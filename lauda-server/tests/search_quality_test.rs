//! Reprodução dos defeitos 1, 2 e 3 do #192 no pipeline híbrido de produção
//! (`SqliteIndexStore::search_hybrid_with_provider`).
//!
//! - Defeito 1: filtro `from:` aplicado só depois da fusão RRF, sobre o
//!   top-50 fundido — remetente fora do top-50 retorna 0.
//! - Defeito 2: canal semântico sem piso de relevância — gibberish retorna
//!   vizinhos semânticos.
//! - Defeito 3: "recuperação de senha conta" zerava por causa do parser
//!   (ver search_quality_parser_test em lauda-index).

use tempfile::tempdir;

use lauda_index::{MessageIndex, SimpleCpuEmbeddingProvider};
use lauda_server::adapters::sqlite_index::SqliteIndexStore;
use lauda_types::{Message, MessageEnvelope};

fn msg(uid: u32, sender: &str, subject: &str, body: &str) -> Message {
    Message {
        envelope: MessageEnvelope {
            uid,
            subject: subject.to_string(),
            sender: sender.to_string(),
            date: "2026-12-01T10:00:00Z".to_string(),
            cc: None,
            has_attachments: false,
            is_read: false,
            is_flagged: false,
            crypto_meta: None,
            ..Default::default()
        },
        txt_auto: Some(body.to_string()),
        txt_original: None,
        html_sanitized: None,
        attachments: vec![],
    }
}

fn store_with(messages: &[Message]) -> (tempfile::TempDir, SqliteIndexStore) {
    let temp = tempdir().expect("tempdir");
    let store = SqliteIndexStore::open(temp.path().join("search_quality.db")).expect("abrir store");
    let provider = SimpleCpuEmbeddingProvider;
    let mut idx = MessageIndex::new();
    for m in messages {
        idx.index_message_semantic("INBOX", m, &provider);
    }
    for doc in idx.documents().values() {
        store.save_document("INBOX", doc, 0).expect("salvar doc");
    }
    (temp, store)
}

fn search(store: &SqliteIndexStore, query: &str, limit: usize) -> Vec<u32> {
    let provider = SimpleCpuEmbeddingProvider;
    store
        .search_hybrid_with_provider("INBOX", query, limit, &provider)
        .expect("busca híbrida")
        .iter()
        .map(|e| e.uid)
        .collect()
}

/// Defeito 1: 60 documentos de outro remetente saturam o top-50 fundido com
/// os tokens do endereço (`cagr`, `sistemas`, `ufsc`, `br`); os 3 documentos
/// reais de cagr@sistemas.ufsc.br ficam fora e o pós-filtro zera tudo.
#[test]
fn from_filter_alone_finds_sender_beyond_fused_top50() {
    let mut messages = Vec::new();
    for i in 0..60u32 {
        messages.push(msg(
            100 + i,
            "boletins@camara.gov.br",
            &format!("Informativo {i} sobre cagr e sistemas"),
            "cagr sistemas ufsc br cagr sistemas ufsc br cagr sistemas ufsc br \
             informacoes sobre o cagr e os sistemas da ufsc no portal br",
        ));
    }
    messages.push(msg(
        1,
        "cagr@sistemas.ufsc.br",
        "Matrícula 2027.1",
        "Período de matrícula aberto no CAGR para o próximo semestre.",
    ));
    messages.push(msg(
        2,
        "cagr@sistemas.ufsc.br",
        "Biblioteca universitária",
        "Horário de funcionamento da biblioteca no recesso.",
    ));
    messages.push(msg(
        3,
        "cagr@sistemas.ufsc.br",
        "Estágio obrigatório",
        "Documentos necessários para o estágio obrigatório.",
    ));

    let (_t, store) = store_with(&messages);
    let results = search(&store, "from:cagr@sistemas.ufsc.br", 50);
    let mut sorted = results.clone();
    sorted.sort_unstable();
    assert_eq!(
        sorted,
        vec![1, 2, 3],
        "from: sozinho deve retornar exatamente os 3 documentos do remetente; obtido: {results:?}"
    );
}

/// Defeito 1 (com texto livre): o filtro restringe a recuperação, não só o
/// pós-corte — `from:X matrícula` retorna só o documento de X sobre matrícula.
#[test]
fn from_filter_with_free_text_restricts_retrieval() {
    let mut messages = Vec::new();
    for i in 0..60u32 {
        messages.push(msg(
            100 + i,
            "boletins@camara.gov.br",
            &format!("Matrícula {i}"),
            "matricula matricula matricula informacoes de matricula para todos",
        ));
    }
    messages.push(msg(
        1,
        "cagr@sistemas.ufsc.br",
        "Matrícula 2027.1",
        "Período de matrícula aberto no CAGR.",
    ));
    messages.push(msg(
        2,
        "cagr@sistemas.ufsc.br",
        "Biblioteca universitária",
        "Horário da biblioteca no recesso.",
    ));

    let (_t, store) = store_with(&messages);
    let results = search(&store, "from:cagr@sistemas.ufsc.br matricula", 50);
    assert_eq!(
        results,
        vec![1],
        "só o documento de matrícula do remetente filtrado; obtido: {results:?}"
    );
}

/// Defeito 2: gibberish não pode retornar vizinhos semânticos.
#[test]
fn gibberish_query_returns_nothing() {
    let messages = vec![
        msg(
            10,
            "laboratorio@clinica.com.br",
            "Laudo de Análises Clínicas - Hemograma Completo",
            "Segue em anexo o laudo de seu hemograma completo e contagem de plaquetas.",
        ),
        msg(
            20,
            "cartao@banco.com",
            "Sua fatura de cartão de crédito fechou",
            "A fatura do seu cartão com vencimento no dia 25 está disponível para pagamento.",
        ),
        msg(
            30,
            "amigo@email.com",
            "Comemoração de 30 anos no sábado!",
            "Venha comemorar comigo meus 30 anos! Teremos bolo, música e churrasco.",
        ),
    ];
    let (_t, store) = store_with(&messages);
    let results = search(&store, "zxqwv kjhgf asdfg", 10);
    assert!(
        results.is_empty(),
        "gibberish deveria retornar vazio com piso de relevância; obtido: {results:?}"
    );
}

/// Defeito 3 (ponta a ponta): a frase que zerou ao vivo encontra o e-mail.
#[test]
fn recuperacao_de_senha_conta_finds_the_email() {
    let messages = vec![
        msg(
            10,
            "suporte@empresa.com.br",
            "Recuperação de senha",
            "Use este link para recuperar o acesso à sua conta e definir uma nova senha.",
        ),
        msg(
            20,
            "cartao@banco.com",
            "Sua fatura de cartão de crédito fechou",
            "A fatura do seu cartão com vencimento no dia 25 está disponível para pagamento.",
        ),
        msg(
            30,
            "amigo@email.com",
            "Comemoração de 30 anos no sábado!",
            "Venha comemorar comigo meus 30 anos! Teremos bolo, música e churrasco.",
        ),
    ];
    let (_t, store) = store_with(&messages);
    let results = search(&store, "recuperação de senha conta", 10);
    assert_eq!(
        results.first(),
        Some(&10),
        "o e-mail de recuperação de senha deve ser o primeiro; obtido: {results:?}"
    );
}

/// Sanidade anti-regressão: termo literal continua no topo.
#[test]
fn literal_term_still_ranks_first() {
    let messages = vec![
        msg(
            10,
            "juridico@empresa.com.br",
            "Contrato de prestação de serviços",
            "Segue o contrato assinado para sua conferência.",
        ),
        msg(
            20,
            "cartao@banco.com",
            "Sua fatura de cartão de crédito fechou",
            "A fatura do seu cartão com vencimento no dia 25 está disponível para pagamento.",
        ),
        msg(
            30,
            "amigo@email.com",
            "Comemoração de 30 anos no sábado!",
            "Venha comemorar comigo meus 30 anos! Teremos bolo, música e churrasco.",
        ),
    ];
    let (_t, store) = store_with(&messages);
    let results = search(&store, "contrato", 10);
    assert_eq!(
        results.first(),
        Some(&10),
        "'contrato' deve trazer o contrato no topo; obtido: {results:?}"
    );
}

/// Sanidade anti-regressão: busca conceitual legítima continua funcionando
/// mesmo com o piso de relevância.
#[test]
fn conceptual_query_still_works_with_floor() {
    let messages = vec![
        msg(
            10,
            "laboratorio@clinica.com.br",
            "Laudo de Análises Clínicas - Hemograma Completo",
            "Segue em anexo o laudo de seu hemograma completo e contagem de plaquetas.",
        ),
        msg(
            20,
            "cartao@banco.com",
            "Sua fatura de cartão de crédito fechou",
            "A fatura do seu cartão com vencimento no dia 25 está disponível para pagamento.",
        ),
    ];
    let (_t, store) = store_with(&messages);
    let results = search(&store, "resultado de exame de sangue", 10);
    assert_eq!(
        results.first(),
        Some(&10),
        "busca conceitual deve manter o laudo no topo; obtido: {results:?}"
    );
}
