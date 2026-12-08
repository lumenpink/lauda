use std::collections::{HashMap, HashSet};
use std::path::Path;

use lauda_index::IndexedDoc;
use lauda_server::adapters::maildir::MaildirBackend;
use lauda_server::adapters::sqlite_index::SqliteIndexStore;
use urupema::domain::SegmentKind;

#[test]
fn test_maildir_watcher_ignores_sqlite_and_tmp_events() {
    assert!(!MaildirBackend::is_relevant_maildir_event_path(Path::new(
        "/var/mail/lumen.pink/hi/.lauda_index.db"
    )));
    assert!(!MaildirBackend::is_relevant_maildir_event_path(Path::new(
        "/var/mail/lumen.pink/hi/.lauda_index.db-wal"
    )));
    assert!(!MaildirBackend::is_relevant_maildir_event_path(Path::new(
        "/var/mail/lumen.pink/hi/.lauda_index.db-shm"
    )));
    assert!(!MaildirBackend::is_relevant_maildir_event_path(Path::new(
        "/var/mail/lumen.pink/hi/.lauda_tokens.db-wal"
    )));
    assert!(!MaildirBackend::is_relevant_maildir_event_path(Path::new(
        "/var/mail/lumen.pink/hi/dovecot-uidlist"
    )));
    assert!(!MaildirBackend::is_relevant_maildir_event_path(Path::new(
        "/var/mail/lumen.pink/hi/tmp/1700000.mail"
    )));
    assert!(!MaildirBackend::is_relevant_maildir_event_path(Path::new(
        "/var/mail/lumen.pink/hi/cur/.hidden"
    )));

    assert!(MaildirBackend::is_relevant_maildir_event_path(Path::new(
        "/var/mail/lumen.pink/hi/cur/1700000.mail:2,S"
    )));
    assert!(MaildirBackend::is_relevant_maildir_event_path(Path::new(
        "/var/mail/lumen.pink/hi/new/1700001.mail"
    )));
    assert!(MaildirBackend::is_relevant_maildir_event_path(Path::new(
        "/var/mail/lumen.pink/hi/.Archive/cur/1700002.mail:2,S"
    )));
}

#[test]
fn test_sqlite_preload_respects_vector_ram_cap() {
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("index.db");

    {
        let store = SqliteIndexStore::open(&db_path).unwrap();
        for uid in 1..=15u32 {
            let mut tf = HashMap::new();
            tf.insert("lauda".to_string(), 1);
            let doc = IndexedDoc {
                uid,
                mailbox: "INBOX".to_string(),
                sender: "a@2lp.in".to_string(),
                subject: format!("Msg {}", uid),
                date: "2026-12-08T10:00:00Z".to_string(),
                is_read: false,
                is_flagged: false,
                has_attachments: false,
                subject_terms: HashSet::new(),
                sender_terms: HashSet::new(),
                term_frequencies: tf,
                doc_len: 1,
                segment_embeddings: vec![(SegmentKind::Body, vec![1.0, 0.0, 0.0, 0.0])],
            };
            store.save_document("INBOX", &doc, 0).unwrap();
        }
    }

    let capped = SqliteIndexStore::open_with_max_vectors(&db_path, 5).unwrap();
    assert_eq!(capped.vector_index_len("INBOX"), 5);
    assert_eq!(capped.indexed_count("INBOX"), 15);
}
