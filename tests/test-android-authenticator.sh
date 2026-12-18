#!/usr/bin/env bash
# ==============================================================================
# Lauda — Teste de Integridade do Authenticator Android (Ticket #225)
# ==============================================================================
# Garante que a conta Lauda pode ser criada nas contas do Android:
#  - addAccount devolve KEY_INTENT para a tela de login (nada de Bundle vazio);
#  - getAuthToken devolve o token da sessao ou forca novo login via KEY_INTENT;
#  - a criacao da conta habilita o sync de contatos e calendario;
#  - o login interno do app (session.json) tambem cria/atualiza a conta;
#  - a fiacao de build copia os fontes Kotlin e declara a activity no manifesto.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
ANDROID_DIR="$REPO_ROOT/lauda-client/android"
AUTH_KT="$ANDROID_DIR/LaudaAuthenticatorService.kt"
ACCOUNT_KT="$ANDROID_DIR/LaudaAccount.kt"
LOGIN_KT="$ANDROID_DIR/LaudaLoginActivity.kt"
MAIN_KT="$ANDROID_DIR/MainActivity.kt"
NIGHTLY="$REPO_ROOT/scripts/publish-nightly.sh"

echo "================================================================="
echo "Lauda — Validação do Authenticator Android (Ticket #225)"
echo "================================================================="

FAILED=0

check() {
    local desc="$1"; shift
    if "$@" >/dev/null 2>&1; then
        echo "✓ $desc"
    else
        echo "❌ Falha: $desc"
        FAILED=1
    fi
}

check_absent() {
    local desc="$1"; shift
    if "$@" >/dev/null 2>&1; then
        echo "❌ Falha: $desc"
        FAILED=1
    else
        echo "✓ $desc"
    fi
}

# --- 1. Authenticator: addAccount/getAuthToken sem bundle vazio ----------------
check "authenticator existe" test -f "$AUTH_KT"
check "addAccount devolve KEY_INTENT" grep -q "KEY_INTENT" "$AUTH_KT"
check "getAuthToken usa peekAuthToken" grep -q "peekAuthToken" "$AUTH_KT"
check "getAuthToken devolve KEY_AUTHTOKEN" grep -q "KEY_AUTHTOKEN" "$AUTH_KT"
check "authenticator aponta para LaudaLoginActivity" grep -q "LaudaLoginActivity" "$AUTH_KT"
check_absent "addAccount nao retorna Bundle() vazio" grep -q "): Bundle = Bundle()" "$AUTH_KT"

# --- 2. Activity de login nativa ----------------------------------------------
check "LaudaLoginActivity existe" test -f "$LOGIN_KT"
check "login autentica em /auth/login" grep -q "/auth/login" "$LOGIN_KT"
check "login responde KEY_ACCOUNT_NAME" grep -q "KEY_ACCOUNT_NAME" "$LOGIN_KT"
check "login responde KEY_ACCOUNT_TYPE" grep -q "KEY_ACCOUNT_TYPE" "$LOGIN_KT"
check "login usa a peca LaudaAccount" grep -q "LaudaAccount" "$LOGIN_KT"
check_absent "login nao registra senha em log" grep -q "Log\..*password" "$LOGIN_KT"

# --- 3. Peca unica de conta + sync ---------------------------------------------
check "LaudaAccount existe" test -f "$ACCOUNT_KT"
check "conta criada com addAccountExplicitly" grep -q "addAccountExplicitly" "$ACCOUNT_KT"
check "token gravado com setAuthToken" grep -q "setAuthToken" "$ACCOUNT_KT"
check "sync de contatos habilitado (setIsSyncable)" grep -q "setIsSyncable.*com.android.contacts\|com.android.contacts.*setIsSyncable\|AUTHORITY_CONTACTS" "$ACCOUNT_KT"
check "sync de calendario habilitado" grep -q "com.android.calendar" "$ACCOUNT_KT"
check "sync automatica habilitada (setSyncAutomatically)" grep -q "setSyncAutomatically" "$ACCOUNT_KT"
check "espelho da sessao via session.json" grep -q "syncAccountFromSessionFile" "$ACCOUNT_KT"
check_absent "LaudaAccount nao registra token em log" grep -q "Log\..*token" "$ACCOUNT_KT"

# --- 4. Login interno do app cria a conta ---------------------------------------
check "MainActivity espelha a sessao na conta Android" grep -q "syncAccountFromSessionFile" "$MAIN_KT"

# --- 5. Fiacao de build ----------------------------------------------------------
check "publish-nightly copia LaudaLoginActivity.kt" grep -q "LaudaLoginActivity.kt" "$NIGHTLY"
check "publish-nightly copia LaudaAccount.kt" grep -q "LaudaAccount.kt" "$NIGHTLY"
check "publish-nightly declara a activity no manifesto" grep -q "in.twolp.lauda.LaudaLoginActivity" "$NIGHTLY"

echo "================================================================="
if [ "$FAILED" -ne 0 ]; then
    echo "❌ Authenticator Android fora do contrato do #225."
    exit 1
fi
echo "✅ Authenticator Android conforme o #225."
