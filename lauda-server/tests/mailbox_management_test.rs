use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use lauda_server::adapters::MaildirBackend;
use lauda_server::adapters::in_memory::InMemoryMailBackend;
use lauda_server::adapters::sqlite_tokens::SqliteServiceTokenStore;
use lauda_server::app_router_with_service_tokens;
use lauda_server::domain::ports::{BackendError, MailBackend};
use lauda_types::{
    CreateServiceTokenRequest, CreatedServiceTokenResponse, LoginRequest, MailboxInfo,
    MailboxMutationOutcome, Message, MessageEnvelope, ServiceTokenScope, TokenResponse,
};
use tower::ServiceExt;

const TEST_SECRET: &str = "segredo-de-teste-mailbox-221";

const MSG: &str = "From: remetente@2lp.in\nTo: dest@2lp.in\nSubject: Teste 221\nDate: Mon, 05 Oct 2026 12:00:00 +0000\nContent-Type: text/plain; charset=utf-8\n\nOla!\n";

const SIEVE_COM_PROJETOS: &str = "require [\"fileinto\", \"imap4flags\"];\n\n# rule:[Projetos antigos]\nif header :contains \"from\" \"chefe@example.com\" {\n    fileinto \"Projetos\";\n}\n\n# rule:[Listas da Lumen]\nif header :contains \"list-id\" \"dev\" {\n    fileinto \"Listas/Dev\";\n    stop;\n}\n";

fn maildir_backend(tmp: &tempfile::TempDir) -> MaildirBackend {
    let root = tmp.path();
    std::fs::create_dir_all(root.join("cur")).unwrap();
    std::fs::create_dir_all(root.join("new")).unwrap();
    std::fs::create_dir_all(root.join("tmp")).unwrap();
    let backend = MaildirBackend::new(root);
    backend.add_user("lumen", "senha-ficticia-de-teste");
    backend
}

fn drop_message(root: &std::path::Path, dir_name: &str, uid: u32, fname: &str) {
    let dir = root.join(dir_name);
    std::fs::create_dir_all(dir.join("cur")).unwrap();
    std::fs::create_dir_all(dir.join("new")).unwrap();
    std::fs::create_dir_all(dir.join("tmp")).unwrap();
    std::fs::write(dir.join("cur").join(fname), MSG).unwrap();
    let prefix = fname.split(':').next().unwrap_or(fname);
    std::fs::write(
        dir.join("dovecot-uidlist"),
        format!("3 V1728000000 N100 Gabcdef\n{uid} :{prefix}\n"),
    )
    .unwrap();
}

async fn names(backend: &MaildirBackend) -> Vec<String> {
    backend
        .list_mailboxes("lumen")
        .await
        .unwrap()
        .into_iter()
        .map(|m| m.name)
        .collect()
}

// ---------- Backend Maildir: criar ----------

#[tokio::test]
async fn test_create_mailbox_appears_in_listing_and_on_disk() {
    let tmp = tempfile::tempdir().unwrap();
    let backend = maildir_backend(&tmp);

    let info = backend.create_mailbox("lumen", "Projetos").await.unwrap();
    assert_eq!(info.name, "Projetos");
    assert_eq!(info.total_messages, 0);

    // Maildir++: .Projetos com cur/new/tmp
    for sub in ["cur", "new", "tmp"] {
        assert!(
            tmp.path().join(".Projetos").join(sub).is_dir(),
            "falta {sub}"
        );
    }
    assert!(names(&backend).await.contains(&"Projetos".to_string()));
}

#[tokio::test]
async fn test_create_nested_mailbox_creates_parents() {
    let tmp = tempfile::tempdir().unwrap();
    let backend = maildir_backend(&tmp);

    backend.create_mailbox("lumen", "Listas/Dev").await.unwrap();
    assert!(tmp.path().join(".Listas.Dev").join("cur").is_dir());
    assert!(tmp.path().join(".Listas").join("cur").is_dir());
    let ns = names(&backend).await;
    assert!(ns.contains(&"Listas".to_string()), "mãe aparece: {ns:?}");
    assert!(
        ns.contains(&"Listas/Dev".to_string()),
        "filha aparece: {ns:?}"
    );
}

#[tokio::test]
async fn test_create_duplicate_and_invalid_do_not_touch_disk() {
    let tmp = tempfile::tempdir().unwrap();
    let backend = maildir_backend(&tmp);
    backend.create_mailbox("lumen", "Projetos").await.unwrap();

    let dup = backend.create_mailbox("lumen", "projetos").await;
    assert!(
        matches!(dup, Err(BackendError::Conflict(_))),
        "duplicada case-insensitive é conflito: {dup:?}"
    );

    for bad in ["Com.Ponto", "Projetos//Sub", ""] {
        let res = backend.create_mailbox("lumen", bad).await;
        assert!(
            matches!(res, Err(BackendError::Unprocessable(_))),
            "nome inválido {bad:?} é 422: {res:?}"
        );
    }
    // Nada além de .Projetos foi criado
    let dirs: Vec<String> = std::fs::read_dir(tmp.path())
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.starts_with('.') && !n.ends_with(".db"))
        .collect();
    assert!(
        !dirs.iter().any(|d| d.contains("Ponto")),
        "lixo em disco: {dirs:?}"
    );
}

#[tokio::test]
async fn test_create_special_name_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let backend = maildir_backend(&tmp);
    for special in ["Sent", "INBOX", "All", "Archive"] {
        let res = backend.create_mailbox("lumen", special).await;
        assert!(
            matches!(res, Err(BackendError::Unprocessable(_))),
            "criar {special} deveria ser recusado: {res:?}"
        );
    }
}

// ---------- Backend Maildir: renomear ----------

#[tokio::test]
async fn test_rename_preserves_messages_and_uids() {
    let tmp = tempfile::tempdir().unwrap();
    let backend = maildir_backend(&tmp);
    backend.create_mailbox("lumen", "Projetos").await.unwrap();
    drop_message(tmp.path(), ".Projetos", 555, "1728000999.M1P1.test:2,S");

    let outcome = backend
        .rename_mailbox("lumen", "Projetos", "Trabalho")
        .await
        .unwrap();
    assert_eq!(outcome.name, "Trabalho");
    assert_eq!(outcome.previous_name.as_deref(), Some("Projetos"));

    assert!(!tmp.path().join(".Projetos").exists());
    assert!(tmp.path().join(".Trabalho").join("cur").is_dir());

    let msgs = backend
        .list_messages("lumen", "Trabalho", None, None)
        .await
        .unwrap();
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0].uid, 555, "UID viaja com o dovecot-uidlist");
    assert!(names(&backend).await.contains(&"Trabalho".to_string()));
}

#[tokio::test]
async fn test_rename_rewrites_sieve_and_reports_rules() {
    let tmp = tempfile::tempdir().unwrap();
    let backend = maildir_backend(&tmp);
    backend
        .put_sieve_script("lumen", SIEVE_COM_PROJETOS)
        .await
        .unwrap();
    backend.create_mailbox("lumen", "Projetos").await.unwrap();

    let outcome = backend
        .rename_mailbox("lumen", "Projetos", "Trabalho")
        .await
        .unwrap();
    assert_eq!(
        outcome.sieve_rules_updated,
        vec!["Projetos antigos".to_string()]
    );

    let script = backend.get_sieve_script("lumen").await.unwrap();
    assert!(
        script.contains("fileinto \"Trabalho\";"),
        "script: {script}"
    );
    assert!(!script.contains("fileinto \"Projetos\";"));
    // Referência de outra pasta fica intacta
    assert!(script.contains("fileinto \"Listas/Dev\";"));
}

#[tokio::test]
async fn test_rename_parent_rewrites_subfolder_dirs_and_sieve_prefix() {
    let tmp = tempfile::tempdir().unwrap();
    let backend = maildir_backend(&tmp);
    backend
        .put_sieve_script("lumen", SIEVE_COM_PROJETOS)
        .await
        .unwrap();
    backend.create_mailbox("lumen", "Listas/Dev").await.unwrap();

    let outcome = backend
        .rename_mailbox("lumen", "Listas", "Coleções")
        .await
        .unwrap();
    assert_eq!(
        outcome.sieve_rules_updated,
        vec!["Listas da Lumen".to_string()]
    );
    assert!(tmp.path().join(".Coleções.Dev").join("cur").is_dir());
    assert!(tmp.path().join(".Coleções").join("cur").is_dir());
    let script = backend.get_sieve_script("lumen").await.unwrap();
    assert!(script.contains("fileinto \"Coleções/Dev\";"));
    let ns = names(&backend).await;
    assert!(ns.contains(&"Coleções/Dev".to_string()), "{ns:?}");
}

#[tokio::test]
async fn test_rename_refusals() {
    let tmp = tempfile::tempdir().unwrap();
    let backend = maildir_backend(&tmp);
    backend.create_mailbox("lumen", "Projetos").await.unwrap();
    backend.create_mailbox("lumen", "Trabalho").await.unwrap();

    // Origem especial
    assert!(matches!(
        backend.rename_mailbox("lumen", "Trash", "Lixeira").await,
        Err(BackendError::Unprocessable(_))
    ));
    // Origem inexistente
    assert!(matches!(
        backend.rename_mailbox("lumen", "Fantasma", "Novo").await,
        Err(BackendError::NotFound(_))
    ));
    // Destino existente
    assert!(matches!(
        backend
            .rename_mailbox("lumen", "Projetos", "Trabalho")
            .await,
        Err(BackendError::Conflict(_))
    ));
    // Destino descendente da origem
    assert!(matches!(
        backend
            .rename_mailbox("lumen", "Projetos", "Projetos/Sub")
            .await,
        Err(BackendError::Unprocessable(_))
    ));
    // Destino inválido
    assert!(matches!(
        backend
            .rename_mailbox("lumen", "Projetos", "Com.Ponto")
            .await,
        Err(BackendError::Unprocessable(_))
    ));
}

#[tokio::test]
async fn test_rename_migrates_index_rows() {
    let tmp = tempfile::tempdir().unwrap();
    let backend = maildir_backend(&tmp);
    // Mensagem na INBOX (uid 100): o root É a INBOX.
    drop_message(tmp.path(), ".", 100, "1728000100.M1P1.test:2,S");
    backend.create_mailbox("lumen", "Destino").await.unwrap();
    backend
        .move_message("lumen", "INBOX", "Destino", 100)
        .await
        .unwrap();

    let store = backend.sqlite_index().expect("índice aberto");
    let before = store.get_indexed_uids("Destino").unwrap();
    assert!(!before.is_empty(), "move indexou a mensagem no destino");
    assert!(store.get_indexed_uids("DestinoNovo").unwrap().is_empty());

    backend
        .rename_mailbox("lumen", "Destino", "DestinoNovo")
        .await
        .unwrap();

    assert_eq!(store.get_indexed_uids("DestinoNovo").unwrap(), before);
    assert!(
        store.get_indexed_uids("Destino").unwrap().is_empty(),
        "nenhuma linha órfã sob o nome antigo"
    );
}

// ---------- Backend Maildir: excluir ----------

#[tokio::test]
async fn test_delete_empty_mailbox() {
    let tmp = tempfile::tempdir().unwrap();
    let backend = maildir_backend(&tmp);
    backend.create_mailbox("lumen", "Projetos").await.unwrap();

    let outcome = backend.delete_mailbox("lumen", "Projetos").await.unwrap();
    assert_eq!(outcome.name, "Projetos");
    assert!(outcome.sieve_rules_affected.is_empty());
    assert!(!tmp.path().join(".Projetos").exists());
    assert!(!names(&backend).await.contains(&"Projetos".to_string()));
}

#[tokio::test]
async fn test_delete_nonempty_refused_with_count() {
    let tmp = tempfile::tempdir().unwrap();
    let backend = maildir_backend(&tmp);
    backend.create_mailbox("lumen", "Projetos").await.unwrap();
    drop_message(tmp.path(), ".Projetos", 555, "1728000999.M1P1.test:2,S");

    match backend.delete_mailbox("lumen", "Projetos").await {
        Err(BackendError::Conflict(msg)) => {
            assert!(msg.contains('1'), "contagem na mensagem: {msg}");
        }
        other => panic!("não vazia deveria ser conflito: {other:?}"),
    }
    assert!(tmp.path().join(".Projetos").exists(), "nada foi apagado");
}

#[tokio::test]
async fn test_delete_with_subfolders_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let backend = maildir_backend(&tmp);
    backend.create_mailbox("lumen", "Listas/Dev").await.unwrap();

    match backend.delete_mailbox("lumen", "Listas").await {
        Err(BackendError::Conflict(msg)) => {
            assert!(msg.contains("Listas/Dev"), "subpasta nomeada: {msg}");
        }
        other => panic!("com subpastas deveria ser conflito: {other:?}"),
    }
    assert!(tmp.path().join(".Listas").exists());
}

#[tokio::test]
async fn test_delete_with_sieve_references_refused_listing_rules() {
    let tmp = tempfile::tempdir().unwrap();
    let backend = maildir_backend(&tmp);
    backend
        .put_sieve_script("lumen", SIEVE_COM_PROJETOS)
        .await
        .unwrap();
    backend.create_mailbox("lumen", "Projetos").await.unwrap();

    match backend.delete_mailbox("lumen", "Projetos").await {
        Err(BackendError::Conflict(msg)) => {
            assert!(
                msg.contains("Projetos antigos"),
                "regra afetada aparece na mensagem: {msg}"
            );
        }
        other => panic!("com regras referenciando deveria ser conflito: {other:?}"),
    }
    assert!(tmp.path().join(".Projetos").exists(), "nada foi apagado");
    // E o script segue intacto
    let script = backend.get_sieve_script("lumen").await.unwrap();
    assert!(script.contains("fileinto \"Projetos\";"));
}

#[tokio::test]
async fn test_delete_special_and_missing_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let backend = maildir_backend(&tmp);
    assert!(matches!(
        backend.delete_mailbox("lumen", "Trash").await,
        Err(BackendError::Unprocessable(_))
    ));
    assert!(matches!(
        backend.delete_mailbox("lumen", "INBOX").await,
        Err(BackendError::Unprocessable(_))
    ));
    assert!(matches!(
        backend.delete_mailbox("lumen", "Fantasma").await,
        Err(BackendError::NotFound(_))
    ));
}

// ---------- API HTTP (fake in-memory, mesma suíte de contrato) ----------

fn api_backend() -> Arc<InMemoryMailBackend> {
    let backend = Arc::new(InMemoryMailBackend::new());
    backend.add_user("lumen", "senha-ficticia-de-teste");
    backend.add_mailbox(
        "lumen",
        MailboxInfo {
            name: "INBOX".to_string(),
            total_messages: 0,
            unread_messages: 0,
        },
    );
    backend
}

fn api_app(backend: Arc<InMemoryMailBackend>) -> axum::Router {
    let store = SqliteServiceTokenStore::in_memory().unwrap();
    app_router_with_service_tokens(backend, TEST_SECRET, store)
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
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice::<TokenResponse>(&body)
        .unwrap()
        .token
}

async fn call(
    app: &axum::Router,
    method: &str,
    uri: &str,
    token: &str,
    json: Option<serde_json::Value>,
) -> (StatusCode, String) {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"));
    let body = match json {
        Some(v) => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            Body::from(v.to_string())
        }
        None => Body::empty(),
    };
    let resp = app
        .clone()
        .oneshot(builder.body(body).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8_lossy(&bytes).to_string())
}

#[tokio::test]
async fn test_api_create_rename_delete_flow() {
    let backend = api_backend();
    let app = api_app(backend);
    let jwt = login(&app).await;

    let (status, body) = call(
        &app,
        "POST",
        "/mailboxes",
        &jwt,
        Some(serde_json::json!({"name": "Projetos"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "corpo: {body}");
    let info: MailboxInfo = serde_json::from_str(&body).unwrap();
    assert_eq!(info.name, "Projetos");

    let (status, body) = call(&app, "GET", "/mailboxes", &jwt, None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("Projetos"), "listagem reflete: {body}");

    let (status, body) = call(
        &app,
        "POST",
        "/mailboxes/rename",
        &jwt,
        Some(serde_json::json!({"from": "Projetos", "to": "Trabalho"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "corpo: {body}");
    let outcome: MailboxMutationOutcome = serde_json::from_str(&body).unwrap();
    assert_eq!(outcome.name, "Trabalho");
    assert_eq!(outcome.previous_name.as_deref(), Some("Projetos"));

    let (status, _) = call(
        &app,
        "POST",
        "/mailboxes/delete",
        &jwt,
        Some(serde_json::json!({"name": "Trabalho"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (_, body) = call(&app, "GET", "/mailboxes", &jwt, None).await;
    assert!(!body.contains("Trabalho"), "sumiu da listagem: {body}");
}

#[tokio::test]
async fn test_api_error_mapping() {
    let backend = api_backend();
    let app = api_app(backend);
    let jwt = login(&app).await;

    // Nome inválido -> 422
    let (status, _) = call(
        &app,
        "POST",
        "/mailboxes",
        &jwt,
        Some(serde_json::json!({"name": "Com.Ponto"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    // Nome reservado -> 422
    let (status, _) = call(
        &app,
        "POST",
        "/mailboxes",
        &jwt,
        Some(serde_json::json!({"name": "Sent"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    // Duplicada -> 409
    call(
        &app,
        "POST",
        "/mailboxes",
        &jwt,
        Some(serde_json::json!({"name": "Projetos"})),
    )
    .await;
    let (status, _) = call(
        &app,
        "POST",
        "/mailboxes",
        &jwt,
        Some(serde_json::json!({"name": "Projetos"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // Renomear inexistente -> 404
    let (status, _) = call(
        &app,
        "POST",
        "/mailboxes/rename",
        &jwt,
        Some(serde_json::json!({"from": "Fantasma", "to": "Novo"})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Excluir especial -> 422
    let (status, _) = call(
        &app,
        "POST",
        "/mailboxes/delete",
        &jwt,
        Some(serde_json::json!({"name": "INBOX"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn test_api_delete_with_sieve_references_returns_409_with_rule_names() {
    let backend = api_backend();
    backend
        .put_sieve_script("lumen", SIEVE_COM_PROJETOS)
        .await
        .unwrap();
    let app = api_app(backend);
    let jwt = login(&app).await;

    call(
        &app,
        "POST",
        "/mailboxes",
        &jwt,
        Some(serde_json::json!({"name": "Projetos"})),
    )
    .await;
    let (status, body) = call(
        &app,
        "POST",
        "/mailboxes/delete",
        &jwt,
        Some(serde_json::json!({"name": "Projetos"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(
        body.contains("Projetos antigos"),
        "regra afetada na resposta: {body}"
    );
}

#[tokio::test]
async fn test_api_delete_nonempty_returns_409() {
    let backend = api_backend();
    backend.add_mailbox(
        "lumen",
        MailboxInfo {
            name: "Cheia".to_string(),
            total_messages: 0,
            unread_messages: 0,
        },
    );
    backend.add_message(
        "lumen",
        "Cheia",
        Message {
            envelope: MessageEnvelope {
                uid: 42,
                subject: "Ocupa a caixa".to_string(),
                sender: "alguem@2lp.in".to_string(),
                date: "2026-12-07T10:00:00Z".to_string(),
                ..Default::default()
            },
            attachments: Vec::new(),
            txt_auto: None,
            txt_original: None,
            html_sanitized: None,
        },
    );
    let app = api_app(backend);
    let jwt = login(&app).await;

    let (status, body) = call(
        &app,
        "POST",
        "/mailboxes/delete",
        &jwt,
        Some(serde_json::json!({"name": "Cheia"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "corpo: {body}");
}

async fn create_service_token(
    app: &axum::Router,
    jwt: &str,
    name: &str,
    scope: ServiceTokenScope,
) -> CreatedServiceTokenResponse {
    let payload = CreateServiceTokenRequest {
        name: name.to_string(),
        scope,
        expires_in_days: Some(365),
    };
    let req = Request::builder()
        .method("POST")
        .uri("/auth/service-tokens")
        .header(header::AUTHORIZATION, format!("Bearer {jwt}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_string(&payload).unwrap()))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&body).unwrap()
}

#[tokio::test]
async fn test_api_service_token_requires_admin_scope() {
    let backend = api_backend();
    let app = api_app(backend);
    let jwt = login(&app).await;

    let read = create_service_token(&app, &jwt, "leitura", ServiceTokenScope::Read).await;
    let (status, _) = call(
        &app,
        "POST",
        "/mailboxes",
        &read.token,
        Some(serde_json::json!({"name": "Projetos"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "Read não cria pasta");

    let organize = create_service_token(&app, &jwt, "organiza", ServiceTokenScope::Organize).await;
    let (status, _) = call(
        &app,
        "POST",
        "/mailboxes",
        &organize.token,
        Some(serde_json::json!({"name": "Projetos"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "Organize não cria pasta");

    let admin = create_service_token(&app, &jwt, "admin", ServiceTokenScope::Admin).await;
    let (status, body) = call(
        &app,
        "POST",
        "/mailboxes",
        &admin.token,
        Some(serde_json::json!({"name": "Projetos"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "Admin cria: {body}");
}
