use std::sync::Arc;

use lauda_server::adapters::http::app_router_with_events_and_tokens;
use lauda_server::adapters::{InMemoryMailBackend, SqliteServiceTokenStore};
use lauda_types::ServiceTokenScope;

fn resolve_tokens_store(maildir_path: Option<&std::path::PathBuf>) -> Arc<SqliteServiceTokenStore> {
    let store = if let Ok(custom_path) = std::env::var("LAUDA_TOKENS_DB_PATH") {
        SqliteServiceTokenStore::open(custom_path)
    } else if let Some(dir) = maildir_path {
        SqliteServiceTokenStore::open(dir.join(".lauda_tokens.db"))
    } else {
        SqliteServiceTokenStore::in_memory()
    }
    .expect("Falha ao inicializar SqliteServiceTokenStore");
    Arc::new(store)
}

fn try_handle_cli_command(
    maildir_path: Option<&std::path::PathBuf>,
) -> Result<bool, Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(|s| s.as_str()) != Some("create-service-token") {
        return Ok(false);
    }

    let mut name: Option<String> = None;
    let mut scope = ServiceTokenScope::Read;
    let mut expires_days: Option<u64> = None;
    let mut username = "lumen".to_string();

    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--name" => {
                i += 1;
                name = args.get(i).cloned();
            }
            "--scope" => {
                i += 1;
                let raw = args.get(i).ok_or("Valor ausente após --scope")?;
                scope = raw.parse().map_err(|e: String| e)?;
            }
            "--expires-days" => {
                i += 1;
                let raw = args.get(i).ok_or("Valor ausente após --expires-days")?;
                expires_days = Some(raw.parse()?);
            }
            "--username" => {
                i += 1;
                username = args
                    .get(i)
                    .cloned()
                    .ok_or("Valor ausente após --username")?;
            }
            other => return Err(format!("Argumento desconhecido: {}", other).into()),
        }
        i += 1;
    }

    let name = name.ok_or("--name é obrigatório para create-service-token")?;
    let store = resolve_tokens_store(maildir_path);
    let created = store.create_token(&username, &name, scope, expires_days)?;
    println!("{}", serde_json::to_string_pretty(&created)?);
    Ok(true)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt::init();

    let jwt_secret = std::env::var("LAUDA_JWT_SECRET")
        .unwrap_or_else(|_| "lauda_default_development_secret_change_in_prod".to_string());
    let listen_addr =
        std::env::var("LAUDA_LISTEN_ADDR").unwrap_or_else(|_| "127.0.0.1:8432".to_string());

    let maildir_env = std::env::var("LAUDA_MAILDIR_PATH").ok();
    let default_maildir =
        std::path::PathBuf::from("/home/lumen/stacks/mail/data/dms/mail-data/lumen.pink/hi");
    let maildir_path = maildir_env.map(std::path::PathBuf::from).or_else(|| {
        if default_maildir.exists() {
            Some(default_maildir)
        } else {
            None
        }
    });

    if try_handle_cli_command(maildir_path.as_ref())? {
        return Ok(());
    }

    let tokens_store = resolve_tokens_store(maildir_path.as_ref());
    let (events_tx, _) = tokio::sync::broadcast::channel(128);

    let backend: Arc<dyn lauda_server::domain::ports::MailBackend> = if let Some(path) =
        maildir_path
    {
        tracing::info!("lauda-server: inicializando MaildirBackend em {:?}", path);
        let m = Arc::new(lauda_server::adapters::MaildirBackend::new(path));
        m.add_user("lumen", "senha123");
        m.add_user("hi@lumen.pink", "senha123");
        let index_interval: u64 = std::env::var("LAUDA_INDEX_INTERVAL_SECS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(300);
        tracing::info!(
            "lauda-server: rotina de anti-entropia configurada para intervalo de {}s",
            index_interval
        );
        m.clone().start_continuous_indexer(index_interval);
        m.clone().start_maildir_watcher(events_tx.clone());
        m
    } else {
        tracing::info!("lauda-server: inicializando InMemoryMailBackend de demonstração");
        let m = Arc::new(InMemoryMailBackend::new());
        m.add_user("lumen", "senha123");
        m.add_mailbox(
            "lumen",
            lauda_types::MailboxInfo {
                name: "INBOX".to_string(),
                total_messages: 2,
                unread_messages: 1,
            },
        );
        m.add_message(
            "lumen",
            "INBOX",
            lauda_types::Message {
                envelope: lauda_types::MessageEnvelope {
                    uid: 101,
                    subject: "Bem-vindo ao Lauda Smolclient".to_string(),
                    sender: "postmaster@2lp.in".to_string(),
                    date: "2026-10-04T12:00:00Z".to_string(),
                    cc: None,
                    has_attachments: false,
                    is_read: false,
                    is_flagged: false,
                    crypto_meta: None,
                    ..Default::default()
                },
                attachments: Vec::new(),
                txt_auto: Some("# Bem-vindo ao Lauda Smolclient\n\nEste é o cliente de e-mail minimalista em texto puro com suporte a Dioxus 0.7 e Rust 2024.\n\n- Visualização limpa\n- Sem JavaScript em execução\n- Alta eficiência energética".to_string()),
                txt_original: Some("Bem-vindo ao Lauda Smolclient\n\nEste é o cliente de e-mail minimalista em texto puro com suporte a Dioxus 0.7 e Rust 2024.".to_string()),
                html_sanitized: Some("<div style='font-family:sans-serif;'><h3>Bem-vindo ao Lauda</h3><p>Cliente de e-mail seguro.</p></div>".to_string()),
            },
        );
        m.add_message(
            "lumen",
            "INBOX",
            lauda_types::Message {
                envelope: lauda_types::MessageEnvelope {
                    uid: 102,
                    subject: "Atualização de Segurança e Criptografia".to_string(),
                    sender: "security@2lp.in".to_string(),
                    date: "2026-10-04T13:30:00Z".to_string(),
                    cc: None,
                    has_attachments: false,
                    is_read: true,
                    is_flagged: false,
                    crypto_meta: None,
                    ..Default::default()
                },
                attachments: Vec::new(),
                txt_auto: Some("## Relatório de Segurança\n\nChaves Autocrypt verificadas com sucesso para lumen@2lp.in.".to_string()),
                txt_original: Some("Relatório de Segurança\n\nChaves Autocrypt verificadas com sucesso para lumen@2lp.in.".to_string()),
                html_sanitized: Some("<p>Chaves Autocrypt verificadas.</p>".to_string()),
            },
        );
        m
    };
    let app = app_router_with_events_and_tokens(backend, jwt_secret, events_tx, tokens_store);

    let listener = tokio::net::TcpListener::bind(&listen_addr).await?;
    tracing::info!("lauda-server escutando em {}", listen_addr);

    axum::serve(listener, app).await?;

    Ok(())
}
