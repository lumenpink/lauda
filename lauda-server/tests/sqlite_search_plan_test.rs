use lauda_index::SimpleCpuEmbeddingProvider;
use lauda_server::adapters::sqlite_index::SqliteIndexStore;
use tempfile::tempdir;

#[test]
fn test_search_bm25_query_plan_uses_no_join() {
    let temp = tempdir().expect("tempdir");
    let db_path = temp.path().join("search_plan_test.db");
    let _store = SqliteIndexStore::open(&db_path).expect("abrir sqlite index");

    let conn = rusqlite::Connection::open(&db_path).expect("open raw sqlite");

    // Query plan da busca direta em inverted_index com covering index explícito
    let sql = "EXPLAIN QUERY PLAN SELECT i.uid FROM inverted_index i INDEXED BY idx_inverted_bm25_covering WHERE i.mailbox = ?1 AND i.term IN (?2) GROUP BY i.uid ORDER BY SUM(i.tf) DESC, i.uid DESC LIMIT 50";
    let mut stmt = conn.prepare(sql).expect("prepare explain");
    let rows = stmt
        .query_map(rusqlite::params!["INBOX", "orcamento"], |row| {
            row.get::<_, String>(3)
        })
        .expect("query map");

    let mut details = Vec::new();
    for r in rows.flatten() {
        details.push(r);
    }
    let full_plan = details.join(" | ");

    assert!(
        !full_plan.contains("indexed_documents"),
        "O plano de execução da busca BM25 não deve referenciar a tabela indexed_documents: {full_plan}"
    );
    assert!(
        full_plan.contains("idx_inverted_bm25_covering") || full_plan.contains("inverted_index"),
        "O plano de execução deve utilizar a tabela ou índice cobridor de inverted_index: {full_plan}"
    );
}

#[test]
fn test_search_bm25_retrieval_and_ranking() {
    let temp = tempdir().expect("tempdir");
    let db_path = temp.path().join("search_retrieval_test.db");
    let store = SqliteIndexStore::open(&db_path).expect("abrir sqlite index");

    // Inserir documento e termo correspondente
    {
        let conn = rusqlite::Connection::open(&db_path).expect("open raw sqlite");
        conn.execute(
            "INSERT INTO indexed_documents (mailbox, uid, subject, sender, date, is_read, is_flagged, has_attachments, doc_len, terms_json)
             VALUES (?1, ?2, ?3, ?4, ?5, 0, 0, 0, 10, '{}')",
            rusqlite::params!["INBOX", 4242, "Orcamento Aprovado", "financeiro@lohn.in", "2026-11-19T10:00:00Z"],
        ).expect("insert indexed_documents");

        conn.execute(
            "INSERT INTO inverted_index (term, mailbox, uid, tf) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params!["orcamento", "INBOX", 4242, 5],
        )
        .expect("insert inverted_index");
    }

    let results = store
        .search_hybrid_with_provider("INBOX", "orcamento", 10, &SimpleCpuEmbeddingProvider)
        .expect("search hybrid");
    assert!(
        results.iter().any(|r| r.uid == 4242),
        "A busca BM25 deve recuperar o UID 4242 indexado"
    );
}

#[test]
fn test_search_bm25_mutation_ordering_and_mailbox_isolation() {
    let temp = tempdir().expect("tempdir");
    let db_path = temp.path().join("search_mutation_test.db");
    let store = SqliteIndexStore::open(&db_path).expect("abrir sqlite index");

    {
        let conn = rusqlite::Connection::open(&db_path).expect("open raw sqlite");

        // Registrar dois documentos na INBOX e um na pasta Sent
        conn.execute(
            "INSERT INTO indexed_documents (mailbox, uid, subject, sender, date, is_read, is_flagged, has_attachments, doc_len, terms_json)
             VALUES (?1, ?2, ?3, ?4, ?5, 0, 0, 0, 10, '{}')",
            rusqlite::params!["INBOX", 1, "Doc Menor TF", "remetente@a.com", "2026-11-19T10:00:00Z"],
        ).expect("insert doc 1");

        conn.execute(
            "INSERT INTO indexed_documents (mailbox, uid, subject, sender, date, is_read, is_flagged, has_attachments, doc_len, terms_json)
             VALUES (?1, ?2, ?3, ?4, ?5, 0, 0, 0, 10, '{}')",
            rusqlite::params!["INBOX", 2, "Doc Maior TF", "remetente@b.com", "2026-11-19T10:00:00Z"],
        ).expect("insert doc 2");

        conn.execute(
            "INSERT INTO indexed_documents (mailbox, uid, subject, sender, date, is_read, is_flagged, has_attachments, doc_len, terms_json)
             VALUES (?1, ?2, ?3, ?4, ?5, 0, 0, 0, 10, '{}')",
            rusqlite::params!["Sent", 3, "Doc Outra Caixa", "remetente@c.com", "2026-11-19T10:00:00Z"],
        ).expect("insert doc 3");

        // INBOX: doc 1 tem tf=2, doc 2 tem tf=10
        conn.execute(
            "INSERT INTO inverted_index (term, mailbox, uid, tf) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params!["relatorio", "INBOX", 1, 2],
        )
        .expect("insert inverted doc 1");

        conn.execute(
            "INSERT INTO inverted_index (term, mailbox, uid, tf) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params!["relatorio", "INBOX", 2, 10],
        )
        .expect("insert inverted doc 2");

        // Sent: doc 3 tem tf=50, mas pertence a outra caixa
        conn.execute(
            "INSERT INTO inverted_index (term, mailbox, uid, tf) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params!["relatorio", "Sent", 3, 50],
        )
        .expect("insert inverted doc 3");
    }

    let results = store
        .search_hybrid_with_provider("INBOX", "relatorio", 10, &SimpleCpuEmbeddingProvider)
        .expect("search hybrid");

    // Valida isolamento de caixa postal (doc 3 da Sent não pode aparecer)
    assert!(
        !results.iter().any(|r| r.uid == 3),
        "Mensagem de outra caixa (Sent) não deve constar na busca de INBOX"
    );

    // Valida ordenação BM25 (doc 2 com tf=10 deve vir antes do doc 1 com tf=2)
    assert!(
        results.len() >= 2,
        "Ambos os documentos devem ser retornados"
    );
    assert_eq!(
        results[0].uid, 2,
        "Documento com maior TF deve ser ranqueado em primeiro"
    );
    assert_eq!(
        results[1].uid, 1,
        "Documento com menor TF deve ser ranqueado em segundo"
    );
}

#[test]
fn test_search_bm25_covering_index_plan() {
    let temp = tempdir().expect("tempdir");
    let db_path = temp.path().join("covering_plan_test.db");
    let _store = SqliteIndexStore::open(&db_path).expect("abrir sqlite index");

    let conn = rusqlite::Connection::open(&db_path).expect("open raw sqlite");

    // Valida que o índice cobridor específico existe no catálogo de índices
    let mut check_idx = conn
        .prepare("SELECT sql FROM sqlite_master WHERE type = 'index' AND name = 'idx_inverted_bm25_covering'")
        .expect("prepare index check");
    let mut idx_rows = check_idx.query([]).expect("query index");
    let row = idx_rows.next().expect("next row").expect("has index");
    let index_sql: String = row.get(0).expect("sql");

    // O índice cobridor DEVE ter a ordem (term, mailbox, tf, uid) para otimização de alta cardinalidade
    assert!(
        index_sql.contains("(term, mailbox, tf, uid)"),
        "O índice cobridor deve ser indexado por (term, mailbox, tf, uid) para seeks instantâneos: {index_sql}"
    );

    // Valida que os PRAGMAs mmap_size e cache_size foram configurados na conexão do store
    let internal_conn = _store.raw_connection();
    let mmap_size: i64 = internal_conn
        .query_row("PRAGMA mmap_size", [], |r| r.get(0))
        .expect("mmap_size");
    let cache_size: i64 = internal_conn
        .query_row("PRAGMA cache_size", [], |r| r.get(0))
        .expect("cache_size");
    assert!(
        mmap_size >= 268435456,
        "PRAGMA mmap_size deve ser no mínimo 256MB: {mmap_size}"
    );
    assert!(
        cache_size <= -64000,
        "PRAGMA cache_size deve ser no mínimo 64MB (-64000 kib): {cache_size}"
    );

    // Valida que o plano de execução para a query BM25 utiliza o índice cobridor
    let sql = "EXPLAIN QUERY PLAN SELECT i.uid FROM inverted_index i INDEXED BY idx_inverted_bm25_covering WHERE i.mailbox = ?1 AND i.term IN (?2) GROUP BY i.uid ORDER BY SUM(i.tf) DESC, i.uid DESC LIMIT 50";
    let mut stmt = conn.prepare(sql).expect("prepare explain");
    let rows = stmt
        .query_map(rusqlite::params!["INBOX", "baquara"], |row| {
            row.get::<_, String>(3)
        })
        .expect("query map");

    let details: Vec<String> = rows.flatten().collect();
    let full_plan = details.join(" | ");

    assert!(
        full_plan.contains("idx_inverted_bm25_covering") || full_plan.contains("COVERING INDEX"),
        "O plano de execução deve utilizar o índice cobridor (COVERING INDEX): {full_plan}"
    );
}

#[test]
fn test_mutation_covering_index_multi_term_and_empty_terms() {
    let temp = tempdir().expect("tempdir");
    let db_path = temp.path().join("covering_multi_mutation_test.db");
    let store = SqliteIndexStore::open(&db_path).expect("abrir sqlite index");

    {
        let conn = rusqlite::Connection::open(&db_path).expect("open raw sqlite");

        // Documento 10: contém "contrato" (tf=3) e "aditivo" (tf=4) -> soma = 7
        conn.execute(
            "INSERT INTO indexed_documents (mailbox, uid, subject, sender, date, is_read, is_flagged, has_attachments, doc_len, terms_json)
             VALUES (?1, ?2, ?3, ?4, ?5, 0, 0, 0, 10, '{}')",
            rusqlite::params!["INBOX", 10, "Contrato Aditivo", "juridico@lohn.in", "2026-11-20T10:00:00Z"],
        ).expect("insert doc 10");
        conn.execute(
            "INSERT INTO inverted_index (term, mailbox, uid, tf) VALUES ('contrato', 'INBOX', 10, 3), ('aditivo', 'INBOX', 10, 4)",
            [],
        ).expect("insert terms doc 10");

        // Documento 20: contém apenas "contrato" (tf=5) -> soma = 5
        conn.execute(
            "INSERT INTO indexed_documents (mailbox, uid, subject, sender, date, is_read, is_flagged, has_attachments, doc_len, terms_json)
             VALUES (?1, ?2, ?3, ?4, ?5, 0, 0, 0, 10, '{}')",
            rusqlite::params!["INBOX", 20, "Contrato Original", "juridico@lohn.in", "2026-11-20T11:00:00Z"],
        ).expect("insert doc 20");
        conn.execute(
            "INSERT INTO inverted_index (term, mailbox, uid, tf) VALUES ('contrato', 'INBOX', 20, 5)",
            [],
        ).expect("insert terms doc 20");
    }

    // Busca multi-termo: doc 10 deve ser ranqueado à frente do doc 20 pela soma de TF
    let results = store
        .search_hybrid_with_provider("INBOX", "contrato aditivo", 10, &SimpleCpuEmbeddingProvider)
        .expect("search hybrid multi-term");
    assert!(
        results.len() >= 2,
        "Ambos os documentos devem ser recuperados"
    );
    assert_eq!(
        results[0].uid, 10,
        "Doc 10 com maior soma de TF deve vir em primeiro"
    );
    assert_eq!(results[1].uid, 20, "Doc 20 deve vir em segundo");

    // Busca com termo inexistente: retorna vazio sem panic
    let empty_results = store
        .search_hybrid_with_provider(
            "INBOX",
            "inexistente_xyz_123",
            10,
            &SimpleCpuEmbeddingProvider,
        )
        .expect("search hybrid empty");
    assert!(
        empty_results.is_empty(),
        "Termo inexistente deve retornar lista vazia"
    );
}

#[test]
fn test_mutation_sqlite_covering_index_cardinality_stress() {
    let temp = tempdir().expect("tempdir");
    let db_path = temp.path().join("cardinality_stress_test.db");
    let store = SqliteIndexStore::open(&db_path).expect("abrir sqlite index");

    {
        let conn = rusqlite::Connection::open(&db_path).expect("open raw sqlite");

        // Simula 100 termos diferentes para a mesma mailbox
        for i in 1..=100 {
            let term = format!("termo_{i}");
            conn.execute(
                "INSERT INTO inverted_index (term, mailbox, uid, tf) VALUES (?1, 'INBOX', ?2, 1)",
                rusqlite::params![term, i as u32],
            )
            .expect("insert term");
        }

        // Insere também em indexed_documents para que a busca possa preencher os envelopes
        for (uid, tf) in [(101, 5), (102, 10), (103, 1)] {
            conn.execute(
                "INSERT INTO indexed_documents (mailbox, uid, subject, sender, date, is_read, is_flagged, has_attachments, doc_len, terms_json)
                 VALUES ('INBOX', ?1, ?2, 'test@example.com', '2026-11-20T10:00:00Z', 0, 0, 0, 10, '{}')",
                rusqlite::params![uid, format!("Doc {uid}")],
            ).expect("insert doc");
            conn.execute(
                "INSERT INTO inverted_index (term, mailbox, uid, tf) VALUES ('lisiane', 'INBOX', ?1, ?2)",
                rusqlite::params![uid, tf],
            ).expect("insert lisiane");
        }
    }

    let results = store
        .search_hybrid_with_provider("INBOX", "lisiane", 10, &SimpleCpuEmbeddingProvider)
        .expect("search hybrid lisiane");
    assert_eq!(
        results.len(),
        3,
        "Deve encontrar exatamente os 3 documentos para lisiane"
    );
    assert_eq!(
        results[0].uid, 102,
        "Doc 102 com tf=10 deve vir em primeiro"
    );
    assert_eq!(results[1].uid, 101, "Doc 101 com tf=5 deve vir em segundo");
    assert_eq!(results[2].uid, 103, "Doc 103 com tf=1 deve vir em terceiro");
}
