#!/usr/bin/env bash
# ==============================================================================
# Lauda — Auditoria estática do job de bump de versão (Ticket #233)
#
# O job version-bump é quem devolve o VERSION calculado pelo cccp à main
# depois do merge pela forja. Este teste trava o contrato dele no
# workflow: gatilho, imagem com cccp, histórico completo, [skip ci],
# guarda anti-laço e a rota do PR curto (gost#85): a protection da main
# recusa push direto (run 3757), então o bump nasce na branch
# chore/version-bump-<NNN> e vira PR. Desde o #258 o laço se fecha no
# próprio job: ele lê o veredito do run no GitHub pro head exato e
# mergeia pela API da forja (o auto-merge nativo não lê os checks do
# GitHub), e as coordenadas da forja vêm de variáveis do repo (#251).
# As verificações são feitas sobre a seção do job, não sobre o
# arquivo inteiro.
# ==============================================================================
set -uo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WORKFLOW="$REPO_ROOT/.github/workflows/ci.yml"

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
need "merge do bump carrega [skip ci]" "[skip ci]"
need "guarda anti-laço olha a mensagem do HEAD" "head_commit"
need "identidade do bot de versão" "Lauda Version Bot"
need "branch curta do bump (gost#85)" "chore/version-bump-"
need "abre PR pela API da forja" "/pulls"
need "laço lê o veredito dos runs no GitHub" "actions/runs"
need "veredito preso ao head exato da branch" "head_sha"
need "endereço da forja por variável do repo" "vars.FORGE_URL"
need "repo da forja por variável do repo" "vars.FORGE_REPO"
need "merge preso ao head exato" "head_commit_id"
need "branch do bump apagada após o merge" "delete_branch_after_merge"
need "credencial da esteira pra API" "GAMBI_2LP_IN_TOKEN"

# O auto-merge nativo da forja não lê os checks do GitHub (#258) e os
# endereços da forja não são mais constantes no job (#251)
for proibido in "merge_when_checks_succeed" "https://gambi.2lp.in/api/v1" "/repos/lumen/lauda"; do
    if echo "$JOB_SECTION" | grep -qF -- "$proibido"; then
        echo "  [FAIL] job version-bump contém trecho proibido: $proibido"
        FAILED=1
    else
        echo "  [PASS] job version-bump sem o trecho proibido: $proibido"
    fi
done

# Push direto na main é o desenho recusado pela protection (run 3757)
if echo "$JOB_SECTION" | grep -qF "git push origin main"; then
    echo "  [FAIL] job version-bump empurra direto na main (rota é o PR curto, gost#85)"
    FAILED=1
else
    echo "  [PASS] job version-bump não empurra direto na main"
fi

# O merge do bump carrega [skip ci] e não dispara run; sem o dispatch
# manual não há como rodar a CD sobre a main já bumpada na mesma rodada
if grep -qF "workflow_dispatch" "$WORKFLOW"; then
    echo "  [PASS] workflow tem gatilho workflow_dispatch"
else
    echo "  [FAIL] workflow sem gatilho workflow_dispatch"
    FAILED=1
fi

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
echo "✔ [GREEN] Job version-bump conforme o contrato do #233/#258."
