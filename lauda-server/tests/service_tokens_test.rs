use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use lauda_server::adapters::in_memory::InMemoryMailBackend;
use lauda_server::adapters::sqlite_tokens::SqliteServiceTokenStore;
use lauda_server::app_router_with_service_tokens;
use lauda_types::{
    ComposeForm, CreateServiceTokenRequest, CreatedServiceTokenResponse, LoginRequest, MailboxInfo,
    Message, MessageEnvelope, ServiceTokenInfo, ServiceTokenScope, TokenResponse,
};
use tower::ServiceExt;

const TEST_SECRET: &str = "segredo-super-secreto-de-teste-123456";

fn setup_backend() -> Arc<InMemoryMailBackend> {
    let backend = Arc::new(InMemoryMailBackend::new());
    backend.add_user("lumen", "senha-ficticia-de-teste");
    backend.add_mailbox(
        "lumen",
        MailboxInfo {
            name: "INBOX".to_string(),
            total_messages: 1,
            unread_messages: 1,
        },
    );
    backend.add_mailbox(
        "lumen",
        MailboxInfo {
            name: "Archive".to_string(),
            total_messages: 0,
            unread_messages: 0,
        },
    );
    backend.add_message(
        "lumen",
        "INBOX",
        Message {
            envelope: MessageEnvelope {
                uid: 1001,
                subject: "Assunto Sigiloso".to_string(),
                sender: "remetente@2lp.in".to_string(),
                date: "2026-12-07T10:00:00Z".to_string(),
                cc: None,
                has_attachments: false,
                is_read: false,
                is_flagged: false,
                crypto_meta: None,
                ..Default::default()
            },
            attachments: Vec::new(),
            txt_auto: Some("Corpo secreto do email.".to_string()),
            txt_original: Some("Corpo secreto do email.".to_string()),
            html_sanitized: None,
        },
    );
    backend
}

async fn login_user(app: &axum::Router) -> String {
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
    let token_resp: TokenResponse = serde_json::from_slice(&body).unwrap();
    token_resp.token
}

async fn create_token(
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
        .header(header::AUTHORIZATION, format!("Bearer {}", jwt))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_string(&payload).unwrap()))
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&body).unwrap()
}

#[tokio::test]
async fn test_service_token_lifecycle_scopes_and_audit() {
    let backend = setup_backend();
    let store = SqliteServiceTokenStore::in_memory().unwrap();
    let app = app_router_with_service_tokens(backend, TEST_SECRET, store.clone());

    let jwt = login_user(&app).await;

    // 1. Criar token read: mostra valor uma vez com prefixo lauda_svc_
    let created_read = create_token(&app, &jwt, "blau-leitura", ServiceTokenScope::Read).await;
    assert!(created_read.token.starts_with("lauda_svc_"));
    assert_eq!(created_read.scope, ServiceTokenScope::Read);

    // 2. Listagem nao expoe valor do token e hash guardado nao e o token cru
    let list_req = Request::builder()
        .method("GET")
        .uri("/auth/service-tokens")
        .header(header::AUTHORIZATION, format!("Bearer {}", jwt))
        .body(Body::empty())
        .unwrap();
    let list_resp = app.clone().oneshot(list_req).await.unwrap();
    assert_eq!(list_resp.status(), StatusCode::OK);
    let list_bytes = list_resp.into_body().collect().await.unwrap().to_bytes();
    let list_str = String::from_utf8_lossy(&list_bytes);
    assert!(!list_str.contains(&created_read.token));
    let tokens: Vec<ServiceTokenInfo> = serde_json::from_slice(&list_bytes).unwrap();
    assert_eq!(tokens.len(), 1);
    assert_eq!(tokens[0].id, created_read.id);

    // 3. Token read le caixas (200) mas nao envia nem organiza (403)
    let read_req = Request::builder()
        .method("GET")
        .uri("/mailboxes")
        .header(
            header::AUTHORIZATION,
            format!("Bearer {}", created_read.token),
        )
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        app.clone().oneshot(read_req).await.unwrap().status(),
        StatusCode::OK
    );

    let compose_form = ComposeForm {
        from: "lumen@2lp.in".to_string(),
        to: "dest@2lp.in".to_string(),
        cc: None,
        bcc: None,
        subject: "Assunto Teste".to_string(),
        body: "Corpo confidencial".to_string(),
        attachments: Vec::new(),
        ..Default::default()
    };
    let compose_read_req = Request::builder()
        .method("POST")
        .uri("/compose")
        .header(
            header::AUTHORIZATION,
            format!("Bearer {}", created_read.token),
        )
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_string(&compose_form).unwrap()))
        .unwrap();
    assert_eq!(
        app.clone()
            .oneshot(compose_read_req)
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );

    let mark_read_req = Request::builder()
        .method("PATCH")
        .uri("/messages/1001/read?box=INBOX&read=true")
        .header(
            header::AUTHORIZATION,
            format!("Bearer {}", created_read.token),
        )
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        app.clone().oneshot(mark_read_req).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );

    // 4. Token organize organiza (204) mas nao envia (403)
    let created_org = create_token(&app, &jwt, "blau-organiza", ServiceTokenScope::Organize).await;
    let mark_org_req = Request::builder()
        .method("PATCH")
        .uri("/messages/1001/read?box=INBOX&read=true")
        .header(
            header::AUTHORIZATION,
            format!("Bearer {}", created_org.token),
        )
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        app.clone().oneshot(mark_org_req).await.unwrap().status(),
        StatusCode::NO_CONTENT
    );

    let compose_org_req = Request::builder()
        .method("POST")
        .uri("/compose")
        .header(
            header::AUTHORIZATION,
            format!("Bearer {}", created_org.token),
        )
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_string(&compose_form).unwrap()))
        .unwrap();
    assert_eq!(
        app.clone().oneshot(compose_org_req).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );

    // 5. Token send pode enviar (201) mas nao pode listar/revogar tokens (403) nem acessar CardDAV (403)
    let created_send = create_token(&app, &jwt, "blau-envio", ServiceTokenScope::Send).await;
    let compose_send_req = Request::builder()
        .method("POST")
        .uri("/compose")
        .header(
            header::AUTHORIZATION,
            format!("Bearer {}", created_send.token),
        )
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_string(&compose_form).unwrap()))
        .unwrap();
    assert_eq!(
        app.clone()
            .oneshot(compose_send_req)
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED
    );

    let admin_with_svc_req = Request::builder()
        .method("GET")
        .uri("/auth/service-tokens")
        .header(
            header::AUTHORIZATION,
            format!("Bearer {}", created_send.token),
        )
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        app.clone()
            .oneshot(admin_with_svc_req)
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );

    let carddav_with_svc_req = Request::builder()
        .method("GET")
        .uri("/dav/addressbooks/lumen/")
        .header(
            header::AUTHORIZATION,
            format!("Bearer {}", created_read.token),
        )
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        app.clone()
            .oneshot(carddav_with_svc_req)
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );

    // 6. Revogacao imediata faz proxima chamada responder 401
    let revoke_req = Request::builder()
        .method("DELETE")
        .uri(format!("/auth/service-tokens/{}", created_read.id))
        .header(header::AUTHORIZATION, format!("Bearer {}", jwt))
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        app.clone().oneshot(revoke_req).await.unwrap().status(),
        StatusCode::NO_CONTENT
    );

    let revoked_req = Request::builder()
        .method("GET")
        .uri("/mailboxes")
        .header(
            header::AUTHORIZATION,
            format!("Bearer {}", created_read.token),
        )
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        app.clone().oneshot(revoked_req).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );

    // 7. Auditoria registrada sem expor token cru, assunto, corpo ou destinatario
    let audits = store.list_audit_entries(50).unwrap();
    assert!(!audits.is_empty());
    assert!(audits.iter().any(|a| a.token_id == created_read.id));
    for entry in &audits {
        assert!(!entry.route.contains(&created_read.token));
        assert!(!entry.route.contains("Corpo confidencial"));
        assert!(!entry.route.contains("dest@2lp.in"));
    }

    // 8. Token de servico invalido ou expirado responde 401
    let invalid_req = Request::builder()
        .method("GET")
        .uri("/mailboxes")
        .header(header::AUTHORIZATION, "Bearer lauda_svc_invalido_123")
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        app.clone().oneshot(invalid_req).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn test_admin_scope_covers_sieve_and_contacts_but_not_token_management() {
    let backend = setup_backend();
    let store = SqliteServiceTokenStore::in_memory().unwrap();
    let app = app_router_with_service_tokens(backend, TEST_SECRET, store.clone());
    let jwt = login_user(&app).await;

    let created_org = create_token(&app, &jwt, "blau-organiza", ServiceTokenScope::Organize).await;
    let created_send = create_token(&app, &jwt, "blau-envio", ServiceTokenScope::Send).await;
    let created_admin = create_token(&app, &jwt, "blau-admin", ServiceTokenScope::Admin).await;
    assert_eq!(created_admin.scope, ServiceTokenScope::Admin);

    let rules_body = serde_json::json!({
        "raw_script": "require [\"fileinto\"];\n",
        "rules": []
    })
    .to_string();
    let sync_body = serde_json::json!({}).to_string();

    async fn status_of(
        app: &axum::Router,
        method: &str,
        uri: &str,
        token: &str,
        body: Option<String>,
    ) -> StatusCode {
        let mut builder = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::AUTHORIZATION, format!("Bearer {}", token));
        let body = match body {
            Some(b) => {
                builder = builder.header(header::CONTENT_TYPE, "application/json");
                Body::from(b)
            }
            None => Body::empty(),
        };
        app.clone()
            .oneshot(builder.body(body).unwrap())
            .await
            .unwrap()
            .status()
    }

    // Leitura de regras e contatos: qualquer escopo de servico le (200)
    for token in [
        &created_org.token,
        &created_send.token,
        &created_admin.token,
    ] {
        assert_eq!(
            status_of(&app, "GET", "/rules", token, None).await,
            StatusCode::OK
        );
        assert_eq!(
            status_of(&app, "GET", "/contacts", token, None).await,
            StatusCode::OK
        );
    }

    // Escrita Sieve e sync de contatos: organize/send 403, admin passa
    for token in [&created_org.token, &created_send.token] {
        assert_eq!(
            status_of(&app, "PUT", "/rules", token, Some(rules_body.clone())).await,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            status_of(
                &app,
                "POST",
                "/contacts/sync",
                token,
                Some(sync_body.clone())
            )
            .await,
            StatusCode::FORBIDDEN
        );
    }
    assert_eq!(
        status_of(
            &app,
            "PUT",
            "/rules",
            &created_admin.token,
            Some(rules_body.clone())
        )
        .await,
        StatusCode::NO_CONTENT
    );
    // Sem contacts store neste router, admin passa do gate de escopo e cai no 501
    assert_eq!(
        status_of(
            &app,
            "POST",
            "/contacts/sync",
            &created_admin.token,
            Some(sync_body.clone())
        )
        .await,
        StatusCode::NOT_IMPLEMENTED
    );

    // Gestao de tokens continua JWT-only, mesmo para admin
    assert_eq!(
        status_of(
            &app,
            "GET",
            "/auth/service-tokens",
            &created_admin.token,
            None
        )
        .await,
        StatusCode::FORBIDDEN
    );
    let create_payload = CreateServiceTokenRequest {
        name: "escalacao".to_string(),
        scope: ServiceTokenScope::Admin,
        expires_in_days: Some(30),
    };
    assert_eq!(
        status_of(
            &app,
            "POST",
            "/auth/service-tokens",
            &created_admin.token,
            Some(serde_json::to_string(&create_payload).unwrap())
        )
        .await,
        StatusCode::FORBIDDEN
    );
}
