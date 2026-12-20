#!/usr/bin/env bash
# ==============================================================================
# Lauda — Script de Compilação & Publicação Contínua do Canal Nightly
# ==============================================================================
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
SITE_DIR="$REPO_ROOT/site"
DIST_APK_DIR="${DIST_APK_DIR:-$REPO_ROOT/target/dist/apk}"
BUCKET_NAME="lauda-downloads"
REMOTE_KEY="lauda-nightly.apk"
NIGHTLY_APK_PATH="$DIST_APK_DIR/lauda-nightly.apk"
MANIFEST_PATH="$SITE_DIR/version-nightly.json"

export JAVA_HOME="${JAVA_HOME:-/usr/lib/jvm/java-17-openjdk-amd64}"
export ANDROID_HOME="${ANDROID_HOME:-/opt/android-sdk}"
export ANDROID_NDK_HOME="${ANDROID_NDK_HOME:-/opt/android-sdk/ndk/27.2.12479018}"
export NDK_HOME="${NDK_HOME:-$ANDROID_NDK_HOME}"
export PATH="${JAVA_HOME}/bin:${ANDROID_NDK_HOME}/toolchains/llvm/prebuilt/linux-x86_64/bin:${PATH}"

DX_BIN="$(command -v dx 2>/dev/null || echo "/home/lumen/.local/dx-0.7/bin/dx")"

LLVM_STRIP="${ANDROID_NDK_HOME}/toolchains/llvm/prebuilt/linux-x86_64/bin/llvm-strip"
if [ ! -x "$LLVM_STRIP" ]; then
    LLVM_STRIP="$(command -v llvm-strip 2>/dev/null || echo "llvm-strip")"
fi

echo "================================================================="
echo "Lauda — Compilação e Publicação do Canal Nightly"
echo "================================================================="

cd "$REPO_ROOT"
git config --global --add safe.directory "$REPO_ROOT" 2>/dev/null || true

# 1. Metadados da versão
BASE_VERSION="$(cat "$REPO_ROOT/VERSION" | tr -d '[:space:]')"
DATE_STR="$(date +%Y%m%d)"
GIT_HASH="$(git rev-parse --short HEAD)"
NIGHTLY_VERSION="$BASE_VERSION"
# Ticket #233: versionCode derivado da versão canônica (fonte única),
# usando a data do commit HEAD — nunca o relógio solto da máquina.
HEAD_DATE="$(git -C "$REPO_ROOT" log -1 --format=%cd --date=format:%Y%m%d)"
VERSION_CODE="$("$SCRIPT_DIR/version-code.sh" "$BASE_VERSION" "$HEAD_DATE")"
PUBLISHED_AT="$(date -u +"%Y-%m-%dT%H:%M:%SZ")"

echo "-> Versão Base (versionName): $BASE_VERSION"
echo "-> versionCode:               $VERSION_CODE"
echo "-> Commit HEAD:               $GIT_HASH"

# 2. Compilar alvos nativos Android (x86_64 e aarch64) com dx
echo "-> Limpando ícones conflitantes anteriores do target..."
rm -f "$REPO_ROOT/target/dx/lauda-client/release/android/app/app/src/main/res"/mipmap-*/*.png 2>/dev/null || true
rm -f "$REPO_ROOT/target/dx/lauda-client/release/android/app/app/src/main/res"/mipmap-*/*.webp 2>/dev/null || true

echo "-> Compilando alvos Android com dx (x86_64)..."
$DX_BIN build -p lauda-client --android --renderer webview --release --target x86_64-linux-android

echo "-> Compilando alvos Android com dx (aarch64)..."
$DX_BIN build -p lauda-client --android --renderer webview --release --target aarch64-linux-android

# 3. Strip das bibliotecas JNI compartilhadas
echo "-> Removendo símbolos de depuração das bibliotecas JNI..."
$LLVM_STRIP --strip-all "$REPO_ROOT/target/dx/lauda-client/release/android/app/app/src/main/jniLibs"/*/*.so

# 4. Ajustar build.gradle.kts para versionCode, versionName e useLegacyPackaging
GRADLE_BUILD_KTS="$REPO_ROOT/target/dx/lauda-client/release/android/app/app/build.gradle.kts"
echo "-> Configurando packaging e versão em $GRADLE_BUILD_KTS..."

sed -i "s/versionCode = [0-9]\+/versionCode = $VERSION_CODE/g" "$GRADLE_BUILD_KTS"
sed -i "s/versionName = \".*\"/versionName = \"$BASE_VERSION\"/g" "$GRADLE_BUILD_KTS"
sed -i 's/applicationId = ".*"/applicationId = "in.twolp.lauda"/g' "$GRADLE_BUILD_KTS"
rm -f "$REPO_ROOT/target/dx/lauda-client/release/android/app/app/src/main/res"/mipmap-*/*.webp 2>/dev/null || true

# Injetar useLegacyPackaging se não estiver presente
if ! grep -q "useLegacyPackaging = true" "$GRADLE_BUILD_KTS"; then
    python3 -c "
path = '$GRADLE_BUILD_KTS'
with open(path, 'r') as f:
    content = f.read()

# Substituir o bloco jniLibs padrão por useLegacyPackaging
old_block = '''            packaging {
                jniLibs.keepDebugSymbols.add(\"*/arm64-v8a/*.so\")
                jniLibs.keepDebugSymbols.add(\"*/armeabi-v7a/*.so\")
                jniLibs.keepDebugSymbols.add(\"*/x86/*.so\")
                jniLibs.keepDebugSymbols.add(\"*/x86_64/*.so\")
            }'''
new_block = '''            packaging {
                jniLibs {
                    useLegacyPackaging = true
                }
            }'''
if old_block in content:
    content = content.replace(old_block, new_block)
    with open(path, 'w') as f:
        f.write(content)
"
fi

# Injetar dependência androidx.work:work-runtime-ktx em build.gradle.kts
if [ -f "$GRADLE_BUILD_KTS" ]; then
    if ! grep -q "androidx.work:work-runtime-ktx" "$GRADLE_BUILD_KTS"; then
        echo "-> Injetando androidx.work:work-runtime-ktx em $GRADLE_BUILD_KTS..."
        sed -i '/dependencies {/a \    implementation("androidx.work:work-runtime-ktx:2.9.0")' "$GRADLE_BUILD_KTS"
    fi
fi

# Injetar network_security_config permitindo cleartext HTTP em rede local/Tailscale
NETSEC_XML="$REPO_ROOT/target/dx/lauda-client/release/android/app/app/src/main/res/xml/network_security_config.xml"
echo "-> Habilitando cleartext HTTP para rede local/Tailscale em $NETSEC_XML..."
mkdir -p "$(dirname "$NETSEC_XML")"
cat <<EOF > "$NETSEC_XML"
<?xml version="1.0" encoding="utf-8"?>
<network-security-config>
    <base-config cleartextTrafficPermitted="true">
        <trust-anchors>
            <certificates src="system" />
        </trust-anchors>
    </base-config>
</network-security-config>
EOF

MANIFEST_XML="$REPO_ROOT/target/dx/lauda-client/release/android/app/app/src/main/AndroidManifest.xml"
if [ -f "$MANIFEST_XML" ]; then
    if ! grep -q "usesCleartextTraffic" "$MANIFEST_XML"; then
        sed -i 's/<application /<application android:usesCleartextTraffic="true" /g' "$MANIFEST_XML"
    fi
    if ! grep -q "roundIcon" "$MANIFEST_XML"; then
        sed -i 's/<application /<application android:roundIcon="@mipmap\/ic_launcher_round" /g' "$MANIFEST_XML"
    fi
    if ! grep -q "android:icon=" "$MANIFEST_XML"; then
        sed -i 's/<application /<application android:icon="@mipmap\/ic_launcher" /g' "$MANIFEST_XML"
    fi
    # Injetar explicitamente ícone na MainActivity para reconhecimento em launchers Android
    sed -i 's/<activity /<activity android:icon="@mipmap\/ic_launcher" android:roundIcon="@mipmap\/ic_launcher_round" /g' "$MANIFEST_XML"
    # Garantir nome canônico "Lauda" e ícones oficiais
    sed -i 's/android:label="[^"]*"/android:label="@string\/app_name"/g' "$MANIFEST_XML"

    # Injetar permissões para SyncAdapters nativos
    for perm in \
        "android.permission.READ_CONTACTS" \
        "android.permission.WRITE_CONTACTS" \
        "android.permission.READ_CALENDAR" \
        "android.permission.WRITE_CALENDAR" \
        "android.permission.GET_ACCOUNTS" \
        "android.permission.MANAGE_ACCOUNTS" \
        "android.permission.AUTHENTICATE_ACCOUNTS" \
        "android.permission.READ_SYNC_SETTINGS" \
        "android.permission.WRITE_SYNC_SETTINGS"; do
        if ! grep -q "$perm" "$MANIFEST_XML"; then
            sed -i "/<manifest/a \    <uses-permission android:name=\"$perm\" />" "$MANIFEST_XML"
        fi
    done

    # Injetar declarações dos serviços de sincronização antes do fechamento </application>
    if ! grep -q "in.twolp.lauda.LaudaAuthenticatorService" "$MANIFEST_XML"; then
        sed -i '/<\/application>/i \
        <service \
            android:name="in.twolp.lauda.LaudaAuthenticatorService" \
            android:exported="false"> \
            <intent-filter> \
                <action android:name="android.accounts.AccountAuthenticator" /> \
            </intent-filter> \
            <meta-data \
                android:name="android.accounts.AccountAuthenticator" \
                android:resource="@xml/authenticator" /> \
        </service>' "$MANIFEST_XML"
    fi

    if ! grep -q "in.twolp.lauda.LaudaSyncService" "$MANIFEST_XML"; then
        sed -i '/<\/application>/i \
        <service \
            android:name="in.twolp.lauda.LaudaSyncService" \
            android:exported="true"> \
            <intent-filter> \
                <action android:name="android.content.SyncAdapter" /> \
            </intent-filter> \
            <meta-data \
                android:name="android.content.SyncAdapter" \
                android:resource="@xml/syncadapter" /> \
        </service>' "$MANIFEST_XML"
    fi

    if ! grep -q "in.twolp.lauda.LaudaCalendarSyncService" "$MANIFEST_XML"; then
        sed -i '/<\/application>/i \
        <service \
            android:name="in.twolp.lauda.LaudaCalendarSyncService" \
            android:exported="true"> \
            <intent-filter> \
                <action android:name="android.content.SyncAdapter" /> \
            </intent-filter> \
            <meta-data \
                android:name="android.content.SyncAdapter" \
                android:resource="@xml/calendar_syncadapter" /> \
        </service>' "$MANIFEST_XML"
    fi

    # Injetar a activity de login do authenticator (#225): destino do KEY_INTENT
    # de addAccount; exported=true porque quem lança o intent é o sistema
    if ! grep -q "in.twolp.lauda.LaudaLoginActivity" "$MANIFEST_XML"; then
        sed -i '/<\/application>/i \
        <activity \
            android:name="in.twolp.lauda.LaudaLoginActivity" \
            android:exported="true" \
            android:label="@string/app_name" />' "$MANIFEST_XML"
    fi

    if ! grep -q "in.twolp.lauda.LaudaPushReceiver" "$MANIFEST_XML"; then
        sed -i '/<\/application>/i \
        <receiver \
            android:name="in.twolp.lauda.LaudaPushReceiver" \
            android:exported="true"> \
            <intent-filter> \
                <action android:name="org.unifiedpush.android.connector.MESSAGE" /> \
                <action android:name="org.unifiedpush.android.connector.NEW_ENDPOINT" /> \
                <action android:name="org.unifiedpush.android.connector.REGISTRATION_FAILED" /> \
                <action android:name="org.unifiedpush.android.connector.UNREGISTERED" /> \
            </intent-filter> \
        </receiver>' "$MANIFEST_XML"
    fi
fi

# Injetar MainActivity.kt com suporte a OnBackPressedDispatcher (gestos de voltar)
MAIN_KT="$REPO_ROOT/target/dx/lauda-client/release/android/app/app/src/main/kotlin/dev/dioxus/main/MainActivity.kt"
if [ -f "$REPO_ROOT/lauda-client/android/MainActivity.kt" ]; then
    echo "-> Configurando OnBackPressedDispatcher em $MAIN_KT..."
    cp "$REPO_ROOT/lauda-client/android/MainActivity.kt" "$MAIN_KT"
fi

# Injetar serviços de sincronização e autenticador Kotlin em in/twolp/lauda/
LAUDA_KOTLIN_DIR="$REPO_ROOT/target/dx/lauda-client/release/android/app/app/src/main/kotlin/in/twolp/lauda"
mkdir -p "$LAUDA_KOTLIN_DIR"
for kt_file in LaudaAuthenticatorService.kt LaudaAccount.kt LaudaLoginActivity.kt LaudaSyncService.kt LaudaCalendarSyncService.kt LaudaContactsSync.kt LaudaCalendarSync.kt LaudaSyncWorker.kt LaudaPushReceiver.kt; do
    if [ -f "$REPO_ROOT/lauda-client/android/$kt_file" ]; then
        echo "-> Sincronizando $kt_file em $LAUDA_KOTLIN_DIR..."
        cp "$REPO_ROOT/lauda-client/android/$kt_file" "$LAUDA_KOTLIN_DIR/$kt_file"
    fi
done

# Injetar recursos de ícones e arquivos do Lauda (res)
ANDROID_APP_RES="$REPO_ROOT/target/dx/lauda-client/release/android/app/app/src/main/res"
if [ -d "$REPO_ROOT/lauda-client/android/res" ]; then
    echo "-> Sincronizando ícones e recursos do Lauda em $ANDROID_APP_RES..."
    # Expurgar templates padrão e qualificadores conflitantes do Dioxus CLI
    rm -rf "$ANDROID_APP_RES/drawable-v24" 2>/dev/null || true
    rm -f "$ANDROID_APP_RES"/drawable*/ic_launcher_foreground.xml 2>/dev/null || true
    rm -f "$ANDROID_APP_RES"/drawable*/\$ic_launcher_foreground* 2>/dev/null || true
    rm -f "$ANDROID_APP_RES"/mipmap-*/*.webp 2>/dev/null || true
    cp -r "$REPO_ROOT/lauda-client/android/res/"* "$ANDROID_APP_RES/"
fi

# 5. Montar APK comprimido via Gradle
echo "-> Montando APK via Gradle (assembleDebug)..."
cd "$REPO_ROOT/target/dx/lauda-client/release/android/app"
./gradlew clean assembleDebug

# 6. Copiar APK gerado para site/lauda-nightly.apk
GEN_APK="$REPO_ROOT/target/dx/lauda-client/release/android/app/app/build/outputs/apk/debug/app-debug.apk"
if [ ! -f "$GEN_APK" ]; then
    echo "ERRO: APK não foi gerado em $GEN_APK."
    exit 1
fi

mkdir -p "$DIST_APK_DIR"
cp "$GEN_APK" "$NIGHTLY_APK_PATH"
cp "$GEN_APK" "$DIST_APK_DIR/lauda-latest.apk"
cp "$GEN_APK" "$DIST_APK_DIR/lauda.apk"
if [ -f "$REPO_ROOT/scripts/sign-release.sh" ]; then
    echo "-> Assinando APKs com in_twolp_release.keystore..."
    "$REPO_ROOT/scripts/sign-release.sh" "$NIGHTLY_APK_PATH" || echo "Aviso: Assinatura de nightly falhou."
    "$REPO_ROOT/scripts/sign-release.sh" "$DIST_APK_DIR/lauda-latest.apk" || echo "Aviso: Assinatura de latest falhou."
    "$REPO_ROOT/scripts/sign-release.sh" "$DIST_APK_DIR/lauda.apk" || echo "Aviso: Assinatura de lauda.apk falhou."
fi
APK_SIZE="$(du -h "$DIST_APK_DIR/lauda.apk" | cut -f1)"
echo "✅ APK gerado e assinado em $DIST_APK_DIR/lauda.apk ($APK_SIZE)"

# 7. Sincronizar manifestos de versão canônicos
echo "-> Atualizando manifestos de versão..."
"$SCRIPT_DIR/sync-version-manifests.sh"

# 7. Compilar WebApp WebAssembly (Dioxus Web) e atualizar site/app
echo "-> Compilando WebApp WebAssembly com dx (target web)..."
(cd "$REPO_ROOT/lauda-client" && $DX_BIN build --platform web --release)
mkdir -p "$SITE_DIR/app"
cp -r "$REPO_ROOT/target/dx/lauda-client/release/web/public/"* "$SITE_DIR/app/"

# Ajustar index.html para caminhos relativos ao /app/ e registrar PWA Service Worker
python3 -c "
with open('$SITE_DIR/app/index.html', 'r') as f:
    html = f.read()
html_fixed = html.replace('/./assets/', '/app/assets/')
html_fixed = html_fixed.replace('dioxus | ⛺', 'LAUDA // Smolclient')
head_insert = '''    <link rel=\"manifest\" href=\"/app/manifest.json\">
    <link rel=\"icon\" type=\"image/svg+xml\" href=\"/lauda-logo.svg\">
    <meta name=\"theme-color\" content=\"#0a0a0a\">
    <style>
      body { margin: 0; padding: 0; background-color: #f4efe6; font-family: monospace; }
    </style>
'''
if '<link rel=\"manifest\"' not in html_fixed:
    html_fixed = html_fixed.replace('</head>', f'{head_insert}</head>')

sw_register = '''
<script>
  if ('serviceWorker' in navigator) {
    window.addEventListener('load', () => {
      navigator.serviceWorker.register('/app/sw.js', { scope: '/app/' }).catch(() => {});
    });
  }
</script>
'''
if 'serviceWorker' not in html_fixed:
    html_fixed = html_fixed.replace('</body>', f'{sw_register}</body>')

with open('$SITE_DIR/app/index.html', 'w') as f:
    f.write(html_fixed)
"
echo "✅ WebApp atualizada em $SITE_DIR/app"

# 8. Upload dos APKs para o Bucket Cloudflare R2
echo "-> Enviando APKs para o bucket R2: $BUCKET_NAME..."
if [ -n "${CLOUDFLARE_API_TOKEN:-}" ] || npx wrangler whoami >/dev/null 2>&1; then
    npx wrangler r2 object put "$BUCKET_NAME/lauda-nightly.apk" \
        --file="$NIGHTLY_APK_PATH" \
        --content-type="application/vnd.android.package-archive" \
        --remote || echo "Aviso: Upload de lauda-nightly.apk para R2 falhou."

    npx wrangler r2 object put "$BUCKET_NAME/lauda-latest.apk" \
        --file="$DIST_APK_DIR/lauda-latest.apk" \
        --content-type="application/vnd.android.package-archive" \
        --remote || echo "Aviso: Upload de lauda-latest.apk para R2 falhou."

    npx wrangler r2 object put "twolp-bucket/lauda.apk" \
        --file="$DIST_APK_DIR/lauda.apk" \
        --content-type="application/vnd.android.package-archive" \
        --remote || echo "Aviso: Upload de lauda.apk para twolp-bucket falhou."

    npx wrangler r2 object put "twolp-bucket/lauda-latest.apk" \
        --file="$DIST_APK_DIR/lauda.apk" \
        --content-type="application/vnd.android.package-archive" \
        --remote || echo "Aviso: Upload de lauda-latest.apk para twolp-bucket falhou."
    echo "✅ Upload dos APKs concluído com sucesso no R2."
else
    echo "Aviso: Credenciais Cloudflare não detectadas; pulando upload R2."
fi

# 9. Deploy do Worker e Assets
echo "-> Fazendo deploy do Worker e Static Assets (lauda.2lp.in)..."
cd "$REPO_ROOT"
if [ -n "${CLOUDFLARE_API_TOKEN:-}" ] || npx wrangler whoami >/dev/null 2>&1; then
    npx wrangler deploy || echo "Aviso: wrangler deploy falhou."
else
    echo "Aviso: Credenciais Cloudflare não detectadas; pulando deploy Worker."
fi

echo ""
echo "================================================================="
echo "🎉 Publicação concluída com sucesso em lauda.2lp.in!"
echo "   Package ID:    in.twolp.lauda"
echo "   APK URL:       https://lauda.2lp.in/lauda-latest.apk"
echo "   Manifesto URL: https://lauda.2lp.in/version.json"
echo "================================================================="
