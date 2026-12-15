use lauda_server::adapters::maildir::{
    MaildirBackend, dispatch_smtp_raw, extract_clean_email, extract_recipient_emails,
    normalize_smtp_data,
};
use lauda_server::domain::ports::MailBackend;
use lauda_types::ComposeForm;
use tempfile::tempdir;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

async fn run_mock_smtp_server(listener: TcpListener, fail_on_rcpt: bool) {
    if let Ok((mut socket, _)) = listener.accept().await {
        tokio::spawn(async move {
            let (reader, mut writer) = socket.split();
            let mut reader = BufReader::new(reader);
            let mut line = String::new();

            // 1. Banner
            writer
                .write_all(b"220 mock.smtp.local ESMTP Mock\r\n")
                .await
                .unwrap();

            // 2. Dialog Loop
            while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                let trimmed = line.trim();
                if trimmed.starts_with("EHLO") || trimmed.starts_with("HELO") {
                    writer
                        .write_all(b"250-mock.smtp.local\r\n250 OK\r\n")
                        .await
                        .unwrap();
                } else if trimmed.starts_with("MAIL FROM:") {
                    writer.write_all(b"250 2.1.0 Sender OK\r\n").await.unwrap();
                } else if trimmed.starts_with("RCPT TO:") {
                    if fail_on_rcpt {
                        writer
                            .write_all(b"550 5.1.1 Recipient rejected\r\n")
                            .await
                            .unwrap();
                    } else {
                        writer
                            .write_all(b"250 2.1.5 Recipient OK\r\n")
                            .await
                            .unwrap();
                    }
                } else if trimmed == "DATA" {
                    writer
                        .write_all(b"354 Start mail input; end with <CRLF>.<CRLF>\r\n")
                        .await
                        .unwrap();
                    // Read until single dot
                    let mut data_line = String::new();
                    while reader.read_line(&mut data_line).await.unwrap_or(0) > 0 {
                        if data_line.trim() == "." {
                            break;
                        }
                        data_line.clear();
                    }
                    writer
                        .write_all(b"250 2.0.0 OK: message queued\r\n")
                        .await
                        .unwrap();
                } else if trimmed == "QUIT" {
                    writer.write_all(b"221 2.0.0 Bye\r\n").await.unwrap();
                    break;
                } else {
                    writer
                        .write_all(b"500 5.5.1 Unrecognized command\r\n")
                        .await
                        .unwrap();
                }
                line.clear();
            }
        });
    }
}

#[tokio::test]
async fn test_smtp_dispatch_success() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();

    tokio::spawn(run_mock_smtp_server(listener, false));

    let recipients = vec![
        "dest@example.test".to_string(),
        "cc@example.test".to_string(),
    ];
    let raw = "From: lumen@example.test\r\nTo: dest@example.test\r\nSubject: Test\r\n\r\nCorpo da mensagem";

    let res = dispatch_smtp_raw("127.0.0.1", port, "lumen@example.test", &recipients, raw).await;
    assert!(
        res.is_ok(),
        "Despacho SMTP deve suceder com mock ativo: {:?}",
        res
    );
}

#[tokio::test]
async fn test_smtp_dispatch_connection_refused() {
    let recipients = vec!["dest@example.test".to_string()];
    let raw = "From: lumen@example.test\r\nTo: dest@example.test\r\nSubject: Test\r\n\r\nCorpo";

    // Porta improvável de estar em uso
    let res = dispatch_smtp_raw("127.0.0.1", 1, "lumen@example.test", &recipients, raw).await;
    assert!(
        res.is_err(),
        "Despacho SMTP deve falhar quando servidor estiver offline"
    );
}

#[tokio::test]
async fn test_smtp_dispatch_recipient_rejected_error() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();

    tokio::spawn(run_mock_smtp_server(listener, true));

    let recipients = vec!["invalido@2lp.in".to_string()];
    let raw = "From: lumen@2lp.in\r\nTo: invalido@2lp.in\r\nSubject: Test\r\n\r\nCorpo";

    let res = dispatch_smtp_raw("127.0.0.1", port, "lumen@2lp.in", &recipients, raw).await;
    assert!(
        res.is_err(),
        "Despacho deve propagar erro se RCPT TO for recusado com 550"
    );
    let err_msg = res.err().unwrap();
    assert!(
        err_msg.contains("550"),
        "Mensagem de erro deve conter código 550: {}",
        err_msg
    );
}

#[test]
fn test_email_parsing_helpers() {
    assert_eq!(extract_clean_email("lumen@2lp.in"), "lumen@2lp.in");
    assert_eq!(extract_clean_email("Lumen <lumen@2lp.in>"), "lumen@2lp.in");
    assert_eq!(
        extract_clean_email("  <destino@exemplo.com>  "),
        "destino@exemplo.com"
    );
    assert_eq!(extract_clean_email(""), "");
    assert_eq!(extract_clean_email("   "), "");

    let recs = extract_recipient_emails(
        "lumen@example.test, Destinatário <dest@example.test>, copy@example.test, ,  ",
    );
    assert_eq!(
        recs,
        vec![
            "lumen@example.test",
            "dest@example.test",
            "copy@example.test"
        ]
    );
}

#[test]
fn test_smtp_dot_stuffing_normalization() {
    let raw = "Linha 1\n.Linha que comeca com ponto\n..Duplo ponto\nNormal";
    let normalized = normalize_smtp_data(raw);
    assert_eq!(
        normalized,
        "Linha 1\r\n..Linha que comeca com ponto\r\n...Duplo ponto\r\nNormal\r\n"
    );

    // Linhas já em CRLF
    let raw_crlf = "Corpo\r\n.Ponto\r\nFim";
    let norm_crlf = normalize_smtp_data(raw_crlf);
    assert_eq!(norm_crlf, "Corpo\r\n..Ponto\r\nFim\r\n");
}

#[tokio::test]
async fn test_send_message_cleans_sent_file_on_dispatch_failure() {
    let tmp = tempdir().unwrap();
    // Configura SMTP para porta fechada diretamente através do endpoint
    let backend = MaildirBackend::with_smtp_endpoint(tmp.path(), "127.0.0.1", 1);

    let form = ComposeForm {
        from: "lumen@example.test".to_string(),
        to: "dest@example.test".to_string(),
        cc: None,
        bcc: None,
        subject: "Falha intencional".to_string(),
        body: "Teste de limpeza".to_string(),
        attachments: vec![],
        ..Default::default()
    };

    let result = backend.send_message("lumen", &form).await;

    assert!(
        result.is_err(),
        "send_message deve retornar Err quando o SMTP falha"
    );

    // Verifica que o diretório .Sent/cur não contém nenhum arquivo salvo
    let sent_cur = tmp.path().join(".Sent").join("cur");
    if sent_cur.exists() {
        let entries = std::fs::read_dir(sent_cur).unwrap();
        let count = entries.count();
        assert_eq!(
            count, 0,
            "Nenhum arquivo provisório deve permanecer em .Sent se o despacho falhar"
        );
    }
}

// --- #182: despacho autenticado (STARTTLS + SASL) ---

use lauda_server::adapters::maildir::{SmtpConfig, dispatch_smtp};
use std::sync::{Arc, Mutex};

/// Mock SMTP que anuncia AUTH PLAIN, registra os comandos recebidos e
/// responde ao AUTH com o código dado. Não anuncia STARTTLS.
async fn run_mock_smtp_auth_server(
    listener: TcpListener,
    auth_reply: &'static str,
    commands: Arc<Mutex<Vec<String>>>,
) {
    if let Ok((mut socket, _)) = listener.accept().await {
        tokio::spawn(async move {
            let (reader, mut writer) = socket.split();
            let mut reader = BufReader::new(reader);
            let mut line = String::new();
            writer
                .write_all(b"220 mock.smtp.local ESMTP Mock\r\n")
                .await
                .unwrap();
            while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                let trimmed = line.trim().to_string();
                commands.lock().unwrap().push(trimmed.clone());
                if trimmed.starts_with("EHLO") || trimmed.starts_with("HELO") {
                    writer
                        .write_all(b"250-mock.smtp.local\r\n250 AUTH PLAIN LOGIN\r\n")
                        .await
                        .unwrap();
                } else if trimmed.starts_with("AUTH PLAIN") {
                    writer.write_all(auth_reply.as_bytes()).await.unwrap();
                } else if trimmed.starts_with("MAIL FROM:") {
                    writer.write_all(b"250 2.1.0 Sender OK\r\n").await.unwrap();
                } else if trimmed.starts_with("RCPT TO:") {
                    writer
                        .write_all(b"250 2.1.5 Recipient OK\r\n")
                        .await
                        .unwrap();
                } else if trimmed == "DATA" {
                    writer
                        .write_all(b"354 Start mail input; end with <CRLF>.<CRLF>\r\n")
                        .await
                        .unwrap();
                    let mut data_line = String::new();
                    while reader.read_line(&mut data_line).await.unwrap_or(0) > 0 {
                        if data_line.trim() == "." {
                            break;
                        }
                        data_line.clear();
                    }
                    writer
                        .write_all(b"250 2.0.0 OK: message queued\r\n")
                        .await
                        .unwrap();
                } else if trimmed == "QUIT" {
                    writer.write_all(b"221 2.0.0 Bye\r\n").await.unwrap();
                    break;
                } else {
                    writer
                        .write_all(b"500 5.5.1 Unrecognized command\r\n")
                        .await
                        .unwrap();
                }
                line.clear();
            }
        });
    }
}

fn auth_config(port: u16, starttls: bool) -> SmtpConfig {
    SmtpConfig {
        host: "127.0.0.1".to_string(),
        port,
        username: Some("hi@lumen.pink".to_string()),
        password: Some("segredo-de-teste".to_string()),
        starttls,
        tls_server_name: None,
        tls_extra_roots: Vec::new(),
    }
}

#[tokio::test]
async fn test_smtp_dispatch_auth_plain_success() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let commands = Arc::new(Mutex::new(Vec::new()));
    tokio::spawn(run_mock_smtp_auth_server(
        listener,
        "235 2.7.0 Authentication successful\r\n",
        commands.clone(),
    ));

    let recipients = vec!["dest@example.test".to_string()];
    let raw = "From: hi@lumen.pink\r\nTo: dest@example.test\r\nSubject: Test\r\n\r\nCorpo";
    // STARTTLS desligado explicitamente: o mock é texto puro.
    let res = dispatch_smtp(&auth_config(port, false), "hi@lumen.pink", &recipients, raw).await;
    assert!(res.is_ok(), "Despacho autenticado deve suceder: {:?}", res);

    let cmds = commands.lock().unwrap().clone();
    let auth_idx = cmds
        .iter()
        .position(|c| c.starts_with("AUTH PLAIN"))
        .expect("AUTH PLAIN deve ser enviado");
    let mail_idx = cmds
        .iter()
        .position(|c| c.starts_with("MAIL FROM:"))
        .expect("MAIL FROM deve ser enviado");
    assert!(
        auth_idx < mail_idx,
        "AUTH deve vir antes do MAIL FROM: {:?}",
        cmds
    );
    let encoded = cmds[auth_idx]
        .strip_prefix("AUTH PLAIN ")
        .expect("AUTH PLAIN deve levar a credencial inline");
    let decoded = STANDARD.decode(encoded).unwrap();
    assert_eq!(decoded, b"\0hi@lumen.pink\0segredo-de-teste");
}

#[tokio::test]
async fn test_smtp_dispatch_auth_rejected_aborts() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let commands = Arc::new(Mutex::new(Vec::new()));
    tokio::spawn(run_mock_smtp_auth_server(
        listener,
        "535 5.7.8 Authentication credentials invalid\r\n",
        commands.clone(),
    ));

    let recipients = vec!["dest@example.test".to_string()];
    let raw = "From: hi@lumen.pink\r\nTo: dest@example.test\r\nSubject: Test\r\n\r\nCorpo";
    let res = dispatch_smtp(&auth_config(port, false), "hi@lumen.pink", &recipients, raw).await;
    let err = res.expect_err("AUTH recusado deve abortar o despacho");
    assert!(err.contains("535"), "Erro deve conter 535: {}", err);
    assert!(
        !err.contains("segredo-de-teste"),
        "Erro nunca pode vazar a senha: {}",
        err
    );
    let cmds = commands.lock().unwrap().clone();
    assert!(
        !cmds.iter().any(|c| c.starts_with("MAIL FROM:")),
        "MAIL FROM não pode ser enviado após AUTH recusado: {:?}",
        cmds
    );
}

#[tokio::test]
async fn test_smtp_dispatch_starttls_required_but_not_advertised_aborts() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let commands = Arc::new(Mutex::new(Vec::new()));
    tokio::spawn(run_mock_smtp_auth_server(
        listener,
        "235 2.7.0 Authentication successful\r\n",
        commands.clone(),
    ));

    let recipients = vec!["dest@example.test".to_string()];
    let raw = "From: hi@lumen.pink\r\nTo: dest@example.test\r\nSubject: Test\r\n\r\nCorpo";
    // STARTTLS exigido, mas o mock não anuncia a extensão: falha fechada.
    let res = dispatch_smtp(&auth_config(port, true), "hi@lumen.pink", &recipients, raw).await;
    let err = res.expect_err("Sem STARTTLS anunciado deve abortar");
    assert!(
        err.contains("STARTTLS"),
        "Erro deve citar STARTTLS: {}",
        err
    );
    let cmds = commands.lock().unwrap().clone();
    assert!(
        !cmds.iter().any(|c| c.starts_with("AUTH")),
        "Credencial nunca pode sair sem o TLS exigido: {:?}",
        cmds
    );
}

// --- #211: regressão do panic do rustls em smtp_starttls ---

/// Mock SMTP com STARTTLS de verdade: anuncia a extensão em texto puro,
/// sobe um TLS local (certificado self-signed gerado no teste) e segue o
/// diálogo (EHLO, AUTH PLAIN, MAIL FROM...) já criptografado. Registra
/// os comandos das duas fases na ordem recebida.
async fn run_mock_smtp_starttls_server(
    listener: TcpListener,
    acceptor: tokio_rustls::TlsAcceptor,
    commands: Arc<Mutex<Vec<String>>>,
) {
    if let Ok((socket, _)) = listener.accept().await {
        tokio::spawn(async move {
            // Fase em texto puro: banner, EHLO e STARTTLS.
            let (reader, mut writer) = tokio::io::split(socket);
            let mut reader = BufReader::new(reader);
            writer
                .write_all(b"220 mock.smtp.local ESMTP Mock\r\n")
                .await
                .unwrap();
            let mut line = String::new();
            loop {
                line.clear();
                if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                    return;
                }
                let trimmed = line.trim().to_string();
                commands.lock().unwrap().push(trimmed.clone());
                if trimmed.starts_with("EHLO") || trimmed.starts_with("HELO") {
                    writer
                        .write_all(b"250-mock.smtp.local\r\n250 STARTTLS\r\n")
                        .await
                        .unwrap();
                } else if trimmed == "STARTTLS" {
                    writer
                        .write_all(b"220 2.0.0 Ready to start TLS\r\n")
                        .await
                        .unwrap();
                    break;
                } else {
                    writer
                        .write_all(b"500 5.5.1 Unrecognized command\r\n")
                        .await
                        .unwrap();
                }
            }

            // Handshake TLS sobre a mesma conexão.
            let socket = reader.into_inner().unsplit(writer);
            let Ok(tls_stream) = acceptor.accept(socket).await else {
                return;
            };

            // Fase criptografada: o diálogo autenticado inteiro.
            let (reader, mut writer) = tokio::io::split(tls_stream);
            let mut reader = BufReader::new(reader);
            let mut line = String::new();
            while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                let trimmed = line.trim().to_string();
                commands.lock().unwrap().push(trimmed.clone());
                if trimmed.starts_with("EHLO") || trimmed.starts_with("HELO") {
                    writer
                        .write_all(b"250-mock.smtp.local\r\n250 AUTH PLAIN LOGIN\r\n")
                        .await
                        .unwrap();
                } else if trimmed.starts_with("AUTH PLAIN") {
                    writer
                        .write_all(b"235 2.7.0 Authentication successful\r\n")
                        .await
                        .unwrap();
                } else if trimmed.starts_with("MAIL FROM:") {
                    writer.write_all(b"250 2.1.0 Sender OK\r\n").await.unwrap();
                } else if trimmed.starts_with("RCPT TO:") {
                    writer
                        .write_all(b"250 2.1.5 Recipient OK\r\n")
                        .await
                        .unwrap();
                } else if trimmed == "DATA" {
                    writer
                        .write_all(b"354 Start mail input; end with <CRLF>.<CRLF>\r\n")
                        .await
                        .unwrap();
                    let mut data_line = String::new();
                    while reader.read_line(&mut data_line).await.unwrap_or(0) > 0 {
                        if data_line.trim() == "." {
                            break;
                        }
                        data_line.clear();
                    }
                    writer
                        .write_all(b"250 2.0.0 OK: message queued\r\n")
                        .await
                        .unwrap();
                } else if trimmed == "QUIT" {
                    writer.write_all(b"221 2.0.0 Bye\r\n").await.unwrap();
                    break;
                } else {
                    writer
                        .write_all(b"500 5.5.1 Unrecognized command\r\n")
                        .await
                        .unwrap();
                }
                line.clear();
            }
        });
    }
}

/// #211: `dispatch_smtp` com `starttls: true` precisa completar STARTTLS +
/// AUTH PLAIN sem panic. Antes da correção, `smtp_starttls` chamava
/// `ClientConfig::builder()` e o processo morria com "Could not
/// automatically determine the process-level CryptoProvider" sempre que
/// a unificação de features deixava ring + aws-lc-rs ativos no rustls.
#[tokio::test]
async fn test_smtp_dispatch_starttls_auth_plain_success() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};

    // Certificado self-signed para "localhost", gerado no próprio teste.
    // Ele entra como raiz extra de confiança do cliente (tls_extra_roots)
    // e como identidade do servidor mock: a verificação de cadeia e de
    // nome continua integral, só a âncora é a CA local do teste.
    let certified = rcgen::generate_simple_self_signed(vec!["localhost".to_string()]).unwrap();
    let cert_der: CertificateDer<'static> = certified.cert.der().clone();
    let key_der = PrivateKeyDer::Pkcs8(certified.signing_key.serialize_der().into());

    // O servidor de teste também fixa o provider ring explicitamente:
    // o ambiente de teste não pode depender da unificação de features.
    let server_config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(vec![cert_der.clone()], key_der)
    .unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server_config));

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let commands = Arc::new(Mutex::new(Vec::new()));
    tokio::spawn(run_mock_smtp_starttls_server(
        listener,
        acceptor,
        commands.clone(),
    ));

    let mut config = auth_config(port, true);
    config.tls_server_name = Some("localhost".to_string());
    config.tls_extra_roots = vec![cert_der];

    let recipients = vec!["dest@example.test".to_string()];
    let raw = "From: hi@lumen.pink\r\nTo: dest@example.test\r\nSubject: Test\r\n\r\nCorpo";
    let res = dispatch_smtp(&config, "hi@lumen.pink", &recipients, raw).await;
    assert!(
        res.is_ok(),
        "Despacho com STARTTLS deve completar sem panic: {:?}",
        res
    );

    let cmds = commands.lock().unwrap().clone();
    let starttls_idx = cmds
        .iter()
        .position(|c| c == "STARTTLS")
        .expect("STARTTLS deve ser negociado");
    let auth_idx = cmds
        .iter()
        .position(|c| c.starts_with("AUTH PLAIN"))
        .expect("AUTH PLAIN deve ser enviado após o TLS");
    let mail_idx = cmds
        .iter()
        .position(|c| c.starts_with("MAIL FROM:"))
        .expect("MAIL FROM deve ser enviado");
    assert!(
        starttls_idx < auth_idx && auth_idx < mail_idx,
        "Ordem obrigatória: STARTTLS -> AUTH -> MAIL FROM: {:?}",
        cmds
    );
    let encoded = cmds[auth_idx]
        .strip_prefix("AUTH PLAIN ")
        .expect("AUTH PLAIN deve levar a credencial inline");
    let decoded = STANDARD.decode(encoded).unwrap();
    assert_eq!(decoded, b"\0hi@lumen.pink\0segredo-de-teste");
}
