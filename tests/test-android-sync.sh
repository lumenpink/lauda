#!/usr/bin/env bash
# ==============================================================================
# Lauda — Teste de Integridade dos SyncAdapters Android (Ticket #238)
# ==============================================================================
# Garante que os adaptadores de contatos e calendário reconciliam de verdade:
#  - motores de sync existem e os onPerformSync delegam (nada de stub com Log);
#  - contatos: ContactsContract <-> POST /contacts/sync com token persistido;
#  - calendário: CalendarContract <-> CalDAV (sync-collection + PUT/DELETE);
#  - erros aparecem nos contadores do SyncResult, nunca engolidos;
#  - a fiacao de build copia os motores Kotlin novos.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
ANDROID_DIR="$REPO_ROOT/lauda-client/android"
SYNC_KT="$ANDROID_DIR/LaudaSyncService.kt"
CAL_KT="$ANDROID_DIR/LaudaCalendarSyncService.kt"
CONTACTS_KT="$ANDROID_DIR/LaudaContactsSync.kt"
CALENDAR_KT="$ANDROID_DIR/LaudaCalendarSync.kt"
NIGHTLY="$REPO_ROOT/scripts/publish-nightly.sh"

echo "================================================================="
echo "Lauda — Validação dos SyncAdapters Android (Ticket #238)"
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

# --- 1. Motores existem e os adaptadores delegam (fim do stub) -----------------
check "motor de contatos existe" test -f "$CONTACTS_KT"
check "motor de calendário existe" test -f "$CALENDAR_KT"
check "adaptador de contatos delega ao motor" grep -q "LaudaContactsSync" "$SYNC_KT"
check "adaptador de calendário delega ao motor" grep -q "LaudaCalendarSync" "$CAL_KT"
check_absent "stub de contatos removido" grep -q "A reconciliação real consome o lote gerado pelo módulo Rust" "$SYNC_KT"
check_absent "stub de calendário removido" grep -q "A reconciliação real consome o lote gerado pelo módulo Rust" "$CAL_KT"

# --- 2. Contatos: ContactsContract <-> /contacts/sync ---------------------------
check "contatos usam ContactsContract" grep -q "ContactsContract" "$CONTACTS_KT"
check "contatos escrevem via applyBatch/ContentProviderOperation" grep -q "applyBatch\|ContentProviderOperation" "$CONTACTS_KT"
check "contatos consultam como sync adapter" grep -q "caller_is_syncadapter\|CALLER_IS_SYNCADAPTER" "$CONTACTS_KT"
check "contatos sobem/descem por /contacts/sync" grep -q "/contacts/sync" "$CONTACTS_KT"
check "contatos enviam upserts" grep -q "upserts" "$CONTACTS_KT"
check "contatos enviam deleted_ids" grep -q "deleted_ids" "$CONTACTS_KT"
check "token de sync de contatos persistido" grep -q "contacts_sync_token" "$CONTACTS_KT"
check "sessão via blockingGetAuthToken" grep -q "blockingGetAuthToken" "$CONTACTS_KT"

# --- 3. Calendário: CalendarContract <-> CalDAV ---------------------------------
check "calendário usa CalendarContract" grep -q "CalendarContract" "$CALENDAR_KT"
check "calendário desce via sync-collection" grep -q "sync-collection" "$CALENDAR_KT"
check "calendário fala com /dav/calendars/" grep -q "/dav/calendars/" "$CALENDAR_KT"
check "calendário sobe via PUT" grep -q '"PUT"' "$CALENDAR_KT"
check "calendário exclui via DELETE" grep -q '"DELETE"' "$CALENDAR_KT"
check "token de sync de calendário persistido" grep -q "calendar_sync_token" "$CALENDAR_KT"
check "calendário usa a peça de sessão compartilhada" grep -q "LaudaSyncSupport" "$CALENDAR_KT"
# Defesa em profundidade do #256: o portão de verdade é a compilação
# Gradle (job android-compile), mas o qualificador errado que quebrou
# o build fica travado aqui também.
check "calendário usa Calendars.CAL_ACCESS_OWNER (herdado de CalendarColumns)" grep -q "Calendars.CAL_ACCESS_OWNER" "$CALENDAR_KT"
check_absent "nome inexistente ACCESS_OWNER (sem o prefixo CAL_) fora" grep -q "\.ACCESS_OWNER" "$CALENDAR_KT"
check_absent "classe inexistente CalendarAccessLevels fora" grep -q "CalendarAccessLevels" "$CALENDAR_KT"

# --- 4. Erros visíveis no SyncResult ---------------------------------------------
check "contatos contam erro de IO no SyncResult" grep -q "numIoExceptions" "$CONTACTS_KT"
check "contatos contam erro de auth no SyncResult" grep -q "numAuthExceptions" "$CONTACTS_KT"
check "calendário conta erro de IO no SyncResult" grep -q "numIoExceptions" "$CALENDAR_KT"
check "calendário conta erro de auth no SyncResult" grep -q "numAuthExceptions" "$CALENDAR_KT"

# --- 5. Segredos fora de log -------------------------------------------------------
check_absent "contatos não registram senha em log" grep -q "Log\..*password" "$CONTACTS_KT"
check_absent "calendário não registra senha em log" grep -q "Log\..*password" "$CALENDAR_KT"

# --- 6. Fiacao de build --------------------------------------------------------------
check "publish-nightly copia LaudaContactsSync.kt" grep -q "LaudaContactsSync.kt" "$NIGHTLY"
check "publish-nightly copia LaudaCalendarSync.kt" grep -q "LaudaCalendarSync.kt" "$NIGHTLY"

echo "================================================================="
if [ "$FAILED" -ne 0 ]; then
    echo "❌ SyncAdapters Android fora do contrato do #238."
    exit 1
fi
echo "✅ SyncAdapters Android conforme o #238."
