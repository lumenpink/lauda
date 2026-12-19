#!/usr/bin/env bash
# ==============================================================================
# Lauda — Teste da derivação do versionCode Android (Ticket #233)
#
# Contrato de scripts/version-code.sh:
#   version-code.sh <VERSAO_CANONICA> <DATA_HEAD_AAAAMMDD>
#   -> imprime AAAAMMDD * 1000 + (NNN mod 1000), onde NNN é o contador
#      "-dev.NNN" da versão calculada pelo cccp (0 quando ausente).
# O código precisa ser monotônico, maior que qualquer código já
# publicado (262, 267 e os ~26,1 milhões do carimbo de data legado) e
# menor que o teto do Android (2.100.000.000).
# ==============================================================================
set -uo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SCRIPT="$REPO_ROOT/scripts/version-code.sh"

FAILED=0

check_eq() {
    local desc="$1" expected="$2" got="$3"
    if [ "$got" = "$expected" ]; then
        echo "  [PASS] $desc -> $got"
    else
        echo "  [FAIL] $desc -> esperado $expected, obtido $got"
        FAILED=1
    fi
}

check_gt() {
    local desc="$1" a="$2" b="$3"
    if [ "$a" -gt "$b" ]; then
        echo "  [PASS] $desc ($a > $b)"
    else
        echo "  [FAIL] $desc ($a deveria ser > $b)"
        FAILED=1
    fi
}

if [ ! -x "$SCRIPT" ]; then
    echo "❌ [RED] $SCRIPT ausente ou não executável."
    exit 1
fi

echo "=== [TEST] Derivação do versionCode (Ticket #233) ==="

# Caso canônico atual: dev.307 com HEAD em 2026-12-18
check_eq "dev.307 @20261218" "20261218307" "$("$SCRIPT" "0.6.0-dev.307+20261218.6422224" "20261218")"

# Sem metadados de build
check_eq "dev.262 @20261212" "20261212262" "$("$SCRIPT" "0.6.0-dev.262" "20261212")"

# NNN com 4 dígitos entra pelo mod 1000, sem estourar a casa do dia
check_eq "dev.1234 @20270101" "20270101234" "$("$SCRIPT" "0.7.0-dev.1234+20270101.abcdef0" "20270101")"

# Estável (sem -dev): NNN = 0
check_eq "estável 0.6.0 @20270102" "20270102000" "$("$SCRIPT" "0.6.0" "20270102")"

# Vence todos os códigos já publicados
CODE_NOVO="$("$SCRIPT" "0.6.0-dev.307+20261218.6422224" "20261218")"
check_gt "novo > 267 (relatado no aparelho)" "$CODE_NOVO" "267"
check_gt "novo > 262 (índice da Pratilera)" "$CODE_NOVO" "262"
check_gt "novo > 26121519 (carimbo de data legado)" "$CODE_NOVO" "26121519"

# Teto do Android
if [ "$CODE_NOVO" -lt 2100000000 ]; then
    echo "  [PASS] novo < 2100000000 (teto do Android)"
else
    echo "  [FAIL] novo estourou o teto do Android: $CODE_NOVO"
    FAILED=1
fi

# Monotonicidade: mesmo dia, NNN maior -> código maior
A="$("$SCRIPT" "0.6.0-dev.307+20261218.6422224" "20261218")"
B="$("$SCRIPT" "0.6.0-dev.308+20261218.aaaaaaa" "20261218")"
check_gt "mesmo dia, dev seguinte" "$B" "$A"

# Monotonicidade: dia seguinte, mesmo com NNN menor (pós-tag), código maior
C="$("$SCRIPT" "0.7.0-dev.1+20261219.bbbbbbb" "20261219")"
check_gt "dia seguinte, dev.1" "$C" "$A"

# Entrada inválida falha ruidosamente (fail-fast)
if "$SCRIPT" "lixo" "20261218" >/dev/null 2>&1; then
    echo "  [FAIL] versão inválida deveria falhar"
    FAILED=1
else
    echo "  [PASS] versão inválida falha (fail-fast)"
fi

if [ "$FAILED" -ne 0 ]; then
    echo "❌ [RED] Derivação do versionCode reprovada."
    exit 1
fi
echo "✔ [GREEN] Derivação do versionCode aprovada."
