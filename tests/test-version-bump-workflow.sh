#!/usr/bin/env bash
# ==============================================================================
# Lauda — Auditoria estática do job de bump de versão (Ticket #233)
#
# O job version-bump é quem devolve o VERSION calculado pelo cccp à main
# depois do merge pela forja. Este teste trava o contrato dele no
# workflow: gatilho, imagem com cccp, histórico completo, [skip ci],
# guarda anti-laço e push com retry/rebase. As verificações são feitas
# sobre a seção do job, não sobre o arquivo inteiro.
# ==============================================================================
set -uo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WORKFLOW="$REPO_ROOT/.forgejo/workflows/ci.yml"

FAILED=0

echo "=== [TEST] Job version-bump no workflow (Ticket #233) ==="

if [ ! -f "$WORKFLOW" ]; then
    echo "❌ [RED] $WORKFLOW ausente."
    exit 1
fi

# Extrai a seção do job version-bump (indentação de 2 espaços em jobs:)
JOB_SECTION="$(awk '
    /^  version-bump:/ { in_job = 1 }
    in_job && /^  [a-z][a-z0-9-]*:/ && $0 !~ /^  version-bump:/ { in_job = 0 }
    in_job { print }
' "$WORKFLOW")"

if [ -z "$JOB_SECTION" ]; then
    echo "  [FAIL] job version-bump existe"
    echo "❌ [RED] Auditoria do job version-bump reprovada (job ausente)."
    exit 1
fi
echo "  [PASS] job version-bump existe"

need() {
    local desc="$1" pattern="$2"
    if echo "$JOB_SECTION" | grep -qF -- "$pattern"; then
        echo "  [PASS] $desc"
    else
        echo "  [FAIL] $desc (padrão ausente na seção do job: $pattern)"
        FAILED=1
    fi
}

need "job depende dos testes" "needs: [test]"
need "job só em push na main" "github.ref == 'refs/heads/main'"
need "job roda na imagem gost-ci-wasm (com cccp)" "gost-ci-wasm"
need "checkout com histórico completo e tags" "fetch-depth: 0"
need "cálculo pela regra do cccp" "cccp gen-version"
need "escrita do VERSION pelo cccp" "gen-version -f dev -w"
need "regenera os manifestos do site" "sync-version-manifests.sh"
need "commit de bump carrega [skip ci]" "[skip ci]"
need "guarda anti-laço olha a mensagem do HEAD" "head_commit"
need "push de volta para a main" "git push origin main"
need "push com rebase em caso de corrida" "pull --rebase"
need "identidade do bot de versão" "Lauda Version Bot"

# O job não pode instalar nada em runtime (CI hermética, GOST)
if echo "$JOB_SECTION" | grep -qE "cargo install|apt-get install|apt install|curl .*\|.*sh|rustup"; then
    echo "  [FAIL] job version-bump instala ferramentas em runtime (CI não hermética)"
    FAILED=1
else
    echo "  [PASS] job version-bump não instala nada em runtime"
fi

if [ "$FAILED" -ne 0 ]; then
    echo "❌ [RED] Auditoria do job version-bump reprovada."
    exit 1
fi
echo "✔ [GREEN] Job version-bump conforme o contrato do #233."
