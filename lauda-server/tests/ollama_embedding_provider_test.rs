use axum::{Json, Router, extract::State, http::StatusCode, routing::post};
use lauda_index::{EmbeddingProvider, MessageIndex, SimpleCpuEmbeddingProvider};
use lauda_server::adapters::embedding_provider::resolve_embedding_provider_from_env;
use lauda_server::adapters::ollama_embedding::{
    OllamaEmbeddingConfig, OllamaEmbeddingProvider, OllamaPrefixMode,
};
use lauda_server::adapters::sqlite_index::SqliteIndexStore;
use lauda_types::{Message, MessageEnvelope};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tempfile::tempdir;

#[derive(Clone)]
struct MockState {
    requests: Arc<Mutex<Vec<Value>>>,
    fail_mode: Arc<Mutex<Option<&'static str>>>,
    dim: usize,
}

async fn mock_embed(
    State(state): State<MockState>,
    Json(payload): Json<Value>,
) -> (StatusCode, Json<Value>) {
    state.requests.lock().unwrap().push(payload);
    if let Some(mode) = *state.fail_mode.lock().unwrap() {
        return match mode {
            "http_500" => (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": "ollama internal error"})),
            ),
            "empty" => (StatusCode::OK, Json(json!({"embeddings": []}))),
            "zero_vec" => (
                StatusCode::OK,
                Json(json!({"embeddings": [vec![0.0f32; state.dim]]})),
            ),
            _ => (StatusCode::BAD_REQUEST, Json(json!({}))),
        };
    }
    let mut vec = vec![0.0f32; state.dim];
    vec[0] = 3.0;
    vec[1] = 4.0;
    (StatusCode::OK, Json(json!({"embeddings": [vec]})))
}

async fn spawn_mock_ollama(dim: usize) -> (String, MockState) {
    let state = MockState {
        requests: Arc::new(Mutex::new(Vec::new())),
        fail_mode: Arc::new(Mutex::new(None)),
        dim,
    };
    let app = Router::new()
        .route("/api/embed", post(mock_embed))
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock ollama");
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{}", addr), state)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ollama_provider_embeds_normalizes_l2_and_respects_keep_alive_and_prefix_mode() {
    let (url, state) = spawn_mock_ollama(1024).await;

    let provider = OllamaEmbeddingProvider::new(OllamaEmbeddingConfig {
        base_url: url.clone(),
        model: "bge-m3".to_string(),
        keep_alive: "2m".to_string(),
        prefix_mode: OllamaPrefixMode::None,
        dim: Some(1024),
        timeout_secs: 10,
    })
    .expect("criar provider");

    let vec = provider
        .try_embed_passage("fatura do cartao")
        .expect("embed passage");
    assert_eq!(vec.len(), 1024);
    let norm: f32 = vec.iter().map(|x| x * x).sum::<f32>().sqrt();
    assert!(
        (norm - 1.0).abs() < 1e-4,
        "Vetor deve ser normalizado L2: {norm}"
    );
    assert!((vec[0] - 0.6).abs() < 1e-4);
    assert!((vec[1] - 0.8).abs() < 1e-4);

    let reqs = state.requests.lock().unwrap();
    assert_eq!(reqs[0]["model"], "bge-m3");
    assert_eq!(reqs[0]["input"], "fatura do cartao");
    assert_eq!(reqs[0]["keep_alive"], "2m");
    drop(reqs);

    let e5_provider = OllamaEmbeddingProvider::new(OllamaEmbeddingConfig {
        base_url: url,
        model: "multilingual-e5-small".to_string(),
        keep_alive: "1m".to_string(),
        prefix_mode: OllamaPrefixMode::E5,
        dim: Some(1024),
        timeout_secs: 10,
    })
    .expect("criar e5 provider");
    let _ = e5_provider.try_embed_query("busca").expect("query");
    let reqs = state.requests.lock().unwrap();
    assert_eq!(reqs[1]["input"], "query: busca");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ollama_provider_propagates_http_and_empty_errors_without_zero_fallback() {
    let (url, state) = spawn_mock_ollama(1024).await;
    let provider = OllamaEmbeddingProvider::new(OllamaEmbeddingConfig {
        base_url: url,
        model: "bge-m3".to_string(),
        keep_alive: "2m".to_string(),
        prefix_mode: OllamaPrefixMode::None,
        dim: Some(1024),
        timeout_secs: 10,
    })
    .expect("criar provider");

    *state.fail_mode.lock().unwrap() = Some("http_500");
    assert!(provider.try_embed("teste").is_err());

    *state.fail_mode.lock().unwrap() = Some("empty");
    assert!(provider.try_embed("teste").is_err());

    *state.fail_mode.lock().unwrap() = Some("zero_vec");
    assert!(
        provider.try_embed("teste").is_err(),
        "Mutacao: vetor todo zero deve retornar Err em vez de dividir por zero ou passar"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resolve_embedding_provider_discovers_1024d_and_triggers_purge_on_384d_index() {
    let (url, _state) = spawn_mock_ollama(1024).await;

    let provider = resolve_embedding_provider_from_env(
        Some("ollama"),
        Some(&url),
        Some("bge-m3"),
        Some("2m"),
        None,
        None,
        None,
    )
    .expect("resolver provider ollama");
    assert_eq!(provider.embedding_dim(), 1024);

    let temp = tempdir().expect("tempdir");
    let store = SqliteIndexStore::open(temp.path().join("idx.db")).expect("open sqlite");

    let msg = Message {
        envelope: MessageEnvelope {
            uid: 10,
            subject: "Teste".to_string(),
            sender: "a@b.c".to_string(),
            date: "2026-12-07T06:00:00Z".to_string(),
            cc: None,
            has_attachments: false,
            is_read: false,
            is_flagged: false,
            crypto_meta: None,
            ..Default::default()
        },
        txt_auto: Some("Corpo de teste".to_string()),
        txt_original: None,
        html_sanitized: None,
        attachments: vec![],
    };
    let mut idx = MessageIndex::new();
    idx.index_message_semantic("INBOX", &msg, &SimpleCpuEmbeddingProvider);
    store
        .save_document("INBOX", idx.documents().get(&10).unwrap(), 0)
        .unwrap();

    let purged = store
        .purge_mismatched_dimensions(provider.embedding_dim())
        .unwrap();
    assert_eq!(
        purged, 1,
        "Documento 384d antigo deve ser expurgado para 1024d"
    );
}
