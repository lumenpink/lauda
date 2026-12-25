#!/usr/bin/env bash
# ==============================================================================
# Lauda — Teste da derivação do versionCode Android (Ticket #296)
#
# Contrato de scripts/version-code.sh (derivação canônica, gost#101):
#   version-code.sh <VERSAO_CANONICA>
#   -> -dev.<N> imprime N (o contador puro, sem data e sem mod);
#      X.Y.Z limpo imprime X*10000 + Y*100 + Z;
#      qualquer outra forma falha ruidosamente (fail-fast).
# É esta a derivação que o gate do Kombinat (kombinat#75) confere na
# entrega pra Pratilera. A fórmula de data do #233 (AAMMDD*1000 +
# NNN mod 1000) foi aposentada no #296: nenhuma entrega passava no
# gate com ela (ERR_APK_VERSION_CODE_MISMATCH).
# O código precisa vencer o publicado no índice (316) e respeitar o
# teto do Android (2.100.000.000).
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

echo "=== [TEST] Derivação do versionCode (Ticket #296) ==="

# Dev: o contador puro
check_eq "dev.307" "307" "$("$SCRIPT" "0.6.0-dev.307+20261218.6422224")"
check_eq "dev.262" "262" "$("$SCRIPT" "0.6.0-dev.262")"

# NNN com 4 dígitos entra inteiro, sem mod
check_eq "dev.1234" "1234" "$("$SCRIPT" "0.7.0-dev.1234+20270101.abcdef0")"

# Release limpa: X*10000 + Y*100 + Z
check_eq "estável 0.6.0" "600" "$("$SCRIPT" "0.6.0")"
check_eq "estável 0.7.2" "702" "$("$SCRIPT" "0.7.2")"
check_eq "estável 1.0.0" "10000" "$("$SCRIPT" "1.0.0")"

# Vence o publicado no índice da Pratilera
CODE_NOVO="$("$SCRIPT" "0.6.0-dev.402+20261223.d2e9c7f")"
check_gt "novo > 316 (índice da Pratilera)" "$CODE_NOVO" "316"

# Teto do Android
if [ "$CODE_NOVO" -lt 2100000000 ]; then
    echo "  [PASS] novo < 2100000000 (teto do Android)"
else
    echo "  [FAIL] novo estourou o teto do Android: $CODE_NOVO"
    FAILED=1
fi

# Monotonicidade: dev seguinte, código maior
A="$("$SCRIPT" "0.6.0-dev.402+20261223.d2e9c7f")"
B="$("$SCRIPT" "0.6.0-dev.403+20261224.aaaaaaa")"
check_gt "dev seguinte" "$B" "$A"

# Entradas inválidas falham ruidosamente (fail-fast)
for V in "lixo" "0.6.0-dev" "1.2" "0.6.0-dev.x"; do
    if "$SCRIPT" "$V" >/dev/null 2>&1; then
        echo "  [FAIL] versão inválida deveria falhar: $V"
        FAILED=1
    else
        echo "  [PASS] versão inválida falha (fail-fast): $V"
    fi
done

if [ "$FAILED" -ne 0 ]; then
    echo "❌ [RED] Derivação do versionCode reprovada."
    exit 1
fi
echo "✔ [GREEN] Derivação do versionCode aprovada."
