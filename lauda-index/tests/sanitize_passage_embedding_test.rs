use lauda_index::{EmbeddingProvider, MessageIndex, sanitize_passage_for_embedding};
use lauda_types::{Message, MessageEnvelope};
use std::sync::Mutex;

struct RecordingProvider {
    recorded: Mutex<Vec<String>>,
}

impl RecordingProvider {
    fn new() -> Self {
        Self {
            recorded: Mutex::new(Vec::new()),
        }
    }
}

impl EmbeddingProvider for RecordingProvider {
    fn embed(&self, text: &str) -> Vec<f32> {
        self.recorded.lock().unwrap().push(text.to_string());
        vec![1.0; 384]
    }
}

#[test]
fn sanitize_removes_http_and_https_urls_and_invisible_chars() {
    let raw = "Confira oferta <https://u28085559.ct.sendgrid.net/ls/click?upn=abc123> \u{200c}\u{200b} até sexta (http://click.pan.com.vc/?qs=xyz)!";
    let clean = sanitize_passage_for_embedding(raw);
    assert_eq!(clean, "Confira oferta até sexta!");
}

#[test]
fn sanitize_returns_empty_for_url_only_segment() {
    let raw = "  <https://substack.com/redirect/9cd52262-4260-4a8e-9462>\u{200b}\u{feff}  ";
    assert_eq!(sanitize_passage_for_embedding(raw), "");
}

#[test]
fn index_message_semantic_strict_strips_urls_and_skips_url_only_segments_preserving_bm25() {
    let msg = Message {
        envelope: MessageEnvelope {
            uid: 77,
            subject: "Oferta Rust".to_string(),
            sender: "news@rust.example".to_string(),
            date: "2026-12-07T05:00:00Z".to_string(),
            cc: None,
            has_attachments: false,
            is_read: false,
            is_flagged: false,
            crypto_meta: None,
            ..Default::default()
        },
        txt_auto: Some(
            "https://tracking.example.com/only-link?token=abcdef\n\nDesconto de 40% em cursos Rust https://promo.example.com/deal"
                .to_string(),
        ),
        txt_original: None,
        html_sanitized: None,
        attachments: vec![],
    };

    let provider = RecordingProvider::new();
    let mut index = MessageIndex::new();
    index
        .index_message_semantic_strict("INBOX", &msg, &provider)
        .expect("indexacao estrita");

    let calls = provider.recorded.lock().unwrap();
    assert!(!calls.is_empty(), "Deveria vetorizar o segmento textual");
    for sent in calls.iter() {
        assert!(
            !sent.contains("https://") && !sent.contains("tracking.example.com"),
            "Nenhuma URL deve chegar ao EmbeddingProvider: {sent}"
        );
    }

    // BM25 continua encontrando termos originais da mensagem
    let bm25_hits = index.search("tracking");
    assert!(
        bm25_hits.contains(&77),
        "BM25 deve preservar os tokens originais da mensagem"
    );
}

#[test]
fn mutation_sync_index_message_semantic_also_sanitizes_urls() {
    let msg = Message {
        envelope: MessageEnvelope {
            uid: 88,
            subject: "Fatura".to_string(),
            sender: "fin@example.com".to_string(),
            date: "2026-12-07T05:00:00Z".to_string(),
            cc: None,
            has_attachments: false,
            is_read: false,
            is_flagged: false,
            crypto_meta: None,
            ..Default::default()
        },
        txt_auto: Some("Pague aqui https://pay.example.com/123456".to_string()),
        txt_original: None,
        html_sanitized: None,
        attachments: vec![],
    };

    let provider = RecordingProvider::new();
    let mut index = MessageIndex::new();
    index.index_message_semantic("INBOX", &msg, &provider);

    let calls = provider.recorded.lock().unwrap();
    assert!(!calls.is_empty());
    assert!(calls.iter().all(|s| !s.contains("https://")));
}
