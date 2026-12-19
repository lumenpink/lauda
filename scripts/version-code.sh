#!/usr/bin/env bash
# ==============================================================================
# Lauda — Derivação do versionCode Android a partir da versão canônica
# ==============================================================================
# Uso: version-code.sh <VERSAO_CANONICA> <DATA_HEAD_AAAAMMDD>
#
# Contrato (Ticket #233): versionCode = AAMMDD * 1000 + (NNN mod 1000),
# onde NNN é o contador "-dev.NNN" da versão calculada pelo cccp (0 quando
# a versão não carrega -dev) e AAMMDD é a data do commit HEAD que está
# sendo compilado, recebida como AAAAMMDD (nunca o relógio solto da
# máquina: a data vem do git). AAMMDD (6 dígitos) é o que cabe no teto
# do Android: AAAAMMDD * 1000 estouraria 2.100.000.000.
#
# A fórmula vence todos os códigos já publicados (262 do índice, 267
# relatado no aparelho e ~26,1 milhões do antigo carimbo de data), é
# monotônica entre merges e respeita o teto do Android (2.100.000.000).
# ==============================================================================
set -euo pipefail

VERSION="${1:-}"
HEAD_DATE="${2:-}"

if ! [[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-dev\.([0-9]+))?(\+.*)?$ ]]; then
    echo "ERR_VERSION_CODE_FORMATO: versão canônica inválida: '$VERSION'" >&2
    exit 1
fi
DEV_NNN="${BASH_REMATCH[2]:-0}"

if ! [[ "$HEAD_DATE" =~ ^[0-9]{8}$ ]]; then
    echo "ERR_VERSION_CODE_DATA: data do HEAD inválida (esperado AAAAMMDD): '$HEAD_DATE'" >&2
    exit 1
fi

DATE6="${HEAD_DATE:2:6}"
echo $((10#$DATE6 * 1000 + (10#$DEV_NNN % 1000)))
