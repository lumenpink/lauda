use lauda_index::{MessageIndex, SimpleCpuEmbeddingProvider};
use lauda_server::adapters::sqlite_index::SqliteIndexStore;
use lauda_types::{Message, MessageEnvelope};
use tempfile::tempdir;

#[test]
fn search_hybrid_fails_explicitly_when_configured_model_is_missing() {
    let temp = tempdir().expect("tempdir");
    let db_path = temp.path().join("strict_search.db");
    let store = SqliteIndexStore::open(&db_path).expect("abrir sqlite index");

    let provider = SimpleCpuEmbeddingProvider;
    let msg = Message {
        envelope: MessageEnvelope {
            uid: 1,
            subject: "Fatura de energia".to_string(),
            sender: "energia@example.com".to_string(),
            date: "2026-12-07T01:00:00Z".to_string(),
            cc: None,
            has_attachments: false,
            is_read: false,
            is_flagged: false,
            crypto_meta: None,
        },
        txt_auto: Some("Sua fatura vence dia 10.".to_string()),
        txt_original: None,
        html_sanitized: None,
        attachments: vec![],
    };

    let mut idx = MessageIndex::new();
    idx.index_message_semantic("INBOX", &msg, &provider);
    for doc in idx.documents().values() {
        store.save_document("INBOX", doc, 0).expect("salvar doc");
    }

    // Configura modelo inexistente: search_hybrid NAO pode degradar silenciosamente para SimpleCpu
    unsafe {
        std::env::set_var("LAUDA_MODEL_PATH", "/tmp/lauda_modelo_inexistente_149");
    }
    let res = store.search_hybrid("INBOX", "energia", 10);
    unsafe {
        std::env::remove_var("LAUDA_MODEL_PATH");
    }

    assert!(
        res.is_err(),
        "search_hybrid deve retornar Err quando modelo neural nao existe, em vez de usar fallback silencioso"
    );
}
