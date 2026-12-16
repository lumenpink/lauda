//! Ticket #215 — stores de CardDAV/CalDAV ligadas no boot.
//!
//! Estes testes exercitam a composição de produção (`resolve_dav_stores` +
//! `app_router_with_events_tokens_and_stores`, a mesma que o `main` usa) e
//! provam três coisas:
//! (a) o builder completo preserva o store **persistente** de tokens de
//!     serviço — a armadilha do `app_router_with_calendar`, que o trocava
//!     pelo de memória e quebrava os tokens;
//! (b) CRUD de contato (CardDAV) e de evento (CalDAV) de ponta a ponta com
//!     autenticação Basic — nada de 501/503 do plano de dados desligado;
//! (c) regressão: a resolução de boot cria os arquivos `.lauda_contacts.db`
//!     e `.lauda_calendar.db` ao lado do maildir, nos caminhos esperados.

use std::path::Path;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use lauda_server::adapters::http::app_router_with_events_tokens_and_stores;
use lauda_server::adapters::in_memory::InMemoryMailBackend;
use lauda_server::adapters::sqlite_tokens::SqliteServiceTokenStore;
use lauda_server::dav_stores::resolve_dav_stores;
use lauda_types::ServiceTokenScope;
use tower::ServiceExt;

fn basic_auth_header() -> String {
    format!(
        "Basic {}",
        base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            "lumen:senha-ficticia-de-teste"
        )
    )
}

fn backend_com_usuario() -> Arc<InMemoryMailBackend> {
    let backend = Arc::new(InMemoryMailBackend::new());
    backend.add_user("lumen", "senha-ficticia-de-teste");
    backend.add_mailbox(
        "lumen",
        lauda_types::MailboxInfo {
            name: "INBOX".to_string(),
            total_messages: 0,
            unread_messages: 0,
        },
    );
    backend
}

/// Monta o app do mesmo jeito que o `main`: stores DAV resolvidas a partir
/// do diretório do maildir e o store de tokens recebido de fora (persistente).
fn app_de_producao(
    maildir: &Path,
    tokens_store: Arc<SqliteServiceTokenStore>,
) -> (axum::Router, lauda_server::dav_stores::DavStores) {
    let dav_stores = resolve_dav_stores(Some(maildir)).expect("resolver stores DAV");
    let (events_tx, _) = tokio::sync::broadcast::channel(128);
    let app = app_router_with_events_tokens_and_stores(
        backend_com_usuario(),
        "test-secret",
        events_tx,
        tokens_store,
        dav_stores.contacts.clone(),
        dav_stores.calendar.clone(),
    );
    (app, dav_stores)
}

#[tokio::test]
async fn builder_completo_preserva_token_de_servico_persistente() {
    let temp_dir = tempfile::tempdir().expect("Criar tempdir");
    let tokens_store = Arc::new(
        SqliteServiceTokenStore::open(temp_dir.path().join(".lauda_tokens.db"))
            .expect("Abrir store de tokens em arquivo"),
    );
    let created = tokens_store
        .create_token("lumen", "teste-215", ServiceTokenScope::Read, None)
        .expect("Criar token de serviço");
    assert!(created.token.starts_with("lauda_svc_"));

    let (app, _dav) = app_de_producao(temp_dir.path(), tokens_store);

    // O token criado no store persistente autentica no app montado pelo
    // builder completo — se o builder trocasse o store pelo de memória
    // (armadilha), este pedido voltaria 401.
    let req = Request::builder()
        .uri("/mailboxes")
        .method("GET")
        .header("Authorization", format!("Bearer {}", created.token))
        .body(Body::empty())
        .unwrap();
    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
}

#[tokio::test]
async fn resolucao_de_boot_cria_arquivos_ao_lado_do_maildir() {
    let temp_dir = tempfile::tempdir().expect("Criar tempdir");
    let stores = resolve_dav_stores(Some(temp_dir.path())).expect("resolver stores DAV");

    assert_eq!(
        stores.contacts_path.as_deref(),
        Some(temp_dir.path().join(".lauda_contacts.db").as_path())
    );
    assert_eq!(
        stores.calendar_path.as_deref(),
        Some(temp_dir.path().join(".lauda_calendar.db").as_path())
    );
    assert!(temp_dir.path().join(".lauda_contacts.db").exists());
    assert!(temp_dir.path().join(".lauda_calendar.db").exists());
    assert_eq!(stores.contacts.count_contacts().unwrap(), 0);
    assert_eq!(stores.calendar.count_events().unwrap(), 0);
}

#[tokio::test]
async fn crud_contato_e_evento_pela_composicao_de_producao() {
    let temp_dir = tempfile::tempdir().expect("Criar tempdir");
    let tokens_store = Arc::new(SqliteServiceTokenStore::in_memory().expect("store em memória"));
    let (app, _dav) = app_de_producao(temp_dir.path(), tokens_store);
    let auth = basic_auth_header();

    // --- CardDAV: criar, ler, editar, excluir ---
    let vcard = "BEGIN:VCARD\r\nVERSION:4.0\r\nUID:teste-215-contato\r\nFN:Teste 215\r\nEMAIL:teste-215@example.org\r\nEND:VCARD\r\n";
    let req = Request::builder()
        .uri("/dav/addressbooks/lumen/default/teste-215-contato.vcf")
        .method("PUT")
        .header("Authorization", &auth)
        .header("Content-Type", "text/vcard; charset=utf-8")
        .body(Body::from(vcard))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert!(
        resp.status() == StatusCode::CREATED || resp.status() == StatusCode::NO_CONTENT,
        "PUT contato devolveu {} (501 = store desligada)",
        resp.status()
    );

    let req = Request::builder()
        .uri("/dav/addressbooks/lumen/default/teste-215-contato.vcf")
        .method("GET")
        .header("Authorization", &auth)
        .body(Body::empty())
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body =
        String::from_utf8_lossy(&resp.into_body().collect().await.unwrap().to_bytes()).to_string();
    assert!(body.contains("Teste 215"));

    let vcard_editado = "BEGIN:VCARD\r\nVERSION:4.0\r\nUID:teste-215-contato\r\nFN:Teste 215 Editado\r\nEMAIL:teste-215@example.org\r\nEND:VCARD\r\n";
    let req = Request::builder()
        .uri("/dav/addressbooks/lumen/default/teste-215-contato.vcf")
        .method("PUT")
        .header("Authorization", &auth)
        .header("Content-Type", "text/vcard; charset=utf-8")
        .body(Body::from(vcard_editado))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert!(resp.status().is_success());

    let req = Request::builder()
        .uri("/dav/addressbooks/lumen/default/teste-215-contato.vcf")
        .method("DELETE")
        .header("Authorization", &auth)
        .body(Body::empty())
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);

    let req = Request::builder()
        .uri("/dav/addressbooks/lumen/default/teste-215-contato.vcf")
        .method("GET")
        .header("Authorization", &auth)
        .body(Body::empty())
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);

    // --- CalDAV: criar, ler, editar, excluir ---
    let ics = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Lauda//PT-BR\r\nBEGIN:VEVENT\r\nUID:teste-215-evento\r\nSUMMARY:Evento Teste 215\r\nDTSTART:20270110T120000Z\r\nDTEND:20270110T130000Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let req = Request::builder()
        .uri("/dav/calendars/lumen/default/teste-215-evento.ics")
        .method("PUT")
        .header("Authorization", &auth)
        .header("Content-Type", "text/calendar; charset=utf-8")
        .body(Body::from(ics))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert!(
        resp.status().is_success(),
        "PUT evento devolveu {} (503 = store desligada)",
        resp.status()
    );

    let req = Request::builder()
        .uri("/dav/calendars/lumen/default/teste-215-evento.ics")
        .method("GET")
        .header("Authorization", &auth)
        .body(Body::empty())
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body =
        String::from_utf8_lossy(&resp.into_body().collect().await.unwrap().to_bytes()).to_string();
    assert!(body.contains("Evento Teste 215"));

    let ics_editado = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Lauda//PT-BR\r\nBEGIN:VEVENT\r\nUID:teste-215-evento\r\nSUMMARY:Evento Teste 215 Editado\r\nDTSTART:20270110T120000Z\r\nDTEND:20270110T130000Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let req = Request::builder()
        .uri("/dav/calendars/lumen/default/teste-215-evento.ics")
        .method("PUT")
        .header("Authorization", &auth)
        .header("Content-Type", "text/calendar; charset=utf-8")
        .body(Body::from(ics_editado))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert!(resp.status().is_success());

    let req = Request::builder()
        .uri("/dav/calendars/lumen/default/teste-215-evento.ics")
        .method("DELETE")
        .header("Authorization", &auth)
        .body(Body::empty())
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);

    let req = Request::builder()
        .uri("/dav/calendars/lumen/default/teste-215-evento.ics")
        .method("GET")
        .header("Authorization", &auth)
        .body(Body::empty())
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}
