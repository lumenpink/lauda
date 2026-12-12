use std::fs;
use std::sync::Arc;
use std::time::Duration;
use tempfile::tempdir;

use lauda_server::adapters::maildir::MaildirBackend;
use lauda_server::domain::ports::MailBackend;

/// Ticket #179: `list_contacts` agrega remetentes do índice SQLite e só
/// varre em disco as caixas pequenas (Sent/Drafts), sem ler todos os
/// arquivos da INBOX. Backend hermético com provedor determinístico.
#[tokio::test]
async fn test_list_contacts_agrega_do_indice_e_destinatario_da_sent() {
    let temp = tempdir().expect("tempdir");
    let base_dir = temp.path().join("maildir");
    let cur_dir = base_dir.join("cur");
    fs::create_dir_all(&cur_dir).expect("criar pasta cur");

    let uidlist =
        "3 V1234567890 N1 G0\n101 :101.mail.test\n102 :102.mail.test\n103 :103.mail.test\n";
    fs::write(base_dir.join("dovecot-uidlist"), uidlist).expect("escrever uidlist");

    let msg = |from: &str, subject: &str| {
        format!(
            "From: {from}\r\nTo: hi@lumen.pink\r\nSubject: {subject}\r\n\
             Date: Mon, 9 Nov 2026 12:00:00 -0300\r\n\r\nCorpo de {subject}"
        )
    };
    fs::write(
        cur_dir.join("101.mail.test:2,S"),
        msg("Alice Exemplo <alice@2lp.in>", "Um"),
    )
    .expect("write 101");
    fs::write(
        cur_dir.join("102.mail.test:2,S"),
        msg("Alice Exemplo <alice@2lp.in>", "Dois"),
    )
    .expect("write 102");
    fs::write(cur_dir.join("103.mail.test:2,S"), msg("bob@2lp.in", "Tres")).expect("write 103");

    let backend = Arc::new(
        MaildirBackend::new(&base_dir)
            .with_embedding_provider(lauda_index::DynamicEmbeddingProvider::new_fallback()),
    );

    // Destinatário na Sent: caixa pequena, varrida em disco.
    let sent_cur = base_dir.join(".Sent").join("cur");
    fs::create_dir_all(&sent_cur).expect("criar .Sent/cur");
    fs::write(
        sent_cur.join("201.mail.test:2,S"),
        "From: hi@lumen.pink\r\nTo: Carol Exemplo <carol@2lp.in>\r\nSubject: Enviado\r\n\
         Date: Mon, 9 Nov 2026 13:00:00 -0300\r\n\r\nCorpo enviado",
    )
    .expect("write sent");

    // Indexa a INBOX pelo indexador contínuo hermético.
    backend.clone().start_continuous_indexer(1);
    let store = backend.sqlite_index().expect("sqlite_index deve existir");
    let mut indexed = false;
    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        if store.indexed_count("INBOX") == 3 {
            indexed = true;
            break;
        }
    }
    assert!(indexed, "INBOX deve ser indexada pelo indexador contínuo");

    let start = std::time::Instant::now();
    let contacts = backend.list_contacts("lumen").await.expect("list_contacts");
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "list_contacts não deve varrer a INBOX em disco"
    );

    assert_eq!(contacts.len(), 3, "alice, bob e carol: {contacts:?}");

    // Ordenado por message_count desc: Alice com 2 primeiro.
    assert_eq!(contacts[0].email, "alice@2lp.in");
    assert_eq!(contacts[0].name.as_deref(), Some("Alice Exemplo"));
    assert_eq!(contacts[0].message_count, 2);
    // Perda registrada no #179: índice não guarda Autocrypt.
    assert!(!contacts[0].has_autocrypt);

    let bob = contacts
        .iter()
        .find(|c| c.email == "bob@2lp.in")
        .expect("bob presente");
    assert_eq!(bob.message_count, 1);

    let carol = contacts
        .iter()
        .find(|c| c.email == "carol@2lp.in")
        .expect("destinatária da Sent presente");
    assert_eq!(carol.name.as_deref(), Some("Carol Exemplo"));
    assert_eq!(carol.message_count, 1);
}
