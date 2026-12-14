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
