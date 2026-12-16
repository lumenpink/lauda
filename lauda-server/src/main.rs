use std::sync::Arc;

use lauda_server::adapters::http::app_router_with_events_tokens_and_stores;
use lauda_server::adapters::{InMemoryMailBackend, SqliteServiceTokenStore};
use lauda_types::ServiceTokenScope;

/// Caminho da base de tokens em arquivo, ou `None` quando o store é em memória.
fn tokens_store_path(maildir_path: Option<&std::path::PathBuf>) -> Option<std::path::PathBuf> {
    if let Ok(custom_path) = std::env::var("LAUDA_TOKENS_DB_PATH") {
        return Some(std::path::PathBuf::from(custom_path));
    }
    maildir_path.map(|dir| dir.join(".lauda_tokens.db"))
}

fn resolve_tokens_store(maildir_path: Option<&std::path::PathBuf>) -> Arc<SqliteServiceTokenStore> {
    let store = match tokens_store_path(maildir_path) {
        Some(path) => SqliteServiceTokenStore::open(path),
        None => SqliteServiceTokenStore::in_memory(),
    }
    .expect("Falha ao inicializar SqliteServiceTokenStore");
    Arc::new(store)
}

/// Registra em log qual base de tokens o servidor abriu e quantos tokens
/// ativos ela contém (ticket #190). Sem isto, um 401 por "base errada/vazia"
/// ou por erro de leitura é indistinguível de "token inexistente" — e o
/// fallback em memória vira uma armadilha silenciosa. Nenhum valor ou hash de
/// token é registrado, só o caminho da base e a contagem.
fn log_tokens_store_status(
    store: &SqliteServiceTokenStore,
    maildir_path: Option<&std::path::PathBuf>,
) {
    match (tokens_store_path(maildir_path), store.count_active_tokens()) {
        (Some(path), Ok(active)) => {
            tracing::info!(
                "lauda-server: base de tokens de serviço aberta em {} ({} token(s) ativo(s))",
                path.display(),
                active
            );
        }
        (None, Ok(active)) => {
            tracing::warn!(
                "lauda-server: ATENÇÃO: base de tokens de serviço EM MEMÓRIA ({} token(s) ativo(s)); nenhum token persiste entre reinícios",
                active
            );
        }
        (_, Err(e)) => {
            tracing::error!(
                "lauda-server: não foi possível contar os tokens de serviço ativos da base aberta: {}",
                e
            );
        }
    }
}

/// Registra em log quais bases de CardDAV/CalDAV o servidor abriu e quantos
/// registros cada uma contém (ticket #215, no padrão do #190). Sem isto, um
/// DAV "ligado" apontando pra base errada/vazia é indistinguível de um DAV
/// funcionando — e o `None` silencioso que reprovou o #204 volta sem deixar
/// rastro. Nenhum valor de contato ou evento é registrado, só caminho e
/// contagem.
fn log_dav_stores_status(stores: &lauda_server::dav_stores::DavStores) {
    match (&stores.contacts_path, stores.contacts.count_contacts()) {
        (Some(path), Ok(count)) => {
            tracing::info!(
                "lauda-server: base de contatos (CardDAV) aberta em {} ({} contato(s))",
                path.display(),
                count
            );
        }
        (None, Ok(count)) => {
            tracing::warn!(
                "lauda-server: ATENÇÃO: base de contatos (CardDAV) EM MEMÓRIA ({} contato(s)); nada persiste entre reinícios",
                count
            );
        }
        (_, Err(e)) => {
            tracing::error!(
                "lauda-server: não foi possível contar os contatos da base aberta: {}",
                e
            );
        }
    }
    match (&stores.calendar_path, stores.calendar.count_events()) {
        (Some(path), Ok(count)) => {
            tracing::info!(
                "lauda-server: base de agenda (CalDAV) aberta em {} ({} evento(s))",
                path.display(),
                count
            );
        }
        (None, Ok(count)) => {
            tracing::warn!(
                "lauda-server: ATENÇÃO: base de agenda (CalDAV) EM MEMÓRIA ({} evento(s)); nada persiste entre reinícios",
                count
            );
        }
        (_, Err(e)) => {
            tracing::error!(
                "lauda-server: não foi possível contar os eventos da base aberta: {}",
                e
            );
        }
    }
}

fn next_flag_value(args: &[String], idx: &mut usize, flag: &str) -> Result<String, String> {
    *idx += 1;
    args.get(*idx)
        .cloned()
        .ok_or_else(|| format!("Valor ausente após {}", flag))
}

fn run_cli_with_store(
    args: &[String],
    store: &SqliteServiceTokenStore,
) -> Result<Option<String>, Box<dyn std::error::Error>> {
    let Some(cmd) = args.get(1).map(|s| s.as_str()) else {
        return Ok(None);
    };

    if !matches!(
        cmd,
        "create-service-token" | "list-service-tokens" | "revoke-service-token"
    ) {
        return Ok(None);
    }

    let mut name: Option<String> = None;
    let mut id: Option<String> = None;
    let mut scope = ServiceTokenScope::Read;
    let mut expires_days: Option<u64> = None;
    let mut username = "lumen".to_string();

    let mut i = 2;
    while i < args.len() {
        match (cmd, args[i].as_str()) {
            ("create-service-token", "--name") => {
                name = Some(next_flag_value(args, &mut i, "--name")?);
            }
            ("create-service-token", "--scope") => {
                let raw = next_flag_value(args, &mut i, "--scope")?;
                scope = raw.parse()?;
            }
            ("create-service-token", "--expires-days") => {
                let raw = next_flag_value(args, &mut i, "--expires-days")?;
                expires_days = Some(raw.parse()?);
            }
            ("revoke-service-token", "--id") => {
                id = Some(next_flag_value(args, &mut i, "--id")?);
            }
            (_, "--username") => {
                username = next_flag_value(args, &mut i, "--username")?;
            }
            (_, other) => return Err(format!("Argumento desconhecido: {}", other).into()),
        }
        i += 1;
    }

    let output = match cmd {
        "create-service-token" => {
            let name = name.ok_or("--name é obrigatório para create-service-token")?;
            let created = store.create_token(&username, &name, scope, expires_days)?;
            serde_json::to_string_pretty(&created)?
        }
        "list-service-tokens" => {
            let tokens = store.list_tokens(&username)?;
            serde_json::to_string_pretty(&tokens)?
        }
        "revoke-service-token" => {
            let token_id = id.ok_or("--id é obrigatório para revoke-service-token")?;
            let revoked = store.revoke_token(&username, &token_id)?;
            if !revoked {
                return Err(format!(
                    "Token de serviço '{}' não encontrado para '{}'",
                    token_id, username
                )
                .into());
            }
            serde_json::to_string_pretty(&serde_json::json!({
                "revoked": true,
                "id": token_id,
                "username": username,
            }))?
        }
        _ => unreachable!(),
    };

    Ok(Some(output))
}

fn try_handle_cli_command(
    maildir_path: Option<&std::path::PathBuf>,
) -> Result<bool, Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    if !matches!(
        args.get(1).map(|s| s.as_str()),
        Some("create-service-token" | "list-service-tokens" | "revoke-service-token")
    ) {
        return Ok(false);
    }

    let store = resolve_tokens_store(maildir_path);
    match run_cli_with_store(&args, &store)? {
        Some(output) => {
            println!("{}", output);
            Ok(true)
        }
        None => Ok(false),
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt::init();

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

    // Falha fechada (ticket #186): sem LAUDA_JWT_SECRET válido o servidor
    // recusa subir, em vez de assinar tokens com um literal conhecido.
    // Os comandos de CLI acima não usam JWT e não exigem o segredo.
    let jwt_secret = match lauda_server::config::jwt_secret_from_env() {
        Ok(secret) => secret,
        Err(err) => {
            eprintln!("lauda-server: {err}");
            std::process::exit(1);
        }
    };

    let tokens_store = resolve_tokens_store(maildir_path.as_ref());
    log_tokens_store_status(&tokens_store, maildir_path.as_ref());

    // Stores de CardDAV/CalDAV abertas de verdade no boot (ticket #215):
    // sem isto o AppState nasce com as duas em `None` e o plano de dados
    // DAV fica desligado (contato 501, agenda 503 — validação do #204).
    // Falha ao abrir é falha de boot, nunca degradação silenciosa.
    let dav_stores = match lauda_server::dav_stores::resolve_dav_stores(maildir_path.as_deref()) {
        Ok(stores) => stores,
        Err(err) => {
            eprintln!("lauda-server: {err}");
            std::process::exit(1);
        }
    };
    log_dav_stores_status(&dav_stores);

    // Usuários de autenticação por senha (login HTTP e Basic do CardDAV/
    // CalDAV) vêm de LAUDA_BASIC_USERS, nunca de literal no código (ticket
    // #213): sem a variável, a lista é vazia e nenhum usuário por senha é
    // aceito — falha fechada; JWT e tokens de serviço não mudam. O log
    // registra só a contagem, nunca usuários ou senhas.
    let basic_users = lauda_server::config::basic_users_from_env();
    if basic_users.is_empty() {
        tracing::warn!(
            "lauda-server: LAUDA_BASIC_USERS não definida: nenhum usuário de senha \
             aceito (login e Basic do DAV fechados — falha fechada)"
        );
    } else {
        tracing::info!(
            "lauda-server: {} usuário(s) de senha configurado(s) via LAUDA_BASIC_USERS",
            basic_users.len()
        );
    }

    let (events_tx, _) = tokio::sync::broadcast::channel(128);

    let backend: Arc<dyn lauda_server::domain::ports::MailBackend> = if let Some(path) =
        maildir_path
    {
        tracing::info!("lauda-server: inicializando MaildirBackend em {:?}", path);
        let m = Arc::new(lauda_server::adapters::MaildirBackend::new(path));
        for (user, password) in &basic_users {
            m.add_user(user.clone(), password.clone());
        }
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
        for (user, password) in &basic_users {
            m.add_user(user.clone(), password.clone());
        }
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
    let app = app_router_with_events_tokens_and_stores(
        backend,
        jwt_secret,
        events_tx,
        tokens_store,
        dav_stores.contacts.clone(),
        dav_stores.calendar.clone(),
    );

    let listener = tokio::net::TcpListener::bind(&listen_addr).await?;
    tracing::info!("lauda-server escutando em {}", listen_addr);

    axum::serve(listener, app).await?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_list_and_revoke_service_tokens_lifecycle() {
        let store = SqliteServiceTokenStore::in_memory().unwrap();

        let no_cmd = run_cli_with_store(&["lauda-server".to_string()], &store).unwrap();
        assert!(no_cmd.is_none());

        let created_out = run_cli_with_store(
            &[
                "lauda-server".to_string(),
                "create-service-token".to_string(),
                "--name".to_string(),
                "blau-teste".to_string(),
                "--scope".to_string(),
                "read".to_string(),
                "--username".to_string(),
                "hi@lumen.pink".to_string(),
            ],
            &store,
        )
        .unwrap()
        .expect("create-service-token deve retornar saída");
        let created_val: serde_json::Value = serde_json::from_str(&created_out).unwrap();
        let token_id = created_val["id"].as_str().unwrap().to_string();

        let listed_out = run_cli_with_store(
            &[
                "lauda-server".to_string(),
                "list-service-tokens".to_string(),
                "--username".to_string(),
                "hi@lumen.pink".to_string(),
            ],
            &store,
        )
        .unwrap()
        .expect("list-service-tokens deve retornar saída");
        let listed_val: Vec<serde_json::Value> = serde_json::from_str(&listed_out).unwrap();
        assert_eq!(listed_val.len(), 1);
        assert_eq!(listed_val[0]["id"], token_id);
        assert!(listed_val[0].get("token").is_none());

        let revoked_out = run_cli_with_store(
            &[
                "lauda-server".to_string(),
                "revoke-service-token".to_string(),
                "--id".to_string(),
                token_id.clone(),
                "--username".to_string(),
                "hi@lumen.pink".to_string(),
            ],
            &store,
        )
        .unwrap()
        .expect("revoke-service-token deve retornar saída");
        let revoked_val: serde_json::Value = serde_json::from_str(&revoked_out).unwrap();
        assert_eq!(revoked_val["revoked"], true);
        assert_eq!(revoked_val["id"], token_id);

        let listed_after = run_cli_with_store(
            &[
                "lauda-server".to_string(),
                "list-service-tokens".to_string(),
                "--username".to_string(),
                "hi@lumen.pink".to_string(),
            ],
            &store,
        )
        .unwrap()
        .unwrap();
        let listed_after_val: Vec<serde_json::Value> = serde_json::from_str(&listed_after).unwrap();
        assert!(listed_after_val.is_empty());

        let second_revoke = run_cli_with_store(
            &[
                "lauda-server".to_string(),
                "revoke-service-token".to_string(),
                "--id".to_string(),
                token_id,
                "--username".to_string(),
                "hi@lumen.pink".to_string(),
            ],
            &store,
        );
        assert!(second_revoke.is_err());

        let missing_id = run_cli_with_store(
            &[
                "lauda-server".to_string(),
                "revoke-service-token".to_string(),
                "--username".to_string(),
                "hi@lumen.pink".to_string(),
            ],
            &store,
        );
        assert!(missing_id.is_err());
    }
}
