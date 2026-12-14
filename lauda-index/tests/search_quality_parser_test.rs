//! Reprodução do defeito 3 do #192: a heurística de linguagem natural
//! "de <autor>" disparava no meio da consulta e transformava substantivo
//! comum em filtro de remetente (ex.: "recuperação de senha conta" virava
//! `From("senha")`, zerando a busca na etapa de filtros).

use lauda_index::{QueryClause, parse_query};

fn from_values(q: &lauda_index::Query) -> Vec<String> {
    q.clauses
        .iter()
        .filter_map(|c| match c {
            QueryClause::From(v) => Some(v.clone()),
            _ => None,
        })
        .collect()
}

fn term_values(q: &lauda_index::Query) -> Vec<String> {
    q.clauses
        .iter()
        .filter_map(|c| match c {
            QueryClause::Term(t) => Some(t.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn recuperacao_de_senha_conta_nao_vira_filtro_de_remetente() {
    let q = parse_query("recuperação de senha conta");
    assert!(
        from_values(&q).is_empty(),
        "'de senha' no meio da frase não pode virar From; cláusulas: {:?}",
        q.clauses
    );
    let terms = term_values(&q);
    for expected in ["recuperacao", "senha", "conta"] {
        assert!(
            terms.iter().any(|t| t == expected),
            "termo '{expected}' deveria permanecer como termo livre; termos: {terms:?}"
        );
    }
}

#[test]
fn de_no_inicio_continua_sendo_remetente() {
    // Comportamento intencional pré-existente (natural_language_query_test):
    // "de lisiane sobre trabalhos dos alunos" extrai From("lisiane").
    let q = parse_query("de lisiane sobre trabalhos dos alunos");
    assert_eq!(from_values(&q), vec!["lisiane".to_string()]);
}

#[test]
fn de_apos_substantivo_de_mensagem_continua_sendo_remetente() {
    let q = parse_query("emails de lisiane sobre trabalhos");
    assert_eq!(from_values(&q), vec!["lisiane".to_string()]);
}

#[test]
fn de_generico_no_meio_da_frase_e_stop_word_inofensiva() {
    let q = parse_query("resultado de exame de sangue");
    assert!(
        from_values(&q).is_empty(),
        "'resultado de exame' não é remetente; cláusulas: {:?}",
        q.clauses
    );
    let terms = term_values(&q);
    for expected in ["resultado", "exame", "sangue"] {
        assert!(terms.iter().any(|t| t == expected));
    }
}

/// Expansão do #192: cláusulas de destinatário e de data no parser.
/// Antes da correção, `cc:` virava termo livre, `to:` era ignorado na
/// recuperação e `since:`/`before:` nem existiam como cláusulas.
#[test]
fn to_e_cc_viram_clausulas_de_destinatario() {
    let q = parse_query("to:ana@exemplo.com cc:bruno@exemplo.com");
    assert_eq!(
        q.clauses,
        vec![
            QueryClause::To("ana@exemplo.com".to_string()),
            QueryClause::Cc("bruno@exemplo.com".to_string()),
        ]
    );
}

#[test]
fn since_before_e_aliases_viram_clausulas_de_data() {
    let q = parse_query("since:2026-01-01 before:2026-06-01");
    assert_eq!(
        q.clauses,
        vec![
            QueryClause::Since("2026-01-01".to_string()),
            QueryClause::Before("2026-06-01".to_string()),
        ]
    );

    let q = parse_query("after:2026/01/01 until:2026/06/01");
    assert_eq!(
        q.clauses,
        vec![
            QueryClause::Since("2026-01-01".to_string()),
            QueryClause::Before("2026-06-01".to_string()),
        ],
        "aliases after:/until: com barras normalizam igual"
    );
}

#[test]
fn data_invalida_nao_vira_filtro_de_data() {
    for input in [
        "since:amanha",
        "since:2026-13-01",
        "before:2026-02-30",
        "after:ontem",
    ] {
        let q = parse_query(input);
        assert!(
            !q.clauses
                .iter()
                .any(|c| matches!(c, QueryClause::Since(_) | QueryClause::Before(_))),
            "'{input}' não pode virar filtro de data; cláusulas: {:?}",
            q.clauses
        );
    }
}

#[test]
fn consulta_combinada_from_since_texto() {
    let q = parse_query("from:cagr@sistemas.ufsc.br since:2026-01-01 relatorio");
    assert_eq!(
        q.clauses,
        vec![
            QueryClause::From("cagr@sistemas.ufsc.br".to_string()),
            QueryClause::Since("2026-01-01".to_string()),
            QueryClause::Term("relatorio".to_string()),
        ]
    );
}
