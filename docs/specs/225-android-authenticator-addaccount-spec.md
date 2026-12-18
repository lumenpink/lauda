# Especificação Técnica: Authenticator Android com addAccount funcional (conta Lauda nas contas do Android)

> **Documento de Especificação e Contrato Preliminar (Fase 3 - DD-TDD GOST)**
> **Ticket Vinculado:** [#225 - fix(android): authenticator sem addAccount — conta Lauda não pode ser criada nas contas do Android](https://gambi.2lp.in/lumen/lauda/issues/225)
> **Norma Base:** GOST / Android AccountManager (`AbstractAccountAuthenticator`), `ContentResolver` (SyncAdapter), API de sessão do `lauda-server` (`POST /auth/login`)

---

## 1. Contexto e causa raiz

O tipo de conta `in.twolp.lauda` é registrado no Android via `res/xml/authenticator.xml`, por isso "Lauda" aparece em **Adicionar conta**. Mas o `LaudaAccountAuthenticator` (`lauda-client/android/LaudaAuthenticatorService.kt`) é uma casca: todos os métodos retornam `Bundle()` vazio. Em especial, `addAccount()` não devolve `AccountManager.KEY_INTENT` para uma tela de login, então o Android aborta o fluxo em silêncio e a conta nunca nasce.

Consequências:

- A conta não aparece em "contas conectadas".
- Os SyncAdapters de contatos (`LaudaSyncService`, authority `com.android.contacts`) e calendário (`LaudaCalendarSyncService`, authority `com.android.calendar`), existentes desde #35/#40, nunca têm conta para sincronizar: o sync embarcado está morto na primeira etapa, bloqueando a validação do #204 pelo caminho embarcado.
- O login interno do app (Dioxus/Rust) grava a sessão em `session.json` (diretório de arquivos do app no Android), mas nunca cria a conta do Android.

## 2. Modelo de sessão vigente (não muda)

- Login: `POST {servidor}/auth/login` com JSON `{"username": "...", "password": "..."}` (`lauda-types::auth::LoginRequest`).
- Resposta 200: `{"token": "<JWT>", "expires_at": <unix>, "username": "..."}` (`TokenResponse`); 401 = credenciais inválidas.
- O app guarda `SessionConfig { server_url, username, token, identities }` em `session.json` (nativo) — **nenhuma regra de negócio nova no servidor**; a camada nativa consome a mesma API e o mesmo token.

## 3. Desenho da correção

### 3.1 `LaudaLoginActivity` (novo, `lauda-client/android/LaudaLoginActivity.kt`)

Activity nativa mínima, sem dependências novas (layout programático, `HttpURLConnection`, `org.json` do framework):

- Campos: **servidor** (pré-preenchido com o servidor conhecido da conta ou o padrão do app), **usuário**, **senha**; botão de entrar; mensagem de erro visível (401, rede, URL inválida).
- Ao submeter, autentica em thread de fundo via `POST /auth/login` (mesma API do app).
- Em sucesso: cria/atualiza a conta via `LaudaAccount` (3.2), grava senha (`setPassword`) e token (`setAuthToken`), responde ao `AccountAuthenticatorResponse` (extra `AccountManager.KEY_ACCOUNT_AUTHENTICATOR_RESPONSE` do intent) com `KEY_ACCOUNT_NAME`/`KEY_ACCOUNT_TYPE` e encerra.
- Modos (extra `in.twolp.lauda.extra.LOGIN_MODE`):
  - `add`: fluxo do `addAccount`.
  - `reauth`: `getAuthToken` sem token válido / `updateCredentials` — ao concluir, atualiza senha e token da conta existente.
  - `confirm`: `confirmCredentials` — ao concluir, devolve `KEY_BOOLEAN_RESULT = true` na resposta.

### 3.2 `LaudaAccount` (novo, `lauda-client/android/LaudaAccount.kt`)

Peça única de criação/atualização da conta, usada pela activity, pelo authenticator e pela `MainActivity`:

- Constantes: `ACCOUNT_TYPE = "in.twolp.lauda"`, `AUTH_TOKEN_TYPE = "lauda.session"`, `KEY_SERVER_URL = "server_url"`.
- `createOrUpdateAccount(context, username, serverUrl, password?, token?)`:
  - `addAccountExplicitly(account, password, bundle{server_url})` se a conta não existir; se existir, atualiza `setUserData(server_url)` e, quando presentes, `setPassword`/`setAuthToken`.
  - Habilita a sincronização das duas authorities: `ContentResolver.setIsSyncable(account, authority, 1)` e `setSyncAutomatically(account, authority, true)` para `com.android.contacts` e `com.android.calendar` — é isso que faz as chaves de sincronização aparecerem na tela da conta.
- `syncAccountFromSessionFile(context)`: lê `session.json` nos caminhos candidatos do app (`filesDir/session.json`, raiz do pacote, `files/session.json` sob `/data/data/in.twolp.lauda`), extrai `server_url`/`username`/`token` e, havendo token, chama `createOrUpdateAccount` **sem senha** (o token da sessão é a credencial). Sem arquivo ou sem token: não faz nada. Nenhum segredo em log (só usuário/servidor, nunca senha/token).

### 3.3 `LaudaAccountAuthenticator` (reescrever os métodos vazios)

- `addAccount()` → `Bundle` com `KEY_INTENT` para `LaudaLoginActivity` (modo `add`), repassando o `AccountAuthenticatorResponse`.
- `getAuthToken()` → `peekAuthToken(account, AUTH_TOKEN_TYPE)`:
  - token presente → `Bundle{KEY_ACCOUNT_NAME, KEY_ACCOUNT_TYPE, KEY_AUTHTOKEN}`.
  - token ausente → `Bundle` com `KEY_INTENT` para `LaudaLoginActivity` (modo `reauth`, conta pré-selecionada).
- `updateCredentials()` → `KEY_INTENT` para `LaudaLoginActivity` (modo `reauth`).
- `confirmCredentials()` → `KEY_INTENT` para `LaudaLoginActivity` (modo `confirm`).
- `getAuthTokenLabel()` → `"Sessão Lauda"`. `hasFeatures()` → `false` (inalterado). `editProperties()` → `KEY_INTENT` para a activity (modo `reauth`) em vez de bundle vazio.

### 3.4 Login dentro do app também cria a conta (item 2 do ticket)

Não existe bridge JS→nativo nem JNI exposto ao cliente Dioxus hoje, e criar uma só para isto seria arquitetura nova. Em vez disso, a `MainActivity` (que já é o ponto de integração nativa, com hook em `onResume`) chama `LaudaAccount.syncAccountFromSessionFile(this)` em `onCreate`/`onResume`, dentro de `try/catch` como o bloco do WorkManager: depois de um login interno bem-sucedido, a sessão gravada em `session.json` faz a conta do Android nascer/atualizar na volta ao primeiro plano, sem passo manual e sem tocar no código Rust.

### 3.5 Fiação de build (`scripts/publish-nightly.sh`)

- Copiar `LaudaLoginActivity.kt` e `LaudaAccount.kt` para o projeto gerado pelo `dx`, junto dos demais `.kt` de `in/twolp/lauda`.
- Injetar no `AndroidManifest.xml` gerado a declaração da activity (antes de `</application>`, mesmo mecanismo dos serviços):
  `<activity android:name="in.twolp.lauda.LaudaLoginActivity" android:exported="true" android:label="@string/app_name" />` (`exported="true"` porque quem lança o intent é o sistema/Configurações, fora do app).
- `package-all.sh --apk` delega ao `publish-nightly.sh`: nenhuma mudança adicional.

## 4. Testes (fases 4–6)

`tests/test-android-authenticator.sh` (mesmo estilo grep/estrutura dos demais `tests/test-android-*.sh`), cobrindo:

1. `LaudaAuthenticatorService.kt`: `addAccount` devolve `KEY_INTENT`; `getAuthToken` usa `peekAuthToken` e devolve `KEY_AUTHTOKEN` ou `KEY_INTENT`; nenhum dos métodos do fluxo retorna `Bundle()` vazio.
2. `LaudaLoginActivity.kt` existe, autentica em `/auth/login`, usa `addAccountExplicitly` (via `LaudaAccount`) e responde com `KEY_ACCOUNT_NAME`/`KEY_ACCOUNT_TYPE`.
3. `LaudaAccount.kt`: `setIsSyncable`/`setSyncAutomatically` para `com.android.contacts` e `com.android.calendar`; `syncAccountFromSessionFile` presente e sem log de senha/token.
4. `MainActivity.kt` chama `syncAccountFromSessionFile`.
5. `publish-nightly.sh` copia os dois `.kt` novos e injeta a `<activity>` no manifesto.

O script é chamado por `package-all.sh` no caminho do APK, ao lado de `test-android-icons.sh`.

## 5. Critérios de aceite (mapeamento)

| Critério do #225 | Como é atendido | Prova |
| --- | --- | --- |
| "Adicionar conta" → Lauda abre login; após login válido, conta consta nas conectadas | 3.1 + 3.3 (`addAccount` → `KEY_INTENT`) | Aceite em aparelho (Lumen) |
| Chaves de sincronização de Contatos e Calendário existem; "sincronizar agora" executa os SyncAdapters | 3.2 (syncable + automática nas duas authorities) | Aceite em aparelho (Lumen) |
| Contato de teste na conta Lauda chega ao servidor (#204 embarcado) | Conta viva + SyncAdapters existentes (#35/#40) | Aceite em aparelho (Lumen) |
| Login interno do app cria/atualiza a conta | 3.4 | Aceite em aparelho (Lumen) |
| Nada de bundle vazio / segredo em log | 3.3 + 3.2 | Teste estrutural (seção 4) + build do APK na CI |

## 6. Fora de escopo

- Qualquer mudança no `lauda-server` ou no fluxo de login do cliente Dioxus/Rust.
- Bridge JNI/JS nova entre o cliente Rust e o AccountManager.
- Implementar a reconciliação dentro dos SyncAdapters (eles seguem como estão; este ticket destrava a conta, não o conteúdo do sync).
