use lauda_index::{DynamicEmbeddingProvider, EmbeddingProvider, MessageIndex};
use lauda_types::{Message, MessageEnvelope};

struct FailingProvider;

impl EmbeddingProvider for FailingProvider {
    fn embed(&self, _text: &str) -> Vec<f32> {
        vec![0.0; 384]
    }

    fn try_embed(&self, _text: &str) -> Result<Vec<f32>, String> {
        Err("falha simulada no provedor neural".to_string())
    }
}

#[test]
fn from_path_strict_fails_when_model_is_missing() {
    let res = DynamicEmbeddingProvider::from_path_strict("/tmp/lauda_modelo_inexistente_149");
    assert!(
        res.is_err(),
        "from_path_strict nunca deve retornar Ok(Fallback) quando modelo nao existe"
    );
}

#[test]
fn index_message_semantic_strict_aborts_without_partial_vectors_on_error() {
    let msg = Message {
        envelope: MessageEnvelope {
            uid: 42,
            subject: "Assunto de teste".to_string(),
            sender: "alice@example.com".to_string(),
            date: "2026-12-07T01:00:00Z".to_string(),
            cc: None,
            has_attachments: false,
            is_read: false,
            is_flagged: false,
            crypto_meta: None,
        },
        txt_auto: Some("Corpo da mensagem para indexacao estrita.".to_string()),
        txt_original: None,
        html_sanitized: None,
        attachments: vec![],
    };

    let mut index = MessageIndex::new();
    let res = index.index_message_semantic_strict("INBOX", &msg, &FailingProvider);
    assert!(res.is_err(), "Deveria propagar erro do provider");

    if let Some(doc) = index.documents().get(&42) {
        assert!(
            doc.segment_embeddings.is_empty(),
            "Nao pode persistir segment_embeddings parciais ou nulos apos falha"
        );
    }
}

struct FailOnSecondCallProvider(std::sync::atomic::AtomicUsize);

impl EmbeddingProvider for FailOnSecondCallProvider {
    fn embed(&self, _text: &str) -> Vec<f32> {
        vec![0.0; 384]
    }

    fn try_embed(&self, _text: &str) -> Result<Vec<f32>, String> {
        let count = self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if count == 0 {
            Ok(vec![1.0; 384])
        } else {
            Err("falha simulada no segundo segmento".to_string())
        }
    }
}

#[test]
fn mutation_partial_segment_failure_leaves_no_partial_embeddings() {
    let msg = Message {
        envelope: MessageEnvelope {
            uid: 99,
            subject: "Assunto".to_string(),
            sender: "bob@example.com".to_string(),
            date: "2026-12-07T01:00:00Z".to_string(),
            cc: None,
            has_attachments: false,
            is_read: false,
            is_flagged: false,
            crypto_meta: None,
        },
        txt_auto: Some(
            "Primeiro paragrafo valido.\n\nSegundo paragrafo que vai falhar.".to_string(),
        ),
        txt_original: None,
        html_sanitized: None,
        attachments: vec![],
    };

    let mut index = MessageIndex::new();
    let provider = FailOnSecondCallProvider(std::sync::atomic::AtomicUsize::new(0));
    let res = index.index_message_semantic_strict("INBOX", &msg, &provider);
    assert!(res.is_err());
    assert!(
        index
            .documents()
            .get(&99)
            .is_none_or(|d| d.segment_embeddings.is_empty()),
        "Mutacao falhou: gravou vetores parciais no documento"
    );
}
