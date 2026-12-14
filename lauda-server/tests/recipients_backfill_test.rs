//! Backfill de destinatários do #192: documento indexado antes de as
//! colunas `recipients_to`/`recipients_cc` existirem (strings vazias)
//! ganha os destinatários varrendo só os headers do arquivo; a flag
//! persistida em `index_meta` impede repetir a varredura. Espelha o
//! teste do backfill de Autocrypt do #179 em `contacts_test.rs`.

use std::fs;
use tempfile::tempdir;

use lauda_server::adapters::maildir::MaildirBackend;
use lauda_server::domain::ports::MailBackend;

#[tokio::test]
async fn test_backfill_recipients_documento_preexistente() {
    let temp = tempdir().expect("tempdir");
    let base_dir = temp.path().join("maildir");
    let cur_dir = base_dir.join("cur");
    fs::create_dir_all(&cur_dir).expect("criar pasta cur");
    fs::write(
        base_dir.join("dovecot-uidlist"),
        "3 V1234567890 N1 G0\n101 :101.mail.test\n",
    )
    .expect("escrever uidlist");
    fs::write(
        cur_dir.join("101.mail.test:2,S"),
        "From: Dave <dave@2lp.in>\r\n\
         To: Ana <ana@exemplo.com>, Bruno <bruno@exemplo.com>\r\n\
         Cc: Carol <carol@exemplo.com>\r\n\
         Subject: Antigo\r\n\
         Date: Mon, 9 Nov 2026 12:00:00 -0300\r\n\r\nCorpo antigo",
    )
    .expect("write 101");

    let backend = MaildirBackend::new(&base_dir)
        .with_embedding_provider(lauda_index::DynamicEmbeddingProvider::new_fallback());
    let store = backend.sqlite_index().expect("sqlite_index deve existir");

    // Documento "antigo": salvo sem destinatários (colunas vazias), como
    // qualquer documento indexado antes de as colunas existirem.
    let doc = lauda_index::IndexedDoc {
        uid: 101,
        mailbox: "INBOX".to_string(),
        sender: "Dave <dave@2lp.in>".to_string(),
        subject: "Antigo".to_string(),
        date: "2026-11-09T12:00:00Z".to_string(),
        is_read: true,
        is_flagged: false,
        has_attachments: false,
        recipients_to: String::new(),
        recipients_cc: String::new(),
        subject_terms: Default::default(),
        sender_terms: Default::default(),
        term_frequencies: Default::default(),
        doc_len: 0,
        segment_embeddings: Vec::new(),
    };
    store.save_document("INBOX", &doc, 0).expect("save doc");

    // Antes do backfill, `to:` não encontra o documento (coluna vazia).
    let before = backend
        .search_messages("lumen", "INBOX", "to:bruno@exemplo.com")
        .await
        .expect("busca antes do backfill");
    assert!(
        before.messages.is_empty(),
        "antes do backfill, to: não pode encontrar documento sem destinatários indexados; obtido: {:?}",
        before.messages.iter().map(|m| m.uid).collect::<Vec<_>>()
    );

    assert_eq!(
        backend.backfill_recipients_once().await,
        1,
        "um documento atualizado"
    );

    // Depois do backfill: To (inclusive segunda posição), Cc e a separação
    // entre os dois funcionam sobre o documento antigo.
    for (query, esperado) in [
        ("to:bruno@exemplo.com", true),
        ("to:ana@exemplo.com", true),
        ("cc:carol@exemplo.com", true),
        ("cc:ana@exemplo.com", false),
        ("to:carol@exemplo.com", false),
    ] {
        let res = backend
            .search_messages("lumen", "INBOX", query)
            .await
            .expect("busca depois do backfill");
        let found = res.messages.iter().any(|m| m.uid == 101);
        assert_eq!(
            found,
            esperado,
            "consulta '{query}' após o backfill; mensagens: {:?}",
            res.messages.iter().map(|m| m.uid).collect::<Vec<_>>()
        );
    }

    assert_eq!(
        backend.backfill_recipients_once().await,
        0,
        "flag persistida: não repete a varredura"
    );
}
