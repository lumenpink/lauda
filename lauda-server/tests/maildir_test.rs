use lauda_server::adapters::MaildirBackend;
use lauda_server::domain::ports::MailBackend;

#[tokio::test]
async fn test_maildir_backend_read_mailboxes_and_messages() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();

    std::fs::create_dir_all(root.join("cur")).unwrap();
    std::fs::create_dir_all(root.join("new")).unwrap();
    std::fs::create_dir_all(root.join(".Sent").join("cur")).unwrap();

    let msg1 = "1728000001.M123P456.test:2,S";
    let msg2 = "1728000002.M123P456.test:2,";
    let content = "From: remetente@2lp.in\nTo: dest@2lp.in\nSubject: Teste Sintetico\nDate: Mon, 05 Oct 2026 12:00:00 +0000\nContent-Type: text/plain; charset=utf-8\n\nOla Mundo!\n";
    std::fs::write(root.join("cur").join(msg1), content).unwrap();
    std::fs::write(root.join("cur").join(msg2), content).unwrap();

    let uidlist = "3 V1728000000 N100 Gabcdef\n100 :1728000001.M123P456.test\n101 :1728000002.M123P456.test\n";
    std::fs::write(root.join("dovecot-uidlist"), uidlist).unwrap();

    let backend = MaildirBackend::new(root);
    backend.add_user("lumen", "senha-ficticia-de-teste");

    // Autenticação
    assert!(
        backend
            .authenticate("lumen", "senha-ficticia-de-teste")
            .await
            .is_ok()
    );
    assert!(backend.authenticate("lumen", "errada").await.is_err());

    // Caixas postais
    let mailboxes = backend
        .list_mailboxes("lumen")
        .await
        .expect("Listar caixas");
    assert!(!mailboxes.is_empty());
    let inbox = mailboxes
        .iter()
        .find(|m| m.name == "INBOX")
        .expect("INBOX existe");
    assert_eq!(inbox.total_messages, 2);

    // Listar mensagens
    let messages = backend
        .list_messages("lumen", "INBOX", None, None)
        .await
        .expect("Listar mensagens");
    assert_eq!(messages.len(), 2);
    assert_eq!(messages.len() as u32, inbox.total_messages);

    // Mensagens devem estar ordenadas de forma decrescente por UID
    for window in messages.windows(2) {
        assert!(
            window[0].uid >= window[1].uid,
            "Mensagens devem estar em ordem decrescente de UID"
        );
    }

    // Carregar mensagem completa
    let first_uid = messages[0].uid;
    let full_msg = backend
        .get_message("lumen", "INBOX", first_uid)
        .await
        .expect("Carregar mensagem");
    assert_eq!(full_msg.envelope.uid, first_uid);
    assert!(
        full_msg.txt_original.is_some()
            || full_msg.html_sanitized.is_some()
            || full_msg.txt_auto.is_some()
    );
}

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
                        let _ = writer
                            .write_all(b"500 5.5.1 Unrecognized command\r\n")
                            .await;
                    }
                    line.clear();
                }
            });
        }
    });
    (handle, port)
}

#[tokio::test]
async fn test_hermetic_maildir_lifecycle() {
    let (_mock_smtp, smtp_port) = spawn_mock_smtp().await;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();

    // Estrutura Maildir básica
    std::fs::create_dir_all(root.join("cur")).unwrap();
    std::fs::create_dir_all(root.join("new")).unwrap();
    std::fs::create_dir_all(root.join(".Sent").join("cur")).unwrap();
    std::fs::create_dir_all(root.join(".Trash").join("cur")).unwrap();

    // Mensagem de teste em cur/
    let msg_filename = "1728000000.M123P456.test:2,";
    let msg_content = "From: remetente@2lp.in\nTo: hi@lumen.pink\nSubject: Teste Hermetico\nDate: Mon, 05 Oct 2026 12:00:00 +0000\nContent-Type: text/plain; charset=utf-8\n\nOla Mundo!\n";
    std::fs::write(root.join("cur").join(msg_filename), msg_content).unwrap();

    // dovecot-uidlist
    let uidlist_content =
        "3 V1790640297 N2 Ga836741ba900bb6a090600002f3acf59\n100 :1728000000.M123P456.test\n";
    std::fs::write(root.join("dovecot-uidlist"), uidlist_content).unwrap();

    let backend = MaildirBackend::with_smtp_endpoint(root, "127.0.0.1", smtp_port);
    backend.add_user("testuser", "senha-ficticia-de-teste");

    // 1. Listar caixas
    let boxes = backend.list_mailboxes("testuser").await.unwrap();
    assert!(boxes.iter().any(|b| b.name == "INBOX"));
    assert!(boxes.iter().any(|b| b.name == "Sent"));
    assert!(boxes.iter().any(|b| b.name == "Trash"));

    let inbox = boxes.iter().find(|b| b.name == "INBOX").unwrap();
    assert_eq!(inbox.total_messages, 1);
    assert_eq!(inbox.unread_messages, 1);

    // 2. Listar mensagens
    let msgs = backend
        .list_messages("testuser", "INBOX", None, None)
        .await
        .unwrap();
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0].uid, 100);
    assert_eq!(msgs[0].subject, "Teste Hermetico");
    assert!(!msgs[0].is_read);

    // 3. Obter mensagem
    let full = backend.get_message("testuser", "INBOX", 100).await.unwrap();
    assert_eq!(full.envelope.subject, "Teste Hermetico");
    assert_eq!(full.txt_original.as_deref(), Some("Ola Mundo!\n"));

    // 4. Marcar como lida
    backend
        .mark_message_read("testuser", "INBOX", 100, true)
        .await
        .unwrap();
    let msgs_after_read = backend
        .list_messages("testuser", "INBOX", None, None)
        .await
        .unwrap();
    assert!(msgs_after_read[0].is_read);

    // 5. Enviar mensagem
    let compose = lauda_types::ComposeForm {
        from: "testuser@example.test".to_string(),
        to: "dest@example.test".to_string(),
        cc: None,
        bcc: None,
        subject: "Resposta de Teste".to_string(),
        body: "Texto enviado.".to_string(),
        attachments: vec![],
        ..Default::default()
    };
    backend.send_message("testuser", &compose).await.unwrap();
    let sent_msgs = backend
        .list_messages("testuser", "Sent", None, None)
        .await
        .unwrap();
    assert_eq!(sent_msgs.len(), 1);
    assert_eq!(sent_msgs[0].subject, "Resposta de Teste");

    // 6. Excluir mensagem (move para Trash)
    backend
        .delete_message("testuser", "INBOX", 100)
        .await
        .unwrap();
    let inbox_after_del = backend
        .list_messages("testuser", "INBOX", None, None)
        .await
        .unwrap();
    assert!(inbox_after_del.is_empty());

    let trash_msgs = backend
        .list_messages("testuser", "Trash", None, None)
        .await
        .unwrap();
    assert_eq!(trash_msgs.len(), 1);

    // 7. Excluir permanentemente da Lixeira
    let trash_uid = trash_msgs[0].uid;
    backend
        .delete_message("testuser", "Trash", trash_uid)
        .await
        .unwrap();
    let trash_after_del = backend
        .list_messages("testuser", "Trash", None, None)
        .await
        .unwrap();
    assert!(trash_after_del.is_empty());
}

#[tokio::test]
async fn test_hermetic_maildir_flag_move_and_attachments() {
    let (_mock_smtp, smtp_port) = spawn_mock_smtp().await;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();

    std::fs::create_dir_all(root.join("cur")).unwrap();
    std::fs::create_dir_all(root.join("new")).unwrap();
    std::fs::create_dir_all(root.join(".Archive").join("cur")).unwrap();

    // Mensagem MIME com anexo em cur/
    let mime_msg = "From: remetente@2lp.in\n\
To: hi@lumen.pink\n\
Cc: team@2lp.in\n\
Subject: Proposta com Anexo\n\
Date: Mon, 05 Oct 2026 14:00:00 +0000\n\
MIME-Version: 1.0\n\
Content-Type: multipart/mixed; boundary=\"BOUNDARY123\"\n\
\n\
--BOUNDARY123\n\
Content-Type: text/plain; charset=utf-8\n\
\n\
Segue proposta anexada.\n\
\n\
--BOUNDARY123\n\
Content-Type: application/pdf; name=\"proposta.pdf\"\n\
Content-Disposition: attachment; filename=\"proposta.pdf\"\n\
Content-Transfer-Encoding: base64\n\
\n\
SGVsbG8gTGF1ZGEh\n\
--BOUNDARY123--\n";

    let msg_filename = "1728000001.M999P888.test:2,";
    std::fs::write(root.join("cur").join(msg_filename), mime_msg).unwrap();

    let uidlist_content =
        "3 V1790640297 N2 Ga836741ba900bb6a090600002f3acf59\n200 :1728000001.M999P888.test\n";
    std::fs::write(root.join("dovecot-uidlist"), uidlist_content).unwrap();

    // Backend hermético (#177): contatos vêm do índice (#179), então a
    // mensagem precisa estar indexada antes de listar.
    let backend = std::sync::Arc::new(
        MaildirBackend::with_smtp_endpoint(root, "127.0.0.1", smtp_port)
            .with_embedding_provider(lauda_index::DynamicEmbeddingProvider::new_fallback()),
    );
    backend.add_user("testuser", "senha-ficticia-de-teste");

    // 1. Obter detalhes e verificar anexo e CC
    let full = backend.get_message("testuser", "INBOX", 200).await.unwrap();
    assert_eq!(full.envelope.subject, "Proposta com Anexo");
    assert_eq!(full.envelope.cc.as_deref(), Some("team@2lp.in"));
    assert_eq!(full.attachments.len(), 1);
    assert_eq!(full.attachments[0].filename, "proposta.pdf");
    assert_eq!(full.attachments[0].content_type, "application/pdf");

    // 2. Extrair anexo diretamente
    let (att_name, att_type, att_bytes) = backend
        .get_attachment("testuser", "INBOX", 200, 0)
        .await
        .unwrap();
    assert_eq!(att_name, "proposta.pdf");
    assert_eq!(att_type, "application/pdf");
    assert_eq!(att_bytes, b"Hello Lauda!");

    // 3. Marcar como Favorito (Flagged)
    backend
        .mark_message_flagged("testuser", "INBOX", 200, true)
        .await
        .unwrap();
    let msgs = backend
        .list_messages("testuser", "INBOX", None, None)
        .await
        .unwrap();
    assert!(msgs[0].is_flagged);

    // 4. Mover para a pasta Archive
    backend
        .move_message("testuser", "INBOX", "Archive", 200)
        .await
        .unwrap();
    let inbox_after = backend
        .list_messages("testuser", "INBOX", None, None)
        .await
        .unwrap();
    assert!(inbox_after.is_empty());

    let archive_after = backend
        .list_messages("testuser", "Archive", None, None)
        .await
        .unwrap();
    assert_eq!(archive_after.len(), 1);
    assert_eq!(archive_after[0].subject, "Proposta com Anexo");

    // 5. Listar contatos (agregados do índice após indexação, #179)
    backend.clone().start_continuous_indexer(1);
    let store = backend.sqlite_index().expect("sqlite_index deve existir");
    let mut indexed = false;
    for _ in 0..40 {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        if store.indexed_count("Archive") == 1 {
            indexed = true;
            break;
        }
    }
    assert!(indexed, "mensagem da Archive deve ser indexada");
    let contacts = backend.list_contacts("testuser").await.unwrap();
    assert_eq!(contacts.len(), 1);
    assert_eq!(contacts[0].email, "remetente@2lp.in");

    // 6. Enviar mensagem com anexo e CC
    let compose_with_att = lauda_types::ComposeForm {
        from: "testuser@example.test".to_string(),
        to: "socio@example.org".to_string(),
        cc: Some("diretoria@example.test".to_string()),
        bcc: None,
        subject: "Contrato Assinado".to_string(),
        body: "Segue em anexo o contrato em PDF.".to_string(),
        attachments: vec![lauda_types::AttachmentUpload {
            filename: "contrato.pdf".to_string(),
            content_type: "application/pdf".to_string(),
            data_base64: "SGVsbG8gTGF1ZGEh".to_string(),
        }],
        ..Default::default()
    };
    backend
        .send_message("testuser", &compose_with_att)
        .await
        .unwrap();
    let sent_msgs = backend
        .list_messages("testuser", "Sent", None, None)
        .await
        .unwrap();
    assert_eq!(sent_msgs.len(), 1);
    assert_eq!(sent_msgs[0].subject, "Contrato Assinado");
    assert!(sent_msgs[0].has_attachments);
}

#[tokio::test]
async fn test_dovecot_maildir_flag_parsing_with_size_metadata() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();

    std::fs::create_dir_all(root.join("cur")).unwrap();
    std::fs::create_dir_all(root.join("new")).unwrap();

    let email_raw = "From: teste@2lp.in\nTo: hi@lumen.pink\nSubject: Dovecot Test\nDate: Mon, 05 Oct 2026 12:00:00 +0000\nContent-Type: text/plain\n\nCorpo\n";

    // 1. Não lido em cur/ com metadados ,S=1099,W=1125:2,
    let f1 = "1790640297.M460601P1545.mail.lumen.pink,S=1099,W=1125:2,";
    std::fs::write(root.join("cur").join(f1), email_raw).unwrap();

    // 2. Lido em cur/ com metadados ,S=2048,W=2100:2,S
    let f2 = "1790640298.M460602P1545.mail.lumen.pink,S=2048,W=2100:2,S";
    std::fs::write(root.join("cur").join(f2), email_raw).unwrap();

    // 3. Lido e Favorito em cur/ com metadados ,S=500,W=510:2,FS
    let f3 = "1790640299.M460603P1545.mail.lumen.pink,S=500,W=510:2,FS";
    std::fs::write(root.join("cur").join(f3), email_raw).unwrap();

    // 4. Não lido em new/ sem sufixo de flags
    let f4 = "1790640300.M460604P1545.mail.lumen.pink,S=1200,W=1250";
    std::fs::write(root.join("new").join(f4), email_raw).unwrap();

    // dovecot-uidlist associando uids 10, 20, 30, 40
    let uidlist = "3 V1790640297 N5 Ga836741ba900bb6a090600002f3acf59\n10 :1790640297.M460601P1545.mail.lumen.pink,S=1099,W=1125\n20 :1790640298.M460602P1545.mail.lumen.pink,S=2048,W=2100\n30 :1790640299.M460603P1545.mail.lumen.pink,S=500,W=510\n40 :1790640300.M460604P1545.mail.lumen.pink,S=1200,W=1250\n";
    std::fs::write(root.join("dovecot-uidlist"), uidlist).unwrap();

    let backend = MaildirBackend::new(root);
    backend.add_user("testuser", "senha-ficticia-de-teste");

    // Verificar contagem de mailboxes
    let boxes = backend.list_mailboxes("testuser").await.unwrap();
    let inbox = boxes.iter().find(|b| b.name == "INBOX").unwrap();
    assert_eq!(inbox.total_messages, 4);
    assert_eq!(inbox.unread_messages, 2); // f1 e f4 não lidos

    // Verificar mensagens individuais
    let msgs = backend
        .list_messages("testuser", "INBOX", None, None)
        .await
        .unwrap();
    let m1 = msgs.iter().find(|m| m.uid == 10).unwrap();
    assert!(!m1.is_read);
    assert!(!m1.is_flagged);

    let m2 = msgs.iter().find(|m| m.uid == 20).unwrap();
    assert!(m2.is_read);
    assert!(!m2.is_flagged);

    let m3 = msgs.iter().find(|m| m.uid == 30).unwrap();
    assert!(m3.is_read);
    assert!(m3.is_flagged);

    let m4 = msgs.iter().find(|m| m.uid == 40).unwrap();
    assert!(!m4.is_read);
    assert!(!m4.is_flagged);

    // Marcar m1 como lida
    backend
        .mark_message_read("testuser", "INBOX", 10, true)
        .await
        .unwrap();
    let boxes_after = backend.list_mailboxes("testuser").await.unwrap();
    let inbox_after = boxes_after.iter().find(|b| b.name == "INBOX").unwrap();
    assert_eq!(inbox_after.unread_messages, 1);

    // Marcar m1 de volta como não lida
    backend
        .mark_message_read("testuser", "INBOX", 10, false)
        .await
        .unwrap();
    let boxes_unread = backend.list_mailboxes("testuser").await.unwrap();
    let inbox_unread = boxes_unread.iter().find(|b| b.name == "INBOX").unwrap();
    assert_eq!(inbox_unread.unread_messages, 2);
}

#[tokio::test]
async fn test_maildir_txt_auto_prioritizes_html_over_plain() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();

    std::fs::create_dir_all(root.join("cur")).unwrap();
    std::fs::create_dir_all(root.join("new")).unwrap();

    let msg = "1728000010.M123P456.test:2,S";
    let content = concat!(
        "From: mailling@abvo.com.br\r\n",
        "To: hi@lumen.pink\r\n",
        "Subject: LEI 14.751/2023\r\n",
        "Content-Type: multipart/alternative; boundary=\"boundary_abc\"\r\n",
        "\r\n",
        "--boundary_abc\r\n",
        "Content-Type: text/plain; charset=utf-8\r\n",
        "\r\n",
        "CORPO EM TEXTO PURO DEGRADADO SEM QUEBRAS\r\n",
        "--boundary_abc\r\n",
        "Content-Type: text/html; charset=utf-8\r\n",
        "\r\n",
        "<p>PUBLICADA LEI 14.751/2023 LOB NACIONAL</p>\r\n",
        "<p>Prezados(as) Dirigentes de Entidades</p>\r\n",
        "<p>DIRETORIA DA FENEME</p>\r\n",
        "--boundary_abc--\r\n"
    );
    std::fs::write(root.join("cur").join(msg), content).unwrap();

    let uidlist = "3 V1728000000 N100 Gabcdef\n200 :1728000010.M123P456.test\n";
    std::fs::write(root.join("dovecot-uidlist"), uidlist).unwrap();

    let backend = MaildirBackend::new(root);
    backend.add_user("lumen", "senha-ficticia-de-teste");

    let full_msg = backend
        .get_message("lumen", "INBOX", 200)
        .await
        .expect("Buscar mensagem");

    assert!(full_msg.txt_auto.is_some());
    let txt_auto = full_msg.txt_auto.unwrap();

    // txt_auto DEVE priorizar o conteúdo derivado do HTML e não o texto puro degradado
    assert!(
        !txt_auto.contains("CORPO EM TEXTO PURO DEGRADADO"),
        "txt_auto não deve usar o texto puro degradado quando há HTML válido"
    );
    assert!(
        txt_auto.contains("PUBLICADA LEI 14.751/2023 LOB NACIONAL"),
        "txt_auto deve conter o conteúdo derivado do HTML"
    );
    assert!(
        txt_auto.contains("Prezados(as) Dirigentes de Entidades"),
        "txt_auto deve conter parágrafos intermediários do HTML"
    );
}

#[tokio::test]
async fn test_maildir_txt_auto_falls_back_to_plain_when_no_html() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();

    std::fs::create_dir_all(root.join("cur")).unwrap();
    std::fs::create_dir_all(root.join("new")).unwrap();

    let msg = "1728000011.M123P456.test:2,S";
    let content = "From: cron@local\r\nTo: root@local\r\nSubject: Backup OK\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nRelatorio de backup executado com sucesso.\r\n";
    std::fs::write(root.join("cur").join(msg), content).unwrap();

    let uidlist = "3 V1728000000 N100 Gabcdef\n201 :1728000011.M123P456.test\n";
    std::fs::write(root.join("dovecot-uidlist"), uidlist).unwrap();

    let backend = MaildirBackend::new(root);
    backend.add_user("lumen", "senha-ficticia-de-teste");

    let full_msg = backend
        .get_message("lumen", "INBOX", 201)
        .await
        .expect("Buscar mensagem");

    assert!(full_msg.txt_auto.is_some());
    let txt_auto = full_msg.txt_auto.unwrap();
    assert!(txt_auto.contains("Relatorio de backup executado com sucesso."));
}

#[tokio::test]
async fn test_maildir_pagination_and_mtime_sorting() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();

    std::fs::create_dir_all(root.join("cur")).unwrap();
    std::fs::create_dir_all(root.join("new")).unwrap();

    let backend = MaildirBackend::new(root);
    backend.add_user("lumen", "senha-ficticia-de-teste");

    // Criar 4 mensagens com mtimes distintos
    let base_time = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1700000000);
    for i in 1..=4 {
        let filename = format!("170000000{i}.M123P456.test:2,S");
        let path = root.join("cur").join(&filename);
        let content = format!(
            "From: test{i}@2lp.in\nSubject: Mensagem {i}\nDate: Mon, 05 Oct 2026 12:00:00 +0000\n\nCorpo {i}"
        );
        std::fs::write(&path, content).unwrap();
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        let mtime = base_time + std::time::Duration::from_secs(i * 100);
        let times = std::fs::FileTimes::new().set_modified(mtime);
        file.set_times(times).unwrap();
    }

    // Página 1: limit 2, offset 0 -> deve retornar msg 4 e msg 3 (mtimes mais recentes)
    let p1 = backend
        .list_messages("lumen", "INBOX", Some(2), Some(0))
        .await
        .expect("pagina 1");
    assert_eq!(p1.len(), 2);
    assert_eq!(p1[0].subject, "Mensagem 4");
    assert_eq!(p1[1].subject, "Mensagem 3");

    // Página 2: limit 2, offset 2 -> deve retornar msg 2 e msg 1
    let p2 = backend
        .list_messages("lumen", "INBOX", Some(2), Some(2))
        .await
        .expect("pagina 2");
    assert_eq!(p2.len(), 2);
    assert_eq!(p2[0].subject, "Mensagem 2");
    assert_eq!(p2[1].subject, "Mensagem 1");
}

#[tokio::test]
async fn test_maildir_dovecot_uidlist_with_size_suffixes_and_perf() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();

    std::fs::create_dir_all(root.join("cur")).unwrap();
    std::fs::create_dir_all(root.join("new")).unwrap();

    // 1. Mensagens com sufixo real do Dovecot no dovecot-uidlist (:prefix,S=1099,W=1125)
    let msg1 = "1790640297.M460601P1545.mail.lumen.pink:2,S";
    let msg2 = "1790704998.M934046P116293.mail.lumen.pink:2,";
    let content = "From: remetente@2lp.in\nTo: dest@2lp.in\nSubject: Teste Dovecot UID\nDate: Mon, 05 Oct 2026 12:00:00 +0000\n\nOla!";
    std::fs::write(root.join("cur").join(msg1), content).unwrap();
    std::fs::write(root.join("cur").join(msg2), content).unwrap();

    let uidlist = "3 V1790640297 N57063 Ga836741ba900bb6a090600002f3acf59\n10 :1790640297.M460601P1545.mail.lumen.pink,S=1099,W=1125\n20 :1790704998.M934046P116293.mail.lumen.pink,S=2508,W=2585\n";
    std::fs::write(root.join("dovecot-uidlist"), uidlist).unwrap();

    let backend = MaildirBackend::new(root);
    backend.add_user("lumen", "senha-ficticia-de-teste");

    let messages = backend
        .list_messages("lumen", "INBOX", None, None)
        .await
        .expect("Listar mensagens");

    assert_eq!(messages.len(), 2);
    let uids: Vec<u32> = messages.iter().map(|m| m.uid).collect();
    assert!(
        uids.contains(&10),
        "UID 10 do dovecot-uidlist com sufixo ,S= deve ser mapeado, mas obtido: {:?}",
        uids
    );
    assert!(
        uids.contains(&20),
        "UID 20 do dovecot-uidlist com sufixo ,S= deve ser mapeado, mas obtido: {:?}",
        uids
    );

    // Mutação: garantir que arquivo com múltiplos sufixos com vírgula ou sem vírgula seja mapeado
    let msg3 = "1790704999.M934047P116293.mail.lumen.pink:2,F";
    std::fs::write(
        root.join("cur").join(msg3),
        "From: x@y.z\nSubject: sub3\n\nbody",
    )
    .unwrap();
    let file = backend.get_message("lumen", "INBOX", 10).await;
    assert!(
        file.is_ok(),
        "Mensagem com UID 10 deve ser recuperada sem erro"
    );
}

fn maildir_perf_budget() -> std::time::Duration {
    if cfg!(debug_assertions) {
        std::time::Duration::from_secs(5)
    } else {
        std::time::Duration::from_millis(500)
    }
}

#[tokio::test]
async fn test_maildir_large_volume_perf() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();

    std::fs::create_dir_all(root.join("cur")).unwrap();
    std::fs::create_dir_all(root.join("new")).unwrap();

    let count = 2000;
    let mut uidlist_builder =
        String::from("3 V1790640297 N57063 Ga836741ba900bb6a090600002f3acf59\n");
    for i in 1..=count {
        let filename = format!("1790640000.M{i:06}P1545.mail.lumen.pink,S=1000,W=1050:2,S");
        std::fs::write(
            root.join("cur").join(&filename),
            "From: a@b.c\nSubject: s\n\nbody",
        )
        .unwrap();
        uidlist_builder.push_str(&format!(
            "{i} :1790640000.M{i:06}P1545.mail.lumen.pink,S=1000,W=1050\n"
        ));
    }
    std::fs::write(root.join("dovecot-uidlist"), uidlist_builder).unwrap();

    let backend = MaildirBackend::new(root);
    backend.add_user("lumen", "senha-ficticia-de-teste");

    let start = std::time::Instant::now();
    let messages = backend
        .list_messages("lumen", "INBOX", Some(50), Some(0))
        .await
        .expect("Listar mensagens");
    let elapsed = start.elapsed();

    assert_eq!(messages.len(), 50);
    let budget = maildir_perf_budget();
    assert!(
        elapsed < budget,
        "Processamento demorou {:?}, esperado < {:?}",
        elapsed,
        budget
    );
}

#[tokio::test]
async fn test_maildir_search_does_not_perform_blocking_reconcile() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();

    std::fs::create_dir_all(root.join("cur")).unwrap();
    std::fs::create_dir_all(root.join("new")).unwrap();

    // Mensagem com conteúdo relevante
    let msg1 = "1728000001.M123P456.test:2,S";
    let content = "From: remetente@2lp.in\nTo: dest@2lp.in\nSubject: Lisiane Contrato\nDate: Mon, 05 Oct 2026 12:00:00 +0000\nContent-Type: text/plain; charset=utf-8\n\nTexto relevante para teste.\n";
    std::fs::write(root.join("cur").join(msg1), content).unwrap();

    let uidlist = "3 V1728000000 N100 Gabcdef\n100 :1728000001.M123P456.test\n";
    std::fs::write(root.join("dovecot-uidlist"), uidlist).unwrap();

    // Hermético (ticket #177): provedor determinístico injetado, para a busca
    // híbrida não resolver o provedor neural via Ollama e estourar o orçamento
    // de tempo sondando um serviço externo.
    let backend = MaildirBackend::new(root)
        .with_embedding_provider(lauda_index::DynamicEmbeddingProvider::new_fallback());
    backend.add_user("lumen", "senha-ficticia-de-teste");

    // A busca NÃO deve depender de reconciliação síncrona nem travar quando não indexada
    let start = std::time::Instant::now();
    let search_res = backend.search_messages("lumen", "INBOX", "lisiane").await;
    let elapsed = start.elapsed();

    assert!(
        search_res.is_ok(),
        "Busca deve retornar Ok mesmo sem mensagens no índice"
    );
    let budget = maildir_perf_budget();
    assert!(
        elapsed < budget,
        "Busca não deve bloquear síncrona com reconciliação: demorou {:?} (limite {:?})",
        elapsed,
        budget
    );

    // O status deve indicar 0 indexados e 1 total sem ter indexado inline
    let res = search_res.unwrap();
    assert_eq!(res.sync_status.total_count, 1);
    assert_eq!(
        res.sync_status.indexed_count, 0,
        "Não deve indexar inline durante a busca"
    );
    assert!(
        res.messages.is_empty(),
        "Sem documentos indexados, a busca deve retornar vazia sem erro"
    );

    // Valida busca com query vazia (listagem direta de mensagens sem reconciliar)
    let empty_search_res = backend.search_messages("lumen", "INBOX", "").await;
    assert!(empty_search_res.is_ok());
    let empty_res = empty_search_res.unwrap();
    assert_eq!(
        empty_res.messages.len(),
        1,
        "Busca vazia deve listar os envelopes físicos disponíveis"
    );
}

#[test]
fn test_maildir_perf_budget_contract() {
    let budget = maildir_perf_budget();
    if cfg!(debug_assertions) {
        assert_eq!(budget, std::time::Duration::from_secs(5));
    } else {
        assert_eq!(budget, std::time::Duration::from_millis(500));
    }
}
