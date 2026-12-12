#!/usr/bin/env bash
# TESTE: Versao nightly no ci.yml incorpora COMMIT_HASH atual quando VERSION esta defasado (#181)
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WORKFLOW="$ROOT_DIR/.forgejo/workflows/ci.yml"

if ! grep -q 'RAW_VER%%+\*' "$WORKFLOW"; then
    echo "FALHA: ci.yml ainda reutiliza VERSION -dev.* sem atualizar DATE_TAG/COMMIT_HASH."
    exit 1
fi

if ! grep -q 'RAW_VER" == \*".${COMMIT_HASH}"' "$WORKFLOW"; then
    echo "FALHA: ci.yml nao verifica se RAW_VER ja termina com .COMMIT_HASH."
    exit 1
fi

echo "OK: ci.yml deriva NIGHTLY_VER com o COMMIT_HASH atual quando VERSION nao coincide."
