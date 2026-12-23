//! Testes da aplicação retroativa de regras (lauda#222): prévia,
//! aplicação com relatório, descarte pra Trash, regras não aplicáveis e
//! interrupção no meio — com Maildir em tmp e pela API HTTP.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use lauda_server::adapters::MaildirBackend;
use lauda_server::adapters::in_memory::InMemoryMailBackend;
use lauda_server::adapters::sqlite_tokens::SqliteServiceTokenStore;
use lauda_server::app_router_with_service_tokens;
use lauda_server::domain::ports::{BackendError, MailBackend};
use lauda_server::domain::rule_apply::{RuleApplyRegistry, preview_rule_apply};
use lauda_types::rule_apply::{RuleApplyJobView, RuleApplyPreview, RuleApplyStatus};
use lauda_types::{
    ComposeForm, ComposeResponse, LoginRequest, MailboxInfo, Message, MessageEnvelope,
    SearchResult, TokenResponse,
};
use tokio::sync::Semaphore;
use tower::ServiceExt;

const TEST_SECRET: &str = "segredo-super-secreto-de-teste-123456";

const SCRIPT_PROJETOS: &str = "require [\"fileinto\", \"imap4flags\"];\n\n# rule:[Do chefe]\nif header :contains \"from\" \"chefe@example.com\" {\n    fileinto \"Projetos\";\n    stop;\n}\n";

const SCRIPT_COMPLETO: &str = "require [\"fileinto\", \"imap4flags\"];\n\n# rule:[Do chefe]\nif header :contains \"from\" \"chefe@example.com\" {\n    fileinto \"Projetos\";\n    stop;\n}\n\n# rule:[Spam]\nif header :contains \"from\" \"spam@example.com\" {\n    discard;\n}\n\n# rule:[Lista dev]\nif header :contains \"list-id\" \"dev\" {\n    fileinto \"Listas/Dev\";\n    stop;\n}\n";

fn raw_msg(from: &str, subject: &str) -> String {
    format!(
        "From: {from}\nTo: dest@2lp.in\nSubject: {subject}\nDate: Mon, 05 Oct 2026 12:00:00 +0000\nContent-Type: text/plain; charset=utf-8\n\nOla!\n"
    )
}

// ---------- Maildir em tmp ----------

fn maildir_backend(tmp: &tempfile::TempDir) -> MaildirBackend {
    let root = tmp.path();
    for sub in ["cur", "new", "tmp"] {
        std::fs::create_dir_all(root.join(sub)).unwrap();
    }
    let backend = MaildirBackend::new(root);
    backend.add_user("lumen", "senha-ficticia-de-teste");
    backend
}

/// Escreve `msgs` (uid, remetente, assunto) numa caixa Maildir++ e
/// regenera o `dovecot-uidlist` da caixa com todas as entradas.
fn seed_box(root: &std::path::Path, dir_name: &str, msgs: &[(u32, &str, &str)]) {
    let dir = if dir_name.is_empty() {
        root.to_path_buf()
    } else {
        root.join(dir_name)
    };
    for sub in ["cur", "new", "tmp"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    let mut uidlist = String::from("3 V1728000000 N100 Gabcdef\n");
    for (uid, from, subject) in msgs {
        let fname = format!("1700000{uid:03}.M{uid}P{uid}.example:2,S");
        std::fs::write(dir.join("cur").join(&fname), raw_msg(from, subject)).unwrap();
        let prefix = fname.split(':').next().unwrap();
        uidlist.push_str(&format!("{uid} :{prefix}\n"));
    }
    std::fs::write(dir.join("dovecot-uidlist"), uidlist).unwrap();
}

fn count_files(root: &std::path::Path, dir_name: &str) -> usize {
    let dir = if dir_name.is_empty() {
        root.to_path_buf()
    } else {
        root.join(dir_name)
    };
    std::fs::read_dir(dir.join("cur"))
        .map(|rd| rd.count())
        .unwrap_or(0)
}

async fn wait_job(registry: &RuleApplyRegistry, job_id: &str) -> RuleApplyJobView {
    for _ in 0..500 {
        let view = registry.get("lumen", job_id).expect("job existe");
        if view.status != RuleApplyStatus::Running {
            return view;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("job não terminou a tempo");
}

#[tokio::test]
async fn maildir_previa_conta_sem_mover_nada() {
    let tmp = tempfile::tempdir().unwrap();
    let backend = maildir_backend(&tmp);
    seed_box(
        tmp.path(),
        "",
        &[
            (1, "chefe@example.com", "Relatório"),
            (2, "outra@example.com", "Oi"),
            (3, "chefe@example.com", "Reunião"),
            (4, "spam@example.com", "Ganhe dinheiro"),
        ],
    );
    backend
        .put_sieve_script("lumen", SCRIPT_COMPLETO)
        .await
        .unwrap();

    let preview = preview_rule_apply(&backend, "lumen", "INBOX")
        .await
        .unwrap();

    assert_eq!(preview.total_varridas, 4);
    let chefe = preview
        .regras
        .iter()
        .find(|r| r.rule_name == "Do chefe")
        .unwrap();
    assert_eq!(chefe.movimentacoes, 2);
    let spam = preview
        .regras
        .iter()
        .find(|r| r.rule_name == "Spam")
        .unwrap();
    assert_eq!(spam.descartes, 1, "descarte contado separado");
    assert_eq!(preview.sem_regra, 1);
    assert_eq!(preview.nao_aplicaveis.len(), 1);
    assert_eq!(preview.nao_aplicaveis[0].rule_name, "Lista dev");
    assert_eq!(
        preview.nao_aplicaveis[0].motivo,
        "campo_nao_indexado:list-id"
    );

    // Prévia não move nada
    assert_eq!(count_files(tmp.path(), ""), 4);
    assert_eq!(count_files(tmp.path(), ".Projetos"), 0);
    assert_eq!(count_files(tmp.path(), ".Trash"), 0);
}

#[tokio::test]
async fn maildir_aplicacao_move_descarta_e_relata_igual_a_previa() {
    let tmp = tempfile::tempdir().unwrap();
    let backend = Arc::new(maildir_backend(&tmp));
    seed_box(
        tmp.path(),
        "",
        &[
            (1, "chefe@example.com", "Relatório"),
            (2, "outra@example.com", "Oi"),
            (3, "chefe@example.com", "Reunião"),
            (4, "spam@example.com", "Ganhe dinheiro"),
        ],
    );
    backend
        .put_sieve_script("lumen", SCRIPT_COMPLETO)
        .await
        .unwrap();

    let preview = preview_rule_apply(backend.as_ref(), "lumen", "INBOX")
        .await
        .unwrap();

    let registry = RuleApplyRegistry::new();
    let job_id = registry
        .start(backend.clone(), "lumen", "INBOX")
        .await
        .unwrap();
    let view = wait_job(&registry, &job_id).await;

    assert_eq!(view.status, RuleApplyStatus::Finished);
    let report = &view.report;
    assert!(report.falhas.is_empty(), "sem falhas: {:?}", report.falhas);
    assert!(!report.interrompido);
    assert_eq!(report.processadas, 4);
    let chefe = report
        .regras
        .iter()
        .find(|r| r.rule_name == "Do chefe")
        .unwrap();
    assert_eq!(chefe.movidas, 2);
    assert_eq!(
        chefe.movidas,
        preview
            .regras
            .iter()
            .find(|r| r.rule_name == "Do chefe")
            .unwrap()
            .movimentacoes,
        "relatório bate com a prévia"
    );
    let spam = report
        .regras
        .iter()
        .find(|r| r.rule_name == "Spam")
        .unwrap();
    assert_eq!(spam.descartadas, 1);

    // Estado em disco: 1 fica na INBOX, 2 em Projetos, 1 na Trash
    assert_eq!(count_files(tmp.path(), ""), 1);
    assert_eq!(count_files(tmp.path(), ".Projetos"), 2);
    assert_eq!(count_files(tmp.path(), ".Trash"), 1);
}

// ---------- Interrupção no meio (backend com portão nas movimentações) ----------

struct GatedBackend {
    inner: Arc<dyn MailBackend>,
    permits: Arc<Semaphore>,
    moves_started: Arc<AtomicUsize>,
    script_gate: Option<Arc<Semaphore>>,
}

#[async_trait]
impl MailBackend for GatedBackend {
    async fn authenticate(&self, u: &str, p: &str) -> Result<(), BackendError> {
        self.inner.authenticate(u, p).await
    }
    async fn list_mailboxes(&self, u: &str) -> Result<Vec<MailboxInfo>, BackendError> {
        self.inner.list_mailboxes(u).await
    }
    async fn list_messages(
        &self,
        u: &str,
        m: &str,
        limit: Option<usize>,
        offset: Option<usize>,
    ) -> Result<Vec<MessageEnvelope>, BackendError> {
        self.inner.list_messages(u, m, limit, offset).await
    }
    async fn get_message(&self, u: &str, m: &str, uid: u32) -> Result<Message, BackendError> {
        self.inner.get_message(u, m, uid).await
    }
    async fn send_message(
        &self,
        u: &str,
        form: &ComposeForm,
    ) -> Result<ComposeResponse, BackendError> {
        self.inner.send_message(u, form).await
    }
    async fn mark_message_read(
        &self,
        u: &str,
        m: &str,
        uid: u32,
        read: bool,
    ) -> Result<(), BackendError> {
        self.inner.mark_message_read(u, m, uid, read).await
    }
    async fn delete_message(&self, u: &str, m: &str, uid: u32) -> Result<(), BackendError> {
        self.inner.delete_message(u, m, uid).await
    }
    async fn mark_message_flagged(
        &self,
        u: &str,
        m: &str,
        uid: u32,
        flagged: bool,
    ) -> Result<(), BackendError> {
        self.inner.mark_message_flagged(u, m, uid, flagged).await
    }
    async fn move_message(
        &self,
        u: &str,
        src: &str,
        dest: &str,
        uid: u32,
    ) -> Result<(), BackendError> {
        let iniciadas = self.moves_started.fetch_add(1, Ordering::SeqCst) + 1;
        if iniciadas > 3 {
            // Da 4ª em diante, trava no portão até o teste liberar —
            // o job é sequencial, então semáforo com permissões não
            // bloquearia nada sozinho.
            let _permit = self.permits.acquire().await.unwrap();
        }
        self.inner.move_message(u, src, dest, uid).await
    }
    async fn get_attachment(
        &self,
        u: &str,
        m: &str,
        uid: u32,
        id: usize,
    ) -> Result<(String, String, Vec<u8>), BackendError> {
        self.inner.get_attachment(u, m, uid, id).await
    }
    async fn list_contacts(&self, u: &str) -> Result<Vec<lauda_types::ContactInfo>, BackendError> {
        self.inner.list_contacts(u).await
    }
    async fn search_messages(
        &self,
        u: &str,
        m: &str,
        q: &str,
    ) -> Result<SearchResult, BackendError> {
        self.inner.search_messages(u, m, q).await
    }
    async fn get_sieve_script(&self, u: &str) -> Result<String, BackendError> {
        if let Some(gate) = &self.script_gate {
            let _permit = gate.acquire().await.unwrap();
        }
        self.inner.get_sieve_script(u).await
    }
    async fn put_sieve_script(&self, u: &str, s: &str) -> Result<(), BackendError> {
        self.inner.put_sieve_script(u, s).await
    }
}

#[tokio::test]
async fn interrupcao_no_meio_deixa_estado_consistente_e_relatorio_parcial() {
    let tmp = tempfile::tempdir().unwrap();
    let inner: Arc<dyn MailBackend> = Arc::new(maildir_backend(&tmp));
    let msgs: Vec<(u32, &str, &str)> = (1..=10)
        .map(|i| (i, "chefe@example.com", "Relatório"))
        .collect();
    seed_box(tmp.path(), "", &msgs);
    inner
        .put_sieve_script("lumen", SCRIPT_PROJETOS)
        .await
        .unwrap();

    // Portão fechado (0 permissões): 3 movimentações andam livres,
    // a 4ª começa e trava no portão até o teste liberar.
    let permits = Arc::new(Semaphore::new(0));
    let moves_started = Arc::new(AtomicUsize::new(0));
    let gated = Arc::new(GatedBackend {
        inner: inner.clone(),
        permits: permits.clone(),
        moves_started: moves_started.clone(),
        script_gate: None,
    });

    let registry = RuleApplyRegistry::new();
    let job_id = registry.start(gated, "lumen", "INBOX").await.unwrap();

    // Espera a 4ª movimentação começar (e travar sem permissão)
    for _ in 0..500 {
        if moves_started.load(Ordering::SeqCst) >= 4 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(moves_started.load(Ordering::SeqCst), 4);

    // Segundo job na mesma caixa enquanto um roda: recusado
    let gated2 = Arc::new(GatedBackend {
        inner: inner.clone(),
        permits: permits.clone(),
        moves_started: moves_started.clone(),
        script_gate: None,
    });
    let segundo = registry.start(gated2, "lumen", "INBOX").await;
    assert!(
        segundo.is_err(),
        "job concorrente na mesma caixa é recusado"
    );

    // Cancela e libera o portão: a 4ª movimentação conclui e o job para
    assert!(registry.cancel("lumen", &job_id));
    permits.add_permits(10);
    let view = wait_job(&registry, &job_id).await;

    assert_eq!(view.status, RuleApplyStatus::Cancelled);
    assert!(view.report.interrompido);
    assert_eq!(view.report.processadas, 4, "parou onde o relatório diz");
    let movidas = view.report.regras.iter().map(|r| r.movidas).sum::<usize>();
    assert_eq!(movidas, 4);

    // Consistência em disco: nada duplicado nem perdido (4 + 6 = 10)
    assert_eq!(count_files(tmp.path(), ".Projetos"), 4);
    assert_eq!(count_files(tmp.path(), ""), 6);
}

// ---------- API HTTP (fake in-memory) ----------

fn api_backend() -> Arc<InMemoryMailBackend> {
    let backend = Arc::new(InMemoryMailBackend::new());
    backend.add_user("lumen", "senha-ficticia-de-teste");
    for name in ["INBOX", "Projetos"] {
        backend.add_mailbox(
            "lumen",
            MailboxInfo {
                name: name.to_string(),
                total_messages: 0,
                unread_messages: 0,
            },
        );
    }
    for (uid, from) in [
        (1, "chefe@example.com"),
        (2, "outra@example.com"),
        (3, "chefe@example.com"),
        (4, "chefe@example.com"),
        (5, "outra@example.com"),
    ] {
        backend.add_message(
            "lumen",
            "INBOX",
            Message {
                envelope: MessageEnvelope {
                    uid,
                    subject: format!("Msg {uid}"),
                    sender: from.to_string(),
                    ..Default::default()
                },
                ..Default::default()
            },
        );
    }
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
async fn api_previa_aplicacao_e_status() {
    let backend = api_backend();
    backend
        .put_sieve_script("lumen", SCRIPT_COMPLETO)
        .await
        .unwrap();
    let app = api_app(backend.clone());
    let jwt = login(&app).await;

    // Prévia
    let (status, body) = call(
        &app,
        "POST",
        "/rules/apply/preview",
        &jwt,
        Some(serde_json::json!({"mailbox": "INBOX"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "corpo: {body}");
    let preview: RuleApplyPreview = serde_json::from_str(&body).unwrap();
    assert_eq!(preview.total_varridas, 5);
    let chefe = preview
        .regras
        .iter()
        .find(|r| r.rule_name == "Do chefe")
        .unwrap();
    assert_eq!(chefe.movimentacoes, 3);
    assert_eq!(preview.nao_aplicaveis.len(), 1);
    // Prévia não moveu nada
    let inbox = backend
        .list_messages("lumen", "INBOX", None, None)
        .await
        .unwrap();
    assert_eq!(inbox.len(), 5);

    // Caixa virtual como origem: erro nomeado
    let (status, body) = call(
        &app,
        "POST",
        "/rules/apply/preview",
        &jwt,
        Some(serde_json::json!({"mailbox": "All"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "corpo: {body}");
    assert!(
        body.contains("caixa_virtual_nao_suportada"),
        "corpo: {body}"
    );

    // Aplicação
    let (status, body) = call(
        &app,
        "POST",
        "/rules/apply",
        &jwt,
        Some(serde_json::json!({"mailbox": "INBOX"})),
    )
    .await;
    assert!(
        status == StatusCode::ACCEPTED || status == StatusCode::OK,
        "corpo: {body}"
    );
    let job_id = serde_json::from_str::<serde_json::Value>(&body).unwrap()["job_id"]
        .as_str()
        .unwrap()
        .to_string();

    let mut view: Option<RuleApplyJobView> = None;
    for _ in 0..500 {
        let (status, body) = call(&app, "GET", &format!("/rules/apply/{job_id}"), &jwt, None).await;
        assert_eq!(status, StatusCode::OK);
        let v: RuleApplyJobView = serde_json::from_str(&body).unwrap();
        if v.status != RuleApplyStatus::Running {
            view = Some(v);
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let view = view.expect("job terminou");
    assert_eq!(view.status, RuleApplyStatus::Finished);
    assert!(view.report.falhas.is_empty());
    let chefe = view
        .report
        .regras
        .iter()
        .find(|r| r.rule_name == "Do chefe")
        .unwrap();
    assert_eq!(chefe.movidas, 3);

    let inbox = backend
        .list_messages("lumen", "INBOX", None, None)
        .await
        .unwrap();
    assert_eq!(inbox.len(), 2);
    let projetos = backend
        .list_messages("lumen", "Projetos", None, None)
        .await
        .unwrap();
    assert_eq!(projetos.len(), 3);

    // Job de outra usuária não aparece (404)
    let (status, _) = call(&app, "GET", "/rules/apply/job-inexistente", &jwt, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

// ---------- Lacunas apontadas pela mutação da ph7 ----------

const SCRIPT_LEITURA: &str = r##"require ["fileinto", "imap4flags"];

# rule:[Leitura do chefe]
if header :contains "from" "chefe@example.com" {
    setflag "\\Seen";
}
"##;

fn memoria_com_mensagens(n: u32) -> Arc<InMemoryMailBackend> {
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
    for uid in 1..=n {
        backend.add_message(
            "lumen",
            "INBOX",
            Message {
                envelope: MessageEnvelope {
                    uid,
                    subject: format!("Msg {uid}"),
                    sender: "outra@example.com".to_string(),
                    ..Default::default()
                },
                ..Default::default()
            },
        );
    }
    backend
}

#[tokio::test]
async fn previa_atravessa_as_paginas_da_listagem() {
    // PAGE_SIZE é 500: 501 mensagens exigem a segunda página — mata os
    // mutantes da condição e do passo da coleta paginada.
    let backend = memoria_com_mensagens(501);
    backend
        .put_sieve_script("lumen", SCRIPT_PROJETOS)
        .await
        .unwrap();

    let preview = preview_rule_apply(backend.as_ref(), "lumen", "INBOX")
        .await
        .unwrap();
    assert_eq!(preview.total_varridas, 501);
    assert_eq!(preview.sem_regra, 501);
}

#[tokio::test]
async fn aplicacao_marca_lida_no_backend() {
    // O relatório conta marcadas mesmo sem mover; o efeito tem que
    // aparecer no backend (mutante: trocar !is_read por is_read).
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
    backend.add_message(
        "lumen",
        "INBOX",
        Message {
            envelope: MessageEnvelope {
                uid: 1,
                subject: "Msg 1".to_string(),
                sender: "chefe@example.com".to_string(),
                ..Default::default()
            },
            ..Default::default()
        },
    );
    backend
        .put_sieve_script("lumen", SCRIPT_LEITURA)
        .await
        .unwrap();

    let registry = RuleApplyRegistry::new();
    let dyn_backend: Arc<dyn MailBackend> = backend.clone();
    let job_id = registry
        .start(dyn_backend, "lumen", "INBOX")
        .await
        .unwrap();
    let view = wait_job(&registry, &job_id).await;
    assert_eq!(view.status, RuleApplyStatus::Finished);
    assert_eq!(view.report.regras[0].marcadas_lidas, 1);

    let envelopes = backend
        .list_messages("lumen", "INBOX", None, None)
        .await
        .unwrap();
    assert!(envelopes[0].is_read, "mensagem marcada como lida no backend");
}

#[tokio::test]
async fn jobs_de_outra_caixa_ou_usuaria_nao_conflitam() {
    let tmp = tempfile::tempdir().unwrap();
    let inner: Arc<dyn MailBackend> = Arc::new(maildir_backend(&tmp));
    let msgs: Vec<(u32, &str, &str)> = (1..=10)
        .map(|i| (i, "chefe@example.com", "Relatório"))
        .collect();
    seed_box(tmp.path(), "", &msgs);
    inner
        .put_sieve_script("lumen", SCRIPT_PROJETOS)
        .await
        .unwrap();

    let permits = Arc::new(Semaphore::new(0));
    let moves_started = Arc::new(AtomicUsize::new(0));
    let gated = Arc::new(GatedBackend {
        inner: inner.clone(),
        permits: permits.clone(),
        moves_started: moves_started.clone(),
        script_gate: None,
    });

    let registry = RuleApplyRegistry::new();
    let job_id = registry
        .start(gated.clone(), "lumen", "INBOX")
        .await
        .unwrap();
    for _ in 0..500 {
        if moves_started.load(Ordering::SeqCst) >= 4 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(moves_started.load(Ordering::SeqCst), 4);

    // A visão inicial do job já carrega a caixa do relatório
    let inicial = registry.get("lumen", &job_id).expect("job existe");
    assert_eq!(inicial.report.mailbox, "INBOX");

    // Outra caixa da mesma usuária e a mesma caixa de outra usuária
    // não são o mesmo job: os dois inícios passam
    let outra_caixa = registry.start(gated.clone(), "lumen", "Projetos").await;
    assert!(outra_caixa.is_ok(), "caixa diferente não conflita");
    let outra_usuaria = registry.start(gated.clone(), "outra", "INBOX").await;
    assert!(outra_usuaria.is_ok(), "usuária diferente não conflita");

    assert!(registry.cancel("lumen", &job_id));
    permits.add_permits(10);
    let view = wait_job(&registry, &job_id).await;
    assert_eq!(view.status, RuleApplyStatus::Cancelled);
}

#[tokio::test]
async fn cancelamento_de_outra_usuaria_e_recusado() {
    let tmp = tempfile::tempdir().unwrap();
    let inner: Arc<dyn MailBackend> = Arc::new(maildir_backend(&tmp));
    let msgs: Vec<(u32, &str, &str)> = (1..=10)
        .map(|i| (i, "chefe@example.com", "Relatório"))
        .collect();
    seed_box(tmp.path(), "", &msgs);
    inner
        .put_sieve_script("lumen", SCRIPT_PROJETOS)
        .await
        .unwrap();

    let permits = Arc::new(Semaphore::new(0));
    let moves_started = Arc::new(AtomicUsize::new(0));
    let gated = Arc::new(GatedBackend {
        inner: inner.clone(),
        permits: permits.clone(),
        moves_started: moves_started.clone(),
        script_gate: None,
    });

    let registry = RuleApplyRegistry::new();
    let job_id = registry.start(gated, "lumen", "INBOX").await.unwrap();
    for _ in 0..500 {
        if moves_started.load(Ordering::SeqCst) >= 4 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(moves_started.load(Ordering::SeqCst), 4);

    // Cancelar job alheio: recusado e sem efeito
    assert!(!registry.cancel("outra", &job_id));

    permits.add_permits(10);
    let view = wait_job(&registry, &job_id).await;
    assert_eq!(view.status, RuleApplyStatus::Finished);
    assert_eq!(view.report.processadas, 10);
}

#[tokio::test]
async fn visao_inicial_do_job_carrega_a_caixa() {
    // Com o script travado no portão, o job ainda não publicou o
    // relatório da execução: a visão é a inicial, criada no start —
    // e ela já carrega a caixa (mutante: apagar o campo mailbox).
    let tmp = tempfile::tempdir().unwrap();
    let inner: Arc<dyn MailBackend> = Arc::new(maildir_backend(&tmp));
    let msgs: Vec<(u32, &str, &str)> = (1..=3)
        .map(|i| (i, "chefe@example.com", "Relatório"))
        .collect();
    seed_box(tmp.path(), "", &msgs);
    inner
        .put_sieve_script("lumen", SCRIPT_PROJETOS)
        .await
        .unwrap();

    let script_gate = Arc::new(Semaphore::new(0));
    let permits = Arc::new(Semaphore::new(0));
    let gated = Arc::new(GatedBackend {
        inner: inner.clone(),
        permits: permits.clone(),
        moves_started: Arc::new(AtomicUsize::new(0)),
        script_gate: Some(script_gate.clone()),
    });

    let registry = RuleApplyRegistry::new();
    let job_id = registry.start(gated, "lumen", "INBOX").await.unwrap();

    let inicial = registry.get("lumen", &job_id).expect("job existe");
    assert_eq!(inicial.status, RuleApplyStatus::Running);
    assert_eq!(inicial.report.mailbox, "INBOX");

    // Libera o script e o portão das movimentações pra encerrar limpo
    script_gate.add_permits(1);
    permits.add_permits(10);
    let view = wait_job(&registry, &job_id).await;
    assert_eq!(view.status, RuleApplyStatus::Finished);
    assert_eq!(view.report.processadas, 3);
}
