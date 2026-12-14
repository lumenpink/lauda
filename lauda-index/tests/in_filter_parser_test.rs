use lauda_index::{QueryClause, parse_query};

#[test]
fn in_filter_parses_to_dedicated_clause() {
    let q = parse_query("in:sent contrato");
    assert!(
        q.clauses
            .contains(&QueryClause::InMailbox("sent".to_string())),
        "in:sent deve virar InMailbox, não termo livre: {:?}",
        q.clauses
    );
    assert!(
        q.clauses
            .contains(&QueryClause::Term("contrato".to_string())),
        "o termo livre continua termo: {:?}",
        q.clauses
    );
}

#[test]
fn in_all_and_negated_in_parse() {
    let q = parse_query("in:all relatorio");
    assert!(
        q.clauses
            .contains(&QueryClause::InMailbox("all".to_string()))
    );

    let q = parse_query("-in:trash relatorio");
    assert!(
        q.clauses
            .contains(&QueryClause::Not(Box::new(QueryClause::InMailbox(
                "trash".to_string()
            )))),
        "-in: deve virar Not(InMailbox): {:?}",
        q.clauses
    );
}
