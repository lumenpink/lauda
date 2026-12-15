use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use lauda_server::adapters::MaildirBackend;
use lauda_server::app_router;
use lauda_server::domain::ports::MailBackend;
use lauda_types::{LoginRequest, SearchResult, TokenResponse};
use tower::ServiceExt;

const TEST_SECRET: &str = "segredo-de-teste-busca-global";

fn write_msg(dir: &std::path::Path, filename: &str, subject: &str, body: &str, date: &str) {
    std::fs::create_dir_all(dir.join("cur")).unwrap();
    std::fs::create_dir_all(dir.join("new")).unwrap();
    std::fs::create_dir_all(dir.join("tmp")).unwrap();
    let content = format!(
        "From: remetente@2lp.in\nTo: dest@2lp.in\nSubject: {subject}\nDate: {date}\nContent-Type: text/plain; charset=utf-8\n\n{body}\n"
    );
    std::fs::write(dir.join("cur").join(filename), content).unwrap();
}

fn uidlist(dir: &std::path::Path, entries: &[(u32, &str)]) {
    let mut s = String::from("3 V1728000000 N100 Gabcdef\n");
    for (uid, file) in entries {
        s.push_str(&format!("{uid} :{file}\n"));
    }
    std::fs::write(dir.join("dovecot-uidlist"), s).unwrap();
}

/// INBOX com termo comum; Archive com o termo raro "xilofone", que não
/// existe em nenhuma outra caixa.
async fn setup_indexed_backend() -> (tempfile::TempDir, Arc<MaildirBackend>) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_path_buf();

    write_msg(
        &root,
        "1728000001.M1.test:2,S",
        "Relatorio mensal",
        "Segue o relatorio mensal de atividades.",
        "Mon, 05 Oct 2026 12:00:00 +0000",
    );
    uidlist(&root, &[(100, "1728000001.M1.test")]);

    let archive = root.join(".Archive");
    write_msg(
        &archive,
        "1728000002.M2.test:2,S",
        "Instrumento guardado",
        "O xilofone ficou guardado no deposito.",
        "Tue, 06 Oct 2026 12:00:00 +0000",
    );
    uidlist(&archive, &[(300, "1728000002.M2.test")]);

    let backend = Arc::new(
        MaildirBackend::new(&root)
            .with_embedding_provider(lauda_index::DynamicEmbeddingProvider::new_fallback()),
    );
    backend.add_user("lumen", "senha-ficticia-de-teste");
    backend.clone().start_continuous_indexer(1);

    let store = backend.sqlite_index().expect("sqlite_index deve existir");
    let mut ready = false;
    for _ in 0..60 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        if store.indexed_count("INBOX") == 1 && store.indexed_count("Archive") == 1 {
            ready = true;
            break;
        }
    }
    assert!(ready, "INBOX e Archive devem ser indexadas");
    (tmp, backend)
}

#[tokio::test]
async fn global_search_finds_term_that_only_exists_in_archive() {
    let (_tmp, backend) = setup_indexed_backend().await;

    // Busca escopada na INBOX não pode retornar a mensagem da Archive.
    // (A main ainda devolve vizinhos semânticos da própria caixa para
    // termos sem match — defeito do ticket #192/PR #193, fora deste escopo;
    // o que a busca global garante é que a mensagem da Archive não vaza
    // para a busca escopada e aparece na global.)
    let scoped = backend
        .search_messages("lumen", "INBOX", "xilofone")
        .await
        .unwrap();
    assert!(
        scoped
            .messages
            .iter()
            .all(|m| m.subject != "Instrumento guardado"),
        "busca na INBOX não pode retornar mensagem da Archive: {:?}",
        scoped
            .messages
            .iter()
            .map(|m| &m.subject)
            .collect::<Vec<_>>()
    );

    // Busca global acha, com a caixa de origem etiquetada.
    let global = backend
        .search_messages("lumen", "All", "xilofone")
        .await
        .unwrap();
    let found = global
        .messages
        .iter()
        .find(|m| m.subject == "Instrumento guardado")
        .expect("busca global deve encontrar a mensagem da Archive");
    assert_eq!(found.mailbox.as_deref(), Some("Archive"));

    // sync_status global agrega as caixas.
    assert_eq!(global.sync_status.total_count, 2);
    assert_eq!(global.sync_status.indexed_count, 2);
}

#[tokio::test]
async fn search_endpoint_without_box_uses_global_search() {
    let (_tmp, backend) = setup_indexed_backend().await;
    let app = app_router(backend, TEST_SECRET);

    let login = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::to_vec(&LoginRequest {
                        username: "lumen".to_string(),
                        password: "senha-ficticia-de-teste".to_string(),
                        client_type: None,
                    })
                    .unwrap(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login.status(), StatusCode::OK);
    let token: TokenResponse =
        serde_json::from_slice(&login.into_body().collect().await.unwrap().to_bytes()).unwrap();

    // Sem parâmetro de caixa: tem que achar o termo que só existe na Archive.
    let resp = app
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/messages/search?q=xilofone")
                .header(header::AUTHORIZATION, format!("Bearer {}", token.token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let result: SearchResult =
        serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    let found = result
        .messages
        .iter()
        .find(|m| m.subject == "Instrumento guardado")
        .expect("busca sem caixa deve encontrar a mensagem da Archive");
    assert_eq!(found.mailbox.as_deref(), Some("Archive"));
}
