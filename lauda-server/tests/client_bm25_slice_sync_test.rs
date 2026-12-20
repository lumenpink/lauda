use lauda_index::{IndexedDoc, SimpleCpuEmbeddingProvider};
use lauda_server::adapters::sqlite_index::SqliteIndexStore;
use lauda_types::{Message, MessageEnvelope};
use std::collections::HashSet;
use tempfile::tempdir;

#[test]
fn test_get_recent_slice_purges_segment_embeddings_for_client_sync() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("test_index.db");
    let store = SqliteIndexStore::open(&db_path).unwrap();
    store.init_schema().unwrap();

    // Data relativa ao relógio: a fatia é dos últimos 30 dias a contar de
    // Utc::now(); uma data fixa vira bomba de tempo quando o relógio cruza a
    // fronteira da janela (lauda#241).
    let msg_date = (chrono::Utc::now() - chrono::Duration::days(1)).to_rfc3339();

    let msg = Message {
        envelope: MessageEnvelope {
            uid: 101,
            subject: "Reunião de Alinhamento Semanal".to_string(),
            sender: "coordenacao@empresa.com".to_string(),
            date: msg_date,
            is_read: true,
            is_flagged: false,
            has_attachments: false,
            ..Default::default()
        },
        txt_auto: Some("Pauta sobre cronograma e entregas prioritárias.".to_string()),
        txt_original: None,
        html_sanitized: None,
        attachments: vec![],
    };

    let provider = SimpleCpuEmbeddingProvider;
    let mut temp_index = lauda_index::MessageIndex::new();
    temp_index.index_message_semantic("INBOX", &msg, &provider);

    let doc = temp_index.documents().get(&101).unwrap();
    assert!(
        !doc.segment_embeddings.is_empty(),
        "Documento indexado no servidor deve conter embeddings de segmentos"
    );

    store.save_document("INBOX", doc, 0).unwrap();

    // Ao exportar a fatia para sincronização com o cliente, os embeddings DEVEM ser purgados
    let slice = store.get_recent_slice("INBOX", 30).unwrap();
    assert_eq!(slice.len(), 1);
    let exported = &slice[0];

    assert!(
        exported.segment_embeddings.is_empty(),
        "Fatia exportada para o cliente DEVE conter segment_embeddings vazios para poupar banda e storage"
    );
}

#[test]
fn test_client_local_search_bm25_operates_without_embeddings() {
    let mut index = lauda_index::MessageIndex::new();
    let mut terms = std::collections::HashMap::new();
    terms.insert("diploma".to_string(), 2);
    terms.insert("universidade".to_string(), 1);

    let doc = IndexedDoc {
        uid: 50,
        mailbox: "INBOX".to_string(),
        sender: "secretaria@universidade.br".to_string(),
        subject: "Emissão de Diploma".to_string(),
        date: "2026-11-21T09:00:00Z".to_string(),
        is_read: true,
        is_flagged: false,
        has_attachments: false,
        subject_terms: HashSet::from_iter(vec!["emissao".to_string(), "diploma".to_string()]),
        sender_terms: HashSet::from_iter(vec![
            "secretaria".to_string(),
            "universidade".to_string(),
        ]),
        term_frequencies: terms,
        doc_len: 20,
        recipients_to: String::new(),
        recipients_cc: String::new(),
        segment_embeddings: Vec::new(), // Zero embeddings
    };

    index.insert_doc(doc);

    // Busca léxica local BM25 pura
    let matches = index.search("Diploma");
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0], 50);
}

#[test]
fn test_get_recent_slice_empty_range_returns_empty_vec() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("test_index_empty.db");
    let store = SqliteIndexStore::open(&db_path).unwrap();
    store.init_schema().unwrap();

    let slice = store.get_recent_slice("INBOX", 30).unwrap();
    assert!(slice.is_empty(), "Mailbox vazia deve retornar fatia vazia");
}

#[test]
fn test_client_bm25_ranking_term_frequencies_without_neural_scoring() {
    let mut index = lauda_index::MessageIndex::new();

    let mut terms_1 = std::collections::HashMap::new();
    terms_1.insert("contrato".to_string(), 1);

    let doc_1 = IndexedDoc {
        uid: 1,
        mailbox: "INBOX".to_string(),
        sender: "advogado@juridico.com".to_string(),
        subject: "Minuta de Contrato".to_string(),
        date: "2026-11-21T09:00:00Z".to_string(),
        is_read: true,
        is_flagged: false,
        has_attachments: false,
        subject_terms: HashSet::from_iter(vec!["minuta".to_string(), "contrato".to_string()]),
        sender_terms: HashSet::from_iter(vec!["advogado".to_string(), "juridico".to_string()]),
        term_frequencies: terms_1,
        doc_len: 20,
        recipients_to: String::new(),
        recipients_cc: String::new(),
        segment_embeddings: Vec::new(),
    };

    let mut terms_2 = std::collections::HashMap::new();
    terms_2.insert("contrato".to_string(), 10);

    let doc_2 = IndexedDoc {
        uid: 2,
        mailbox: "INBOX".to_string(),
        sender: "financeiro@empresa.com".to_string(),
        subject: "Contrato Assinado e Aditivo Contratual".to_string(),
        date: "2026-11-22T09:00:00Z".to_string(),
        is_read: true,
        is_flagged: false,
        has_attachments: false,
        subject_terms: HashSet::from_iter(vec![
            "contrato".to_string(),
            "assinado".to_string(),
            "aditivo".to_string(),
        ]),
        sender_terms: HashSet::from_iter(vec!["financeiro".to_string()]),
        term_frequencies: terms_2,
        doc_len: 20,
        recipients_to: String::new(),
        recipients_cc: String::new(),
        segment_embeddings: Vec::new(),
    };

    index.insert_doc(doc_1);
    index.insert_doc(doc_2);

    let matches = index.search("contrato");
    assert_eq!(matches.len(), 2);
    // doc_2 tem maior frequência do termo 'contrato' e termo no assunto com mais relevância
    assert_eq!(matches[0], 2);
    assert_eq!(matches[1], 1);
}

#[test]
fn test_get_recent_slice_window_boundary_uses_relative_dates() {
    // Guarda determinística da semântica da janela de `get_recent_slice`:
    // as datas são relativas ao relógio (nunca fixas), pros dois lados do corte.
    // Documento de 29 dias atrás entra na fatia de 30; o de 40 dias, não.
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("test_index_window.db");
    let store = SqliteIndexStore::open(&db_path).unwrap();
    store.init_schema().unwrap();

    let date_days_ago = |days_ago: i64| {
        (chrono::Utc::now() - chrono::Duration::days(days_ago)).to_rfc3339()
    };
    let mk_doc = |uid: u32, days_ago: i64| IndexedDoc {
        uid,
        mailbox: "INBOX".to_string(),
        sender: "janela@empresa.com".to_string(),
        subject: "Janela da Fatia".to_string(),
        date: date_days_ago(days_ago),
        is_read: true,
        is_flagged: false,
        has_attachments: false,
        subject_terms: HashSet::from_iter(vec!["janela".to_string()]),
        sender_terms: HashSet::from_iter(vec!["janela".to_string()]),
        term_frequencies: std::collections::HashMap::from([("janela".to_string(), 1)]),
        doc_len: 10,
        recipients_to: String::new(),
        recipients_cc: String::new(),
        segment_embeddings: Vec::new(),
    };

    store.save_document("INBOX", &mk_doc(201, 29), 0).unwrap();
    store.save_document("INBOX", &mk_doc(202, 40), 0).unwrap();

    let slice = store.get_recent_slice("INBOX", 30).unwrap();
    assert_eq!(slice.len(), 1);
    assert_eq!(slice[0].uid, 201);
}
