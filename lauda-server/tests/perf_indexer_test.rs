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
        segment_embeddings: Vec::new(),
    };
    store.save_document("INBOX", &doc, 0).unwrap();
    // Sem thread_id ainda -> backfill deve atualizar 1 linha
    assert_eq!(store.backfill_threads().unwrap(), 1);
    // Segunda chamada com tudo preenchido -> pula imediatamente sem varredura (0)
    assert_eq!(store.backfill_threads().unwrap(), 0);
}
