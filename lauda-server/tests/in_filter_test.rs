use std::sync::Arc;
use std::time::Duration;

use lauda_server::adapters::MaildirBackend;
use lauda_server::domain::ports::MailBackend;

fn write_msg(
    dir: &std::path::Path,
    filename: &str,
    from: &str,
    subject: &str,
    body: &str,
    date: &str,
) {
    std::fs::create_dir_all(dir.join("cur")).unwrap();
    std::fs::create_dir_all(dir.join("new")).unwrap();
    std::fs::create_dir_all(dir.join("tmp")).unwrap();
    let content = format!(
        "From: {from}\nTo: dest@2lp.in\nSubject: {subject}\nDate: {date}\nContent-Type: text/plain; charset=utf-8\n\n{body}\n"
    );
    std::fs::write(dir.join("cur").join(filename), content).unwrap();
}

fn uidlist(dir: &std::path::Path, entries: &[(u32, &str)]) {
    let mut s = String::from("3 V1728000000 N100 Gabcdef\n");
    for (uid, file) in entries {
        s.push_str(&format!("{uid} :{file}\n"));
    }
    std::fs::write(dir.join("dovecot-uidlist"), s).unwrap();
}

/// Três caixas com o termo "contrato" em todas; remetentes distintos.
async fn setup_backend() -> (tempfile::TempDir, Arc<MaildirBackend>) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_path_buf();

    write_msg(
        &root,
        "1728000001.M1.test:2,S",
        "alice@2lp.in",
        "Contrato da inbox",
        "Texto do contrato recebido.",
        "Mon, 05 Oct 2026 12:00:00 +0000",
    );
    uidlist(&root, &[(100, "1728000001.M1.test")]);

    let sent = root.join(".Sent");
    write_msg(
        &sent,
        "1728000002.M2.test:2,S",
        "hi@lumen.pink",
        "Contrato enviado",
        "Texto do contrato enviado.",
        "Tue, 06 Oct 2026 12:00:00 +0000",
    );
    uidlist(&sent, &[(200, "1728000002.M2.test")]);

    let trash = root.join(".Trash");
    write_msg(
        &trash,
        "1728000003.M3.test:2,S",
        "alice@2lp.in",
        "Contrato apagado",
        "Texto do contrato apagado.",
        "Wed, 07 Oct 2026 12:00:00 +0000",
    );
    uidlist(&trash, &[(300, "1728000003.M3.test")]);

    let backend = Arc::new(
        MaildirBackend::new(&root)
            .with_embedding_provider(lauda_index::DynamicEmbeddingProvider::new_fallback()),
    );
    backend.add_user("lumen", "senha-ficticia-de-teste");
    backend.clone().start_continuous_indexer(1);

    let store = backend.sqlite_index().expect("sqlite_index deve existir");
    let mut ready = false;
    for _ in 0..60 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        if store.indexed_count("INBOX") == 1
            && store.indexed_count("Sent") == 1
            && store.indexed_count("Trash") == 1
        {
            ready = true;
            break;
        }
    }
    assert!(ready, "as três caixas devem ser indexadas");
    (tmp, backend)
}

#[tokio::test]
async fn in_filter_restricts_global_search_to_named_box() {
    let (_tmp, backend) = setup_backend().await;

    let res = backend
        .search_messages("lumen", "All", "in:sent contrato")
        .await
        .unwrap();
    assert_eq!(
        res.messages.len(),
        1,
        "in:sent deve trazer só a Sent: {:?}",
        res.messages.iter().map(|m| &m.subject).collect::<Vec<_>>()
    );
    assert_eq!(res.messages[0].subject, "Contrato enviado");
    assert_eq!(res.messages[0].mailbox.as_deref(), Some("Sent"));

    // Sem o filtro, a busca global traz as três caixas.
    let global = backend
        .search_messages("lumen", "All", "contrato")
        .await
        .unwrap();
    assert_eq!(global.messages.len(), 3);
}

#[tokio::test]
async fn in_filter_combines_with_from_filter() {
    let (_tmp, backend) = setup_backend().await;

    // alice tem contrato na INBOX e na Trash; in:trash recorta para a Trash.
    let res = backend
        .search_messages("lumen", "All", "in:trash from:alice@2lp.in contrato")
        .await
        .unwrap();
    assert_eq!(
        res.messages.len(),
        1,
        "in:trash + from:alice: {:?}",
        res.messages.iter().map(|m| &m.subject).collect::<Vec<_>>()
    );
    assert_eq!(res.messages[0].subject, "Contrato apagado");
    assert_eq!(res.messages[0].mailbox.as_deref(), Some("Trash"));
}

#[tokio::test]
async fn in_filter_unknown_box_returns_empty() {
    let (_tmp, backend) = setup_backend().await;

    let res = backend
        .search_messages("lumen", "All", "in:caixaquenaoexiste contrato")
        .await
        .unwrap();
    assert!(
        res.messages.is_empty(),
        "caixa desconhecida no in: deve retornar vazio, sem cair em outra caixa"
    );
}

#[tokio::test]
async fn in_filter_redirects_scoped_search() {
    let (_tmp, backend) = setup_backend().await;

    // Mesmo pedindo a busca na INBOX, in:sent redireciona para a Sent.
    let res = backend
        .search_messages("lumen", "INBOX", "in:sent contrato")
        .await
        .unwrap();
    assert_eq!(res.messages.len(), 1);
    assert_eq!(res.messages[0].mailbox.as_deref(), Some("Sent"));
}
