use lauda_index::{MessageIndex, SimpleCpuEmbeddingProvider};
use lauda_server::adapters::embedding_provider::resolve_embedding_provider_from_env;
use lauda_server::adapters::sqlite_index::SqliteIndexStore;
use lauda_types::{Message, MessageEnvelope};
use tempfile::tempdir;

#[test]
fn search_hybrid_fails_explicitly_when_ollama_is_unreachable() {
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
            ..Default::default()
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

    // Porta fechada no loopback garante falha imediata sem depender do Ollama real
    unsafe {
        std::env::set_var("LAUDA_OLLAMA_URL", "http://127.0.0.1:9");
        std::env::remove_var("LAUDA_OLLAMA_DIM");
    }
    let res = store.search_hybrid("INBOX", "energia", 10);
    unsafe {
        std::env::remove_var("LAUDA_OLLAMA_URL");
    }

    assert!(
        res.is_err(),
        "search_hybrid deve retornar Err quando Ollama esta inacessivel, sem usar fallback silencioso"
    );
}

#[test]
fn legacy_candle_backend_env_is_rejected_explicitly() {
    let res = resolve_embedding_provider_from_env(
        Some("candle"),
        None,
        None,
        None,
        None,
        None,
        Some("models/multilingual-e5-small"),
    );
    assert!(
        res.is_err(),
        "Backend candle removido deve retornar Err explícito"
    );
}
