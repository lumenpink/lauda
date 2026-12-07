use std::fs;

use lauda_server::adapters::maildir::MaildirBackend;
use lauda_server::domain::ports::MailBackend;

#[tokio::test]
async fn test_archive_mailbox_auto_created_and_archive_trash_semantics() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path();
    fs::create_dir_all(base.join("cur")).unwrap();
    fs::create_dir_all(base.join("new")).unwrap();
    fs::create_dir_all(base.join("tmp")).unwrap();

    // Cria duas mensagens na INBOX sem .Archive nem .Trash prévios
    let msg1 = "From: a@2lp.in\nTo: lumen@2lp.in\nSubject: Arquivar\nMessage-ID: <m1@2lp.in>\nDate: Mon, 07 Dec 2026 10:00:00 +0000\n\nCorpo 1\n";
    let msg2 = "From: b@2lp.in\nTo: lumen@2lp.in\nSubject: Excluir\nMessage-ID: <m2@2lp.in>\nDate: Mon, 07 Dec 2026 10:05:00 +0000\n\nCorpo 2\n";
    fs::write(base.join("cur/1001.mail:2,S"), msg1).unwrap();
    fs::write(base.join("cur/1002.mail:2,S"), msg2).unwrap();
    fs::write(
        base.join("dovecot-uidlist"),
        "3 V1700000000 N1003\n1001 :1001.mail\n1002 :1002.mail\n",
    )
    .unwrap();

    let backend = MaildirBackend::new(base);

    // 1. Archive e Trash devem existir automaticamente no disco e na API
    assert!(base.join(".Archive/cur").is_dir());
    assert!(base.join(".Archive/new").is_dir());
    assert!(base.join(".Archive/tmp").is_dir());
    assert!(base.join(".Trash/cur").is_dir());

    let boxes = backend.list_mailboxes("lumen").await.unwrap();
    assert!(boxes.iter().any(|b| b.name == "Archive"));
    assert!(boxes.iter().any(|b| b.name == "Trash"));

    let inbox_msgs = backend
        .list_messages("lumen", "INBOX", None, None)
        .await
        .unwrap();
    assert_eq!(inbox_msgs.len(), 2);
    let uid_archive = inbox_msgs
        .iter()
        .find(|m| m.subject == "Arquivar")
        .unwrap()
        .uid;
    let uid_trash = inbox_msgs
        .iter()
        .find(|m| m.subject == "Excluir")
        .unwrap()
        .uid;

    // 2. Arquivar (mesmo com "archive" minúsculo) move para .Archive
    backend
        .move_message("lumen", "INBOX", "archive", uid_archive)
        .await
        .unwrap();
    let archive_msgs = backend
        .list_messages("lumen", "Archive", None, None)
        .await
        .unwrap();
    assert_eq!(archive_msgs.len(), 1);
    assert_eq!(archive_msgs[0].subject, "Arquivar");

    // 3. Excluir fora da Trash move para .Trash; excluir dentro da Trash apaga definitivo
    backend
        .delete_message("lumen", "INBOX", uid_trash)
        .await
        .unwrap();
    let trash_msgs = backend
        .list_messages("lumen", "Trash", None, None)
        .await
        .unwrap();
    assert_eq!(trash_msgs.len(), 1);
    assert_eq!(trash_msgs[0].subject, "Excluir");

    backend
        .delete_message("lumen", "Trash", trash_msgs[0].uid)
        .await
        .unwrap();
    let trash_after = backend
        .list_messages("lumen", "Trash", None, None)
        .await
        .unwrap();
    assert!(trash_after.is_empty());
}
