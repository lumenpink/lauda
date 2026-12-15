use std::sync::Arc;
use std::time::Duration;

use lauda_index::{MessageIndex, SimpleCpuEmbeddingProvider};
use lauda_server::adapters::MaildirBackend;
use lauda_server::adapters::sqlite_index::SqliteIndexStore;
use lauda_server::domain::ports::MailBackend;
use lauda_types::{Message, MessageEnvelope};

fn write_msg(
    dir: &std::path::Path,
    filename: &str,
    headers_extra: &str,
    from: &str,
    subject: &str,
    date: &str,
) {
    std::fs::create_dir_all(dir.join("cur")).unwrap();
    std::fs::create_dir_all(dir.join("new")).unwrap();
    std::fs::create_dir_all(dir.join("tmp")).unwrap();
    let content = format!(
        "From: {from}\nTo: dest@2lp.in\nSubject: {subject}\nDate: {date}\n{headers_extra}Content-Type: text/plain; charset=utf-8\n\nCorpo\n"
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

#[tokio::test]
async fn thread_with_reply_in_sent_appears_complete_in_all_listing() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_path_buf();

    // Original na INBOX; resposta na Sent, ligada por In-Reply-To/References.
    write_msg(
        &root,
        "1728000001.M1.test:2,S",
        "Message-ID: <raiz@2lp.in>\n",
        "alice@2lp.in",
        "Conversa importante",
        "Mon, 05 Oct 2026 12:00:00 +0000",
    );
    uidlist(&root, &[(100, "1728000001.M1.test")]);

    let sent = root.join(".Sent");
    write_msg(
        &sent,
        "1728000002.M2.test:2,S",
        "Message-ID: <resp@2lp.in>\nIn-Reply-To: <raiz@2lp.in>\nReferences: <raiz@2lp.in>\n",
        "hi@lumen.pink",
        "Re: Conversa importante",
        "Tue, 06 Oct 2026 12:00:00 +0000",
    );
    uidlist(&sent, &[(200, "1728000002.M2.test")]);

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
        if store.indexed_count("INBOX") == 1 && store.indexed_count("Sent") == 1 {
            ready = true;
            break;
        }
    }
    assert!(ready, "INBOX e Sent devem ser indexadas");

    // Listagem por caixa: a thread aparece cortada (count=1).
    let inbox_threads = backend
        .list_threads("lumen", "INBOX", None, None)
        .await
        .unwrap();
    let t_inbox = inbox_threads
        .iter()
        .find(|t| t.subject.contains("Conversa importante"))
        .expect("thread presente na listagem da INBOX");
    assert_eq!(t_inbox.count, 1);

    // Listagem agregada: uma thread só, completa (count=2), com os dois
    // participantes e last_date da resposta na Sent.
    let all_threads = backend
        .list_threads("lumen", "All", None, None)
        .await
        .unwrap();
    let matches: Vec<_> = all_threads
        .iter()
        .filter(|t| t.thread_id == t_inbox.thread_id)
        .collect();
    assert_eq!(
        matches.len(),
        1,
        "a thread deve aparecer uma única vez na agregada"
    );
    let t_all = matches[0];
    assert_eq!(t_all.count, 2, "count deve somar INBOX + Sent");
    assert!(
        t_all
            .participants
            .iter()
            .any(|p| p.contains("alice@2lp.in"))
    );
    assert!(
        t_all
            .participants
            .iter()
            .any(|p| p.contains("hi@lumen.pink"))
    );
    assert!(
        t_all.last_date.contains("2026-10-06"),
        "last_date deve ser a da resposta: {}",
        t_all.last_date
    );
}

#[test]
fn all_listing_does_not_merge_uid_fallback_threads_across_boxes() {
    let tmp = tempfile::tempdir().unwrap();
    let store = SqliteIndexStore::open(tmp.path().join("threads.db")).unwrap();
    let provider = SimpleCpuEmbeddingProvider;

    // Dois documentos sem thread_id (coluna vazia), mesma uid, caixas
    // diferentes: no fallback por uid eles NÃO podem virar uma thread só.
    let mut index = MessageIndex::new();
    for (mailbox, subject) in [("INBOX", "Assunto da inbox"), ("Sent", "Assunto da sent")] {
        let msg = Message {
            envelope: MessageEnvelope {
                uid: 100,
                subject: subject.to_string(),
                sender: "alguem@2lp.in".to_string(),
                date: "2026-10-05T12:00:00Z".to_string(),
                is_read: true,
                ..Default::default()
            },
            attachments: vec![],
            txt_auto: Some("corpo".to_string()),
            txt_original: None,
            html_sanitized: None,
        };
        index.index_message_semantic(mailbox, &msg, &provider);
        let doc = index
            .documents()
            .values()
            .find(|d| d.mailbox == mailbox)
            .expect("doc indexado")
            .clone();
        store.save_document(mailbox, &doc, 1000).unwrap();
    }

    let all = store.list_threads_all(50, 0).unwrap();
    assert_eq!(all.len(), 2, "duas threads distintas na agregada: {all:?}");
    let tids: Vec<&str> = all.iter().map(|t| t.thread_id.as_str()).collect();
    assert!(tids.contains(&"uid-INBOX-100"), "tids: {tids:?}");
    assert!(tids.contains(&"uid-Sent-100"), "tids: {tids:?}");

    // Na listagem por caixa, o formato legado da chave se mantém.
    let inbox = store.list_threads("INBOX", 50, 0).unwrap();
    assert_eq!(inbox.len(), 1);
    assert_eq!(inbox[0].thread_id, "uid-100");
}
