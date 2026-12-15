use lauda_server::adapters::MaildirBackend;
use lauda_server::domain::ports::{BackendError, MailBackend};

fn write_msg(dir: &std::path::Path, filename: &str, subject: &str) {
    std::fs::create_dir_all(dir.join("cur")).unwrap();
    std::fs::create_dir_all(dir.join("new")).unwrap();
    std::fs::create_dir_all(dir.join("tmp")).unwrap();
    let content = format!(
        "From: remetente@2lp.in\nTo: dest@2lp.in\nSubject: {subject}\nDate: Mon, 05 Oct 2026 12:00:00 +0000\nContent-Type: text/plain; charset=utf-8\n\nCorpo de {subject}\n"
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

/// Colisão deliberada: uid 100 existe na INBOX e na Sent, com assuntos
/// diferentes. A Sent tem ainda a uid 200, única.
fn setup_collision() -> (tempfile::TempDir, MaildirBackend) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_path_buf();

    write_msg(&root, "1728000001.M1.test:2,", "Mensagem da inbox uid cem");
    uidlist(&root, &[(100, "1728000001.M1.test")]);

    let sent = root.join(".Sent");
    write_msg(&sent, "1728000002.M2.test:2,", "Mensagem da sent uid cem");
    write_msg(
        &sent,
        "1728000003.M3.test:2,",
        "Mensagem da sent uid duzentos",
    );
    uidlist(
        &sent,
        &[(100, "1728000002.M2.test"), (200, "1728000003.M3.test")],
    );

    let backend = MaildirBackend::new(&root);
    backend.add_user("lumen", "senha-ficticia-de-teste");
    (tmp, backend)
}

async fn is_read(backend: &MaildirBackend, mailbox: &str, uid: u32) -> bool {
    backend
        .list_messages("lumen", mailbox, None, None)
        .await
        .unwrap()
        .iter()
        .find(|m| m.uid == uid)
        .map(|m| m.is_read)
        .expect("mensagem existe")
}

#[tokio::test]
async fn action_addressed_to_origin_box_hits_only_that_message() {
    let (_tmp, backend) = setup_collision();

    // Marcar lida a uid 100 endereçada à Sent: só a da Sent muda.
    backend
        .mark_message_read("lumen", "Sent", 100, true)
        .await
        .unwrap();
    assert!(is_read(&backend, "Sent", 100).await);
    assert!(
        !is_read(&backend, "INBOX", 100).await,
        "a uid 100 da INBOX não pode ser tocada pela ação endereçada à Sent"
    );

    // Abrir pela caixa de origem devolve a mensagem certa.
    let msg = backend.get_message("lumen", "INBOX", 100).await.unwrap();
    assert_eq!(msg.envelope.subject, "Mensagem da inbox uid cem");
}

#[tokio::test]
async fn action_via_all_with_colliding_uid_fails_without_touching_anything() {
    let (_tmp, backend) = setup_collision();

    let err = backend
        .mark_message_read("lumen", "All", 100, true)
        .await
        .expect_err("uid em duas caixas via All deve ser ambiguidade");
    assert!(
        matches!(err, BackendError::Conflict(_)),
        "erro deve ser Conflict (ambiguidade), veio: {err:?}"
    );
    assert!(!is_read(&backend, "Sent", 100).await);
    assert!(!is_read(&backend, "INBOX", 100).await);

    let err = backend
        .delete_message("lumen", "All", 100)
        .await
        .expect_err("apagar uid ambígua via All deve falhar");
    assert!(matches!(err, BackendError::Conflict(_)));
    // Nada foi apagado/movido.
    assert_eq!(
        backend
            .list_messages("lumen", "All", None, None)
            .await
            .unwrap()
            .len(),
        3
    );
}

#[tokio::test]
async fn action_via_all_with_unique_uid_resolves_to_its_box() {
    let (_tmp, backend) = setup_collision();

    // uid 200 só existe na Sent: abrir e marcar via All resolve para ela.
    let msg = backend.get_message("lumen", "All", 200).await.unwrap();
    assert_eq!(msg.envelope.subject, "Mensagem da sent uid duzentos");
    assert_eq!(msg.envelope.mailbox.as_deref(), Some("Sent"));

    backend
        .mark_message_flagged("lumen", "All", 200, true)
        .await
        .unwrap();
    let flagged = backend
        .list_messages("lumen", "Sent", None, None)
        .await
        .unwrap()
        .iter()
        .find(|m| m.uid == 200)
        .map(|m| m.is_flagged)
        .unwrap();
    assert!(flagged);

    // Mover via All: uid 200 da Sent para a Archive.
    backend
        .move_message("lumen", "All", "Archive", 200)
        .await
        .unwrap();
    let all = backend
        .list_messages("lumen", "All", None, None)
        .await
        .unwrap();
    let moved = all
        .iter()
        .find(|m| m.subject == "Mensagem da sent uid duzentos")
        .expect("mensagem movida continua visível na agregada");
    assert_eq!(moved.mailbox.as_deref(), Some("Archive"));
}
