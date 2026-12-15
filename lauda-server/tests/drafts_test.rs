use std::fs;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use lauda_server::adapters::maildir::MaildirBackend;
use lauda_server::adapters::sqlite_tokens::SqliteServiceTokenStore;
use lauda_server::app_router_with_service_tokens;
use lauda_types::{
    ComposeForm, ComposeResponse, Draft, LoginRequest, MailboxInfo, ServiceTokenScope,
    TokenResponse,
};
use tower::ServiceExt;

const TEST_SECRET: &str = "segredo-drafts-teste-123456";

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
async fn test_drafts_crud_atomic_edit_send_conflict_and_validation() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path();
    fs::create_dir_all(base.join("cur")).unwrap();
    fs::create_dir_all(base.join("new")).unwrap();
    fs::create_dir_all(base.join("tmp")).unwrap();

    let (_smtp_handle, smtp_port) = spawn_mock_smtp().await;
    let backend = Arc::new(MaildirBackend::with_smtp_endpoint(
        base,
        "127.0.0.1",
        smtp_port,
    ));
    backend.add_user("lumen", "senha-ficticia-de-teste");
    let token_store = SqliteServiceTokenStore::in_memory().unwrap();
    let svc_org = token_store
        .create_token("lumen", "blau-org", ServiceTokenScope::Organize, Some(30))
        .unwrap();
    let app = app_router_with_service_tokens(backend, TEST_SECRET, token_store);
    let jwt = login(&app).await;

    // 1. Criar rascunho sem destinatario (permitido salvar: 201)
    let form_no_to = ComposeForm {
        from: "lumen@2lp.in".to_string(),
        to: "".to_string(),
        subject: "Rascunho 1".to_string(),
        body: "Texto inicial".to_string(),
        thread_id: Some("thread-abc".to_string()),
        in_reply_to_message_id: Some("<orig@2lp.in>".to_string()),
        ..Default::default()
    };
    let create_req = Request::builder()
        .method("POST")
        .uri("/drafts")
        .header(header::AUTHORIZATION, format!("Bearer {}", svc_org.token))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_string(&form_no_to).unwrap()))
        .unwrap();
    let create_resp = app.clone().oneshot(create_req).await.unwrap();
    assert_eq!(create_resp.status(), StatusCode::CREATED);
    let created: Draft =
        serde_json::from_slice(&create_resp.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    assert_eq!(created.subject, "Rascunho 1");
    assert_eq!(created.thread_id.as_deref(), Some("thread-abc"));

    // 2. Enviar rascunho sem destinatario responde 422 (com JWT principal, pois svc_org nao tem send)
    let send_empty_req = Request::builder()
        .method("POST")
        .uri(format!("/drafts/{}/send", created.draft_id))
        .header(header::AUTHORIZATION, format!("Bearer {}", jwt))
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        app.clone().oneshot(send_empty_req).await.unwrap().status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );

    // 3. Token organize nao pode enviar rascunho (403)
    let send_org_req = Request::builder()
        .method("POST")
        .uri(format!("/drafts/{}/send", created.draft_id))
        .header(header::AUTHORIZATION, format!("Bearer {}", svc_org.token))
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        app.clone().oneshot(send_org_req).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );

    // 4. Editar rascunho substitui conteudo sem criar segunda copia em .Drafts
    let form_updated = ComposeForm {
        from: "lumen@2lp.in".to_string(),
        to: "dest@2lp.in".to_string(),
        subject: "Rascunho 1 Editado".to_string(),
        body: "Texto atualizado".to_string(),
        thread_id: Some("thread-abc".to_string()),
        in_reply_to_message_id: Some("<orig@2lp.in>".to_string()),
        ..Default::default()
    };
    let put_req = Request::builder()
        .method("PUT")
        .uri(format!("/drafts/{}", created.draft_id))
        .header(header::AUTHORIZATION, format!("Bearer {}", svc_org.token))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_string(&form_updated).unwrap()))
        .unwrap();
    let put_resp = app.clone().oneshot(put_req).await.unwrap();
    assert_eq!(put_resp.status(), StatusCode::OK);
    let updated: Draft =
        serde_json::from_slice(&put_resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(updated.draft_id, created.draft_id);
    assert_eq!(updated.subject, "Rascunho 1 Editado");
    assert_eq!(updated.to, "dest@2lp.in");

    let list_req = Request::builder()
        .method("GET")
        .uri("/drafts")
        .header(header::AUTHORIZATION, format!("Bearer {}", svc_org.token))
        .body(Body::empty())
        .unwrap();
    let drafts: Vec<Draft> = serde_json::from_slice(
        &app.clone()
            .oneshot(list_req)
            .await
            .unwrap()
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes(),
    )
    .unwrap();
    assert_eq!(drafts.len(), 1);

    // Rascunho nao conta como nao lido em /mailboxes
    let boxes_req = Request::builder()
        .method("GET")
        .uri("/mailboxes")
        .header(header::AUTHORIZATION, format!("Bearer {}", jwt))
        .body(Body::empty())
        .unwrap();
    let boxes: Vec<MailboxInfo> = serde_json::from_slice(
        &app.clone()
            .oneshot(boxes_req)
            .await
            .unwrap()
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes(),
    )
    .unwrap();
    let drafts_box = boxes.iter().find(|b| b.name == "Drafts").unwrap();
    assert_eq!(drafts_box.total_messages, 1);
    assert_eq!(drafts_box.unread_messages, 0);

    // 5. Enviar rascunho remove de Drafts e devolve ComposeResponse; reenviar responde 409
    let send_req = Request::builder()
        .method("POST")
        .uri(format!("/drafts/{}/send", created.draft_id))
        .header(header::AUTHORIZATION, format!("Bearer {}", jwt))
        .body(Body::empty())
        .unwrap();
    let send_resp = app.clone().oneshot(send_req).await.unwrap();
    assert_eq!(send_resp.status(), StatusCode::CREATED);
    let sent_res: ComposeResponse =
        serde_json::from_slice(&send_resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(sent_res.thread_id, "thread-abc");

    let send_again_req = Request::builder()
        .method("POST")
        .uri(format!("/drafts/{}/send", created.draft_id))
        .header(header::AUTHORIZATION, format!("Bearer {}", jwt))
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        app.clone().oneshot(send_again_req).await.unwrap().status(),
        StatusCode::CONFLICT
    );

    let list_after_req = Request::builder()
        .method("GET")
        .uri("/drafts")
        .header(header::AUTHORIZATION, format!("Bearer {}", jwt))
        .body(Body::empty())
        .unwrap();
    let drafts_after: Vec<Draft> = serde_json::from_slice(
        &app.clone()
            .oneshot(list_after_req)
            .await
            .unwrap()
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes(),
    )
    .unwrap();
    assert!(drafts_after.is_empty());

    // 6. Criar e descartar rascunho (DELETE /drafts/{id} -> 204)
    let del_create_req = Request::builder()
        .method("POST")
        .uri("/drafts")
        .header(header::AUTHORIZATION, format!("Bearer {}", svc_org.token))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_string(&form_updated).unwrap()))
        .unwrap();
    let to_del: Draft = serde_json::from_slice(
        &app.clone()
            .oneshot(del_create_req)
            .await
            .unwrap()
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes(),
    )
    .unwrap();

    let del_req = Request::builder()
        .method("DELETE")
        .uri(format!("/drafts/{}", to_del.draft_id))
        .header(header::AUTHORIZATION, format!("Bearer {}", svc_org.token))
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        app.clone().oneshot(del_req).await.unwrap().status(),
        StatusCode::NO_CONTENT
    );
}
