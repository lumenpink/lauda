//! Testes do cliente para a aplicação retroativa de regras (lauda#222)
//! contra o fake em memória: prévia sem mover, aplicação com relatório e
//! regras não aplicáveis nomeadas.

use lauda_client::adapters::InMemoryApiClient;
use lauda_client::domain::ports::MailApiClient;
use lauda_types::rule_apply::RuleApplyStatus;
use lauda_types::sieve::{ConditionField, MatchType, SieveAction, SieveCondition, SieveRule};
use lauda_types::{MailboxInfo, Message, MessageEnvelope};

fn client_com_mensagens() -> InMemoryApiClient {
    let client = InMemoryApiClient::new();
    for name in ["INBOX", "Projetos"] {
        client.add_mailbox(MailboxInfo {
            name: name.to_string(),
            total_messages: 0,
            unread_messages: 0,
        });
    }
    for (uid, from) in [
        (1, "chefe@example.com"),
        (2, "outra@example.com"),
        (3, "chefe@example.com"),
    ] {
        client.add_message(
            "INBOX",
            Message {
                envelope: MessageEnvelope {
                    uid,
                    subject: format!("Msg {uid}"),
                    sender: from.to_string(),
                    ..Default::default()
                },
                ..Default::default()
            },
        );
    }
    client.set_rules(vec![SieveRule {
        id: "rule_1".to_string(),
        name: "Do chefe".to_string(),
        enabled: true,
        match_all: true,
        conditions: vec![SieveCondition {
            field: ConditionField::From,
            match_type: MatchType::Contains,
            value: "chefe@example.com".to_string(),
        }],
        actions: vec![SieveAction::FileInto("Projetos".to_string())],
    }]);
    client
}

#[tokio::test]
async fn cliente_previa_nao_move_e_aplicacao_relata() {
    let client = client_com_mensagens();

    let preview = client.preview_rule_apply("token", "INBOX").await.unwrap();
    assert_eq!(preview.total_varridas, 3);
    assert_eq!(preview.regras.len(), 1);
    assert_eq!(preview.regras[0].movimentacoes, 2);

    // Prévia não moveu nada
    let inbox = client
        .list_messages("token", "INBOX", None, None)
        .await
        .unwrap();
    assert_eq!(inbox.len(), 3);

    let started = client.start_rule_apply("token", "INBOX").await.unwrap();
    let view = client
        .get_rule_apply_status("token", &started.job_id)
        .await
        .unwrap();
    assert_eq!(view.status, RuleApplyStatus::Finished);
    assert_eq!(view.report.regras[0].movidas, 2);
    assert!(view.report.falhas.is_empty());

    let inbox = client
        .list_messages("token", "INBOX", None, None)
        .await
        .unwrap();
    assert_eq!(inbox.len(), 1);
    let projetos = client
        .list_messages("token", "Projetos", None, None)
        .await
        .unwrap();
    assert_eq!(projetos.len(), 2);

    // Cancelar job já terminado não sinaliza nada
    let sinalizou = client
        .cancel_rule_apply("token", &started.job_id)
        .await
        .unwrap();
    assert!(!sinalizou);
}

#[tokio::test]
async fn cliente_previa_lista_regra_nao_aplicavel() {
    let client = client_com_mensagens();
    client.set_rules(vec![SieveRule {
        id: "rule_9".to_string(),
        name: "Lista dev".to_string(),
        enabled: true,
        match_all: true,
        conditions: vec![SieveCondition {
            field: ConditionField::ListId,
            match_type: MatchType::Contains,
            value: "dev".to_string(),
        }],
        actions: vec![SieveAction::FileInto("Listas/Dev".to_string())],
    }]);

    let preview = client.preview_rule_apply("token", "INBOX").await.unwrap();
    assert_eq!(preview.nao_aplicaveis.len(), 1);
    assert_eq!(
        preview.nao_aplicaveis[0].motivo,
        "campo_nao_indexado:list-id"
    );
    assert_eq!(preview.sem_regra, 3);
}
