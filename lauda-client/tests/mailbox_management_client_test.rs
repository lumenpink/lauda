use lauda_client::adapters::InMemoryApiClient;
use lauda_client::domain::ports::MailApiClient;
use lauda_types::MailboxInfo;

fn client_with_boxes() -> InMemoryApiClient {
    let client = InMemoryApiClient::new();
    client.add_mailbox(MailboxInfo {
        name: "INBOX".to_string(),
        total_messages: 0,
        unread_messages: 0,
    });
    client.add_mailbox(MailboxInfo {
        name: "Projetos".to_string(),
        total_messages: 0,
        unread_messages: 0,
    });
    client
}

#[tokio::test]
async fn test_client_create_rename_delete_mailbox() {
    let client = client_with_boxes();

    let created = client.create_mailbox("token", "Listas/Dev").await.unwrap();
    assert_eq!(created.name, "Listas/Dev");

    let outcome = client
        .rename_mailbox("token", "Projetos", "Trabalho")
        .await
        .unwrap();
    assert_eq!(outcome.name, "Trabalho");
    assert_eq!(outcome.previous_name.as_deref(), Some("Projetos"));

    let names: Vec<String> = client
        .list_mailboxes("token")
        .await
        .unwrap()
        .into_iter()
        .map(|m| m.name)
        .collect();
    assert!(names.contains(&"Trabalho".to_string()));
    assert!(names.contains(&"Listas/Dev".to_string()));
    assert!(!names.contains(&"Projetos".to_string()));

    client.delete_mailbox("token", "Trabalho").await.unwrap();
    let names: Vec<String> = client
        .list_mailboxes("token")
        .await
        .unwrap()
        .into_iter()
        .map(|m| m.name)
        .collect();
    assert!(!names.contains(&"Trabalho".to_string()));
}

#[tokio::test]
async fn test_client_mailbox_refusals_surface_as_errors() {
    let client = client_with_boxes();

    // Duplicada
    assert!(client.create_mailbox("token", "projetos").await.is_err());
    // Nome inválido
    assert!(client.create_mailbox("token", "Com.Ponto").await.is_err());
    // Especial não se cria, renomeia nem exclui
    assert!(client.create_mailbox("token", "Sent").await.is_err());
    assert!(
        client
            .rename_mailbox("token", "INBOX", "Entrada")
            .await
            .is_err()
    );
    assert!(client.delete_mailbox("token", "INBOX").await.is_err());
    // Inexistente
    assert!(
        client
            .rename_mailbox("token", "Fantasma", "Novo")
            .await
            .is_err()
    );
    assert!(client.delete_mailbox("token", "Fantasma").await.is_err());
}
