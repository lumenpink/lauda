use lauda_server::adapters::MaildirBackend;
use lauda_server::domain::ports::MailBackend;

fn write_msg(dir: &std::path::Path, filename: &str, subject: &str, date: &str) {
    std::fs::create_dir_all(dir.join("cur")).unwrap();
    std::fs::create_dir_all(dir.join("new")).unwrap();
    std::fs::create_dir_all(dir.join("tmp")).unwrap();
    let content = format!(
        "From: remetente@2lp.in\nTo: dest@2lp.in\nSubject: {subject}\nDate: {date}\nContent-Type: text/plain; charset=utf-8\n\nCorpo de {subject}\n"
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

fn backend_two_boxes() -> (tempfile::TempDir, MaildirBackend) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_path_buf();

    // INBOX: 1 mensagem mais antiga; Sent: 1 mais recente. Archive não existe.
    write_msg(
        &root,
        "1728000001.M1.test:2,S",
        "Mensagem da inbox",
        "Mon, 05 Oct 2026 12:00:00 +0000",
    );
    uidlist(&root, &[(100, "1728000001.M1.test")]);

    let sent = root.join(".Sent");
    write_msg(
        &sent,
        "1728000009.M9.test:2,S",
        "Mensagem enviada",
        "Wed, 07 Oct 2026 12:00:00 +0000",
    );
    uidlist(&sent, &[(200, "1728000009.M9.test")]);

    let backend = MaildirBackend::new(&root);
    backend.add_user("lumen", "senha-ficticia-de-teste");
    (tmp, backend)
}

#[tokio::test]
async fn all_mailbox_appears_in_listing_with_summed_totals() {
    let (_tmp, backend) = backend_two_boxes();

    let mailboxes = backend.list_mailboxes("lumen").await.unwrap();
    let all = mailboxes
        .iter()
        .find(|m| m.name == "All")
        .expect("caixa virtual All presente na listagem");
    assert_eq!(all.total_messages, 2);
    assert_eq!(all.unread_messages, 0);

    let real_total: u32 = mailboxes
        .iter()
        .filter(|m| m.name != "All")
        .map(|m| m.total_messages)
        .sum();
    assert_eq!(all.total_messages, real_total);
}

#[tokio::test]
async fn all_mailbox_aggregates_messages_sorted_by_date_with_origin() {
    let (_tmp, backend) = backend_two_boxes();

    let messages = backend
        .list_messages("lumen", "All", None, None)
        .await
        .unwrap();
    assert_eq!(messages.len(), 2);

    // Mais recente primeiro: a da Sent (07/10) antes da INBOX (05/10).
    assert_eq!(messages[0].subject, "Mensagem enviada");
    assert_eq!(messages[0].mailbox.as_deref(), Some("Sent"));
    assert_eq!(messages[1].subject, "Mensagem da inbox");
    assert_eq!(messages[1].mailbox.as_deref(), Some("INBOX"));

    // Paginação sobre o agregado.
    let page = backend
        .list_messages("lumen", "All", Some(1), Some(1))
        .await
        .unwrap();
    assert_eq!(page.len(), 1);
    assert_eq!(page[0].subject, "Mensagem da inbox");
}

#[tokio::test]
async fn all_mailbox_creates_no_folder_on_disk() {
    let (tmp, backend) = backend_two_boxes();

    let _ = backend.list_mailboxes("lumen").await.unwrap();
    let _ = backend
        .list_messages("lumen", "All", None, None)
        .await
        .unwrap();

    assert!(
        !tmp.path().join(".All").exists(),
        "a caixa virtual não pode criar pasta .All no disco"
    );
}
