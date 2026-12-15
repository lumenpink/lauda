use std::fs;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use lauda_server::adapters::maildir::MaildirBackend;
use lauda_server::app_router;
use lauda_types::{
    ComposeForm, ComposeResponse, LoginRequest, MessageEnvelope, ThreadDetail, ThreadSummary,
    TokenResponse,
};
use tower::ServiceExt;

const TEST_SECRET: &str = "segredo-threads-teste-123456";

async fn spawn_mock_smtp() -> (tokio::task::JoinHandle<()>, u16) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
                let (reader, mut writer) = socket.split();
                let mut reader = BufReader::new(reader);
                let mut line = String::new();
                let _ = writer
                    .write_all(b"220 mock.smtp.local ESMTP Mock\r\n")
                    .await;
                while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                    let trimmed = line.trim();
                    if trimmed.starts_with("EHLO") || trimmed.starts_with("HELO") {
                        let _ = writer.write_all(b"250-mock.smtp.local\r\n250 OK\r\n").await;
                    } else if trimmed.starts_with("MAIL FROM:") {
                        let _ = writer.write_all(b"250 2.1.0 Sender OK\r\n").await;
                    } else if trimmed.starts_with("RCPT TO:") {
                        let _ = writer.write_all(b"250 2.1.5 Recipient OK\r\n").await;
                    } else if trimmed == "DATA" {
                        let _ = writer
                            .write_all(b"354 Start mail input; end with <CRLF>.<CRLF>\r\n")
                            .await;
                        let mut data_line = String::new();
                        while reader.read_line(&mut data_line).await.unwrap_or(0) > 0 {
                            if data_line.trim() == "." {
                                break;
                            }
                            data_line.clear();
                        }
                        let _ = writer.write_all(b"250 2.0.0 OK: message queued\r\n").await;
                    } else if trimmed == "QUIT" {
                        let _ = writer.write_all(b"221 2.0.0 Bye\r\n").await;
                        break;
                    } else {
                        let _ = writer.write_all(b"500 5.5.1 Unknown\r\n").await;
                    }
                    line.clear();
                }
            });
        }
    });
    (handle, port)
}

async fn login(app: &axum::Router) -> String {
    let req = Request::builder()
        .method("POST")
        .uri("/auth/login")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            serde_json::to_string(&LoginRequest::new("lumen", "senha-ficticia-de-teste")).unwrap(),
        ))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let tok: TokenResponse = serde_json::from_slice(&bytes).unwrap();
    tok.token
}

#[tokio::test]
async fn test_threads_grouping_backfill_move_and_chained_reply() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path();
    fs::create_dir_all(base.join("cur")).unwrap();
    fs::create_dir_all(base.join("new")).unwrap();
    fs::create_dir_all(base.join("tmp")).unwrap();

    // Conversa pre-existente (root + resposta por In-Reply-To/References)
    let root_eml = "From: alice@2lp.in\nTo: lumen@2lp.in\nSubject: Projeto Lauda\nMessage-ID: <root-1@2lp.in>\nDate: Mon, 01 Dec 2026 10:00:00 +0000\n\nOla, tudo bem?\n";
    let reply_eml = "From: bob@2lp.in\nTo: lumen@2lp.in\nSubject: Re: Projeto Lauda\nMessage-ID: <reply-2@2lp.in>\nIn-Reply-To: <root-1@2lp.in>\nReferences: <root-1@2lp.in>\nDate: Mon, 01 Dec 2026 11:00:00 +0000\n\nTudo certo por aqui.\n";
    fs::write(base.join("cur/1001.mail:2,S"), root_eml).unwrap();
    fs::write(base.join("cur/1002.mail:2,"), reply_eml).unwrap();
    fs::write(
        base.join("dovecot-uidlist"),
        "3 V1700000000 N1003\n1001 :1001.mail\n1002 :1002.mail\n",
    )
    .unwrap();

    let (_smtp_handle, smtp_port) = spawn_mock_smtp().await;
    let backend = Arc::new(MaildirBackend::with_smtp_endpoint(
        base,
        "127.0.0.1",
        smtp_port,
    ));
    backend.add_user("lumen", "senha-ficticia-de-teste");
    // Forca indexacao inicial + backfill
    backend.sync_all_mailboxes_once().await;

    let app = app_router(backend, TEST_SECRET);
    let jwt = login(&app).await;

    // 1. GET /messages traz thread_id e message_id iguais para root e reply
    let list_req = Request::builder()
        .method("GET")
        .uri("/messages?box=INBOX")
        .header(header::AUTHORIZATION, format!("Bearer {}", jwt))
        .body(Body::empty())
        .unwrap();
    let list_resp = app.clone().oneshot(list_req).await.unwrap();
    assert_eq!(list_resp.status(), StatusCode::OK);
    let envelopes: Vec<MessageEnvelope> =
        serde_json::from_slice(&list_resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(envelopes.len(), 2);
    let t1 = envelopes[0].thread_id.clone().expect("thread_id esperado");
    let t2 = envelopes[1].thread_id.clone().expect("thread_id esperado");
    assert_eq!(t1, t2);

    // 2. GET /threads?box=INBOX lista 1 conversa agrupada com count=2, unread_count=1
    let threads_req = Request::builder()
        .method("GET")
        .uri("/threads?box=INBOX")
        .header(header::AUTHORIZATION, format!("Bearer {}", jwt))
        .body(Body::empty())
        .unwrap();
    let threads_resp = app.clone().oneshot(threads_req).await.unwrap();
    assert_eq!(threads_resp.status(), StatusCode::OK);
    let summaries: Vec<ThreadSummary> =
        serde_json::from_slice(&threads_resp.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].thread_id, t1);
    assert_eq!(summaries[0].count, 2);
    assert_eq!(summaries[0].unread_count, 1);

    // 3. Mover root (UID 1001) para Archive nao muda thread_id
    let move_req = Request::builder()
        .method("POST")
        .uri("/messages/1001/move?src=INBOX&dest=Archive")
        .header(header::AUTHORIZATION, format!("Bearer {}", jwt))
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        app.clone().oneshot(move_req).await.unwrap().status(),
        StatusCode::NO_CONTENT
    );

    let archive_req = Request::builder()
        .method("GET")
        .uri("/messages?box=Archive")
        .header(header::AUTHORIZATION, format!("Bearer {}", jwt))
        .body(Body::empty())
        .unwrap();
    let archive_envs: Vec<MessageEnvelope> = serde_json::from_slice(
        &app.clone()
            .oneshot(archive_req)
            .await
            .unwrap()
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes(),
    )
    .unwrap();
    assert_eq!(archive_envs.len(), 1);
    assert_eq!(archive_envs[0].thread_id.as_deref(), Some(t1.as_str()));

    // 4. GET /threads/{thread_id} traz original (Archive) + resposta (INBOX) em ordem cronologica
    let detail_req = Request::builder()
        .method("GET")
        .uri(format!("/threads/{}", t1))
        .header(header::AUTHORIZATION, format!("Bearer {}", jwt))
        .body(Body::empty())
        .unwrap();
    let detail_resp = app.clone().oneshot(detail_req).await.unwrap();
    assert_eq!(detail_resp.status(), StatusCode::OK);
    let detail: ThreadDetail =
        serde_json::from_slice(&detail_resp.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    assert_eq!(detail.messages.len(), 2);
    assert_eq!(detail.messages[0].mailbox, "Archive");
    assert_eq!(detail.messages[1].mailbox, "INBOX");

    // 5. Responder via POST /compose com in_reply_to_message_id mantem thread_id e prefixa Re:
    let reply_form = ComposeForm {
        from: "lumen@2lp.in".to_string(),
        to: "alice@2lp.in".to_string(),
        cc: None,
        bcc: None,
        subject: "Projeto Lauda".to_string(),
        body: "Respondendo na mesma thread.".to_string(),
        attachments: Vec::new(),
        thread_id: Some(t1.clone()),
        in_reply_to_message_id: Some("<reply-2@2lp.in>".to_string()),
    };
    let compose_req = Request::builder()
        .method("POST")
        .uri("/compose")
        .header(header::AUTHORIZATION, format!("Bearer {}", jwt))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_string(&reply_form).unwrap()))
        .unwrap();
    let compose_resp = app.clone().oneshot(compose_req).await.unwrap();
    assert_eq!(compose_resp.status(), StatusCode::CREATED);
    let composed: ComposeResponse =
        serde_json::from_slice(&compose_resp.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    assert_eq!(composed.thread_id, t1);

    // Verifica que a mensagem gravada em .Sent tem Re: e In-Reply-To / References
    let sent_msgs_req = Request::builder()
        .method("GET")
        .uri("/messages?box=Sent")
        .header(header::AUTHORIZATION, format!("Bearer {}", jwt))
        .body(Body::empty())
        .unwrap();
    let sent_envs: Vec<MessageEnvelope> = serde_json::from_slice(
        &app.clone()
            .oneshot(sent_msgs_req)
            .await
            .unwrap()
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes(),
    )
    .unwrap();
    assert_eq!(sent_envs.len(), 1);
    assert!(sent_envs[0].subject.starts_with("Re: "));
    assert_eq!(sent_envs[0].thread_id.as_deref(), Some(t1.as_str()));
    assert_eq!(
        sent_envs[0].in_reply_to.as_deref(),
        Some("<reply-2@2lp.in>")
    );
}

#[tokio::test]
async fn test_get_thread_finds_sent_only_thread_when_inbox_indexed() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path();
    for sub in ["cur", "new", "tmp"] {
        fs::create_dir_all(base.join(sub)).unwrap();
    }
    let inbox_eml = "From: alice@2lp.in\nTo: lumen@2lp.in\nSubject: Caixa de entrada\nMessage-ID: <inbox-1@2lp.in>\nDate: Mon, 01 Dec 2026 10:00:00 +0000\n\nMensagem da INBOX.\n";
    fs::write(base.join("cur/1001.mail:2,S"), inbox_eml).unwrap();
    fs::write(
        base.join("dovecot-uidlist"),
        "3 V1700000000 N1002\n1001 :1001.mail\n",
    )
    .unwrap();

    let backend = Arc::new(MaildirBackend::new(base));
    backend.add_user("lumen", "senha-ficticia-de-teste");
    // Indexa a INBOX (indice nao vazio, como em producao)
    backend.sync_all_mailboxes_once().await;

    // Mensagem so na Sent, gravada depois da indexacao: fora do indice
    let sent_dir = base.join(".Sent");
    let sent_eml = "From: lumen@2lp.in\nTo: bob@2lp.in\nSubject: So na Sent\nMessage-ID: <sent-1@2lp.in>\nDate: Mon, 01 Dec 2026 12:00:00 +0000\n\nMensagem enviada.\n";
    fs::write(sent_dir.join("cur/2001.mail:2,S"), sent_eml).unwrap();
    fs::write(
        sent_dir.join("dovecot-uidlist"),
        "3 V1700000000 N2002\n2001 :2001.mail\n",
    )
    .unwrap();

    let app = app_router(backend, TEST_SECRET);
    let jwt = login(&app).await;

    let list_req = Request::builder()
        .method("GET")
        .uri("/messages?box=Sent")
        .header(header::AUTHORIZATION, format!("Bearer {}", jwt))
        .body(Body::empty())
        .unwrap();
    let list_resp = app.clone().oneshot(list_req).await.unwrap();
    assert_eq!(list_resp.status(), StatusCode::OK);
    let envs: Vec<MessageEnvelope> =
        serde_json::from_slice(&list_resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(envs.len(), 1);
    let tid = envs[0].thread_id.clone().expect("thread_id na Sent");

    let thread_req = Request::builder()
        .method("GET")
        .uri(format!("/threads/{}", tid))
        .header(header::AUTHORIZATION, format!("Bearer {}", jwt))
        .body(Body::empty())
        .unwrap();
    let thread_resp = app.clone().oneshot(thread_req).await.unwrap();
    assert_eq!(thread_resp.status(), StatusCode::OK);
    let detail: ThreadDetail =
        serde_json::from_slice(&thread_resp.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    assert_eq!(detail.messages.len(), 1);
    assert_eq!(detail.messages[0].mailbox, "Sent");
    assert_eq!(detail.messages[0].message.envelope.subject, "So na Sent");
}
