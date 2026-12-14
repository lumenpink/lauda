//! Observabilidade do store de tokens de serviço (ticket #190).
//!
//! Cobre o cenário da subida do servidor: a base aberta em arquivo precisa
//! enxergar os tokens ativos que já existiam (é essa contagem que o log de
//! inicialização registra), e a verificação detalhada precisa distinguir os
//! desfechos sem mudar a resposta externa (`verify_token` segue `Option`).

use lauda_server::adapters::sqlite_tokens::{SqliteServiceTokenStore, TokenVerifyOutcome};
use lauda_types::ServiceTokenScope;

#[test]
fn reopened_file_store_counts_and_verifies_existing_tokens() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join(".lauda_tokens.db");

    let raw_token = {
        let store = SqliteServiceTokenStore::open(&db_path).unwrap();
        assert_eq!(store.count_active_tokens().unwrap(), 0);
        let created = store
            .create_token("lumen", "blau-admin", ServiceTokenScope::Admin, None)
            .unwrap();
        store
            .create_token("lumen", "outro-ativo", ServiceTokenScope::Read, None)
            .unwrap();
        let revoked = store
            .create_token("lumen", "temp", ServiceTokenScope::Read, None)
            .unwrap();
        assert!(store.revoke_token("lumen", &revoked.id).unwrap());
        created.token
    };

    // Reabre como um novo processo faria na subida.
    let store = SqliteServiceTokenStore::open(&db_path).unwrap();
    assert_eq!(store.count_active_tokens().unwrap(), 2);
    assert!(matches!(
        store.verify_token_detailed(&raw_token),
        TokenVerifyOutcome::Valid(_)
    ));
    assert!(store.verify_token(&raw_token).is_some());
}

#[test]
fn detailed_outcomes_via_public_api() {
    let store = SqliteServiceTokenStore::in_memory().unwrap();
    let created = store
        .create_token("lumen", "ok", ServiceTokenScope::Read, None)
        .unwrap();

    assert!(matches!(
        store.verify_token_detailed(&created.token),
        TokenVerifyOutcome::Valid(_)
    ));
    assert!(matches!(
        store.verify_token_detailed("lauda_svc_nao-existe"),
        TokenVerifyOutcome::NotFound
    ));

    assert!(store.revoke_token("lumen", &created.id).unwrap());
    assert!(matches!(
        store.verify_token_detailed(&created.token),
        TokenVerifyOutcome::Revoked
    ));
}
