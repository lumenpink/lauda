#!/usr/bin/env bash
# ==============================================================================
# Lauda — Derivação do versionCode Android a partir da versão canônica
# ==============================================================================
# Uso: version-code.sh <VERSAO_CANONICA>
#
# Contrato (Ticket #296, gost#101): a derivação canônica da fábrica —
# a mesma que o gate do Kombinat (kombinat#75) confere na entrega e
# que o lacraia aplica no Gradle:
#   -dev.<N>  -> N (o contador de commits da main, puro)
#   X.Y.Z     -> X*10000 + Y*100 + Z (release limpa)
#   resto     -> fail-fast (ERR_VERSION_CODE_FORMATO)
#
# A fórmula de data do #233 (AAMMDD*1000 + NNN mod 1000) foi
# aposentada aqui: nenhuma entrega do Lauda passava no gate com ela
# (ERR_APK_VERSION_CODE_MISMATCH, dispatch disp-d7d11bf6 de
# 2026-12-24). Os códigos legados de ~26,1M que ela vencia não
# constam do índice atual da Pratilera (entrada única do Lauda:
# versionCode 316, vencido pelo contador atual).
# ==============================================================================
set -euo pipefail

VERSION="${1:-}"

if [[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+-dev\.([0-9]+)(\+.*)?$ ]]; then
    echo $((10#${BASH_REMATCH[1]}))
    exit 0
fi

if [[ "$VERSION" =~ ^([0-9]+)\.([0-9]+)\.([0-9]+)$ ]]; then
    echo $((10#${BASH_REMATCH[1]} * 10000 + 10#${BASH_REMATCH[2]} * 100 + 10#${BASH_REMATCH[3]}))
    exit 0
fi

echo "ERR_VERSION_CODE_FORMATO: versão canônica inválida: '$VERSION'" >&2
exit 1
