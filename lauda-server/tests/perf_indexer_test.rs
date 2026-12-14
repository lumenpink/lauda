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
                recipients_to: String::new(),
                recipients_cc: String::new(),
                segment_embeddings: vec![(SegmentKind::Body, vec![1.0, 0.0, 0.0, 0.0])],
            };
            store.save_document("INBOX", &doc, 0).unwrap();
        }
    }

    let capped = SqliteIndexStore::open_with_max_vectors(&db_path, 5).unwrap();
    assert_eq!(capped.vector_index_len("INBOX"), 5);
    assert_eq!(capped.indexed_count("INBOX"), 15);
}

#[test]
fn test_sqlite_default_zero_ram_vectors_and_disk_rerank() {
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("zero_ram.db");

    {
        let store = SqliteIndexStore::open(&db_path).unwrap();
        for (uid, vec) in [
            (1u32, vec![0.0, 1.0, 0.0, 0.0]),
            (2u32, vec![1.0, 0.0, 0.0, 0.0]),
        ] {
            let mut tf = HashMap::new();
            tf.insert("lauda".to_string(), 1);
            let doc = IndexedDoc {
                uid,
                mailbox: "INBOX".to_string(),
                sender: "a@2lp.in".to_string(),
                subject: format!("Doc {}", uid),
                date: "2026-12-08T10:00:00Z".to_string(),
                is_read: false,
                is_flagged: false,
                has_attachments: false,
                subject_terms: HashSet::new(),
                sender_terms: HashSet::new(),
                term_frequencies: tf,
                doc_len: 1,
                recipients_to: String::new(),
                recipients_cc: String::new(),
                segment_embeddings: vec![(SegmentKind::Body, vec)],
            };
            store.save_document("INBOX", &doc, 0).unwrap();
        }
    }

    struct FixedProvider(Vec<f32>);
    impl lauda_index::EmbeddingProvider for FixedProvider {
        fn embed(&self, _text: &str) -> Vec<f32> {
            self.0.clone()
        }
        fn try_embed_query(&self, _query: &str) -> Result<Vec<f32>, String> {
            Ok(self.0.clone())
        }
        fn try_embed_passage(&self, _passage: &str) -> Result<Vec<f32>, String> {
            Ok(self.0.clone())
        }
        fn embedding_dim(&self) -> usize {
            self.0.len()
        }
    }

    let reopened = SqliteIndexStore::open(&db_path).unwrap();
    assert_eq!(reopened.vector_index_len("INBOX"), 0);
    let results = reopened
        .search_hybrid_with_provider(
            "INBOX",
            "lauda",
            10,
            &FixedProvider(vec![1.0, 0.0, 0.0, 0.0]),
        )
        .unwrap();
    assert_eq!(results.len(), 2);
    assert_eq!(results[0].uid, 2);
}

#[test]
fn test_backfill_threads_skips_full_scan_when_no_null_thread_id() {
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("backfill_skip.db");
    let store = SqliteIndexStore::open(&db_path).unwrap();

    let doc = IndexedDoc {
        uid: 1,
        mailbox: "INBOX".to_string(),
        sender: "a@2lp.in".to_string(),
        subject: "Teste".to_string(),
        date: "2026-12-08T10:00:00Z".to_string(),
        is_read: false,
        is_flagged: false,
        has_attachments: false,
        subject_terms: HashSet::new(),
        sender_terms: HashSet::new(),
        term_frequencies: HashMap::new(),
        doc_len: 0,
        recipients_to: String::new(),
        recipients_cc: String::new(),
        segment_embeddings: Vec::new(),
    };
    store.save_document("INBOX", &doc, 0).unwrap();
    // Sem thread_id ainda -> backfill deve atualizar 1 linha
    assert_eq!(store.backfill_threads().unwrap(), 1);
    // Segunda chamada com tudo preenchido -> pula imediatamente sem varredura (0)
    assert_eq!(store.backfill_threads().unwrap(), 0);
}

#[test]
fn test_read_message_for_indexing_truncates_large_body_and_skips_attachments() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path();
    std::fs::create_dir_all(base.join("cur")).unwrap();
    std::fs::create_dir_all(base.join("new")).unwrap();
    std::fs::create_dir_all(base.join("tmp")).unwrap();

    let big_body = "palavra ".repeat(50_000); // ~400 KB
    let eml = format!(
        "From: a@2lp.in\nTo: lumen@2lp.in\nSubject: Grande\nMessage-ID: <big@2lp.in>\nMIME-Version: 1.0\nContent-Type: multipart/mixed; boundary=\"B\"\n\n--B\nContent-Type: text/plain; charset=utf-8\n\n{}\n\n--B\nContent-Type: application/octet-stream; name=\"f.bin\"\nContent-Disposition: attachment; filename=\"f.bin\"\nContent-Transfer-Encoding: base64\n\nAAAA\n\n--B--\n",
        big_body
    );
    std::fs::write(base.join("cur/1001.mail:2,S"), eml).unwrap();
    std::fs::write(base.join("dovecot-uidlist"), "3 V1 N2\n1001 :1001.mail\n").unwrap();

    let msg = MaildirBackend::read_message_for_indexing_static(base, 1001).unwrap();
    let txt = msg.txt_auto.unwrap();
    assert!(txt.len() <= 256 * 1024 + 64);
    assert!(msg.html_sanitized.is_none());
    assert!(msg.attachments.is_empty());
    assert!(msg.envelope.has_attachments);
}

#[test]
fn test_sqlite_list_threads_groups_and_paginates() {
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("threads_sql.db");
    let store = SqliteIndexStore::open(&db_path).unwrap();

    for (uid, tid, sender, date, is_read) in [
        (1u32, "t1", "alice@2lp.in", "2026-12-01T10:00:00Z", true),
        (2u32, "t1", "bob@2lp.in", "2026-12-01T11:00:00Z", false),
        (3u32, "t2", "carol@2lp.in", "2026-12-02T10:00:00Z", false),
    ] {
        let doc = IndexedDoc {
            uid,
            mailbox: "INBOX".to_string(),
            sender: sender.to_string(),
            subject: format!("Sub {}", tid),
            date: date.to_string(),
            is_read,
            is_flagged: false,
            has_attachments: false,
            subject_terms: HashSet::new(),
            sender_terms: HashSet::new(),
            term_frequencies: HashMap::new(),
            doc_len: 0,
            recipients_to: String::new(),
            recipients_cc: String::new(),
            segment_embeddings: Vec::new(),
        };
        store.save_document("INBOX", &doc, 0).unwrap();
        store
            .save_thread_metadata("INBOX", uid, None, None, &[], tid)
            .unwrap();
    }

    let page1 = store.list_threads("INBOX", 1, 0).unwrap();
    assert_eq!(page1.len(), 1);
    assert_eq!(page1[0].thread_id, "t2");

    let all = store.list_threads("INBOX", 10, 0).unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(all[1].thread_id, "t1");
    assert_eq!(all[1].count, 2);
    assert_eq!(all[1].unread_count, 1);
    assert_eq!(all[1].participants.len(), 2);
}

#[tokio::test]
async fn test_search_empty_query_is_bounded_and_get_thread_404_fast() {
    use lauda_server::domain::ports::MailBackend;

    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path();
    std::fs::create_dir_all(base.join("cur")).unwrap();
    std::fs::create_dir_all(base.join("new")).unwrap();
    std::fs::create_dir_all(base.join("tmp")).unwrap();

    let eml = "From: a@2lp.in\nTo: lumen@2lp.in\nSubject: Msg\nMessage-ID: <m1@2lp.in>\nDate: Mon, 01 Dec 2026 10:00:00 +0000\n\nOi\n";
    std::fs::write(base.join("cur/1001.mail:2,S"), eml).unwrap();
    std::fs::write(base.join("dovecot-uidlist"), "3 V1 N2\n1001 :1001.mail\n").unwrap();

    let backend = MaildirBackend::new(base);
    backend.sync_all_mailboxes_once().await;

    let res = backend
        .search_messages("lumen", "INBOX", "   ")
        .await
        .unwrap();
    assert_eq!(res.messages.len(), 1);

    let err = backend
        .get_thread("lumen", "thread-inexistente")
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        lauda_server::domain::ports::BackendError::NotFound(_)
    ));
}

#[test]
fn test_get_recent_slice_respects_limit() {
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("slice_limit.db");
    let store = SqliteIndexStore::open(&db_path).unwrap();

    for uid in 1..=10u32 {
        let doc = IndexedDoc {
            uid,
            mailbox: "INBOX".to_string(),
            sender: "a@2lp.in".to_string(),
            subject: format!("Msg {}", uid),
            date: chrono::Utc::now().to_rfc3339(),
            is_read: false,
            is_flagged: false,
            has_attachments: false,
            subject_terms: HashSet::new(),
            sender_terms: HashSet::new(),
            term_frequencies: HashMap::new(),
            doc_len: 0,
            recipients_to: String::new(),
            recipients_cc: String::new(),
            segment_embeddings: Vec::new(),
        };
        store.save_document("INBOX", &doc, 0).unwrap();
    }

    let slice = store.get_recent_slice_with_limit("INBOX", 90, 4).unwrap();
    assert_eq!(slice.len(), 4);
    assert_eq!(slice[0].uid, 10);
}
