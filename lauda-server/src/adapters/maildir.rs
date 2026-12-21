use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, RwLock};
use std::time::Duration;

use async_trait::async_trait;
use lauda_types::{
    ComposeForm, ComposeResponse, Draft, MailboxInfo, MailboxSyncStatus, Message, MessageEnvelope,
    SearchResult, ThreadDetail, ThreadMessageItem, ThreadSummary,
    message::{
        CryptoMeta, SignatureStatus, clean_ishcondidim_preamble_html,
        clean_ishcondidim_preamble_text,
    },
};
use mail_parser::{Address, MessageParser, MimeHeaders};

use crate::adapters::sqlite_index::SqliteIndexStore;
use crate::domain::ports::{BackendError, MailBackend};

/// Caixas padrão mantidas no índice SQLite pelo indexador contínuo e pelo watcher.
/// INBOX primeiro; caixas inexistentes em disco são puladas sem erro.
pub const INDEXED_MAILBOXES: [&str; 6] = ["INBOX", "Sent", "Archive", "Trash", "Junk", "Drafts"];

/// Nome da caixa virtual que agrega todas as caixas reais indexadas.
/// É só uma visão: não corresponde a nenhuma pasta em disco (o mapeamento
/// legado `"ALL" => .All` em `canonical_mailbox_dir` não é usado por ela).
pub const VIRTUAL_ALL_MAILBOX: &str = "All";

/// `true` quando o nome pedido é a caixa virtual agregada ("All", qualquer caixa).
pub fn is_virtual_all_mailbox(mailbox: &str) -> bool {
    mailbox.eq_ignore_ascii_case(VIRTUAL_ALL_MAILBOX)
}

/// Agregação de contatos: email -> (nome, contagem, has_autocrypt, fingerprint).
type ContactAggregate = HashMap<String, (Option<String>, usize, bool, Option<String>)>;

/// Backend de correio baseado em armazenamento Maildir real (padrão Dovecot).
pub struct MaildirBackend {
    base_dir: PathBuf,
    users: RwLock<HashMap<String, String>>, // username -> password
    sqlite_index: Option<SqliteIndexStore>,
    smtp: SmtpConfig,
    indexing_active: Arc<AtomicBool>,
    watcher_active: Arc<AtomicBool>,
    sent_drafts: RwLock<HashSet<String>>,
    reconcile_lock: Arc<tokio::sync::Mutex<()>>,
    cached_provider: Arc<tokio::sync::Mutex<Option<Arc<lauda_index::DynamicEmbeddingProvider>>>>,
}

/// Informações em cache de um arquivo de mensagem individual no Maildir.
#[derive(Clone, Debug)]
pub struct CachedFileInfo {
    pub path: PathBuf,
    pub filename: String,
    pub is_read: bool,
    pub is_flagged: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct MaildirDirMtimes {
    cur_mtime: Option<std::time::SystemTime>,
    new_mtime: Option<std::time::SystemTime>,
    uidlist_mtime: Option<std::time::SystemTime>,
    uidlist_len: Option<u64>,
}

impl MaildirDirMtimes {
    fn capture(dir: &Path) -> Self {
        let cur_mtime = std::fs::metadata(dir.join("cur"))
            .and_then(|m| m.modified())
            .ok();
        let new_mtime = std::fs::metadata(dir.join("new"))
            .and_then(|m| m.modified())
            .ok();
        let uidlist_meta = std::fs::metadata(dir.join("dovecot-uidlist")).ok();
        let uidlist_mtime = uidlist_meta.as_ref().and_then(|m| m.modified().ok());
        let uidlist_len = uidlist_meta.as_ref().map(|m| m.len());
        Self {
            cur_mtime,
            new_mtime,
            uidlist_mtime,
            uidlist_len,
        }
    }
}

#[derive(Clone, Debug)]
pub struct MaildirDirCache {
    mtimes: MaildirDirMtimes,
    uid_to_file: HashMap<u32, CachedFileInfo>,
    prefix_to_uid: HashMap<String, u32>,
    uid_to_prefix: HashMap<u32, String>,
}

static MAILDIR_CACHE: LazyLock<RwLock<HashMap<PathBuf, MaildirDirCache>>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));

/// Extrai o endereço de e-mail limpo de uma string que pode conter nome de exibição (ex: "Lumen <lumen@2lp.in>").
pub fn extract_clean_email(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(start) = trimmed.find('<')
        && let Some(end) = trimmed[start + 1..].find('>')
    {
        return trimmed[start + 1..start + 1 + end].trim().to_string();
    }
    trimmed.to_string()
}

/// Extrai múltiplos e-mails separados por vírgula.
pub fn extract_recipient_emails(to_or_cc: &str) -> Vec<String> {
    to_or_cc
        .split(',')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(extract_clean_email)
        .filter(|s| !s.is_empty())
        .collect()
}

/// Normaliza os dados brutos de e-mail de acordo com a RFC 5321 (dot-stuffing e terminação CRLF).
pub fn normalize_smtp_data(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 64);
    let normalized = raw.replace("\r\n", "\n");
    for line in normalized.lines() {
        if line.starts_with('.') {
            out.push('.');
        }
        out.push_str(line);
        out.push_str("\r\n");
    }
    out
}

/// Configuração do despacho SMTP (#182).
///
/// Sem `username`, o despacho é o histórico: SMTP puro sem autenticação,
/// suficiente para entrega interna. Com `username`, o Postfix exige SASL
/// para relay externo, então o diálogo passa a exigir STARTTLS (salvo
/// desligamento explícito) e AUTH PLAIN antes do MAIL FROM, com falha
/// fechada: nunca cai para texto puro nem vaza a senha em erro.
#[derive(Clone)]
pub struct SmtpConfig {
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub password: Option<String>,
    /// Exigir STARTTLS antes de autenticar/enviar.
    pub starttls: bool,
    /// Nome esperado no certificado TLS quando difere do host TCP
    /// (ex.: conectar em `mailserver` validando `mail.lohn.in`).
    pub tls_server_name: Option<String>,
    /// Raízes de confiança adicionais (DER) somadas às raízes webpki na
    /// verificação do certificado do servidor SMTP. Vazio em produção
    /// (`plain`/`from_env` nunca preenchem); existe para testes com CA
    /// local exercitarem o STARTTLS de verdade, sem enfraquecer a
    /// verificação — cadeia e nome continuam exigidos (#211).
    pub tls_extra_roots: Vec<rustls::pki_types::CertificateDer<'static>>,
}

impl SmtpConfig {
    /// Endpoint simples sem autenticação (testes e entrega interna).
    pub fn plain(host: impl Into<String>, port: u16) -> Self {
        Self {
            host: host.into(),
            port,
            username: None,
            password: None,
            starttls: false,
            tls_server_name: None,
            tls_extra_roots: Vec::new(),
        }
    }

    /// Lê a configuração das variáveis `LAUDA_SMTP_*`. Com username
    /// configurado, STARTTLS é exigido salvo `LAUDA_SMTP_STARTTLS`
    /// explicitamente falso (`0`/`false`/`no`/`off`).
    pub fn from_env() -> Self {
        let host = std::env::var("LAUDA_SMTP_HOST").unwrap_or_else(|_| "mailserver".to_string());
        let port: u16 = std::env::var("LAUDA_SMTP_PORT")
            .ok()
            .and_then(|p| p.parse().ok())
            .unwrap_or(25);
        let username = std::env::var("LAUDA_SMTP_USERNAME")
            .ok()
            .filter(|u| !u.trim().is_empty());
        let password = std::env::var("LAUDA_SMTP_PASSWORD")
            .ok()
            .filter(|p| !p.is_empty());
        let starttls = match std::env::var("LAUDA_SMTP_STARTTLS") {
            Ok(v) => !matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "0" | "false" | "no" | "off"
            ),
            Err(_) => username.is_some(),
        };
        let tls_server_name = std::env::var("LAUDA_SMTP_TLS_SERVER_NAME")
            .ok()
            .filter(|n| !n.trim().is_empty());
        Self {
            host,
            port,
            username,
            password,
            starttls,
            tls_server_name,
            tls_extra_roots: Vec::new(),
        }
    }
}

/// Envia e-mail via SMTP puro sem autenticação (RFC 5321).
/// Mantido para entrega interna e testes; relay externo pede
/// [`dispatch_smtp`] com credenciais (#182).
pub async fn dispatch_smtp_raw(
    host: &str,
    port: u16,
    sender: &str,
    recipients: &[String],
    raw_email: &str,
) -> Result<(), String> {
    dispatch_smtp(
        &SmtpConfig::plain(host, port),
        sender,
        recipients,
        raw_email,
    )
    .await
}

/// Envia e-mail via SMTP conforme a configuração: com username, exige
/// STARTTLS (se configurado) e AUTH PLAIN antes do MAIL FROM.
pub async fn dispatch_smtp(
    config: &SmtpConfig,
    sender: &str,
    recipients: &[String],
    raw_email: &str,
) -> Result<(), String> {
    use tokio::io::BufReader;
    use tokio::net::TcpStream;

    let clean_sender = extract_clean_email(sender);
    if clean_sender.is_empty() {
        return Err("Remetente (MAIL FROM) inválido ou vazio".to_string());
    }
    if recipients.is_empty() {
        return Err("Lista de destinatários vazia".to_string());
    }
    if config.username.is_some() && config.password.is_none() {
        return Err(
            "LAUDA_SMTP_USERNAME configurado sem LAUDA_SMTP_PASSWORD: despacho recusado"
                .to_string(),
        );
    }

    let addr = format!("{}:{}", config.host, config.port);
    let stream = tokio::time::timeout(Duration::from_secs(10), TcpStream::connect(&addr))
        .await
        .map_err(|_| format!("Timeout ao conectar ao servidor SMTP em {}", addr))?
        .map_err(|e| format!("Falha de conexão ao servidor SMTP em {}: {}", addr, e))?;

    if config.starttls {
        // Fase em texto puro só até o STARTTLS; credencial nenhuma sai aqui.
        let mut stream = stream;
        let extensions = {
            let (reader, mut writer) = tokio::io::split(&mut stream);
            let mut reader = BufReader::new(reader);
            smtp_read_reply(&mut reader, &["220"]).await?;
            let extensions = smtp_ehlo(&mut reader, &mut writer).await?;
            if !extensions.to_ascii_uppercase().contains("STARTTLS") {
                return Err(
                    "STARTTLS exigido mas não anunciado pelo servidor SMTP: despacho recusado"
                        .to_string(),
                );
            }
            smtp_send_line(&mut writer, "STARTTLS").await?;
            smtp_read_reply(&mut reader, &["220"]).await?;
            extensions
        };
        let _ = extensions;

        let tls_stream = smtp_starttls(config, stream).await?;
        let (reader, mut writer) = tokio::io::split(tls_stream);
        let mut reader = BufReader::new(reader);
        let extensions = smtp_ehlo(&mut reader, &mut writer).await?;
        smtp_dialogue(
            &mut reader,
            &mut writer,
            config,
            &extensions,
            &clean_sender,
            recipients,
            raw_email,
        )
        .await
    } else {
        let (reader, mut writer) = tokio::io::split(stream);
        let mut reader = BufReader::new(reader);
        smtp_read_reply(&mut reader, &["220"]).await?;
        let extensions = smtp_ehlo(&mut reader, &mut writer).await?;
        smtp_dialogue(
            &mut reader,
            &mut writer,
            config,
            &extensions,
            &clean_sender,
            recipients,
            raw_email,
        )
        .await
    }
}

/// Sobe o TLS sobre a conexão já negociada, verificando o certificado
/// contra as raízes webpki (mais as raízes extras da configuração,
/// usadas só em testes) e o nome esperado. O CryptoProvider é fixado
/// em ring explicitamente (#211).
async fn smtp_starttls(
    config: &SmtpConfig,
    stream: tokio::net::TcpStream,
) -> Result<tokio_rustls::client::TlsStream<tokio::net::TcpStream>, String> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    roots.add_parsable_certificates(config.tls_extra_roots.iter().cloned());
    // Provider ring explícito (#211): `ClientConfig::builder()` entra em
    // panic quando a unificação de features do workspace deixa ring +
    // aws-lc-rs ativos no rustls. Fixar o provider aqui torna o despacho
    // imune ao grafo de dependências, sem depender de estado global.
    let tls_config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|e| format!("Falha ao montar a configuração TLS do SMTP: {}", e))?
    .with_root_certificates(roots)
    .with_no_client_auth();
    let connector = tokio_rustls::TlsConnector::from(Arc::new(tls_config));
    let server_name_str = config
        .tls_server_name
        .clone()
        .unwrap_or_else(|| config.host.clone());
    let server_name =
        rustls::pki_types::ServerName::try_from(server_name_str.clone()).map_err(|_| {
            format!(
                "Nome TLS inválido para o servidor SMTP: {}",
                server_name_str
            )
        })?;
    tokio::time::timeout(
        Duration::from_secs(10),
        connector.connect(server_name, stream),
    )
    .await
    .map_err(|_| "Timeout no handshake STARTTLS com o servidor SMTP".to_string())?
    .map_err(|e| format!("Falha no STARTTLS com o servidor SMTP: {}", e))
}

async fn smtp_send_line<W: tokio::io::AsyncWrite + Unpin>(
    writer: &mut W,
    line: &str,
) -> Result<(), String> {
    use tokio::io::AsyncWriteExt;
    writer
        .write_all(line.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    writer.write_all(b"\r\n").await.map_err(|e| e.to_string())?;
    writer.flush().await.map_err(|e| e.to_string())
}

async fn smtp_read_reply<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
    expected_prefix: &[&str],
) -> Result<String, String> {
    use tokio::io::AsyncBufReadExt;
    let mut full_reply = String::new();
    let mut line = String::new();
    loop {
        line.clear();
        let n = tokio::time::timeout(Duration::from_secs(10), reader.read_line(&mut line))
            .await
            .map_err(|_| "Timeout lendo resposta SMTP".to_string())?
            .map_err(|e| format!("Erro lendo resposta SMTP: {}", e))?;
        if n == 0 {
            return Err("Conexão fechada prematuramente pelo servidor SMTP".to_string());
        }
        full_reply.push_str(&line);
        if line.len() >= 4 && line.as_bytes()[3] == b' ' {
            break;
        }
        if line.len() == 3 {
            break;
        }
    }
    let code = if full_reply.len() >= 3 {
        &full_reply[..3]
    } else {
        ""
    };
    if !expected_prefix.iter().any(|&p| code.starts_with(p)) {
        return Err(format!(
            "Erro SMTP (esperado {:?}): {}",
            expected_prefix,
            full_reply.trim()
        ));
    }
    Ok(full_reply)
}

/// EHLO e devolve as extensões anunciadas (resposta completa).
async fn smtp_ehlo<R: tokio::io::AsyncBufRead + Unpin, W: tokio::io::AsyncWrite + Unpin>(
    reader: &mut R,
    writer: &mut W,
) -> Result<String, String> {
    smtp_send_line(writer, "EHLO localhost").await?;
    smtp_read_reply(reader, &["250"]).await
}

/// AUTH (se configurado), MAIL FROM, RCPT TO, DATA e QUIT sobre uma
/// conexão já saudada (e já em TLS, quando exigido).
async fn smtp_dialogue<R: tokio::io::AsyncBufRead + Unpin, W: tokio::io::AsyncWrite + Unpin>(
    reader: &mut R,
    writer: &mut W,
    config: &SmtpConfig,
    extensions: &str,
    clean_sender: &str,
    recipients: &[String],
    raw_email: &str,
) -> Result<(), String> {
    use tokio::io::AsyncWriteExt;

    if let Some(username) = &config.username {
        let password = config.password.as_deref().unwrap_or_default();
        let upper = extensions.to_ascii_uppercase();
        let auth_advertised = upper
            .lines()
            .any(|l| l.contains("AUTH") && l.split_whitespace().any(|t| t == "PLAIN"));
        if !auth_advertised {
            return Err(
                "Servidor SMTP não anuncia AUTH PLAIN: despacho autenticado recusado".to_string(),
            );
        }
        use base64::{Engine, engine::general_purpose::STANDARD};
        let credential = STANDARD.encode(format!("\0{}\0{}", username, password));
        smtp_send_line(writer, &format!("AUTH PLAIN {}", credential)).await?;
        // 235 direto ou 334 pedindo a credencial numa segunda linha.
        match smtp_read_reply(reader, &["235", "334"]).await {
            Ok(reply) if reply.starts_with("334") => {
                smtp_send_line(writer, &credential).await?;
                smtp_read_reply(reader, &["235"]).await?;
            }
            Ok(_) => {}
            Err(e) => return Err(e),
        }
    }

    smtp_send_line(writer, &format!("MAIL FROM:<{}>", clean_sender)).await?;
    smtp_read_reply(reader, &["250"]).await?;

    for rcpt in recipients {
        let clean_rcpt = extract_clean_email(rcpt);
        if clean_rcpt.is_empty() {
            continue;
        }
        smtp_send_line(writer, &format!("RCPT TO:<{}>", clean_rcpt)).await?;
        smtp_read_reply(reader, &["250", "251"]).await?;
    }

    smtp_send_line(writer, "DATA").await?;
    smtp_read_reply(reader, &["354"]).await?;

    let normalized = normalize_smtp_data(raw_email);
    writer
        .write_all(normalized.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    writer
        .write_all(b".\r\n")
        .await
        .map_err(|e| e.to_string())?;
    writer.flush().await.map_err(|e| e.to_string())?;
    smtp_read_reply(reader, &["250"]).await?;

    let _ = smtp_send_line(writer, "QUIT").await;
    Ok(())
}

impl MaildirBackend {
    fn ensure_standard_mailboxes(base_dir: &Path) {
        if !base_dir.exists() {
            return;
        }
        for folder in [".Archive", ".Trash", ".Drafts", ".Sent"] {
            let folder_dir = base_dir.join(folder);
            for sub in ["cur", "new", "tmp"] {
                let _ = std::fs::create_dir_all(folder_dir.join(sub));
            }
        }
    }

    pub fn new(base_dir: impl Into<PathBuf>) -> Self {
        let dir: PathBuf = base_dir.into();
        Self::ensure_standard_mailboxes(&dir);
        let db_path = dir.join(".lauda_index.db");
        let sqlite_index = SqliteIndexStore::open(&db_path).ok();
        let smtp = SmtpConfig::from_env();
        Self {
            base_dir: dir,
            users: RwLock::new(HashMap::new()),
            sqlite_index,
            smtp,
            indexing_active: Arc::new(AtomicBool::new(false)),
            watcher_active: Arc::new(AtomicBool::new(false)),
            sent_drafts: RwLock::new(HashSet::new()),
            reconcile_lock: Arc::new(tokio::sync::Mutex::new(())),
            cached_provider: Arc::new(tokio::sync::Mutex::new(None)),
        }
    }

    pub fn with_smtp_endpoint(
        base_dir: impl Into<PathBuf>,
        smtp_host: impl Into<String>,
        smtp_port: u16,
    ) -> Self {
        let dir: PathBuf = base_dir.into();
        Self::ensure_standard_mailboxes(&dir);
        let db_path = dir.join(".lauda_index.db");
        let sqlite_index = SqliteIndexStore::open(&db_path).ok();
        Self {
            base_dir: dir,
            users: RwLock::new(HashMap::new()),
            sqlite_index,
            smtp: SmtpConfig::plain(smtp_host, smtp_port),
            indexing_active: Arc::new(AtomicBool::new(false)),
            watcher_active: Arc::new(AtomicBool::new(false)),
            sent_drafts: RwLock::new(HashSet::new()),
            reconcile_lock: Arc::new(tokio::sync::Mutex::new(())),
            cached_provider: Arc::new(tokio::sync::Mutex::new(None)),
        }
    }

    /// Injeta um provedor de embeddings já construído, dispensando a resolução
    /// via Ollama (`resolve_embedding_provider`) na indexação, na busca híbrida
    /// e no purge de dimensões da inicialização do indexador contínuo.
    ///
    /// Pensado para testes herméticos/offline, ex.:
    /// `MaildirBackend::new(dir).with_embedding_provider(DynamicEmbeddingProvider::new_fallback())`.
    /// Em produção, sem injeção, o comportamento segue o mesmo: sem provedor
    /// neural disponível, as mensagens ficam pendentes, sem vetores sintéticos.
    pub fn with_embedding_provider(
        mut self,
        provider: lauda_index::DynamicEmbeddingProvider,
    ) -> Self {
        self.cached_provider = Arc::new(tokio::sync::Mutex::new(Some(Arc::new(provider))));
        self
    }

    pub fn sqlite_index(&self) -> Option<&SqliteIndexStore> {
        self.sqlite_index.as_ref()
    }

    /// Limpa o índice persistido de uma caixa postal, forçando uma reindexação vetorial completa.
    pub fn reindex_mailbox(&self, mailbox: &str) -> Result<(), BackendError> {
        if let Some(ref store) = self.sqlite_index {
            store.clear_mailbox_index(mailbox).map_err(|e| {
                BackendError::Internal(format!("Erro ao limpar índice para reindexação: {}", e))
            })?;
        }
        Ok(())
    }

    /// Backfill único de `has_autocrypt` nos documentos indexados antes de
    /// a coluna existir (#179). Varre os arquivos das caixas indexadas
    /// parseando só os headers (primeiros 256 KB) e liga a coluna onde há
    /// header `Autocrypt` com `type=p`, em lotes com respiro entre eles.
    /// Idempotente: só liga, nunca desliga, e a flag persistida
    /// `autocrypt_backfill_done` em `index_meta` impede repetir a varredura
    /// a cada restart depois de concluída. Se o processo cair no meio, a
    /// próxima subida refaz do início sem dano. Retorna quantos documentos
    /// foram marcados nesta execução.
    pub async fn backfill_autocrypt_once(&self) -> usize {
        use std::io::Read as _;
        const FLAG: &str = "autocrypt_backfill_done";
        let Some(ref store) = self.sqlite_index else {
            return 0;
        };
        if store.meta_flag(FLAG) {
            return 0;
        }
        let mut marked = 0usize;
        for mailbox in INDEXED_MAILBOXES {
            let Ok(dir) = self.resolve_mailbox_dir(mailbox) else {
                continue;
            };
            let (_, uid_to_prefix) = self.load_uid_maps(&dir);
            let mut uids: Vec<u32> = uid_to_prefix.keys().copied().collect();
            uids.sort_unstable();
            for chunk in uids.chunks(200) {
                for &uid in chunk {
                    let Some((path, _, _, _)) = Self::find_message_file_static(&dir, uid) else {
                        continue;
                    };
                    let Ok(file) = std::fs::File::open(&path) else {
                        continue;
                    };
                    let mut bytes = Vec::new();
                    if file.take(256 * 1024).read_to_end(&mut bytes).is_err() {
                        continue;
                    }
                    if let Some(parsed) = MessageParser::default().parse_headers(&bytes)
                        && Self::has_autocrypt_header(&parsed)
                        && store.mark_has_autocrypt(mailbox, uid).is_ok()
                    {
                        marked += 1;
                    }
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        }
        let _ = store.set_meta_flag(FLAG);
        if marked > 0 {
            tracing::info!(
                "Backfill Autocrypt concluído: {} documentos marcados",
                marked
            );
        }
        marked
    }

    /// Backfill único de `recipients_to`/`recipients_cc` nos documentos
    /// indexados antes de as colunas existirem (#192). Mesmo desenho do
    /// backfill do Autocrypt: varre os arquivos das caixas indexadas
    /// parseando só os headers (primeiros 256 KB) e grava os destinatários
    /// via UPDATE pontual, em lotes com respiro entre eles. Idempotente e
    /// com a flag persistida `recipients_backfill_done` em `index_meta`;
    /// se o processo cair no meio, a próxima subida refaz do início sem
    /// dano (a indexação contínua grava o mesmo valor do mesmo arquivo).
    /// Retorna quantos documentos ganharam destinatários nesta execução.
    pub async fn backfill_recipients_once(&self) -> usize {
        use std::io::Read as _;
        const FLAG: &str = "recipients_backfill_done";
        let Some(ref store) = self.sqlite_index else {
            return 0;
        };
        if store.meta_flag(FLAG) {
            return 0;
        }
        let mut updated = 0usize;
        for mailbox in INDEXED_MAILBOXES {
            let Ok(dir) = self.resolve_mailbox_dir(mailbox) else {
                continue;
            };
            let (_, uid_to_prefix) = self.load_uid_maps(&dir);
            let mut uids: Vec<u32> = uid_to_prefix.keys().copied().collect();
            uids.sort_unstable();
            for chunk in uids.chunks(200) {
                for &uid in chunk {
                    let Some((path, _, _, _)) = Self::find_message_file_static(&dir, uid) else {
                        continue;
                    };
                    let Ok(file) = std::fs::File::open(&path) else {
                        continue;
                    };
                    let mut bytes = Vec::new();
                    if file.take(256 * 1024).read_to_end(&mut bytes).is_err() {
                        continue;
                    }
                    if let Some(parsed) = MessageParser::default().parse_headers(&bytes) {
                        let (to, cc) = Self::recipients_from_headers(&parsed);
                        if (!to.is_empty() || !cc.is_empty())
                            && store.update_recipients(mailbox, uid, &to, &cc).is_ok()
                        {
                            updated += 1;
                        }
                    }
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        }
        let _ = store.set_meta_flag(FLAG);
        if updated > 0 {
            tracing::info!(
                "Backfill de destinatários concluído: {} documentos atualizados",
                updated
            );
        }
        updated
    }

    /// Dispara o indexador contínuo em segundo plano para manter a base vetorial SQLite
    /// estritamente sincronizada com os e-mails na pasta Maildir em tempo real.
    pub fn start_continuous_indexer(self: Arc<Self>, interval_secs: u64) {
        if self.sqlite_index.is_none() {
            return;
        }

        let is_running = self.indexing_active.clone();
        if is_running.swap(true, Ordering::SeqCst) {
            // Já existe um indexador contínuo em execução para este backend
            return;
        }

        tokio::spawn(async move {
            let interval = Duration::from_secs(interval_secs.max(1));
            tracing::info!(
                "Indexador contínuo de segundo plano iniciado (intervalo de {}s)",
                interval_secs
            );

            // Dimensão esperada do índice: provedor injetado/cache quando presente
            // (testes herméticos, sem sondar Ollama); senão resolve o neural.
            let cached_dim = self
                .cached_provider
                .lock()
                .await
                .as_ref()
                .map(|p| p.embedding_dim());
            let startup_dim = match cached_dim {
                Some(dim) => Ok(dim),
                None => crate::adapters::embedding_provider::resolve_embedding_provider()
                    .map(|p| p.embedding_dim()),
            };
            match startup_dim {
                Ok(expected_dim) => {
                    if let Some(ref store) = self.sqlite_index
                        && let Ok(purged) = store.purge_mismatched_dimensions(expected_dim)
                        && purged > 0
                    {
                        tracing::info!(
                            "Expurgados {} documentos com dimensão divergente (esperado: {}d); reindexação agendada",
                            purged,
                            expected_dim
                        );
                    }
                }
                Err(err) => {
                    tracing::warn!(
                        "Provedor neural indisponível na inicialização ({}); mantendo índice atual até recuperação",
                        err
                    );
                }
            }

            // Backfill único do has_autocrypt dos documentos indexados
            // antes da coluna existir (#179): tarefa separada, em lotes,
            // sem bloquear o loop de indexação nem a API.
            {
                let backend = self.clone();
                tokio::spawn(async move {
                    backend.backfill_autocrypt_once().await;
                });
            }

            // Backfill único dos destinatários (To/Cc) dos documentos
            // indexados antes de as colunas existirem (#192): mesmo
            // desenho, tarefa separada ao lado da do Autocrypt.
            {
                let backend = self.clone();
                tokio::spawn(async move {
                    backend.backfill_recipients_once().await;
                });
            }

            loop {
                for mailbox in INDEXED_MAILBOXES {
                    if let Ok(dir) = self.resolve_mailbox_dir(mailbox) {
                        let (_, uid_to_prefix) = self.load_uid_maps(&dir);
                        let active_uids: HashSet<u32> = uid_to_prefix.keys().copied().collect();

                        if let Some(ref store) = self.sqlite_index {
                            self.reconcile_and_index_mailbox(
                                store,
                                mailbox,
                                &dir,
                                &active_uids,
                                true,
                            )
                            .await;
                        }
                    }
                }

                tokio::time::sleep(interval).await;
            }
        });
    }

    /// Filtra eventos do `notify` para ignorar bancos SQLite (`.lauda_index.db*`, `.lauda_tokens.db*`),
    /// metadados do Dovecot (`dovecot*`) e pasta `tmp/`, aceitando apenas arquivos reais em `cur/` ou `new/`.
    pub fn is_relevant_maildir_event_path(path: &Path) -> bool {
        let Some(fname) = path.file_name().and_then(|s| s.to_str()) else {
            return false;
        };
        if fname.starts_with('.') || fname.starts_with("dovecot") {
            return false;
        }
        matches!(
            path.parent()
                .and_then(|p| p.file_name())
                .and_then(|s| s.to_str()),
            Some("cur" | "new")
        )
    }

    /// Inicia o monitoramento em nível de kernel (inotify via notify) nas pastas Maildir,
    /// disparando reconciliação imediata com debounce de 300ms e difusão no events_tx.
    pub fn start_maildir_watcher(
        self: Arc<Self>,
        events_tx: tokio::sync::broadcast::Sender<String>,
    ) -> Option<tokio::task::JoinHandle<()>> {
        use notify::{Config, Event, RecommendedWatcher, RecursiveMode, Watcher};

        let is_running = self.watcher_active.clone();
        if is_running.swap(true, Ordering::SeqCst) {
            tracing::warn!(
                "Watcher inotify já está em execução para este backend. Ignorando chamada duplicada."
            );
            return None;
        }

        let base_path = self.base_dir.clone();
        if !base_path.exists() {
            return None;
        }

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut watcher = match RecommendedWatcher::new(
            move |res: Result<Event, notify::Error>| {
                if let Ok(event) = res {
                    let _ = tx.send(event);
                }
            },
            Config::default(),
        ) {
            Ok(w) => w,
            Err(e) => {
                tracing::warn!("Falha ao instanciar watcher notify: {}", e);
                return None;
            }
        };

        if let Err(e) = watcher.watch(&base_path, RecursiveMode::Recursive) {
            tracing::warn!("Falha ao registrar watch no Maildir: {}", e);
            return None;
        }

        let handle = tokio::spawn(async move {
            let _watcher = watcher;
            let mut debounce_timer = std::pin::pin!(tokio::time::sleep(Duration::from_millis(300)));
            let mut pending_event = false;

            loop {
                tokio::select! {
                    maybe_event = rx.recv() => {
                        match maybe_event {
                            Some(ev) => {
                                use notify::EventKind;
                                match ev.kind {
                                    EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)
                                        if ev
                                            .paths
                                            .iter()
                                            .any(|p| Self::is_relevant_maildir_event_path(p)) =>
                                    {
                                        pending_event = true;
                                        debounce_timer.as_mut().reset(
                                            tokio::time::Instant::now() + Duration::from_millis(300),
                                        );
                                    }
                                    _ => {}
                                }
                            }
                            None => break,
                        }
                    }
                    _ = &mut debounce_timer, if pending_event => {
                        pending_event = false;
                        tracing::debug!("Alteração no Maildir detectada via inotify. Executando reconciliação...");
                        for mailbox in INDEXED_MAILBOXES {
                            if let Ok(dir) = self.resolve_mailbox_dir(mailbox) {
                                let (_, uid_to_prefix) = self.load_uid_maps(&dir);
                                let active_uids: HashSet<u32> = uid_to_prefix.keys().copied().collect();
                                if let Some(ref store) = self.sqlite_index {
                                    self.reconcile_and_index_mailbox(
                                        store,
                                        mailbox,
                                        &dir,
                                        &active_uids,
                                        false,
                                    )
                                    .await;
                                }

                                // Emite o evento mailbox_updated sempre que o inotify estabilizar uma alteração no Maildir,
                                // garantindo propagação imediata de renomeações de flags externas (:2,S) mesmo sem UIDs novos.
                                let _ = events_tx.send(format!(
                                    "{{\"event\":\"mailbox_updated\",\"mailbox\":\"{}\"}}",
                                    mailbox
                                ));
                            }
                        }
                    }
                }
            }
        });

        Some(handle)
    }

    pub fn add_user(&self, username: impl Into<String>, password: impl Into<String>) {
        if let Ok(mut lock) = self.users.write() {
            lock.insert(username.into(), password.into());
        }
    }

    /// Caixas reais indexadas que existem em disco, na ordem canônica.
    fn present_indexed_mailboxes(&self) -> Vec<&'static str> {
        INDEXED_MAILBOXES
            .into_iter()
            .filter(|name| self.canonical_mailbox_dir(name).exists())
            .collect()
    }

    /// Identidade composta (ticket #197): resolve uma uid a partir da caixa
    /// virtual "All" para a caixa real que a contém. Zero caixas →
    /// `NotFound`; mais de uma → `Conflict` (ambiguidade), porque agir na
    /// caixa errada atingiria outra mensagem com a mesma uid.
    fn resolve_unique_box_for_uid(&self, uid: u32) -> Result<String, BackendError> {
        let mut found: Vec<&str> = Vec::new();
        for real_box in self.present_indexed_mailboxes() {
            let dir = self.canonical_mailbox_dir(real_box);
            let (_, uid_to_prefix) = self.load_uid_maps(&dir);
            if uid_to_prefix.contains_key(&uid) {
                found.push(real_box);
            }
        }
        match found.len() {
            0 => Err(BackendError::NotFound(format!(
                "Mensagem uid {uid} não encontrada em nenhuma caixa"
            ))),
            1 => Ok(found[0].to_string()),
            _ => Err(BackendError::Conflict(format!(
                "UID {uid} existe em mais de uma caixa ({}); informe a caixa de origem",
                found.join(", ")
            ))),
        }
    }

    /// Extrai os alvos de `in:<caixa>` da consulta e devolve a consulta sem
    /// esses tokens (o valor do filtro não pode virar termo livre).
    /// `in:` negado (`-in:`) não é alvo: fica fora dos dois lados por ora.
    fn extract_in_filter(query: &str) -> (Vec<String>, String) {
        let parsed = lauda_index::parse_query(query);
        let targets: Vec<String> = parsed
            .clauses
            .iter()
            .filter_map(|c| match c {
                lauda_index::QueryClause::InMailbox(name) => Some(name.clone()),
                _ => None,
            })
            .collect();
        if targets.is_empty() {
            return (targets, query.to_string());
        }
        let cleaned = query
            .split_whitespace()
            .filter(|tok| {
                let lower = tok.to_ascii_lowercase();
                !lower.starts_with("in:") && !lower.starts_with("-in:")
            })
            .collect::<Vec<_>>()
            .join(" ");
        (targets, cleaned)
    }

    fn canonical_mailbox_dir(&self, mailbox: &str) -> PathBuf {
        match mailbox.to_uppercase().as_str() {
            "INBOX" => self.base_dir.clone(),
            "SENT" => self.base_dir.join(".Sent"),
            "DRAFTS" => self.base_dir.join(".Drafts"),
            "TRASH" => self.base_dir.join(".Trash"),
            "JUNK" | "SPAM" => self.base_dir.join(".Junk"),
            "ARCHIVE" => self.base_dir.join(".Archive"),
            "ALL" => self.base_dir.join(".All"),
            // Maildir++ (ticket #221, decisão 1): a hierarquia pública usa
            // '/', o diretório usa '.' — `Listas/Dev` é `.Listas.Dev`.
            // Nomes planos produzem o mesmo caminho de sempre.
            _ => self
                .base_dir
                .join(format!(".{}", mailbox.replace('/', "."))),
        }
    }

    /// Conta (total, não lidas) dos arquivos de mensagem de um diretório
    /// Maildir, varrendo `cur/` e `new/` como a listagem sempre fez.
    fn count_messages_in(dir: &Path) -> (u32, u32) {
        let mut total = 0u32;
        let mut unread = 0u32;
        for sub in &["cur", "new"] {
            let sub_path = dir.join(sub);
            if let Ok(entries) = std::fs::read_dir(sub_path) {
                for entry in entries.flatten() {
                    let filename = entry.file_name().to_string_lossy().to_string();
                    if filename.starts_with('.') {
                        continue;
                    }
                    total += 1;
                    let (is_read, _) = Self::parse_maildir_flags(sub, &filename);
                    if !is_read {
                        unread += 1;
                    }
                }
            }
        }
        (total, unread)
    }

    /// Pastas customizadas presentes em disco: diretórios `.<nome>` com
    /// `cur/new/tmp` que não são nenhuma das caixas fixas. Devolve
    /// (nome público com '/' como separador, diretório), ordenado pelo
    /// nome público. É a fonte da listagem dinâmica e das operações de
    /// pasta do ticket #221.
    fn custom_mailbox_dirs(&self) -> Vec<(String, PathBuf)> {
        let fixed: Vec<PathBuf> = [
            self.base_dir.clone(),
            self.base_dir.join(".Sent"),
            self.base_dir.join(".Drafts"),
            self.base_dir.join(".Trash"),
            self.base_dir.join(".Junk"),
            self.base_dir.join(".Archive"),
            self.base_dir.join(".All"),
        ]
        .into_iter()
        .collect();

        let mut found = Vec::new();
        let Ok(entries) = std::fs::read_dir(&self.base_dir) else {
            return found;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() || fixed.contains(&path) {
                continue;
            }
            let Some(fname) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            let Some(stem) = fname.strip_prefix('.') else {
                continue;
            };
            if stem.is_empty()
                || !path.join("cur").is_dir()
                || !path.join("new").is_dir()
                || !path.join("tmp").is_dir()
            {
                continue;
            }
            found.push((stem.replace('.', "/"), path));
        }
        found.sort_by(|a, b| a.0.cmp(&b.0));
        found
    }

    /// Diretórios afetados por uma operação sobre `name`: a própria pasta
    /// e cada subpasta dela (que no Maildir++ são diretórios irmãos).
    fn mailbox_family_dirs(&self, name: &str) -> Vec<(String, PathBuf)> {
        let prefix = format!("{}/", name);
        self.custom_mailbox_dirs()
            .into_iter()
            .filter(|(n, _)| n == name || n.starts_with(&prefix))
            .collect()
    }

    fn resolve_mailbox_dir(&self, mailbox: &str) -> Result<PathBuf, BackendError> {
        let dir = self.canonical_mailbox_dir(mailbox);

        if !dir.exists() {
            return Err(BackendError::NotFound(format!(
                "Caixa postal '{}' não encontrada",
                mailbox
            )));
        }

        Ok(dir)
    }

    fn load_uid_maps(&self, dir: &Path) -> (HashMap<String, u32>, HashMap<u32, String>) {
        Self::load_uid_maps_static(dir)
    }

    /// Invalida explicitamente o cache em memória para um diretório Maildir.
    pub fn invalidate_cache_static(dir: &Path) {
        let canonical = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
        if let Ok(mut cache) = MAILDIR_CACHE.write() {
            cache.remove(&canonical);
        }
    }

    /// Obtém ou atualiza o cache quente para o diretório informado.
    fn get_or_refresh_dir_cache(dir: &Path) -> MaildirDirCache {
        let canonical = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
        let current_mtimes = MaildirDirMtimes::capture(dir);

        // 1. Tentar leitura rápida (fast path)
        if let Ok(read_guard) = MAILDIR_CACHE.read()
            && let Some(entry) = read_guard.get(&canonical)
            && entry.mtimes == current_mtimes
        {
            return entry.clone();
        }

        // 2. Cache miss ou dirty: reconstruir em um único passo
        let mut prefix_to_uid = HashMap::new();
        let mut uid_to_prefix = HashMap::new();
        let uidlist_file = dir.join("dovecot-uidlist");

        let mut max_uid = 1000u32;
        if let Ok(content) = std::fs::read_to_string(&uidlist_file) {
            for line in content.lines() {
                // Ignora o cabeçalho de metadados do Dovecot (ex: "3 V1234567890 N100 ...") que não contém ':'
                if !line.contains(':') {
                    continue;
                }
                let parts: Vec<&str> = line.split_whitespace().collect();
                if parts.len() >= 2
                    && let Ok(uid) = parts[0].parse::<u32>()
                {
                    let raw_prefix = parts[1].trim_start_matches(':');
                    let prefix = raw_prefix.split(',').next().unwrap_or(raw_prefix);
                    if !prefix.is_empty() {
                        prefix_to_uid.insert(prefix.to_string(), uid);
                        uid_to_prefix.insert(uid, prefix.to_string());
                        if uid > max_uid {
                            max_uid = uid;
                        }
                    }
                }
            }
        }

        // Scan de subpastas new e cur (cur após new para prevalecer flags finais)
        struct DiscoveredFile {
            path: PathBuf,
            filename: String,
            prefix: String,
            is_read: bool,
            is_flagged: bool,
        }

        let mut files = Vec::new();
        let mut unmapped_set = HashSet::new();
        let mut unmapped = Vec::new();

        for sub in &["new", "cur"] {
            let sub_path = dir.join(sub);
            if let Ok(entries) = std::fs::read_dir(sub_path) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    let filename = entry.file_name().to_string_lossy().to_string();
                    if filename.starts_with('.') {
                        continue;
                    }
                    let prefix = Self::extract_prefix(&filename).to_string();
                    if !prefix_to_uid.contains_key(&prefix) && unmapped_set.insert(prefix.clone()) {
                        unmapped.push(prefix.clone());
                    }
                    let (is_read, is_flagged) = Self::parse_maildir_flags(sub, &filename);
                    files.push(DiscoveredFile {
                        path,
                        filename,
                        prefix,
                        is_read,
                        is_flagged,
                    });
                }
            }
        }

        unmapped.sort();
        for prefix in unmapped {
            max_uid += 1;
            prefix_to_uid.insert(prefix.clone(), max_uid);
            uid_to_prefix.insert(max_uid, prefix);
        }

        let mut uid_to_file = HashMap::with_capacity(files.len());
        for f in files {
            if let Some(&uid) = prefix_to_uid.get(&f.prefix) {
                uid_to_file.insert(
                    uid,
                    CachedFileInfo {
                        path: f.path,
                        filename: f.filename,
                        is_read: f.is_read,
                        is_flagged: f.is_flagged,
                    },
                );
            }
        }

        let new_cache_entry = MaildirDirCache {
            mtimes: current_mtimes,
            uid_to_file,
            prefix_to_uid,
            uid_to_prefix,
        };

        if let Ok(mut write_guard) = MAILDIR_CACHE.write() {
            write_guard.insert(canonical, new_cache_entry.clone());
        }

        new_cache_entry
    }

    pub fn load_uid_maps_static(dir: &Path) -> (HashMap<String, u32>, HashMap<u32, String>) {
        let cache = Self::get_or_refresh_dir_cache(dir);
        (cache.prefix_to_uid, cache.uid_to_prefix)
    }

    fn format_address(addr: &Address) -> String {
        match addr {
            Address::List(list) => {
                if let Some(first) = list.first() {
                    match (&first.name, &first.address) {
                        (Some(name), Some(email)) => format!("{} <{}>", name, email),
                        (None, Some(email)) => email.to_string(),
                        (Some(name), None) => name.to_string(),
                        _ => "Desconhecido".to_string(),
                    }
                } else {
                    "Desconhecido".to_string()
                }
            }
            Address::Group(groups) => {
                if let Some(first_grp) = groups.first() {
                    if let Some(first) = first_grp.addresses.first() {
                        match (&first.name, &first.address) {
                            (Some(name), Some(email)) => format!("{} <{}>", name, email),
                            (None, Some(email)) => email.to_string(),
                            (Some(name), None) => name.to_string(),
                            _ => "Desconhecido".to_string(),
                        }
                    } else {
                        "Desconhecido".to_string()
                    }
                } else {
                    "Desconhecido".to_string()
                }
            }
        }
    }

    /// Formata TODOS os endereços de um header de destinatários
    /// (`To`/`Cc`), unidos por ", ". Diferente de `format_address` (que
    /// fica com o primeiro, suficiente para remetente), o índice de
    /// destinatários dos filtros `to:`/`cc:` precisa da lista inteira:
    /// com só o primeiro, destinatário em segunda posição não casaria
    /// nunca (#192). Endereços vazios são omitidos.
    fn format_address_list(addr: &Address) -> String {
        fn one(
            name: &Option<std::borrow::Cow<'_, str>>,
            email: &Option<std::borrow::Cow<'_, str>>,
        ) -> Option<String> {
            match (name, email) {
                (Some(name), Some(email)) => Some(format!("{} <{}>", name, email)),
                (None, Some(email)) => Some(email.to_string()),
                (Some(name), None) => Some(name.to_string()),
                _ => None,
            }
        }
        let mut parts: Vec<String> = Vec::new();
        match addr {
            Address::List(list) => {
                for item in list {
                    if let Some(s) = one(&item.name, &item.address) {
                        parts.push(s);
                    }
                }
            }
            Address::Group(groups) => {
                for grp in groups {
                    for item in &grp.addresses {
                        if let Some(s) = one(&item.name, &item.address) {
                            parts.push(s);
                        }
                    }
                }
            }
        }
        parts.join(", ")
    }

    /// Destinatários (To, Cc) formatados de uma mensagem parseada, para as
    /// colunas `recipients_to`/`recipients_cc` do índice (#192). String
    /// vazia quando o header não existe.
    fn recipients_from_headers(parsed: &mail_parser::Message) -> (String, String) {
        let to = parsed
            .to()
            .map(Self::format_address_list)
            .unwrap_or_default();
        let cc = parsed
            .cc()
            .map(Self::format_address_list)
            .unwrap_or_default();
        (to, cc)
    }

    /// Separa "Nome <email>" em (nome, email); sem colchetes, tudo é email.
    fn parse_name_email(formatted: &str) -> (Option<String>, String) {
        if formatted.contains('<') && formatted.contains('>') {
            let parts: Vec<&str> = formatted.split('<').collect();
            let name = parts[0].trim().to_string();
            let email = parts[1].trim_matches('>').trim().to_string();
            (if name.is_empty() { None } else { Some(name) }, email)
        } else {
            (None, formatted.to_string())
        }
    }

    /// Varre uma caixa em disco agregando contatos no mapa
    /// email -> (nome, contagem, has_autocrypt, fingerprint).
    /// Na Sent o contato é o destinatário (`to`); nas demais, o remetente.
    /// Só deve ser usado em caixas pequenas (Sent/Drafts) ou como fallback
    /// sem índice: varrer a INBOX inteira estoura o timeout (ticket #179).
    fn scan_contacts_box(&self, box_name: &str, map: &mut ContactAggregate) {
        let Ok(dir) = self.resolve_mailbox_dir(box_name) else {
            return;
        };
        for sub in &["cur", "new"] {
            let sub_dir = dir.join(sub);
            let Ok(entries) = std::fs::read_dir(sub_dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                if let Ok(bytes) = std::fs::read(&path)
                    && let Some(parsed) = MessageParser::default().parse_headers(&bytes)
                {
                    let addr_opt = if box_name == "Sent" {
                        parsed.to()
                    } else {
                        parsed.from()
                    };
                    if let Some(addr) = addr_opt {
                        let (name, email) = Self::parse_name_email(&Self::format_address(addr));
                        if !email.is_empty() && email != "Desconhecido" {
                            let entry = map.entry(email).or_insert((name, 0, false, None));
                            entry.1 += 1;
                            if Self::has_autocrypt_header(&parsed) {
                                entry.2 = true;
                            }
                        }
                    }
                }
            }
        }
    }

    fn extract_prefix(filename: &str) -> &str {
        let raw = filename.split(":2,").next().unwrap_or(filename);
        raw.split(',').next().unwrap_or(raw)
    }

    fn find_message_file(&self, dir: &Path, uid: u32) -> Option<(PathBuf, String, bool, bool)> {
        Self::find_message_file_static(dir, uid)
    }

    pub fn find_message_file_static(dir: &Path, uid: u32) -> Option<(PathBuf, String, bool, bool)> {
        let cache = Self::get_or_refresh_dir_cache(dir);
        cache.uid_to_file.get(&uid).map(|info| {
            (
                info.path.clone(),
                info.filename.clone(),
                info.is_read,
                info.is_flagged,
            )
        })
    }

    fn parse_maildir_flags(sub: &str, filename: &str) -> (bool, bool) {
        let (is_read, is_flagged) = if let Some(flags) = filename.split(":2,").nth(1) {
            (flags.contains('S'), flags.contains('F'))
        } else {
            (false, false)
        };

        let is_read = if sub == "new" { false } else { is_read };
        (is_read, is_flagged)
    }

    fn clean_comment_tags(text: &str) -> String {
        let mut result = String::with_capacity(text.len());
        let mut remaining = text;

        while let Some(start_idx) = remaining.find("<!--") {
            result.push_str(&remaining[..start_idx]);
            if let Some(end_rel) = remaining[start_idx..].find("-->") {
                let after_comment = start_idx + end_rel + 3;
                remaining = &remaining[after_comment..];
                if remaining.starts_with("\r\n") {
                    remaining = &remaining[2..];
                } else if remaining.starts_with('\n') {
                    remaining = &remaining[1..];
                }
            } else if let Some(end_rel) = remaining[start_idx..].find('>') {
                let after_comment = start_idx + end_rel + 1;
                remaining = &remaining[after_comment..];
                if remaining.starts_with("\r\n") {
                    remaining = &remaining[2..];
                } else if remaining.starts_with('\n') {
                    remaining = &remaining[1..];
                }
            } else {
                result.push_str(&remaining[start_idx..]);
                remaining = "";
                break;
            }
        }
        result.push_str(remaining);
        result
    }

    /// Regra histórica do `has_autocrypt` dos contatos: header `Autocrypt`
    /// presente com `type=p` (chave pública OpenPGP do remetente).
    fn has_autocrypt_header(parsed: &mail_parser::Message) -> bool {
        parsed
            .header("Autocrypt")
            .and_then(|v| v.as_text())
            .map(|v| v.contains("type=p"))
            .unwrap_or(false)
    }

    fn extract_crypto_meta_from_headers(parsed: &mail_parser::Message) -> Option<CryptoMeta> {
        let mut is_encrypted = false;
        let has_autocrypt = Self::has_autocrypt_header(parsed);
        let mut signature_status = SignatureStatus::None;
        let signer_key_id = None;
        let mut has_crypto_headers = false;

        for header in parsed.headers() {
            let name = header.name();
            let val = header.value().as_text().unwrap_or_default();
            if name.eq_ignore_ascii_case("X-Ixcondidim-Decrypted")
                || name.eq_ignore_ascii_case("X-Ishcondidim-Decrypted")
            {
                has_crypto_headers = true;
                is_encrypted = true;
                if val.contains("verified=pass") || val.contains("verified=true") {
                    signature_status = SignatureStatus::Valid;
                } else if val.contains("verified=fail") || val.contains("verified=invalid") {
                    signature_status = SignatureStatus::Invalid;
                }
            } else if name.eq_ignore_ascii_case("X-Ixcondidim-Status")
                || name.eq_ignore_ascii_case("X-Ishcondidim-Status")
            {
                has_crypto_headers = true;
                if val.contains("decrypted-and-verified") {
                    is_encrypted = true;
                    signature_status = SignatureStatus::Valid;
                } else if val.contains("decrypted") {
                    is_encrypted = true;
                }
            } else if name.eq_ignore_ascii_case("Autocrypt") {
                has_crypto_headers = true;
            } else if name.eq_ignore_ascii_case("X-GPG-Status") {
                has_crypto_headers = true;
                if val.contains("GOODSIG") || val.contains("VALIDSIG") {
                    signature_status = SignatureStatus::Valid;
                } else if val.contains("BADSIG") || val.contains("ERRSIG") {
                    signature_status = SignatureStatus::Invalid;
                }
            }
        }

        if has_crypto_headers {
            Some(CryptoMeta {
                is_encrypted,
                signature_status,
                signer_key_id,
                verified_sender: None,
                security_word: None,
                has_autocrypt,
            })
        } else {
            None
        }
    }

    pub async fn dispatch_email(
        &self,
        sender: &str,
        recipients: &[String],
        raw_email: &str,
    ) -> Result<(), String> {
        if let Ok(custom_cmd) = std::env::var("LAUDA_SENDMAIL_CMD") {
            let mut child = std::process::Command::new("sh")
                .arg("-c")
                .arg(&custom_cmd)
                .stdin(std::process::Stdio::piped())
                .spawn()
                .map_err(|e| format!("Erro ao iniciar comando configurado: {}", e))?;
            if let Some(mut stdin) = child.stdin.take() {
                use std::io::Write;
                stdin
                    .write_all(raw_email.as_bytes())
                    .map_err(|e| e.to_string())?;
            }
            let status = child.wait().map_err(|e| e.to_string())?;
            if !status.success() {
                return Err(format!("Comando retornou erro: {:?}", status.code()));
            }
            return Ok(());
        }

        dispatch_smtp(&self.smtp, sender, recipients, raw_email).await
    }

    /// Analisa bytes RFC 5322 e constrói a estrutura Message do Lauda.
    pub(crate) fn parse_rfc5322_into_message(
        uid: u32,
        is_read: bool,
        is_flagged: bool,
        bytes: &[u8],
    ) -> Option<Message> {
        let parsed = MessageParser::default().parse(bytes)?;

        let subject = parsed.subject().unwrap_or("(Sem assunto)").to_string();
        let sender = parsed
            .from()
            .map(Self::format_address)
            .unwrap_or_else(|| "Desconhecido".to_string());
        let date = parsed
            .date()
            .map(|d| d.to_rfc3339())
            .unwrap_or_else(|| "2026-10-05T00:00:00Z".to_string());
        let (to_list, cc_list) = Self::recipients_from_headers(&parsed);
        let to = if to_list.is_empty() {
            None
        } else {
            Some(to_list)
        };
        let cc = if cc_list.is_empty() {
            None
        } else {
            Some(cc_list)
        };

        let mut crypto_meta = Self::extract_crypto_meta_from_headers(&parsed);

        let (txt_original, meta_from_txt) = match parsed.body_text(0) {
            Some(txt) => {
                let (cleaned, meta) = clean_ishcondidim_preamble_text(&txt);
                (Some(cleaned), meta)
            }
            None => (None, None),
        };

        let (html_sanitized, meta_from_html) = match parsed.body_html(0) {
            Some(html) => {
                let (cleaned, meta) = clean_ishcondidim_preamble_html(&html);
                (Some(cleaned), meta)
            }
            None => (None, None),
        };

        // Mesclar metadados: prioriza o mais completo (preâmbulo costuma ter key id e sender)
        if let Some(m) = meta_from_txt.or(meta_from_html) {
            if let Some(existing) = crypto_meta.as_mut() {
                existing.is_encrypted = existing.is_encrypted || m.is_encrypted;
                if m.signature_status != SignatureStatus::None {
                    existing.signature_status = m.signature_status;
                }
                if m.signer_key_id.is_some() {
                    existing.signer_key_id = m.signer_key_id;
                }
                if m.verified_sender.is_some() {
                    existing.verified_sender = m.verified_sender;
                }
                if m.security_word.is_some() {
                    existing.security_word = m.security_word;
                }
            } else {
                crypto_meta = Some(m);
            }
        }

        let txt_auto = if let Some(ref html) = html_sanitized {
            let clean = Self::clean_comment_tags(html);
            let raw_md = html2text::config::plain()
                .no_table_borders()
                .string_from_read(clean.as_bytes(), 10_000)
                .unwrap_or_else(|_| html2text::from_read(clean.as_bytes(), 10_000));
            let clean_md = urupema::domain::sanitize_markdown_noise(&raw_md);
            let fallback_to_plain =
                urupema::domain::is_markdown_empty_or_polluted(&clean_md, txt_original.as_deref());
            if fallback_to_plain && txt_original.is_some() {
                txt_original.as_deref().map(Self::clean_comment_tags)
            } else if !clean_md.trim().is_empty() {
                Some(clean_md)
            } else {
                txt_original.as_deref().map(Self::clean_comment_tags)
            }
        } else {
            txt_original.as_deref().map(Self::clean_comment_tags)
        };

        let attachments: Vec<lauda_types::AttachmentMeta> = parsed
            .attachments()
            .enumerate()
            .map(|(idx, part)| {
                let filename = part
                    .attachment_name()
                    .unwrap_or("anexo_sem_nome")
                    .to_string();
                let content_type = part
                    .content_type()
                    .map(|ct| match ct.subtype() {
                        Some(sub) => format!("{}/{}", ct.c_type, sub),
                        None => ct.c_type.to_string(),
                    })
                    .unwrap_or_else(|| "application/octet-stream".to_string());
                let size_bytes = part.contents().len();

                lauda_types::AttachmentMeta {
                    id: idx,
                    filename,
                    content_type,
                    size_bytes,
                }
            })
            .collect();

        let has_attachments = !attachments.is_empty();
        let (message_id, in_reply_to, references) =
            crate::domain::threading::extract_threading_headers(&parsed);
        let thread_id = Some(crate::domain::threading::resolve_thread_id(
            message_id.as_deref(),
            in_reply_to.as_deref(),
            &references,
            &subject,
            &sender,
        ));

        let envelope = MessageEnvelope {
            uid,
            subject,
            sender,
            date,
            is_read,
            is_flagged,
            to,
            cc,
            has_attachments,
            crypto_meta,
            thread_id,
            message_id,
            in_reply_to,
            mailbox: None,
        };

        Some(Message {
            envelope,
            txt_auto,
            txt_original,
            html_sanitized,
            attachments,
        })
    }

    /// Lê uma mensagem de forma enxuta para indexação: limita corpo a 256 KB
    /// antes de converter HTML e não aloca `html_sanitized`, `txt_original` nem `attachments`.
    pub fn read_message_for_indexing_static(dir: &Path, uid: u32) -> Option<Message> {
        const MAX_INDEX_BODY_BYTES: usize = 256 * 1024;
        fn truncate_utf8(s: &str, max_bytes: usize) -> &str {
            if s.len() <= max_bytes {
                return s;
            }
            let mut idx = max_bytes;
            while idx > 0 && !s.is_char_boundary(idx) {
                idx -= 1;
            }
            &s[..idx]
        }

        let (file_path, _, is_read, is_flagged) = Self::find_message_file_static(dir, uid)?;
        let bytes = std::fs::read(&file_path).ok()?;
        let parsed = MessageParser::default().parse(&bytes)?;

        let subject = parsed.subject().unwrap_or("(Sem assunto)").to_string();
        let sender = parsed
            .from()
            .map(Self::format_address)
            .unwrap_or_else(|| "Desconhecido".to_string());
        let date = parsed
            .date()
            .map(|d| d.to_rfc3339())
            .unwrap_or_else(|| "2026-10-05T00:00:00Z".to_string());
        let (to_list, cc_list) = Self::recipients_from_headers(&parsed);
        let to = if to_list.is_empty() {
            None
        } else {
            Some(to_list)
        };
        let cc = if cc_list.is_empty() {
            None
        } else {
            Some(cc_list)
        };
        let has_attachments = parsed.attachment_count() > 0;
        let (message_id, in_reply_to, references) =
            crate::domain::threading::extract_threading_headers(&parsed);
        let thread_id = Some(crate::domain::threading::resolve_thread_id(
            message_id.as_deref(),
            in_reply_to.as_deref(),
            &references,
            &subject,
            &sender,
        ));
        let crypto_meta = Self::extract_crypto_meta_from_headers(&parsed);

        let txt_auto = if let Some(html) = parsed.body_html(0) {
            let sliced = truncate_utf8(&html, MAX_INDEX_BODY_BYTES);
            let (cleaned, _) = clean_ishcondidim_preamble_html(sliced);
            let clean = Self::clean_comment_tags(&cleaned);
            let raw_md = html2text::config::plain()
                .no_table_borders()
                .string_from_read(clean.as_bytes(), 10_000)
                .unwrap_or_else(|_| html2text::from_read(clean.as_bytes(), 10_000));
            let clean_md = urupema::domain::sanitize_markdown_noise(&raw_md);
            if !clean_md.trim().is_empty() {
                Some(clean_md)
            } else {
                parsed.body_text(0).map(|t| {
                    let (c, _) =
                        clean_ishcondidim_preamble_text(truncate_utf8(&t, MAX_INDEX_BODY_BYTES));
                    Self::clean_comment_tags(&c)
                })
            }
        } else {
            parsed.body_text(0).map(|t| {
                let (c, _) =
                    clean_ishcondidim_preamble_text(truncate_utf8(&t, MAX_INDEX_BODY_BYTES));
                Self::clean_comment_tags(&c)
            })
        };

        Some(Message {
            envelope: MessageEnvelope {
                uid,
                subject,
                sender,
                date,
                is_read,
                is_flagged,
                to,
                cc,
                has_attachments,
                crypto_meta,
                thread_id,
                message_id,
                in_reply_to,
                mailbox: None,
            },
            txt_auto,
            txt_original: None,
            html_sanitized: None,
            attachments: Vec::new(),
        })
    }

    async fn get_or_init_provider(
        &self,
    ) -> Result<Arc<lauda_index::DynamicEmbeddingProvider>, String> {
        let mut guard = self.cached_provider.lock().await;
        if let Some(ref p) = *guard {
            return Ok(p.clone());
        }
        let provider = Arc::new(crate::adapters::embedding_provider::resolve_embedding_provider()?);
        *guard = Some(provider.clone());
        Ok(provider)
    }

    /// Reconcilia exclusões e indexa mensagens pendentes usando estritamente o provedor neural.
    /// Em falha do provedor, mantém os UIDs pendentes sem gravar vetores sintéticos/nulos.
    async fn reconcile_and_index_mailbox(
        &self,
        store: &SqliteIndexStore,
        mailbox: &str,
        dir: &Path,
        active_uids: &HashSet<u32>,
        sleep_between_chunks: bool,
    ) {
        let Ok(_reconcile_guard) = self.reconcile_lock.try_lock() else {
            return;
        };

        let Ok(mut reconcile) = store.reconcile_mailbox(mailbox, active_uids) else {
            return;
        };

        for del_uid in reconcile.to_remove {
            let _ = store.remove_document(mailbox, del_uid);
        }

        if reconcile.to_index.is_empty() {
            return;
        }

        let provider = match self.get_or_init_provider().await {
            Ok(p) => p,
            Err(err) => {
                tracing::error!(
                    "Provedor neural indisponível para '{}' ({}); {} mensagens mantidas pendentes",
                    mailbox,
                    err,
                    reconcile.to_index.len()
                );
                return;
            }
        };

        // Prioriza os UIDs mais recentes e limita o lote por ciclo para evitar picos de CPU/RAM
        reconcile.to_index.sort_unstable_by(|a, b| b.cmp(a));
        let batch_limit: usize = std::env::var("LAUDA_INDEX_BATCH_LIMIT")
            .ok()
            .and_then(|v| v.parse().ok())
            .filter(|&v| v > 0)
            .unwrap_or(200);
        reconcile.to_index.truncate(batch_limit);

        for chunk in reconcile.to_index.chunks(25) {
            for &uid in chunk {
                if let Some(msg) = Self::read_message_for_indexing_static(dir, uid) {
                    let mut temp_index = lauda_index::MessageIndex::new();
                    match temp_index.index_message_semantic_strict(mailbox, &msg, provider.as_ref())
                    {
                        Ok(()) => {
                            if let Some(doc) = temp_index.documents().get(&uid) {
                                let has_autocrypt = msg
                                    .envelope
                                    .crypto_meta
                                    .as_ref()
                                    .map(|c| c.has_autocrypt)
                                    .unwrap_or(false);
                                let _ = store.save_document_full(mailbox, doc, 0, has_autocrypt);
                                let tid = msg.envelope.thread_id.as_deref().unwrap_or("");
                                let _ = store.save_thread_metadata(
                                    mailbox,
                                    uid,
                                    msg.envelope.message_id.as_deref(),
                                    msg.envelope.in_reply_to.as_deref(),
                                    &[],
                                    tid,
                                );
                            }
                        }
                        Err(err) => {
                            tracing::warn!(
                                "Falha ao vetorizar UID {} em '{}': {}; mantido pendente",
                                uid,
                                mailbox,
                                err
                            );
                        }
                    }
                }
                tokio::task::yield_now().await;
            }
            if sleep_between_chunks {
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        }
        let _ = store.backfill_threads();
    }

    /// Sincroniza metadados de threads de todas as caixas padrão no índice SQLite (backfill).
    pub async fn sync_all_mailboxes_once(&self) {
        let Some(ref store) = self.sqlite_index else {
            return;
        };
        let boxes = [
            ("INBOX", self.base_dir.clone()),
            ("Sent", self.base_dir.join(".Sent")),
            ("Archive", self.base_dir.join(".Archive")),
            ("Trash", self.base_dir.join(".Trash")),
        ];
        for (box_name, dir) in boxes {
            if !dir.exists() {
                continue;
            }
            let (prefix_to_uid, _) = self.load_uid_maps(&dir);
            let mut fallback_uid = 0u32;
            for sub in ["cur", "new"] {
                let sub_dir = dir.join(sub);
                let Ok(entries) = std::fs::read_dir(sub_dir) else {
                    continue;
                };
                for entry in entries.flatten() {
                    let fname = entry.file_name().to_string_lossy().to_string();
                    if fname.starts_with('.') {
                        continue;
                    }
                    let prefix = Self::extract_prefix(&fname);
                    let uid = prefix_to_uid.get(prefix).copied().unwrap_or_else(|| {
                        fallback_uid += 1;
                        fallback_uid
                    });
                    if let Ok(bytes) = std::fs::read(entry.path())
                        && let Some(parsed) = MessageParser::default().parse_headers(&bytes)
                    {
                        let subject = parsed.subject().unwrap_or("(Sem assunto)").to_string();
                        let sender = parsed
                            .from()
                            .map(Self::format_address)
                            .unwrap_or_else(|| "Desconhecido".to_string());
                        let date = parsed
                            .date()
                            .map(|d| d.to_rfc3339())
                            .unwrap_or_else(|| "2026-10-05T00:00:00Z".to_string());
                        let (is_read, is_flagged) = Self::parse_maildir_flags(sub, &fname);
                        let (mid, irt, refs) =
                            crate::domain::threading::extract_threading_headers(&parsed);
                        let tid = crate::domain::threading::resolve_thread_id(
                            mid.as_deref(),
                            irt.as_deref(),
                            &refs,
                            &subject,
                            &sender,
                        );
                        let doc = lauda_index::IndexedDoc {
                            uid,
                            mailbox: box_name.to_string(),
                            sender,
                            subject,
                            date,
                            is_read,
                            is_flagged,
                            has_attachments: false,
                            subject_terms: std::collections::HashSet::new(),
                            sender_terms: std::collections::HashSet::new(),
                            term_frequencies: std::collections::HashMap::new(),
                            doc_len: 0,
                            recipients_to: Self::recipients_from_headers(&parsed).0,
                            recipients_cc: Self::recipients_from_headers(&parsed).1,
                            segment_embeddings: Vec::new(),
                        };
                        let _ = store.save_document_full(
                            box_name,
                            &doc,
                            0,
                            Self::has_autocrypt_header(&parsed),
                        );
                        let _ = store.save_thread_metadata(
                            box_name,
                            uid,
                            mid.as_deref(),
                            irt.as_deref(),
                            &refs,
                            &tid,
                        );
                    }
                }
            }
        }
        let _ = store.backfill_threads();
    }
}

impl MaildirBackend {
    /// Busca dentro de uma única caixa real (corpo histórico de
    /// `search_messages`); a busca global agrega chamadas a este helper.
    async fn search_messages_single_box(
        &self,
        username: &str,
        mailbox: &str,
        query: &str,
    ) -> Result<SearchResult, BackendError> {
        if let Some(ref store) = self.sqlite_index {
            let dir = self.resolve_mailbox_dir(mailbox)?;
            let (_, uid_to_prefix) = self.load_uid_maps(&dir);
            let active_uids: HashSet<u32> = uid_to_prefix.keys().copied().collect();
            let total_count = active_uids.len() as u64;

            // Busca puramente de leitura instantânea no índice SQLite (sem travar em reconciliações síncronas)
            let sync_status = store
                .get_sync_status(mailbox, total_count)
                .unwrap_or_else(|_| MailboxSyncStatus::new(0, total_count));

            if query.trim().is_empty() {
                let envelopes = self
                    .list_messages(username, mailbox, Some(50), Some(0))
                    .await?;
                return Ok(SearchResult {
                    messages: envelopes,
                    sync_status,
                });
            }

            // Busca híbrida (BM25 + Cosseno Urupema) direta do índice SQLite em sub-segundo.
            // Com provedor injetado/cache (testes herméticos), usa ele em vez de
            // resolver o neural via Ollama; sem injeção, caminho de produção igual.
            let cached_provider = self.cached_provider.lock().await.clone();
            let ranked = match cached_provider {
                Some(provider) => {
                    store.search_hybrid_with_provider(mailbox, query, 50, provider.as_ref())
                }
                None => store.search_hybrid(mailbox, query, 50),
            }
            .map_err(|e| BackendError::Internal(format!("Erro na busca híbrida SQLite: {}", e)))?;

            let mut ranked = ranked;
            for env in &mut ranked {
                env.mailbox = Some(mailbox.to_string());
            }
            Ok(SearchResult {
                messages: ranked,
                sync_status,
            })
        } else {
            let envelopes = self
                .list_messages(username, mailbox, Some(50), Some(0))
                .await?;
            let total_count = envelopes.len() as u64;
            let sync_status = MailboxSyncStatus::new(total_count, total_count);

            if query.trim().is_empty() {
                return Ok(SearchResult {
                    messages: envelopes,
                    sync_status,
                });
            }

            let mut index = lauda_index::MessageIndex::new();
            let provider = crate::adapters::embedding_provider::resolve_embedding_provider()
                .map_err(|e| {
                    BackendError::Internal(format!("Provedor neural indisponível: {e}"))
                })?;

            for env in &envelopes {
                if let Ok(msg) = self.get_message(username, mailbox, env.uid).await {
                    index
                        .index_message_semantic_strict(mailbox, &msg, &provider)
                        .map_err(BackendError::Internal)?;
                }
            }

            let results = index.search_hybrid(query, &provider, 0.5);

            let mut ranked = Vec::new();
            for res in results {
                if let Some(found) = envelopes.iter().find(|e| e.uid == res.uid) {
                    ranked.push(found.clone());
                }
            }

            for env in &mut ranked {
                env.mailbox = Some(mailbox.to_string());
            }
            Ok(SearchResult {
                messages: ranked,
                sync_status,
            })
        }
    }
}

#[async_trait]
impl MailBackend for MaildirBackend {
    async fn authenticate(&self, username: &str, password: &str) -> Result<(), BackendError> {
        let lock = self
            .users
            .read()
            .map_err(|e| BackendError::Internal(e.to_string()))?;
        if let Some(expected_pass) = lock.get(username)
            && expected_pass == password
        {
            return Ok(());
        }
        Err(BackendError::AuthFailed)
    }

    async fn list_mailboxes(&self, _username: &str) -> Result<Vec<MailboxInfo>, BackendError> {
        let mut mailboxes = Vec::new();
        let candidates = vec![
            ("INBOX", self.base_dir.clone()),
            ("Sent", self.base_dir.join(".Sent")),
            ("Drafts", self.base_dir.join(".Drafts")),
            ("Trash", self.base_dir.join(".Trash")),
            ("Junk", self.base_dir.join(".Junk")),
            ("Archive", self.base_dir.join(".Archive")),
        ];

        for (name, path) in candidates {
            if !path.exists() {
                continue;
            }

            let (total, unread) = Self::count_messages_in(&path);
            mailboxes.push(MailboxInfo {
                name: name.to_string(),
                total_messages: total,
                unread_messages: unread,
            });
        }

        // Pastas customizadas presentes em disco (ticket #221): sem esta
        // varredura, uma pasta criada pela API não apareceria na lista.
        for (name, path) in self.custom_mailbox_dirs() {
            let (total, unread) = Self::count_messages_in(&path);
            mailboxes.push(MailboxInfo {
                name,
                total_messages: total,
                unread_messages: unread,
            });
        }

        // Caixa virtual "All": visão agregada das caixas reais acima.
        // Não lê nem cria pasta nenhuma — só soma os contadores já calculados.
        if !mailboxes.is_empty() {
            mailboxes.push(MailboxInfo {
                name: VIRTUAL_ALL_MAILBOX.to_string(),
                total_messages: mailboxes.iter().map(|m| m.total_messages).sum(),
                unread_messages: mailboxes.iter().map(|m| m.unread_messages).sum(),
            });
        }

        Ok(mailboxes)
    }

    async fn create_mailbox(
        &self,
        username: &str,
        name: &str,
    ) -> Result<MailboxInfo, BackendError> {
        let valid = lauda_types::mailbox::validate_mailbox_name(name)
            .map_err(BackendError::Unprocessable)?;

        // Duplicidade case-insensitive contra tudo que a listagem enxerga
        // (inclui as fixas e a virtual) e contra o diretório cru em disco.
        let existing = self.list_mailboxes(username).await?;
        if existing.iter().any(|m| m.name.eq_ignore_ascii_case(&valid))
            || self.canonical_mailbox_dir(&valid).exists()
        {
            return Err(BackendError::Conflict(format!(
                "A caixa '{}' já existe",
                valid
            )));
        }

        // Cria a pasta e cada pasta-mãe do caminho como pasta de verdade
        // (cur/new/tmp), no padrão Maildir++ das caixas existentes.
        let mut prefix = String::new();
        for (i, segment) in valid.split('/').enumerate() {
            if i > 0 {
                prefix.push('/');
            }
            prefix.push_str(segment);
            let dir = self.canonical_mailbox_dir(&prefix);
            for sub in ["cur", "new", "tmp"] {
                std::fs::create_dir_all(dir.join(sub)).map_err(|e| {
                    BackendError::Internal(format!("Falha ao criar a pasta '{}': {}", prefix, e))
                })?;
            }
        }

        Ok(MailboxInfo {
            name: valid,
            total_messages: 0,
            unread_messages: 0,
        })
    }

    async fn rename_mailbox(
        &self,
        username: &str,
        old_name: &str,
        new_name: &str,
    ) -> Result<lauda_types::MailboxMutationOutcome, BackendError> {
        let from = old_name.trim();
        if lauda_types::mailbox::is_special_mailbox(from) {
            return Err(BackendError::Unprocessable(format!(
                "A caixa '{}' é do sistema e não pode ser renomeada",
                from
            )));
        }
        let to = lauda_types::mailbox::validate_mailbox_name(new_name)
            .map_err(BackendError::Unprocessable)?;
        if to == from {
            return Err(BackendError::Unprocessable(
                "O novo nome é igual ao nome atual".to_string(),
            ));
        }
        if to.starts_with(&format!("{}/", from)) {
            return Err(BackendError::Unprocessable(
                "A pasta não pode ser renomeada para dentro de si mesma".to_string(),
            ));
        }

        let family = self.mailbox_family_dirs(from);
        if family.is_empty() {
            return Err(BackendError::NotFound(format!(
                "Caixa postal '{}' não encontrada",
                from
            )));
        }

        let existing = self.list_mailboxes(username).await?;
        let dest_dir_taken = self.canonical_mailbox_dir(&to).exists()
            && self.canonical_mailbox_dir(from) != self.canonical_mailbox_dir(&to);
        if existing
            .iter()
            .any(|m| m.name != from && m.name.eq_ignore_ascii_case(&to))
            || dest_dir_taken
        {
            return Err(BackendError::Conflict(format!(
                "A caixa '{}' já existe",
                to
            )));
        }

        // Ordem da operação (spec #221, decisão 6): Sieve -> índice ->
        // diretórios, compensando na ordem inversa se algo falhar no meio.
        // Nunca divergência silenciosa entre pasta e script.
        let original_script = self.get_sieve_script(username).await?;
        let (new_script, updated_rules) =
            lauda_types::sieve::rename_fileinto_references(&original_script, from, &to);
        let script_changed = new_script != original_script;
        if script_changed {
            self.put_sieve_script(username, &new_script).await?;
        }

        let index_result = match &self.sqlite_index {
            Some(store) => store.rename_mailbox(from, &to),
            None => Ok(()),
        };
        if let Err(e) = index_result {
            if script_changed {
                let _ = self.put_sieve_script(username, &original_script).await;
            }
            return Err(BackendError::Internal(format!(
                "Falha ao migrar o índice na renomeação de '{}' para '{}': {}",
                from, to, e
            )));
        }

        let mut renamed: Vec<(PathBuf, PathBuf)> = Vec::new();
        let mut dir_error: Option<String> = None;
        for (public_name, dir) in &family {
            let suffix = &public_name[from.len()..];
            let target = self.canonical_mailbox_dir(&format!("{}{}", to, suffix));
            match std::fs::rename(dir, &target) {
                Ok(()) => renamed.push((dir.clone(), target)),
                Err(e) => {
                    dir_error = Some(format!(
                        "Falha ao renomear o diretório da pasta '{}': {}",
                        public_name, e
                    ));
                    break;
                }
            }
        }
        if let Some(err) = dir_error {
            // Compensação: diretórios de volta, índice de volta, script de volta.
            for (old_dir, new_dir) in renamed.iter().rev() {
                let _ = std::fs::rename(new_dir, old_dir);
            }
            if let Some(store) = &self.sqlite_index {
                let _ = store.rename_mailbox(&to, from);
            }
            if script_changed {
                let _ = self.put_sieve_script(username, &original_script).await;
            }
            return Err(BackendError::Internal(err));
        }

        for (old_dir, new_dir) in &renamed {
            Self::invalidate_cache_static(old_dir);
            Self::invalidate_cache_static(new_dir);
        }

        Ok(lauda_types::MailboxMutationOutcome {
            name: to,
            previous_name: Some(from.to_string()),
            sieve_rules_updated: updated_rules,
            sieve_rules_affected: Vec::new(),
        })
    }

    async fn delete_mailbox(
        &self,
        username: &str,
        name: &str,
    ) -> Result<lauda_types::MailboxMutationOutcome, BackendError> {
        let target = name.trim();
        if lauda_types::mailbox::is_special_mailbox(target) {
            return Err(BackendError::Unprocessable(format!(
                "A caixa '{}' é do sistema e não pode ser excluída",
                target
            )));
        }

        let family = self.mailbox_family_dirs(target);
        if family.is_empty() {
            return Err(BackendError::NotFound(format!(
                "Caixa postal '{}' não encontrada",
                target
            )));
        }

        // Subpastas primeiro: apagar a mãe órfanaria a hierarquia (409
        // nomeando as subpastas), mesmo com a mãe vazia.
        let subfolders: Vec<&str> = family
            .iter()
            .map(|(n, _)| n.as_str())
            .filter(|n| *n != target)
            .collect();
        if !subfolders.is_empty() {
            return Err(BackendError::Conflict(format!(
                "A pasta '{}' possui subpastas ({}); exclua ou mova as subpastas antes",
                target,
                subfolders.join(", ")
            )));
        }

        let dir = self.canonical_mailbox_dir(target);
        let (total, _) = Self::count_messages_in(&dir);
        if total > 0 {
            return Err(BackendError::Conflict(format!(
                "A pasta '{}' ainda tem {} mensagem(ns); esvazie a pasta antes de excluir",
                target, total
            )));
        }

        // Sieve: excluir nunca escreve no script — havendo regra apontando
        // pra pasta, recusa nomeando as regras (spec #221, decisão 6).
        let script = self.get_sieve_script(username).await?;
        let affected = lauda_types::sieve::fileinto_references(&script, target);
        if !affected.is_empty() {
            return Err(BackendError::Conflict(format!(
                "Regras do Sieve apontam para a pasta '{}': {}; ajuste as regras antes de excluir",
                target,
                affected.join(", ")
            )));
        }

        std::fs::remove_dir_all(&dir).map_err(|e| {
            BackendError::Internal(format!("Falha ao excluir a pasta '{}': {}", target, e))
        })?;
        Self::invalidate_cache_static(&dir);

        // Limpa eventuais linhas de índice da caixa (mensagens movidas pra
        // ela entram no índice via move_message). A pasta já sumiu do
        // disco: se a limpeza falhar, o erro nomeia o estado em vez de
        // fingir que nada aconteceu.
        if let Some(store) = &self.sqlite_index {
            store.clear_mailbox_index(target).map_err(|e| {
                BackendError::Internal(format!(
                    "Pasta '{}' excluída do disco, mas a limpeza do índice falhou: {}",
                    target, e
                ))
            })?;
        }

        Ok(lauda_types::MailboxMutationOutcome {
            name: target.to_string(),
            previous_name: None,
            sieve_rules_updated: Vec::new(),
            sieve_rules_affected: Vec::new(),
        })
    }

    async fn list_messages(
        &self,
        _username: &str,
        mailbox: &str,
        limit: Option<usize>,
        offset: Option<usize>,
    ) -> Result<Vec<MessageEnvelope>, BackendError> {
        // Caixa virtual "All": agrega as caixas reais presentes, etiqueta
        // cada envelope com a caixa de origem e ordena o conjunto por data.
        if is_virtual_all_mailbox(mailbox) {
            let mut all: Vec<MessageEnvelope> = Vec::new();
            for real_box in self.present_indexed_mailboxes() {
                let mut envs =
                    Box::pin(self.list_messages(_username, real_box, None, None)).await?;
                for env in &mut envs {
                    env.mailbox = Some(real_box.to_string());
                }
                all.append(&mut envs);
            }
            all.sort_by(|a, b| {
                b.date
                    .cmp(&a.date)
                    .then_with(|| b.uid.cmp(&a.uid))
                    .then_with(|| a.mailbox.cmp(&b.mailbox))
            });
            let off = offset.unwrap_or(0);
            return Ok(all
                .into_iter()
                .skip(off)
                .take(limit.unwrap_or(usize::MAX))
                .collect());
        }

        let dir = self.resolve_mailbox_dir(mailbox)?;
        let (prefix_to_uid, _) = self.load_uid_maps(&dir);

        struct FileEntry {
            path: std::path::PathBuf,
            filename: String,
            sub: &'static str,
            mtime: std::time::SystemTime,
        }

        let mut entries = Vec::new();

        for sub in &["new", "cur"] {
            let sub_path = dir.join(sub);
            if let Ok(dir_entries) = std::fs::read_dir(sub_path) {
                for entry in dir_entries.flatten() {
                    let path = entry.path();
                    if !path.is_file() {
                        continue;
                    }

                    let filename = entry.file_name().to_string_lossy().to_string();
                    if filename.starts_with('.') {
                        continue;
                    }

                    let mtime = entry
                        .metadata()
                        .and_then(|m| m.modified())
                        .unwrap_or(std::time::SystemTime::UNIX_EPOCH);

                    entries.push(FileEntry {
                        path,
                        filename,
                        sub,
                        mtime,
                    });
                }
            }
        }

        // Ordenar do mais novo para o mais antigo (mtime decrescente, secundário por filename)
        entries.sort_by(|a, b| {
            b.mtime
                .cmp(&a.mtime)
                .then_with(|| b.filename.cmp(&a.filename))
        });

        let offset = offset.unwrap_or(0);
        let selected_entries: Vec<FileEntry> = if let Some(limit) = limit {
            entries.into_iter().skip(offset).take(limit).collect()
        } else {
            entries.into_iter().skip(offset).collect()
        };

        let mut envelopes = Vec::with_capacity(selected_entries.len());
        let mut fallback_uid = 1000u32;

        for item in selected_entries {
            let prefix = Self::extract_prefix(&item.filename);
            let uid = prefix_to_uid.get(prefix).copied().unwrap_or_else(|| {
                fallback_uid += 1;
                fallback_uid
            });

            let (is_read, is_flagged) = Self::parse_maildir_flags(item.sub, &item.filename);

            if let Ok(bytes) = std::fs::read(&item.path)
                && let Some(parsed) = MessageParser::default().parse_headers(&bytes)
            {
                let subject = parsed.subject().unwrap_or("(Sem assunto)").to_string();
                let sender = parsed
                    .from()
                    .map(Self::format_address)
                    .unwrap_or_else(|| "Desconhecido".to_string());
                let date = parsed.date().map(|d| d.to_rfc3339()).unwrap_or_else(|| {
                    let datetime: chrono::DateTime<chrono::Utc> = item.mtime.into();
                    datetime.to_rfc3339()
                });

                let (to_list, cc_list) = Self::recipients_from_headers(&parsed);
                let to = if to_list.is_empty() {
                    None
                } else {
                    Some(to_list)
                };
                let cc = if cc_list.is_empty() {
                    None
                } else {
                    Some(cc_list)
                };
                let has_attachments = parsed
                    .content_type()
                    .map(|ct| {
                        ct.c_type.eq_ignore_ascii_case("multipart")
                            && !ct
                                .subtype()
                                .map(|s| s.eq_ignore_ascii_case("alternative"))
                                .unwrap_or(false)
                    })
                    .unwrap_or(false);

                let crypto_meta = Self::extract_crypto_meta_from_headers(&parsed);
                let (message_id, in_reply_to, references) =
                    crate::domain::threading::extract_threading_headers(&parsed);
                let thread_id = Some(crate::domain::threading::resolve_thread_id(
                    message_id.as_deref(),
                    in_reply_to.as_deref(),
                    &references,
                    &subject,
                    &sender,
                ));

                envelopes.push(MessageEnvelope {
                    uid,
                    subject,
                    sender,
                    date,
                    is_read,
                    is_flagged,
                    to,
                    cc,
                    has_attachments,
                    crypto_meta,
                    thread_id,
                    message_id,
                    in_reply_to,
                    mailbox: None,
                });
            }
        }

        Ok(envelopes)
    }

    async fn get_message(
        &self,
        _username: &str,
        mailbox: &str,
        uid: u32,
    ) -> Result<Message, BackendError> {
        if is_virtual_all_mailbox(mailbox) {
            let real_box = self.resolve_unique_box_for_uid(uid)?;
            let mut msg = Box::pin(self.get_message(_username, &real_box, uid)).await?;
            msg.envelope.mailbox = Some(real_box);
            return Ok(msg);
        }
        let dir = self.resolve_mailbox_dir(mailbox)?;
        let (file_path, _, is_read, is_flagged) =
            self.find_message_file(&dir, uid).ok_or_else(|| {
                BackendError::NotFound(format!(
                    "Mensagem UID {} não encontrada na caixa {}",
                    uid, mailbox
                ))
            })?;

        let bytes = std::fs::read(&file_path).map_err(|e| BackendError::Internal(e.to_string()))?;
        Self::parse_rfc5322_into_message(uid, is_read, is_flagged, &bytes).ok_or_else(|| {
            BackendError::Internal("Falha ao analisar mensagem RFC 5322".to_string())
        })
    }

    async fn send_message(
        &self,
        _username: &str,
        form: &ComposeForm,
    ) -> Result<ComposeResponse, BackendError> {
        use crate::domain::threading::{
            compute_thread_id_from_root, format_angle_message_id, format_reply_subject,
        };

        let sent_dir = self.base_dir.join(".Sent").join("cur");
        let _ = std::fs::create_dir_all(&sent_dir);

        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let pid = std::process::id();
        let sender_domain = form
            .from
            .split('@')
            .nth(1)
            .map(|d| d.trim_matches(&['>', ' ', '\t', '\r', '\n'][..]))
            .filter(|d| !d.is_empty())
            .unwrap_or("lauda.local");
        let msg_id = format!(
            "<{}.{}.{}@{}>",
            timestamp,
            pid,
            uuid::Uuid::new_v4(),
            sender_domain
        );

        let mut in_reply_to_hdr = String::new();
        let mut references_hdr = String::new();
        let mut subject = form.subject.clone();

        let resolved_thread_id = if let Some(ref reply_mid_raw) = form.in_reply_to_message_id {
            let reply_mid = format_angle_message_id(reply_mid_raw);
            in_reply_to_hdr = format!("In-Reply-To: {}\n", reply_mid);
            subject = format_reply_subject(&subject);

            let (mut refs, indexed_tid) = self
                .sqlite_index
                .as_ref()
                .and_then(|s| s.find_threading_by_message_id(&reply_mid).ok().flatten())
                .map(|(_, r, tid)| (r, Some(tid)))
                .unwrap_or_else(|| (Vec::new(), None));

            if !refs.iter().any(|r| r == &reply_mid) {
                refs.push(reply_mid.clone());
            }
            references_hdr = format!("References: {}\n", refs.join(" "));

            form.thread_id
                .clone()
                .or(indexed_tid)
                .unwrap_or_else(|| compute_thread_id_from_root(refs.first().unwrap_or(&reply_mid)))
        } else if let Some(ref tid) = form.thread_id {
            subject = format_reply_subject(&subject);
            tid.clone()
        } else {
            compute_thread_id_from_root(&msg_id)
        };

        let cc_header = form
            .cc
            .as_ref()
            .map(|cc| format!("Cc: {}\n", cc))
            .unwrap_or_default();

        let raw_email = if form.attachments.is_empty() {
            format!(
                "From: {}\nTo: {}\n{}Subject: {}\nDate: {}\nMessage-ID: {}\n{}{}Content-Type: text/plain; charset=utf-8\n\n{}\n",
                form.from,
                form.to,
                cc_header,
                subject,
                chrono::Utc::now().to_rfc2822(),
                msg_id,
                in_reply_to_hdr,
                references_hdr,
                form.body
            )
        } else {
            let boundary = format!("=_lauda_{}_{}", timestamp, pid);
            let mut parts = format!(
                "From: {}\nTo: {}\n{}Subject: {}\nDate: {}\nMessage-ID: {}\n{}{}MIME-Version: 1.0\nContent-Type: multipart/mixed; boundary=\"{}\"\n\n--{}\nContent-Type: text/plain; charset=utf-8\nContent-Transfer-Encoding: 8bit\n\n{}\n\n",
                form.from,
                form.to,
                cc_header,
                subject,
                chrono::Utc::now().to_rfc2822(),
                msg_id,
                in_reply_to_hdr,
                references_hdr,
                boundary,
                boundary,
                form.body
            );

            for att in &form.attachments {
                parts.push_str(&format!(
                    "--{}\nContent-Type: {}; name=\"{}\"\nContent-Disposition: attachment; filename=\"{}\"\nContent-Transfer-Encoding: base64\n\n{}\n\n",
                    boundary,
                    att.content_type,
                    att.filename,
                    att.filename,
                    att.data_base64
                ));
            }

            parts.push_str(&format!("--{}--\n", boundary));
            parts
        };

        let filename = format!("{}.M{}P{}.lauda:2,S", timestamp, timestamp % 1000, pid);
        let sent_file_path = sent_dir.join(&filename);
        std::fs::write(&sent_file_path, &raw_email).map_err(|e| {
            BackendError::Internal(format!("Erro ao gravar mensagem em .Sent: {}", e))
        })?;

        let mut recipients = extract_recipient_emails(&form.to);
        if let Some(ref cc) = form.cc {
            recipients.extend(extract_recipient_emails(cc));
        }
        if let Some(ref bcc) = form.bcc {
            recipients.extend(extract_recipient_emails(bcc));
        }

        if let Err(e) = self
            .dispatch_email(&form.from, &recipients, &raw_email)
            .await
        {
            let _ = std::fs::remove_file(&sent_file_path);
            return Err(BackendError::Internal(format!(
                "Falha ao despachar e-mail: {}",
                e
            )));
        }

        Self::invalidate_cache_static(&sent_dir);
        let sent_box_dir = self.base_dir.join(".Sent");
        Self::invalidate_cache_static(&sent_box_dir);
        let (prefix_to_uid, _) = self.load_uid_maps(&sent_box_dir);
        let sent_uid = prefix_to_uid.get(Self::extract_prefix(&filename)).copied();

        Ok(ComposeResponse {
            message_id: msg_id,
            thread_id: resolved_thread_id,
            uid: sent_uid,
        })
    }

    async fn list_threads(
        &self,
        username: &str,
        mailbox: &str,
        limit: Option<usize>,
        offset: Option<usize>,
    ) -> Result<Vec<ThreadSummary>, BackendError> {
        // Caixa virtual "All" (ticket #198): threads através das caixas.
        // O detalhe de thread já era cross-caixa; a listagem era por caixa.
        if is_virtual_all_mailbox(mailbox) {
            if let Some(ref store) = self.sqlite_index {
                let total_indexed: usize = self
                    .present_indexed_mailboxes()
                    .iter()
                    .map(|b| store.indexed_count(b))
                    .sum();
                if total_indexed > 0
                    && let Ok(threads) =
                        store.list_threads_all(limit.unwrap_or(50), offset.unwrap_or(0))
                {
                    return Ok(threads);
                }
            }

            // Fallback em disco sobre a listagem agregada (envelopes já
            // etiquetados com a caixa de origem). A chave de fallback de
            // mensagem sem thread_id inclui a caixa: uid colide entre caixas.
            let envs = self
                .list_messages(username, VIRTUAL_ALL_MAILBOX, None, None)
                .await?;
            let mut by_tid: HashMap<String, ThreadSummary> = HashMap::new();
            for env in envs {
                let tid = env.thread_id.clone().unwrap_or_else(|| {
                    format!(
                        "uid-{}-{}",
                        env.mailbox.as_deref().unwrap_or("INBOX"),
                        env.uid
                    )
                });
                let entry = by_tid.entry(tid.clone()).or_insert_with(|| ThreadSummary {
                    thread_id: tid,
                    subject: env.subject.clone(),
                    participants: Vec::new(),
                    count: 0,
                    unread_count: 0,
                    last_date: env.date.clone(),
                    last_uid: env.uid,
                });
                entry.count += 1;
                if !env.is_read {
                    entry.unread_count += 1;
                }
                if !entry.participants.contains(&env.sender) {
                    entry.participants.push(env.sender.clone());
                }
                if env.date >= entry.last_date {
                    entry.last_date = env.date.clone();
                    entry.last_uid = env.uid;
                }
            }
            let mut threads: Vec<ThreadSummary> = by_tid.into_values().collect();
            threads.sort_by(|a, b| b.last_date.cmp(&a.last_date));
            let off = offset.unwrap_or(0);
            let lim = limit.unwrap_or(usize::MAX);
            return Ok(threads.into_iter().skip(off).take(lim).collect());
        }

        if let Some(ref store) = self.sqlite_index
            && store.indexed_count(mailbox) > 0
            && let Ok(threads) =
                store.list_threads(mailbox, limit.unwrap_or(50), offset.unwrap_or(0))
        {
            return Ok(threads);
        }

        let envs = self.list_messages(username, mailbox, None, None).await?;
        let mut by_tid: HashMap<String, ThreadSummary> = HashMap::new();
        for env in envs {
            let tid = env
                .thread_id
                .clone()
                .unwrap_or_else(|| format!("uid-{}", env.uid));
            let entry = by_tid.entry(tid.clone()).or_insert_with(|| ThreadSummary {
                thread_id: tid,
                subject: env.subject.clone(),
                participants: Vec::new(),
                count: 0,
                unread_count: 0,
                last_date: env.date.clone(),
                last_uid: env.uid,
            });
            entry.count += 1;
            if !env.is_read {
                entry.unread_count += 1;
            }
            if !entry.participants.contains(&env.sender) {
                entry.participants.push(env.sender.clone());
            }
            if env.date >= entry.last_date {
                entry.last_date = env.date.clone();
                entry.last_uid = env.uid;
            }
        }
        let mut threads: Vec<ThreadSummary> = by_tid.into_values().collect();
        threads.sort_by(|a, b| b.last_date.cmp(&a.last_date));
        let off = offset.unwrap_or(0);
        let lim = limit.unwrap_or(usize::MAX);
        Ok(threads.into_iter().skip(off).take(lim).collect())
    }

    async fn get_thread(
        &self,
        username: &str,
        thread_id: &str,
    ) -> Result<ThreadDetail, BackendError> {
        let mut items: Vec<ThreadMessageItem> = Vec::new();
        let mut seen = std::collections::HashSet::new();

        // Caminho rápido O(1) via idx_indexed_docs_thread no SQLite
        if let Some(ref store) = self.sqlite_index
            && let Ok(locations) = store.get_thread_locations(thread_id)
        {
            for (box_name, uid) in locations {
                if seen.insert((box_name.clone(), uid))
                    && let Ok(msg) = self.get_message(username, &box_name, uid).await
                {
                    items.push(ThreadMessageItem {
                        mailbox: box_name,
                        message: msg,
                    });
                }
            }
        }

        // Fallback em disco quando o índice não conhece a thread (ex.: mensagem
        // só na Sent ainda não indexada). Caixas pequenas primeiro; a INBOX só é
        // varrida se não estiver indexada, para não escanear dezenas de milhares
        // de envelopes em toda thread inexistente.
        if items.is_empty() {
            let inbox_indexed = self
                .sqlite_index
                .as_ref()
                .map(|s| s.indexed_count("INBOX") > 0)
                .unwrap_or(false);
            let mut fallback_boxes: Vec<&str> = vec!["Sent", "Archive", "Trash", "Junk", "Drafts"];
            if !inbox_indexed {
                fallback_boxes.push("INBOX");
            }
            for box_name in fallback_boxes {
                if let Ok(envs) = self.list_messages(username, box_name, None, None).await {
                    for env in envs {
                        if env.thread_id.as_deref() == Some(thread_id)
                            && seen.insert((box_name.to_string(), env.uid))
                            && let Ok(msg) = self.get_message(username, box_name, env.uid).await
                        {
                            items.push(ThreadMessageItem {
                                mailbox: box_name.to_string(),
                                message: msg,
                            });
                        }
                    }
                }
            }
        }

        if items.is_empty() {
            return Err(BackendError::NotFound(format!(
                "Thread '{}' não encontrada",
                thread_id
            )));
        }

        items.sort_by(|a, b| {
            a.message
                .envelope
                .date
                .cmp(&b.message.envelope.date)
                .then_with(|| a.message.envelope.uid.cmp(&b.message.envelope.uid))
        });

        let subject = items[0].message.envelope.subject.clone();
        Ok(ThreadDetail {
            thread_id: thread_id.to_string(),
            subject,
            messages: items,
        })
    }

    async fn mark_message_read(
        &self,
        _username: &str,
        mailbox: &str,
        uid: u32,
        read: bool,
    ) -> Result<(), BackendError> {
        if is_virtual_all_mailbox(mailbox) {
            let real_box = self.resolve_unique_box_for_uid(uid)?;
            return Box::pin(self.mark_message_read(_username, &real_box, uid, read)).await;
        }
        let dir = self.resolve_mailbox_dir(mailbox)?;
        let (file_path, filename, current_read, _) =
            self.find_message_file(&dir, uid).ok_or_else(|| {
                BackendError::NotFound(format!(
                    "Mensagem UID {} não encontrada na caixa {}",
                    uid, mailbox
                ))
            })?;

        if current_read == read {
            return Ok(());
        }

        let parts: Vec<&str> = filename.split(":2,").collect();
        let base_name = parts[0];
        let current_flags = if parts.len() > 1 { parts[1] } else { "" };

        let mut flags_chars: Vec<char> = current_flags.chars().filter(|&c| c != 'S').collect();
        if read {
            flags_chars.push('S');
        }
        flags_chars.sort();
        flags_chars.dedup();
        let new_flags: String = flags_chars.into_iter().collect();

        let new_filename = format!("{}:2,{}", base_name, new_flags);
        let target_dir = dir.join("cur");
        let new_path = target_dir.join(new_filename);

        std::fs::rename(&file_path, &new_path)
            .map_err(|e| BackendError::Internal(e.to_string()))?;
        Self::invalidate_cache_static(&dir);
        if let Some(ref store) = self.sqlite_index {
            let _ = store.update_read_flag(mailbox, uid, read);
        }
        Ok(())
    }

    async fn delete_message(
        &self,
        _username: &str,
        mailbox: &str,
        uid: u32,
    ) -> Result<(), BackendError> {
        if is_virtual_all_mailbox(mailbox) {
            let real_box = self.resolve_unique_box_for_uid(uid)?;
            return Box::pin(self.delete_message(_username, &real_box, uid)).await;
        }
        let dir = self.resolve_mailbox_dir(mailbox)?;
        let (file_path, filename, _, _) = self.find_message_file(&dir, uid).ok_or_else(|| {
            BackendError::NotFound(format!(
                "Mensagem UID {} não encontrada na caixa {}",
                uid, mailbox
            ))
        })?;

        if mailbox.eq_ignore_ascii_case("Trash") {
            std::fs::remove_file(&file_path).map_err(|e| BackendError::Internal(e.to_string()))?;
        } else {
            let trash_dir = self.base_dir.join(".Trash").join("cur");
            let _ = std::fs::create_dir_all(&trash_dir);
            let target_path = trash_dir.join(&filename);
            std::fs::rename(&file_path, &target_path)
                .map_err(|e| BackendError::Internal(e.to_string()))?;
        }

        if let Some(ref store) = self.sqlite_index {
            let _ = store.remove_document(mailbox, uid);
        }

        Self::invalidate_cache_static(&dir);
        if !mailbox.eq_ignore_ascii_case("Trash") {
            Self::invalidate_cache_static(&self.base_dir.join(".Trash"));
        }

        Ok(())
    }

    async fn mark_message_flagged(
        &self,
        _username: &str,
        mailbox: &str,
        uid: u32,
        flagged: bool,
    ) -> Result<(), BackendError> {
        if is_virtual_all_mailbox(mailbox) {
            let real_box = self.resolve_unique_box_for_uid(uid)?;
            return Box::pin(self.mark_message_flagged(_username, &real_box, uid, flagged)).await;
        }
        let dir = self.resolve_mailbox_dir(mailbox)?;
        let (file_path, filename, _, current_flagged) =
            self.find_message_file(&dir, uid).ok_or_else(|| {
                BackendError::NotFound(format!(
                    "Mensagem UID {} não encontrada na caixa {}",
                    uid, mailbox
                ))
            })?;

        if current_flagged == flagged {
            return Ok(());
        }

        let parts: Vec<&str> = filename.split(":2,").collect();
        let base_name = parts[0];
        let current_flags = if parts.len() > 1 { parts[1] } else { "" };

        let mut flags_chars: Vec<char> = current_flags.chars().filter(|&c| c != 'F').collect();
        if flagged {
            flags_chars.push('F');
        }
        flags_chars.sort();
        flags_chars.dedup();
        let new_flags: String = flags_chars.into_iter().collect();

        let new_filename = format!("{}:2,{}", base_name, new_flags);
        let target_dir = dir.join("cur");
        let new_path = target_dir.join(new_filename);

        std::fs::rename(&file_path, &new_path)
            .map_err(|e| BackendError::Internal(e.to_string()))?;
        Self::invalidate_cache_static(&dir);
        Ok(())
    }

    async fn move_message(
        &self,
        _username: &str,
        src_box: &str,
        dest_box: &str,
        uid: u32,
    ) -> Result<(), BackendError> {
        if is_virtual_all_mailbox(src_box) {
            let real_box = self.resolve_unique_box_for_uid(uid)?;
            return Box::pin(self.move_message(_username, &real_box, dest_box, uid)).await;
        }
        let src_dir = self.resolve_mailbox_dir(src_box)?;
        let (file_path, filename, _, _) =
            self.find_message_file(&src_dir, uid).ok_or_else(|| {
                BackendError::NotFound(format!(
                    "Mensagem UID {} não encontrada na caixa {}",
                    uid, src_box
                ))
            })?;

        let dest_dir = self.canonical_mailbox_dir(dest_box);
        for sub in ["new", "tmp"] {
            let _ = std::fs::create_dir_all(dest_dir.join(sub));
        }
        let target_dir = dest_dir.join("cur");
        std::fs::create_dir_all(&target_dir).map_err(|e| BackendError::Internal(e.to_string()))?;
        let target_path = target_dir.join(&filename);
        std::fs::rename(&file_path, &target_path)
            .map_err(|e| BackendError::Internal(e.to_string()))?;

        Self::invalidate_cache_static(&src_dir);
        Self::invalidate_cache_static(&dest_dir);

        if let Some(ref store) = self.sqlite_index {
            let _ = store.remove_document(src_box, uid);
            if !dest_box.eq_ignore_ascii_case("Trash")
                && let Ok(bytes) = std::fs::read(&target_path)
                && let Some(parsed) = MessageParser::default().parse_headers(&bytes)
            {
                let (prefix_to_uid, _) = self.load_uid_maps(&dest_dir);
                let dest_uid = prefix_to_uid
                    .get(Self::extract_prefix(&filename))
                    .copied()
                    .unwrap_or(1);
                let subject = parsed.subject().unwrap_or("(Sem assunto)").to_string();
                let sender = parsed
                    .from()
                    .map(Self::format_address)
                    .unwrap_or_else(|| "Desconhecido".to_string());
                let date = parsed
                    .date()
                    .map(|d| d.to_rfc3339())
                    .unwrap_or_else(|| "2026-10-05T00:00:00Z".to_string());
                let (mid, irt, refs) = crate::domain::threading::extract_threading_headers(&parsed);
                let tid = crate::domain::threading::resolve_thread_id(
                    mid.as_deref(),
                    irt.as_deref(),
                    &refs,
                    &subject,
                    &sender,
                );
                let doc = lauda_index::IndexedDoc {
                    uid: dest_uid,
                    mailbox: dest_box.to_string(),
                    sender,
                    subject,
                    date,
                    is_read: true,
                    is_flagged: false,
                    has_attachments: false,
                    subject_terms: std::collections::HashSet::new(),
                    sender_terms: std::collections::HashSet::new(),
                    term_frequencies: std::collections::HashMap::new(),
                    doc_len: 0,
                    recipients_to: Self::recipients_from_headers(&parsed).0,
                    recipients_cc: Self::recipients_from_headers(&parsed).1,
                    segment_embeddings: Vec::new(),
                };
                let _ = store.save_document_full(
                    dest_box,
                    &doc,
                    0,
                    Self::has_autocrypt_header(&parsed),
                );
                let _ = store.save_thread_metadata(
                    dest_box,
                    dest_uid,
                    mid.as_deref(),
                    irt.as_deref(),
                    &refs,
                    &tid,
                );
            }
        }

        Ok(())
    }

    async fn get_attachment(
        &self,
        _username: &str,
        mailbox: &str,
        uid: u32,
        attachment_id: usize,
    ) -> Result<(String, String, Vec<u8>), BackendError> {
        let dir = self.resolve_mailbox_dir(mailbox)?;
        let (file_path, _, _, _) = self.find_message_file(&dir, uid).ok_or_else(|| {
            BackendError::NotFound(format!(
                "Mensagem UID {} não encontrada na caixa {}",
                uid, mailbox
            ))
        })?;

        let bytes = std::fs::read(&file_path).map_err(|e| BackendError::Internal(e.to_string()))?;
        let parsed = MessageParser::default().parse(&bytes).ok_or_else(|| {
            BackendError::Internal("Falha ao analisar mensagem RFC 5322".to_string())
        })?;

        let part = parsed.attachments().nth(attachment_id).ok_or_else(|| {
            BackendError::NotFound(format!(
                "Anexo {} da mensagem UID {} não encontrado",
                attachment_id, uid
            ))
        })?;

        let filename = part
            .attachment_name()
            .unwrap_or("anexo_sem_nome")
            .to_string();
        let content_type = part
            .content_type()
            .map(|ct| match ct.subtype() {
                Some(sub) => format!("{}/{}", ct.c_type, sub),
                None => ct.c_type.to_string(),
            })
            .unwrap_or_else(|| "application/octet-stream".to_string());
        let contents = part.contents().to_vec();

        Ok((filename, content_type, contents))
    }

    async fn list_contacts(
        &self,
        _username: &str,
    ) -> Result<Vec<lauda_types::ContactInfo>, BackendError> {
        let mut map = ContactAggregate::new();

        if let Some(ref store) = self.sqlite_index {
            // Remetentes agregados do índice SQLite (GROUP BY sender), sem
            // varrer o Maildir: a INBOX tem dezenas de milhares de arquivos
            // e a varredura estourava o timeout do GET /contacts (#179).
            // Sent/Drafts ficam fora da agregação porque o contato nelas é
            // o destinatário, que o índice não guarda; são caixas pequenas
            // e continuam varridas em disco abaixo.
            // has_autocrypt vem da coluna do índice (MAX por remetente),
            // populada na indexação e pelo backfill único dos documentos
            // antigos; a varredura de Sent/Drafts abaixo faz OR por cima.
            if let Ok(senders) = store.aggregate_senders(&["Sent", "Drafts"]) {
                for (sender, count, has_autocrypt) in senders {
                    let (name, email) = Self::parse_name_email(&sender);
                    if !email.is_empty() && email != "Desconhecido" {
                        let entry = map.entry(email).or_insert((name, 0, false, None));
                        entry.1 += count;
                        entry.2 |= has_autocrypt;
                    }
                }
            }
            for box_name in ["Sent", "Drafts"] {
                self.scan_contacts_box(box_name, &mut map);
            }
        } else {
            // Fallback conservador sem índice: varredura antiga de todas as
            // caixas, comportamento anterior ao #179.
            let boxes = self.list_mailboxes(_username).await.unwrap_or_default();
            let box_names: Vec<String> = if boxes.is_empty() {
                vec![
                    "INBOX".to_string(),
                    "Sent".to_string(),
                    "Archive".to_string(),
                ]
            } else {
                boxes.into_iter().map(|b| b.name).collect()
            };
            for box_name in &box_names {
                self.scan_contacts_box(box_name, &mut map);
            }
        }

        let mut contacts: Vec<lauda_types::ContactInfo> = map
            .into_iter()
            .map(
                |(email, (name, count, has_autocrypt, fingerprint))| lauda_types::ContactInfo {
                    email,
                    name,
                    message_count: count,
                    has_autocrypt,
                    autocrypt_fingerprint: fingerprint,
                    birthday: None,
                },
            )
            .collect();

        contacts.sort_by_key(|c| std::cmp::Reverse(c.message_count));
        Ok(contacts)
    }

    async fn search_messages(
        &self,
        username: &str,
        mailbox: &str,
        query: &str,
    ) -> Result<SearchResult, BackendError> {
        // Filtro in:<caixa> (ticket #196): resolvido aqui, antes de delegar,
        // porque ele escolhe as caixas onde a busca roda — e o valor do
        // filtro é removido da consulta para não virar termo livre.
        let (in_targets, effective_query) = Self::extract_in_filter(query);

        // Caixa virtual "All": busca global sobre todas as caixas presentes.
        // Executa a busca por caixa (o índice é unificado, mas o ranking é
        // calculado por caixa), etiqueta a origem e funde por data.
        if is_virtual_all_mailbox(mailbox) || !in_targets.is_empty() {
            let present = self.present_indexed_mailboxes();
            let boxes: Vec<&str> = if in_targets.is_empty() {
                present.clone()
            } else {
                // in: manda na seleção: cada alvo nomeia uma caixa real
                // (ou "all" = todas). Alvo desconhecido/ausente não entra —
                // se nenhum entrar, o resultado é vazio, sem cair em outra.
                let mut selected: Vec<&str> = Vec::new();
                for target in &in_targets {
                    if is_virtual_all_mailbox(target) {
                        for b in &present {
                            if !selected.contains(b) {
                                selected.push(b);
                            }
                        }
                    } else if let Some(b) = present.iter().find(|b| b.eq_ignore_ascii_case(target))
                        && !selected.contains(b)
                    {
                        selected.push(b);
                    }
                }
                selected
            };

            let mut messages: Vec<MessageEnvelope> = Vec::new();
            let mut indexed_total: u64 = 0;
            let mut grand_total: u64 = 0;
            for real_box in boxes {
                let res = self
                    .search_messages_single_box(username, real_box, &effective_query)
                    .await?;
                indexed_total += res.sync_status.indexed_count;
                grand_total += res.sync_status.total_count;
                messages.extend(res.messages);
            }
            messages.sort_by(|a, b| b.date.cmp(&a.date).then_with(|| b.uid.cmp(&a.uid)));
            messages.truncate(50);
            return Ok(SearchResult {
                messages,
                sync_status: MailboxSyncStatus::new(indexed_total, grand_total),
            });
        }

        self.search_messages_single_box(username, mailbox, &effective_query)
            .await
    }

    async fn get_index_slice(
        &self,
        username: &str,
        mailbox: &str,
        days: u32,
    ) -> Result<Vec<lauda_index::IndexedDoc>, BackendError> {
        let _ = username;
        if let Some(ref store) = self.sqlite_index {
            store.get_recent_slice(mailbox, days).map_err(|e| {
                BackendError::Internal(format!("Erro ao obter fatia de índice: {}", e))
            })
        } else {
            Ok(Vec::new())
        }
    }

    async fn get_sieve_script(&self, username: &str) -> Result<String, BackendError> {
        let _ = username;
        // Caminho do script de usuário no home do Maildir ou na raiz do Maildir
        let candidates = [
            self.base_dir
                .join("home")
                .join("sieve")
                .join("active.sieve"),
            self.base_dir.join("home").join(".dovecot.sieve"),
            self.base_dir.join(".dovecot.sieve"),
            self.base_dir.join("active.sieve"),
        ];

        for path in &candidates {
            if path.exists()
                && let Ok(content) = std::fs::read_to_string(path)
            {
                return Ok(content);
            }
        }

        Ok(String::new())
    }

    async fn put_sieve_script(&self, username: &str, script: &str) -> Result<(), BackendError> {
        let _ = username;
        let sieve_dir = self.base_dir.join("home").join("sieve");
        let _ = std::fs::create_dir_all(&sieve_dir);

        let script_path = sieve_dir.join("active.sieve");
        std::fs::write(&script_path, script)
            .map_err(|e| BackendError::Internal(format!("Falha ao salvar script Sieve: {}", e)))?;

        // Link simbólico ou cópia para ~/.dovecot.sieve
        let active_link = self.base_dir.join("home").join(".dovecot.sieve");
        let _ = std::fs::write(&active_link, script);

        Ok(())
    }

    async fn create_draft(
        &self,
        _username: &str,
        form: &ComposeForm,
    ) -> Result<Draft, BackendError> {
        let draft_id = uuid::Uuid::new_v4().to_string();
        let now = chrono::Utc::now().to_rfc3339();
        let draft = Draft {
            draft_id,
            thread_id: form.thread_id.clone(),
            in_reply_to_message_id: form.in_reply_to_message_id.clone(),
            from: form.from.clone(),
            to: form.to.clone(),
            cc: form.cc.clone(),
            bcc: form.bcc.clone(),
            subject: form.subject.clone(),
            body: form.body.clone(),
            attachments: form.attachments.clone(),
            created_at: now.clone(),
            updated_at: now,
        };
        self.write_draft_file(&draft)?;
        Ok(draft)
    }

    async fn list_drafts(&self, _username: &str) -> Result<Vec<Draft>, BackendError> {
        let drafts_dir = self.base_dir.join(".Drafts");
        let mut drafts = Vec::new();
        for sub in ["cur", "new"] {
            let sub_dir = drafts_dir.join(sub);
            let Ok(entries) = std::fs::read_dir(sub_dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let fname = entry.file_name().to_string_lossy().to_string();
                if fname.starts_with('.') {
                    continue;
                }
                if let Some(d) = Self::parse_draft_file(&entry.path()) {
                    drafts.push(d);
                }
            }
        }
        drafts.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        Ok(drafts)
    }

    async fn get_draft(&self, _username: &str, draft_id: &str) -> Result<Draft, BackendError> {
        let (_, draft) = self.find_draft_file(draft_id).ok_or_else(|| {
            BackendError::NotFound(format!("Rascunho '{}' não encontrado", draft_id))
        })?;
        Ok(draft)
    }

    async fn update_draft(
        &self,
        _username: &str,
        draft_id: &str,
        form: &ComposeForm,
    ) -> Result<Draft, BackendError> {
        let (old_path, existing) = self.find_draft_file(draft_id).ok_or_else(|| {
            BackendError::NotFound(format!("Rascunho '{}' não encontrado", draft_id))
        })?;

        let now = chrono::Utc::now().to_rfc3339();
        let updated = Draft {
            draft_id: draft_id.to_string(),
            thread_id: form.thread_id.clone(),
            in_reply_to_message_id: form.in_reply_to_message_id.clone(),
            from: form.from.clone(),
            to: form.to.clone(),
            cc: form.cc.clone(),
            bcc: form.bcc.clone(),
            subject: form.subject.clone(),
            body: form.body.clone(),
            attachments: form.attachments.clone(),
            created_at: existing.created_at,
            updated_at: now,
        };

        // Substituição atômica em Maildir: grava o novo arquivo e remove o antigo
        self.write_draft_file(&updated)?;
        let _ = std::fs::remove_file(old_path);
        Self::invalidate_cache_static(&self.base_dir.join(".Drafts"));
        Ok(updated)
    }

    async fn delete_draft(&self, _username: &str, draft_id: &str) -> Result<(), BackendError> {
        let (old_path, _) = self.find_draft_file(draft_id).ok_or_else(|| {
            BackendError::NotFound(format!("Rascunho '{}' não encontrado", draft_id))
        })?;
        std::fs::remove_file(old_path).map_err(|e| BackendError::Internal(e.to_string()))?;
        Self::invalidate_cache_static(&self.base_dir.join(".Drafts"));
        Ok(())
    }

    async fn send_draft(
        &self,
        username: &str,
        draft_id: &str,
    ) -> Result<ComposeResponse, BackendError> {
        if self.sent_drafts.read().unwrap().contains(draft_id) {
            return Err(BackendError::Conflict(format!(
                "Rascunho '{}' já foi enviado",
                draft_id
            )));
        }

        let (draft_path, draft) = self.find_draft_file(draft_id).ok_or_else(|| {
            BackendError::NotFound(format!("Rascunho '{}' não encontrado", draft_id))
        })?;

        if draft.to.trim().is_empty() {
            return Err(BackendError::Unprocessable(
                "Rascunho sem destinatário não pode ser enviado".to_string(),
            ));
        }

        let form = ComposeForm {
            from: draft.from,
            to: draft.to,
            cc: draft.cc,
            bcc: draft.bcc,
            subject: draft.subject,
            body: draft.body,
            attachments: draft.attachments,
            thread_id: draft.thread_id,
            in_reply_to_message_id: draft.in_reply_to_message_id,
        };

        let sent = self.send_message(username, &form).await?;
        let _ = std::fs::remove_file(draft_path);
        Self::invalidate_cache_static(&self.base_dir.join(".Drafts"));
        self.sent_drafts
            .write()
            .unwrap()
            .insert(draft_id.to_string());
        Ok(sent)
    }
}

impl MaildirBackend {
    fn write_draft_file(&self, draft: &Draft) -> Result<(), BackendError> {
        let cur_dir = self.base_dir.join(".Drafts").join("cur");
        std::fs::create_dir_all(&cur_dir).map_err(|e| BackendError::Internal(e.to_string()))?;

        let mut headers = format!(
            "X-Lauda-Draft-Id: {}\nX-Lauda-Draft-Created-At: {}\nX-Lauda-Draft-Updated-At: {}\n",
            draft.draft_id, draft.created_at, draft.updated_at
        );
        if let Some(ref tid) = draft.thread_id {
            headers.push_str(&format!("X-Lauda-Thread-Id: {}\n", tid));
        }
        if let Some(ref irt) = draft.in_reply_to_message_id {
            headers.push_str(&format!("In-Reply-To: {}\n", irt));
        }
        headers.push_str(&format!("From: {}\nTo: {}\n", draft.from, draft.to));
        if let Some(ref cc) = draft.cc {
            headers.push_str(&format!("Cc: {}\n", cc));
        }
        if let Some(ref bcc) = draft.bcc {
            headers.push_str(&format!("Bcc: {}\n", bcc));
        }
        headers.push_str(&format!(
            "Subject: {}\nDate: {}\nContent-Type: text/plain; charset=utf-8\n\n{}\n",
            draft.subject,
            chrono::Utc::now().to_rfc2822(),
            draft.body
        ));

        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let filename = format!("{}.{}.lauda:2,DS", ts, uuid::Uuid::new_v4());
        std::fs::write(cur_dir.join(filename), headers)
            .map_err(|e| BackendError::Internal(e.to_string()))?;
        Self::invalidate_cache_static(&self.base_dir.join(".Drafts"));
        Ok(())
    }

    fn parse_draft_file(path: &Path) -> Option<Draft> {
        let raw = std::fs::read_to_string(path).ok()?;
        let (head, body) = raw
            .split_once("\n\n")
            .or_else(|| raw.split_once("\r\n\r\n"))?;

        let mut draft = Draft {
            body: body.trim_end_matches('\n').to_string(),
            ..Default::default()
        };

        for line in head.lines() {
            if let Some((k, v)) = line.split_once(':') {
                let val = v.trim().to_string();
                match k.trim().to_ascii_lowercase().as_str() {
                    "x-lauda-draft-id" => draft.draft_id = val,
                    "x-lauda-draft-created-at" => draft.created_at = val,
                    "x-lauda-draft-updated-at" => draft.updated_at = val,
                    "x-lauda-thread-id" => draft.thread_id = (!val.is_empty()).then_some(val),
                    "in-reply-to" => {
                        draft.in_reply_to_message_id = (!val.is_empty()).then_some(val)
                    }
                    "from" => draft.from = val,
                    "to" => draft.to = val,
                    "cc" => draft.cc = (!val.is_empty()).then_some(val),
                    "bcc" => draft.bcc = (!val.is_empty()).then_some(val),
                    "subject" => draft.subject = val,
                    _ => {}
                }
            }
        }

        if draft.draft_id.is_empty() {
            return None;
        }
        Some(draft)
    }

    fn find_draft_file(&self, draft_id: &str) -> Option<(PathBuf, Draft)> {
        let drafts_dir = self.base_dir.join(".Drafts");
        for sub in ["cur", "new"] {
            let Ok(entries) = std::fs::read_dir(drafts_dir.join(sub)) else {
                continue;
            };
            for entry in entries.flatten() {
                let fname = entry.file_name().to_string_lossy().to_string();
                if fname.starts_with('.') {
                    continue;
                }
                let path = entry.path();
                if let Some(d) = Self::parse_draft_file(&path)
                    && d.draft_id == draft_id
                {
                    return Some((path, d));
                }
            }
        }
        None
    }
}
