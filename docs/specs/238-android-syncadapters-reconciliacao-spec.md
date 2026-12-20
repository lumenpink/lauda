# Especificação Técnica: SyncAdapters Android de Contatos e Calendário com reconciliação real

> **Documento de Especificação e Contrato Preliminar (Fase 3 - DD-TDD GOST)**
> **Ticket Vinculado:** [#238 - fix(android): adaptadores de sync de Contatos e Calendário são stubs — implementar a reconciliação embarcada](https://gambi.2lp.in/lumen/lauda/issues/238)
> **Norma Base:** GOST / Android `AbstractThreadedSyncAdapter`, `ContactsContract`, `CalendarContract`, API do `lauda-server` (`POST /contacts/sync`, CalDAV RFC 4791 + sync-collection RFC 6578)

---

## 1. Contexto e causa raiz

O #225 fez a conta `in.twolp.lauda` poder ser criada no Android e ligou as chaves de sincronização. O aceite de 2026-12-20 provou a conta viva, mas a sincronização não move nada:

- `LaudaSyncAdapter.onPerformSync` (`lauda-client/android/LaudaSyncService.kt`) só faz `Log.i(...)` e traz o comentário de que a reconciliação real consumiria o lote de `lauda-types::android_sync`. Nenhuma escrita no provedor, nenhuma chamada ao servidor.
- `LaudaCalendarSyncAdapter.onPerformSync` (`lauda-client/android/LaudaCalendarSyncService.kt`): idêntico, referenciando `lauda-types::android_calendar_sync`.
- Busca na árvore Kotlin inteira: zero ocorrências de `ContactsContract`, `CalendarContract` ou `ContentProviderOperation`.
- Prova viva (2026-12-20): contato de teste criado no aparelho, sincronização manual executada, e o store de contatos no servidor seguiu vazio (leitura via `POST /contacts/sync`, resposta 200). A conta também não publica contatos no provedor do sistema, então nenhum app de contatos a lista como fonte.

Sem esta implementação, o #204 (validação do DAV pelo caminho embarcado) não fecha e #205/#206 seguem bloqueados.

## 2. Estado do servidor (conferido no código, 2026-12-20)

### 2.1 Contatos

- Store SQLite único (`SqliteContactsStore`, #215), compartilhado entre CardDAV e a API JSON: o que entra por um caminho é visível pelo outro.
- `POST /contacts/sync` existe, mas é **somente leitura**: `ContactSyncRequest` tem apenas `sync_token` e `limit`, e `sync_contacts` só lê (atualizados desde o token + tombstones). Não há canal JSON de subida; contatos hoje só entram no store via CardDAV (`PUT` de vCard).
- Autenticação: JWT de usuária passa em `require_scope` sem restrição (`AuthKind::UserJwt => Ok`); o handler exige escopo Admin apenas de tokens de serviço.

### 2.2 Calendário

- **Não existe** endpoint JSON de sync de calendário análogo ao `/contacts/sync` (a porta `sync_calendar` do cliente Dioxus é um default vazio da trait, sem implementação HTTP).
- Existe CalDAV completo e em produção: `REPORT` com `sync-collection` (RFC 6578) sobre `/dav/calendars/{username}/default/` devolvendo `multistatus` com `calendar-data` em CDATA, tombstones como respostas `404` e `<D:sync-token>` ao final; `PUT`/`DELETE` por item em `/dav/calendars/{username}/default/{uid}.ics` (o `id` do store é o UID do evento); token inválido ou ausente degrada para sync completo (`since_ts = 0`).
- Auth CalDAV: Basic (senha da caixa) ou **Bearer JWT**; tokens de serviço são explicitamente proibidos (403).

## 3. Decisões

### D1 — Contatos sobem pelo `POST /contacts/sync` estendido

Estender `ContactSyncRequest` com dois campos opcionais, `upserts: Vec<ContactEntry>` e `deleted_ids: Vec<String>` (`#[serde(default, skip_serializing_if = "Vec::is_empty")]`). O servidor aplica a subida **antes** de computar a descida da mesma requisição. Compatibilidade: o cliente Dioxus atual não envia os campos e segue válido; nenhum outro consumidor muda.

- **Recusado:** CardDAV em Kotlin pros contatos. Exigiria serializar vCard e falar WebDAV/XML na mão pra chegar no mesmo store que o JSON já alcança; o store é compartilhado, então o #204 continua validável via CardDAV por qualquer cliente.
- **Recusado:** endpoint novo (`/contacts/push`). Um endpoint a mais pra mesma responsabilidade violaria a unicidade canônica; a extensão do request é o menor passo.

### D2 — Calendário via CalDAV embarcado em Kotlin

Sem endpoint JSON análogo, a rota é o CalDAV que já está pronto e é exatamente o caminho que o #204 valida: `REPORT` sync-collection pra descer, `PUT`/`DELETE` por item pra subir, Bearer JWT.

- **Recusado:** criar `/calendar/sync` JSON análogo ao de contatos. Endpoint novo sem nenhum outro consumidor, duplicando em JSON o que o CalDAV já resolve com store, tombstones e tokens prontos.

### D3 — Sessão e segredos

- Token: `AccountManager.blockingGetAuthToken(account, LaudaAccount.AUTH_TOKEN_TYPE, false)`. Em 401, `invalidateAuthToken` e erro contado no `SyncResult` (`stats.numAuthExceptions`), sem retentativa em loop: o próximo `getAuthToken` do sistema força o re-login pelo authenticator (#225).
- Servidor: `LaudaAccount.serverUrlFor(context, account)`; ausente = erro visível, nunca URL chutada.
- Nenhum segredo (senha ou token) em log — mesma regra do #225.

### D4 — Tokens de sync persistidos no `userData` da conta

Chaves `contacts_sync_token` e `calendar_sync_token` via `AccountManager.setUserData`. Sobrevivem enquanto a conta existir; conta recriada = token ausente = sync completo idempotente.

### D5 — Conflito: último a escrever vence, por `updated_at`

Na subida de contatos, o servidor compara `updated_at`: entrada do aparelho mais antiga que a do store é ignorada, e a entrada vencedora do servidor volta em `updated` da mesma resposta pra o aparelho convergir. Empate ou mais nova: aplica a do aparelho. Exclusões são tombstones (`delete_contact`), nunca delete físico. No calendário, a regra é a do próprio store CalDAV (upsert com `updated_at` monotônico), sem camada nova.

## 4. Desenho — Contatos

### 4.1 Servidor e tipos (Rust)

- `lauda-types::contact::ContactSyncRequest`: novos campos da D1.
- `SqliteContactsStore::push_contacts(username, upserts, deleted_ids, now_ts) -> Result<Vec<ContactEntry>, rusqlite::Error>`:
  - Força `username` = o da autenticação (o do payload é ignorado).
  - Pra cada upsert: se não existe, insere (com `deleted_at = None`); se existe e `incoming.updated_at >= stored.updated_at`, aplica via `upsert_contact`; se existe e é mais antiga, mantém o servidor e inclui a entrada guardada na lista devolvida ("server wins").
  - Pra cada `deleted_id`: `delete_contact(username, id, now_ts)` (soft delete = tombstone).
  - Devolve as entradas "server wins".
- `sync_contacts_handler`: havendo subida, chama `push_contacts` (agora = relógio do servidor) e depois o pull `sync_contacts` com o token do request; mescla as entradas "server wins" em `updated` sem duplicar por `id`. Resposta e token são os do pull.

### 4.2 Aparelho (Kotlin)

Novo arquivo `lauda-client/android/LaudaContactsSync.kt` com o motor `object LaudaContactsSync { fun reconcile(context, account, syncResult) }`; `LaudaSyncAdapter.onPerformSync` só delega (conta nula = `Log.e` + `stats.numSkippedEntries++`).

Reconciliação, nesta ordem:

1. **Coleta local** — query em `RawContacts` com URI `?caller_is_syncadapter=true`: `_ID`, `SOURCE_ID`, `DIRTY`, `DELETED`, `VERSION`. Mapa `id → VERSION` já sincronizado persistido em `userData` (`contacts_synced_versions`, JSON).
2. **Exclusões locais** (`DELETED = 1` e `SOURCE_ID` presente): entram em `deleted_ids`; após resposta 200, delete físico da linha como sync adapter.
3. **Novos** (`SOURCE_ID` vazio): gera UUID, grava em `SOURCE_ID` (update como sync adapter), monta a entrada e entra em `upserts`.
4. **Sujos** (`DIRTY = 1` ou `VERSION` diferente da sincronizada): monta a entrada a partir das linhas `Data` do raw contact e entra em `upserts`. Montagem da `ContactEntry`:
   - `id` = `SOURCE_ID`; `username` = `account.name`;
   - `display_name` = `StructuredName.DISPLAY_NAME`;
   - `primary_email` = primeiro `Email.ADDRESS`; demais viram `secondary_emails`;
   - `phone_numbers` = todos os `Phone.NUMBER`, na ordem do provedor;
   - `birthday` = `Event.START_DATE` do `Event` com `TYPE_BIRTHDAY`;
   - `notes` = `Note.NOTE`;
   - `vcard_raw` = vCard 4.0 mínimo sintetizado (`BEGIN:VCARD`, `VERSION:4.0`, `UID`, `FN`, um `EMAIL` por endereço, um `TEL` por telefone, `BDAY` e `NOTE` quando presentes, `END:VCARD`) — o servidor extrai o aniversário do `BDAY:` do vCard;
   - `etag` = `"android-v<VERSION>"`; `version` = `VERSION` local; `created_at` = `updated_at` = agora em segundos (o store preserva o `created_at` original em updates, pois o `ON CONFLICT` não o sobrescreve); `has_autocrypt` = `false`; `autocrypt_fingerprint` = `null`; `deleted_at` = `null`.
5. **Chamada** — `POST {servidor}/contacts/sync`, `Authorization: Bearer <JWT>`, corpo JSON `{sync_token, upserts, deleted_ids}` (campos vazios omitidos, espelhando o `skip_serializing_if`).
6. **Aplica a descida** — pra cada entrada de `updated`: localiza o raw contact por `SOURCE_ID`; existindo, apaga todas as linhas `Data` e reinsere o conjunto equivalente ao lote de `lauda-types::android_sync` (StructuredName; Email tipo 1 pro principal e 2 pros secundários; Phone tipo 2; Event aniversário tipo 3; Note) via `applyBatch` como sync adapter; não existindo, insere raw contact novo (`ACCOUNT_TYPE`, `ACCOUNT_NAME`, `SOURCE_ID`) + dados. Pra cada id de `deleted_ids` da resposta: apaga o raw contact correspondente, se existir.
7. **Fecha o ciclo** — limpa `DIRTY` das linhas subidas/aplicadas (update como sync adapter), atualiza o mapa de versões sincronizadas, persiste o novo `sync_token` (D4).
8. **Erros** — `IOException`/HTTP 5xx: `stats.numIoExceptions++`; HTTP 401: invalida o token + `stats.numAuthExceptions++`; JSON malformado: `stats.numParseExceptions++`. Nada é engolido: toda falha sai pelo `SyncResult` ou por exceção.

## 5. Desenho — Calendário

Novo arquivo `lauda-client/android/LaudaCalendarSync.kt` com o motor `object LaudaCalendarSync { fun reconcile(context, account, syncResult) }`; `LaudaCalendarSyncAdapter.onPerformSync` só delega (conta nula idem contatos).

1. **Calendário local** — query em `Calendars` por conta; ausente, insere como sync adapter: `NAME = "lauda-default"`, `CALENDAR_DISPLAY_NAME = "Agenda Lauda"` (mesmo nome do servidor), `ACCOUNT_TYPE`/`ACCOUNT_NAME` da conta, `CALENDAR_ACCESS_LEVEL = ACCESS_OWNER`, `SYNC_EVENTS = 1`, `VISIBLE = 1`, `CALENDAR_TIME_ZONE = "UTC"`.
2. **Coleta local** — `Events` do calendário local como sync adapter (enxerga `DELETED`): `_ID`, `_SYNC_ID`, `DIRTY`, `DELETED` e os campos do evento.
3. **Subida primeiro** (o pull seguinte é idempotente por `_SYNC_ID`):
   - Novo sem `_SYNC_ID`: gera UUID e grava.
   - Sujo: monta o iCalendar (VCALENDAR `VERSION:2.0`, `PRODID:-//Lauda//PT-BR`, VEVENT com `UID`, `DTSTAMP` UTC, `SUMMARY`, `DESCRIPTION`, `LOCATION`, `DTSTART`/`DTEND` em UTC `...Z` ou `;VALUE=DATE:` pra dia inteiro, `RRULE` quando houver, `STATUS` por `EVENT_STATUS` 0/1/2 → `TENTATIVE`/`CONFIRMED`/`CANCELLED`, com escape iCalendar de `\`, `;`, `,` e quebra de linha) e `PUT {servidor}/dav/calendars/{username}/default/{uid}.ics`, `Content-Type: text/calendar; charset=utf-8`, Bearer JWT. 2xx → limpa `DIRTY`.
   - Deletado com `_SYNC_ID`: `DELETE` no mesmo URL; 2xx ou 404 → delete físico local.
   - O `username` do caminho é o `account.name` com URL-encoding por segmento.
4. **Descida** — `REPORT` na coleção com corpo `sync-collection` (`sync-token` salvo ou vazio, `sync-level` 1, prop `getetag` + `calendar-data`). Detalhe de transporte: o `HttpURLConnection` do Android recusa verbos fora da lista padrão (`ProtocolException` pra `REPORT`), e o handler do servidor despacha o REPORT pelo conteúdo do corpo, sem conferir o verbo — então o corpo do REPORT viaja como `POST`, o que funciona em qualquer versão do Android sem truque de reflexão. Parse da `multistatus` por varredura de string, no mesmo estilo dos helpers do servidor:
   - blocos `<D:response>` com `calendar-data` em CDATA = evento a aplicar; o UID sai do `href` (`{uid}.ics`) e confere com o `UID:` do ICS;
   - blocos com `<D:status>HTTP/1.1 404` = exclusão do UID do `href`;
   - `<D:sync-token>` fora dos responses = novo token (D4).
   - Pra cada ICS: parse mínimo de VEVENT (desdobramento de linhas RFC 5545 §3.1, `UID`, `SUMMARY`, `DESCRIPTION`, `LOCATION`, `DTSTART`, `DTEND`, `RRULE`, `STATUS`; datas `YYYYMMDD` = dia inteiro, `...Z`/sem sufixo = UTC) → insert ou update em `Events` por `_SYNC_ID` como sync adapter (sem marcar `DIRTY`); exclusões apagam por `_SYNC_ID`.
5. **Erros** — mesmos contadores dos contatos; 401 invalida o token.

## 6. Fiação de build

- `scripts/publish-nightly.sh`: a lista de cópia de `.kt` ganha `LaudaContactsSync.kt` e `LaudaCalendarSync.kt`.
- Manifesto: nada novo — os dois serviços já são declarados e as permissões `READ/WRITE_CONTACTS` e `READ/WRITE_CALENDAR` já são injetadas pelo script.

## 7. Testes

- **Estrutural** `tests/test-android-sync.sh` (novo, padrão do `test-android-authenticator.sh`): trava a presença dos motores, dos contratos (`ContactsContract`, `CalendarContract`, `applyBatch`, `/contacts/sync`, `sync-collection`, contadores do `SyncResult`), a ausência do stub (nenhum `onPerformSync` só com `Log.i`) e a cópia dos arquivos novos no `publish-nightly.sh`. Ligado no `scripts/package-all.sh` ao lado do teste do authenticator.
- **Contrato Rust** `lauda-client/tests/android_sync_reconciliation_contract_test.rs` (novo): mesma trava lida dos fontes Kotlin e do script de build, no padrão dos contratos existentes.
- **Servidor** em `lauda-server/tests/contacts_storage_test.rs`: `push_contacts` sobe criação/edição/exclusão, respeita LWW (mais antiga perde e volta na resposta), força o `username` da autenticação e gera tombstone consultável pelo pull seguinte.
- Suíte completa do workspace (`cargo test --workspace`) e o script estrutural rodados localmente antes do PR; CI lida no head exato.

## 8. Aceite e limites

Critérios do ticket: contato criado sob a conta aparece no store (conferível via `/contacts/sync`), edições e exclusões propagam nos dois sentidos, contato do servidor aparece no aparelho e nos apps de contatos do sistema, e evento de calendário faz ida e volta.

**Não provado neste ticket:** o aceite vivo no aparelho — instalar o build novo e repetir o teste do #204 — depende da Lumen e fica registrado como pendente no laudo de fechamento. Este ticket **não** fecha o #204.
