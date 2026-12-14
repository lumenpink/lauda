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
    msg_full(
        uid,
        sender,
        subject,
        body,
        "2026-12-01T10:00:00Z",
        false,
        false,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
fn msg_full(
    uid: u32,
    sender: &str,
    subject: &str,
    body: &str,
    date: &str,
    is_read: bool,
    is_flagged: bool,
    has_attachments: bool,
) -> Message {
    Message {
        envelope: MessageEnvelope {
            uid,
            subject: subject.to_string(),
            sender: sender.to_string(),
            date: date.to_string(),
            cc: None,
            has_attachments,
            is_read,
            is_flagged,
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

/// Expansão do #192 (pedido da Lumen): filtros de data `since:`/`before:`
/// aplicados na recuperação. Antes da correção, `since:2026-01-01` virava
/// termo livre e retornava documentos por coincidência de tokens.
fn dated_corpus() -> Vec<Message> {
    vec![
        msg_full(
            1,
            "ana@exemplo.com",
            "Relatório anual",
            "Segue o relatório anual da equipe.",
            "2025-12-31T10:00:00Z",
            false,
            false,
            false,
        ),
        msg_full(
            2,
            "ana@exemplo.com",
            "Relatório de janeiro",
            "Segue o relatório de janeiro da equipe.",
            "2026-01-01T00:00:00Z",
            false,
            false,
            false,
        ),
        msg_full(
            3,
            "ana@exemplo.com",
            "Relatório de junho",
            "Segue o relatório de junho da equipe.",
            "2026-06-15T10:00:00Z",
            false,
            false,
            false,
        ),
    ]
}

#[test]
fn since_filter_alone_returns_docs_from_date_on() {
    let (_t, store) = store_with(&dated_corpus());
    let results = search(&store, "since:2026-01-01", 50);
    assert_eq!(
        results,
        vec![3, 2],
        "since: sozinho retorna os documentos do dia em diante, por recência; obtido: {results:?}"
    );
}

#[test]
fn before_filter_alone_returns_docs_before_date() {
    let (_t, store) = store_with(&dated_corpus());
    let results = search(&store, "before:2026-01-01", 50);
    assert_eq!(
        results,
        vec![1],
        "before: sozinho retorna só documentos anteriores ao dia; obtido: {results:?}"
    );
}

#[test]
fn since_before_interval_combined() {
    let (_t, store) = store_with(&dated_corpus());
    let results = search(&store, "since:2026-01-01 before:2026-06-01", 50);
    assert_eq!(
        results,
        vec![2],
        "intervalo [since, before) retorna só o documento de janeiro; obtido: {results:?}"
    );
}

/// Combinação pedida no #192: `from:x since:DATA texto` — os três filtros
/// juntos restringem a recuperação.
#[test]
fn from_since_and_free_text_combined() {
    let messages = vec![
        msg_full(
            1,
            "ana@exemplo.com",
            "Relatório mensal",
            "Segue o relatório mensal consolidado da equipe.",
            "2026-03-01T10:00:00Z",
            false,
            false,
            false,
        ),
        msg_full(
            2,
            "ana@exemplo.com",
            "Relatório antigo",
            "Segue o relatório mensal consolidado da equipe.",
            "2025-03-01T10:00:00Z",
            false,
            false,
            false,
        ),
        msg_full(
            3,
            "bruno@exemplo.com",
            "Relatório mensal",
            "Segue o relatório mensal consolidado da equipe.",
            "2026-03-01T10:00:00Z",
            false,
            false,
            false,
        ),
        msg_full(
            4,
            "ana@exemplo.com",
            "Festa de aniversário",
            "Venha comemorar com bolo, música e churrasco no sábado.",
            "2026-03-01T10:00:00Z",
            false,
            false,
            false,
        ),
    ];
    let (_t, store) = store_with(&messages);
    let results = search(
        &store,
        "from:ana@exemplo.com since:2026-01-01 relatorio",
        50,
    );
    assert_eq!(
        results,
        vec![1],
        "só o relatório de 2026 da ana casa os três critérios; obtido: {results:?}"
    );
}

/// Negação de filtro estrutural: `-from:` exclui o remetente da recuperação.
/// Antes da correção, a cláusula `Not(From)` era ignorada pelo conjunto de
/// filtros e o documento excluído voltava pelo canal léxico.
#[test]
fn negated_from_excludes_sender() {
    let messages = vec![
        msg(
            1,
            "spam@exemplo.com",
            "Fatura imperdível",
            "Sua fatura chegou, pague agora mesmo.",
        ),
        msg(
            2,
            "banco@exemplo.com",
            "Fatura do cartão",
            "Sua fatura do cartão fechou neste mês.",
        ),
    ];
    let (_t, store) = store_with(&messages);
    let results = search(&store, "-from:spam@exemplo.com fatura", 50);
    assert_eq!(
        results,
        vec![2],
        "-from: deve excluir o remetente negado; obtido: {results:?}"
    );
}

/// Confirmação pós-#193: `subject:` sozinho retorna só assuntos que casam.
#[test]
fn subject_filter_alone() {
    let messages = vec![
        msg(1, "ana@exemplo.com", "Matrícula 2027.1", "Período aberto."),
        msg(2, "ana@exemplo.com", "Biblioteca", "Horário da biblioteca."),
        msg(
            3,
            "bruno@exemplo.com",
            "Matrícula especial",
            "Turma especial.",
        ),
    ];
    let (_t, store) = store_with(&messages);
    let mut results = search(&store, "subject:matricula", 50);
    results.sort_unstable();
    assert_eq!(
        results,
        vec![1, 3],
        "subject: filtra pelo assunto; obtido: {results:?}"
    );
}

/// Confirmação pós-#193: `has:attachment` sozinho retorna só quem tem anexo.
#[test]
fn has_attachment_filter_alone() {
    let messages = vec![
        msg_full(
            1,
            "ana@exemplo.com",
            "Com anexo",
            "Segue o arquivo combinado.",
            "2026-12-01T10:00:00Z",
            false,
            false,
            true,
        ),
        msg_full(
            2,
            "ana@exemplo.com",
            "Sem anexo",
            "Só texto, sem arquivo.",
            "2026-12-01T10:00:00Z",
            false,
            false,
            false,
        ),
    ];
    let (_t, store) = store_with(&messages);
    let results = search(&store, "has:attachment", 50);
    assert_eq!(
        results,
        vec![1],
        "has:attachment retorna só documentos com anexo; obtido: {results:?}"
    );
}

/// Confirmação pós-#193: `is:read`, `is:unread` e `is:flagged` sozinhos.
#[test]
fn is_read_unread_flagged_filters() {
    let messages = vec![
        msg_full(
            1,
            "ana@exemplo.com",
            "Lida e marcada",
            "Primeira mensagem.",
            "2026-12-01T10:00:00Z",
            true,
            true,
            false,
        ),
        msg_full(
            2,
            "ana@exemplo.com",
            "Não lida",
            "Segunda mensagem.",
            "2026-12-01T10:00:00Z",
            false,
            false,
            false,
        ),
        msg_full(
            3,
            "ana@exemplo.com",
            "Lida simples",
            "Terceira mensagem.",
            "2026-12-01T10:00:00Z",
            true,
            false,
            false,
        ),
    ];
    let (_t, store) = store_with(&messages);

    let mut read = search(&store, "is:read", 50);
    read.sort_unstable();
    assert_eq!(read, vec![1, 3], "is:read; obtido: {read:?}");

    let unread = search(&store, "is:unread", 50);
    assert_eq!(unread, vec![2], "is:unread; obtido: {unread:?}");

    let flagged = search(&store, "is:flagged", 50);
    assert_eq!(flagged, vec![1], "is:flagged; obtido: {flagged:?}");
}

/// Expansão do #192: filtros de destinatário `to:`/`cc:`. Antes da
/// correção, o índice não tinha coluna de destinatários e a cláusula `To`
/// era ignorada na recuperação (`cc:` nem cláusula era).
fn msg_to_cc(
    uid: u32,
    sender: &str,
    subject: &str,
    body: &str,
    to: Option<&str>,
    cc: Option<&str>,
) -> Message {
    let mut m = msg(uid, sender, subject, body);
    m.envelope.to = to.map(str::to_string);
    m.envelope.cc = cc.map(str::to_string);
    m
}

fn recipient_corpus() -> Vec<Message> {
    vec![
        msg_to_cc(
            1,
            "remetente@exemplo.com",
            "Convite",
            "Você foi convidado para a reunião de amanhã.",
            Some("Ana <ana@exemplo.com>"),
            None,
        ),
        msg_to_cc(
            2,
            "remetente@exemplo.com",
            "Convite da equipe",
            "Você foi convidado para a reunião de amanhã.",
            Some("Ana <ana@exemplo.com>, Bruno <bruno@exemplo.com>"),
            None,
        ),
        msg_to_cc(
            3,
            "remetente@exemplo.com",
            "Ata da reunião",
            "Segue a ata da reunião de ontem.",
            Some("Carol <carol@exemplo.com>"),
            Some("Ana <ana@exemplo.com>"),
        ),
    ]
}

#[test]
fn to_filter_alone_finds_recipients_including_second_position() {
    let (_t, store) = store_with(&recipient_corpus());

    let mut ana = search(&store, "to:ana@exemplo.com", 50);
    ana.sort_unstable();
    assert_eq!(
        ana,
        vec![1, 2],
        "to: casa os documentos endereçados à ana (não o que só a copia); obtido: {ana:?}"
    );

    // Bruno é o SEGUNDO destinatário do documento 2: com a formatação de
    // só-primeiro-endereço ele nunca casaria.
    let bruno = search(&store, "to:bruno@exemplo.com", 50);
    assert_eq!(
        bruno,
        vec![2],
        "to: casa destinatário em segunda posição na lista; obtido: {bruno:?}"
    );
}

#[test]
fn cc_filter_alone_and_separate_from_to() {
    let (_t, store) = store_with(&recipient_corpus());

    let ana_cc = search(&store, "cc:ana@exemplo.com", 50);
    assert_eq!(
        ana_cc,
        vec![3],
        "cc: casa só quem está em cópia; obtido: {ana_cc:?}"
    );

    let carol_cc = search(&store, "cc:carol@exemplo.com", 50);
    assert!(
        carol_cc.is_empty(),
        "carol é To do documento 3, não Cc: cc: não pode casar; obtido: {carol_cc:?}"
    );
}

#[test]
fn to_filter_with_free_text_restricts_retrieval() {
    let (_t, store) = store_with(&recipient_corpus());
    let results = search(&store, "to:bruno@exemplo.com reuniao", 50);
    assert_eq!(
        results,
        vec![2],
        "to: + texto livre retorna só o documento do destinatário sobre o tema; obtido: {results:?}"
    );
}

/// Aliases `after:`/`until:` ponta a ponta no pipeline (o parser é coberto
/// em lauda-index; aqui é a recuperação de verdade).
#[test]
fn after_until_aliases_filter_by_date() {
    let (_t, store) = store_with(&dated_corpus());
    let results = search(&store, "after:2026-01-01 until:2026-06-01", 50);
    assert_eq!(
        results,
        vec![2],
        "after:/until: equivalem a since:/before:; obtido: {results:?}"
    );
}
