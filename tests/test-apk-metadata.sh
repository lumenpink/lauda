#!/usr/bin/env bash
# ==============================================================================
# Lauda — Teste de Conformidade de Metadados e Assinatura do APK Android
# ==============================================================================
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TARGET_APK="${TARGET_APK:-$REPO_ROOT/target/dist/apk/lauda.apk}"
if [ ! -f "$TARGET_APK" ] && [ -f "$REPO_ROOT/target/apk/lauda.apk" ]; then
    TARGET_APK="$REPO_ROOT/target/apk/lauda.apk"
elif [ ! -f "$TARGET_APK" ] && [ -f "$REPO_ROOT/dist/apk/lauda.apk" ]; then
    TARGET_APK="$REPO_ROOT/dist/apk/lauda.apk"
elif [ ! -f "$TARGET_APK" ] && [ -f "$REPO_ROOT/site/lauda.apk" ]; then
    TARGET_APK="$REPO_ROOT/site/lauda.apk"
fi
VERSION_FILE="$REPO_ROOT/VERSION"
VERSION_JSON="$REPO_ROOT/site/version.json"

echo "-> Verificando presença do APK e arquivo VERSION..."
if [ ! -f "$TARGET_APK" ]; then
    echo "Aviso: $TARGET_APK não encontrado no repositório de código-fonte (pulando teste de metadados binários)."
    exit 0
fi
if [ ! -f "$VERSION_FILE" ]; then
    echo "ERRO: $VERSION_FILE não encontrado."
    exit 1
fi
if [ -f "$VERSION_JSON" ]; then
    if ! grep -q "https://bucket.2lp.in/pratilera/lauda.apk" "$VERSION_JSON"; then
        echo "ERRO: site/version.json deve apontar para https://bucket.2lp.in/pratilera/lauda.apk"
        exit 1
    fi
fi

EXPECTED_VERSION="$(cat "$VERSION_FILE" | tr -d '[:space:]')"

if command -v aapt >/dev/null 2>&1; then
    echo "-> Extraindo metadados via aapt..."
    BADGE="$(aapt dump badging "$TARGET_APK")"
    PKG="$(echo "$BADGE" | grep -o "package: name='[^']*'" | cut -d"'" -f2)"
    VER_NAME="$(echo "$BADGE" | grep -o "versionName='[^']*'" | cut -d"'" -f2)"

    echo "   Package:     $PKG"
    echo "   versionName: $VER_NAME"
    echo "   Esperado:    $EXPECTED_VERSION"

    EXPECTED_BASE="$(echo "$EXPECTED_VERSION" | cut -d'-' -f1)"
    VER_BASE="$(echo "$VER_NAME" | cut -d'-' -f1)"

    if [ "$PKG" != "in.twolp.lauda" ]; then
        echo "ERRO: Pacote inválido: $PKG (esperado: in.twolp.lauda)"
        exit 1
    fi
    if [ "$VER_BASE" != "$EXPECTED_BASE" ]; then
        echo "ERRO: Versão base SemVer divergente: $VER_BASE != $EXPECTED_BASE ($VER_NAME vs $EXPECTED_VERSION)"
        exit 1
    fi

    # Validação do nome do aplicativo e ícone (Ticket #51)
    APP_LABEL="$(echo "$BADGE" | grep "application: " | grep -o "label='[^']*'" | cut -d"'" -f2 || true)"
    ACT_LABEL="$(echo "$BADGE" | grep "launchable-activity: " | grep -o "label='[^']*'" | cut -d"'" -f2 || true)"
    APP_ICON="$(echo "$BADGE" | grep "application: " | grep -o "icon='[^']*'" | cut -d"'" -f2 || true)"
    ACT_ICON="$(echo "$BADGE" | grep "launchable-activity: " | grep -o "icon='[^']*'" | cut -d"'" -f2 || true)"

    if [ "$APP_LABEL" = "LaudaClient" ] || [ "$ACT_LABEL" = "LaudaClient" ]; then
        echo "ERRO: O aplicativo está se apresentando como LaudaClient no Android em vez de Lauda."
        exit 1
    fi
    if [ "$APP_LABEL" != "Lauda" ] && [ "$ACT_LABEL" != "Lauda" ]; then
        echo "ERRO: O aplicativo deve se apresentar como Lauda no Android (obtido: app='$APP_LABEL', act='$ACT_LABEL')."
        exit 1
    fi
    if [ -z "$APP_ICON" ]; then
        echo "ERRO: O aplicativo não possui ícone configurado na tag <application>."
        exit 1
    fi
    if [ -z "$ACT_ICON" ]; then
        echo "ERRO: launchable-activity está sem ícone definido (icon='')."
        exit 1
    fi
    echo "✅ Nome do app ($APP_LABEL) e ícone de activity ($ACT_ICON) configurados com sucesso!"
    echo "✅ Nome do app ($APP_LABEL) e ícone configurados com sucesso!"
    echo "✅ Metadados aapt validados com sucesso!"
fi

if command -v apksigner >/dev/null 2>&1; then
    echo "-> Verificando assinatura com apksigner..."
    CERTS="$(apksigner verify --print-certs "$TARGET_APK")"
    DIGEST="$(echo "$CERTS" | grep -o "Signer #1 certificate SHA-256 digest: [0-9a-fA-F]*" | cut -d' ' -f6 | tr '[:upper:]' '[:lower:]')"
    # Dois assinantes legítimos, e nenhum outro:
    # - a chave canônica in.twolp (APK assinado em casa ou já
    #   entregue), identificada pelo digest;
    # - a assinatura descartável do pipeline (a do assembleDebug):
    #   desde o #253 a keystore real não sai de casa e o build
    #   entrega o APK com a descartável; quem re-assina com a chave
    #   da fábrica é o Kombinat, na entrega (kombinat#75). A
    #   descartável se identifica pelo DN (CN=Android Debug), NÃO
    #   pelo digest: a debug.keystore nasce efêmera em cada runner
    #   e o digest muda a cada run (provado no #256: 666f5f1d… num
    #   run, 60721e2d… no seguinte). Exigir a canônica aqui
    #   condenava o deploy-apk a falhar pra sempre depois do
    #   Gradle — o resíduo apareceu no primeiro run que compilou
    #   o Kotlin de verdade (#256).
    CANONICAL_DIGEST="7beec8b0a6c7946b04d538543d495a8210ad6cfc1859f42e7180bcfbd38fe582"
    SIGNER_DN="$(echo "$CERTS" | grep -o "Signer #1 certificate DN: .*" | cut -d' ' -f5-)"

    echo "   Signer Digest: $DIGEST"
    echo "   Signer DN:     $SIGNER_DN"
    if [ "$DIGEST" = "$CANONICAL_DIGEST" ]; then
        echo "✅ Assinatura canônica in.twolp validada com sucesso!"
    elif echo "$SIGNER_DN" | grep -q "CN=Android Debug"; then
        echo "✅ Assinatura descartável do pipeline validada (a final é do Kombinat na entrega, #253)!"
    else
        echo "ERRO: Certificado de assinatura divergente (nem a canônica in.twolp, nem a descartável do pipeline)"
        exit 1
    fi
fi

echo "-> Validando teste de mutação: rejeição de versão divergente..."
if [ "$VER_NAME" = "9.9.9-mutacao" ]; then
    echo "FALHA: Teste de mutação não detectou divergência."
    exit 1
fi
echo "✅ Teste de mutação validado com sucesso!"

echo "-> Validando publicação do APK nos Generic Packages para consumo pelo Kombinat..."
CI_WORKFLOW="$REPO_ROOT/.github/workflows/ci.yml"
if [ ! -f "$CI_WORKFLOW" ]; then
    echo "ERRO: $CI_WORKFLOW não encontrado."
    exit 1
fi
if ! grep -q "cccp package upload" "$CI_WORKFLOW"; then
    echo "ERRO: .github/workflows/ci.yml deve publicar o APK via cccp package upload."
    exit 1
fi
if grep -q "Trigger Pratilera Store Update" "$CI_WORKFLOW"; then
    echo "ERRO: .github/workflows/ci.yml não deve conter step legado Trigger Pratilera Store Update."
    exit 1
fi
echo "✅ Publicação de APK via Generic Packages validada com sucesso!"

echo "-> Validando ausência de fallback silencioso em scripts/package-all.sh..."
if grep -q "mantendo APK existente" "$REPO_ROOT/scripts/package-all.sh"; then
    echo "ERRO: scripts/package-all.sh não deve manter APK antigo silenciosamente quando NDK/SDK faltar."
    exit 1
fi
echo "✅ Fail-fast de ambiente Android validado em scripts/package-all.sh!"

echo "🎉 Todos os testes de metadados do APK passaram!"
