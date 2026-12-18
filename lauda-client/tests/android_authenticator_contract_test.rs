//! Contrato estrutural do authenticator Android (ticket #225).
//!
//! A conta Lauda precisa poder nascer nas contas do Android: `addAccount`
//! devolve `KEY_INTENT` para a tela de login nativa, `getAuthToken` devolve o
//! token da sessão (ou força novo login), a criação da conta habilita o sync
//! de contatos e calendário, e o login interno do app (session.json) também
//! cria/atualiza a conta. Estes testes leem os fontes Kotlin e a fiação de
//! build — mesmo estilo de `android_syncadapter_contract_test.rs`.

use std::path::PathBuf;

fn read_android_file(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("android")
        .join(name);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|_| panic!("{name} deve existir em lauda-client/android/"))
}

fn read_repo_file(rel: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("{rel} deve existir"))
}

#[test]
fn test_add_account_returns_login_intent() {
    let auth = read_android_file("LaudaAuthenticatorService.kt");
    assert!(
        auth.contains("KEY_INTENT"),
        "addAccount deve devolver KEY_INTENT para a tela de login"
    );
    assert!(
        auth.contains("LaudaLoginActivity"),
        "authenticator deve apontar para LaudaLoginActivity"
    );
    assert!(
        !auth.contains("): Bundle = Bundle()"),
        "nenhum método do fluxo pode retornar Bundle() vazio"
    );
}

#[test]
fn test_get_auth_token_returns_session_token_or_relogin() {
    let auth = read_android_file("LaudaAuthenticatorService.kt");
    assert!(
        auth.contains("peekAuthToken"),
        "getAuthToken deve consultar o token gravado via peekAuthToken"
    );
    assert!(
        auth.contains("KEY_AUTHTOKEN"),
        "getAuthToken deve devolver KEY_AUTHTOKEN quando há token"
    );
}

#[test]
fn test_login_activity_authenticates_via_server_api() {
    let login = read_android_file("LaudaLoginActivity.kt");
    assert!(
        login.contains("/auth/login"),
        "login nativo deve autenticar pela mesma API do app (POST /auth/login)"
    );
    assert!(
        login.contains("KEY_ACCOUNT_NAME") && login.contains("KEY_ACCOUNT_TYPE"),
        "login deve responder KEY_ACCOUNT_NAME/KEY_ACCOUNT_TYPE ao AccountManager"
    );
    assert!(
        login.contains("LaudaAccount"),
        "login deve criar a conta pela peça única LaudaAccount"
    );
}

#[test]
fn test_account_creation_enables_contacts_and_calendar_sync() {
    let account = read_android_file("LaudaAccount.kt");
    assert!(
        account.contains("addAccountExplicitly"),
        "conta deve ser criada com addAccountExplicitly"
    );
    assert!(
        account.contains("setAuthToken"),
        "token da sessão deve ser gravado com setAuthToken"
    );
    assert!(
        account.contains("setIsSyncable") && account.contains("com.android.contacts"),
        "sync de contatos deve ser habilitado na criação da conta"
    );
    assert!(
        account.contains("com.android.calendar"),
        "sync de calendário deve ser habilitado na criação da conta"
    );
    assert!(
        account.contains("setSyncAutomatically"),
        "sync automática deve ser habilitada nas authorities"
    );
}

#[test]
fn test_in_app_login_mirrors_account_from_session_file() {
    let account = read_android_file("LaudaAccount.kt");
    assert!(
        account.contains("syncAccountFromSessionFile"),
        "LaudaAccount deve espelhar a sessão de session.json na conta Android"
    );
    let main = read_android_file("MainActivity.kt");
    assert!(
        main.contains("syncAccountFromSessionFile"),
        "MainActivity deve chamar o espelho de sessão (login interno cria a conta)"
    );
}

#[test]
fn test_build_wiring_copies_login_sources_and_declares_activity() {
    let nightly = read_repo_file("../scripts/publish-nightly.sh");
    assert!(
        nightly.contains("LaudaLoginActivity.kt"),
        "publish-nightly.sh deve copiar LaudaLoginActivity.kt"
    );
    assert!(
        nightly.contains("LaudaAccount.kt"),
        "publish-nightly.sh deve copiar LaudaAccount.kt"
    );
    assert!(
        nightly.contains("in.twolp.lauda.LaudaLoginActivity"),
        "publish-nightly.sh deve declarar LaudaLoginActivity no AndroidManifest"
    );
}
