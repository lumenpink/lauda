# Lauda — Especificação da API de e-mail para a Blau — v3.1, spec de implementação

> Documento de implementação — Versão 3.1 — 7 de dezembro de 2026
> Verificado contra: `lumenpink/lauda`, commit `289803aa21d64afed3644138cc57057ef9574091`
> Base verificada ao vivo em 2026-12-07: `https://lauda.lohn.in`, via Caddy, pela Tailscale
> Serviço: Lauda — é o serviço de e-mail. Não é um servidor genérico.
> A v1 descrevia uma API genérica `/v1/messages`, com rótulos, threads, rascunhos e histórico. Isso não existe no Lauda. A v2 corrigiu a especificação para o que o código realmente faz. A v3 acrescentou o que falta implementar antes de a Blau ter acesso: token de serviço, threads, rascunhos e caixa `Archive`. Esta v3.1 fecha os contratos de `in_reply_to_message_id`, `mailbox` em threads, `uid` opcional no retorno de envio, proteção de rotas admin/WebSocket e substituição atômica de rascunhos em Maildir.

Uma API HTTP simples, em JSON, para dar à Blau sobre a sua caixa principal o mesmo acesso que ela tem hoje no Gmail: ler, buscar, classificar, arquivar, responder e enviar — usando as rotas reais do Lauda.

## Estado: o que existe, o que falta, o que não vai existir

| Item | Estado |
| --- | --- |
| Ler, buscar, marcar, mover, excluir, enviar | Existe, verificado no código e ao vivo |
| Cliente web em `/app` | Existe, verificado ao vivo: 200, LAUDA // Smolclient |
| Login JWT com acesso total à conta | Existe — não serve para a Blau |
| Token de serviço, com escopo | **Não existe. Implementar antes de qualquer acesso da Blau.** |
| Threads (`thread_id`) | **Não existe. Implementar.** |
| Rascunhos (`draft_id`) | **Não existe. Implementar.** |
| Caixa `Archive` (`.Archive` no disco) | **Não existe. Implementar antes da Fase 2.** |
| Rótulos | Não existe e não vai existir, por decisão |
| Histórico (`/v1/history`) | Não existe e não vai existir, por decisão |

Regra de ordem: nada de acesso da Blau com a conta principal. Primeiro implementa o token de serviço, depois a Blau testa leitura, depois organização, depois envio. Sem atalho.

## O que já existe, verificado no código

- **Stack:** Rust, Axum 0.8, Tokio, Dioxus 0.7 no cliente, `lauda-types`, `lauda-index`, `lauda-server`, `lauda-client`.
- **Backend:** Dovecot IMAP por UNIX socket, Postfix MTA por `/usr/sbin/sendmail`, Maildir.
- **Servidor:** `lauda-server`, micro-daemon HTTP. Porta interna 8432, não acessível diretamente. Acesso só por `https://lauda.lohn.in`, via Caddy, pela Tailscale.
- **Busca:** `lauda-index` — parser Gmail, BM25 e fuzzy search. Busca híbrida com Reciprocal Rank Fusion, e embeddings via Ollama, rota `/api/mail/embed`.
- **Identidade da mensagem:** `(mailbox, uid)`, onde `uid` é o identificador estável do Dovecot IMAP **por caixa** (não é global entre caixas e muda ao mover a mensagem). Não há `thread_id` no Lauda atual.
- **Corpo:** `txt_auto` — Markdown limpo gerado a partir do HTML higienizado, ou fallback de texto puro; `txt_original`; `html_sanitized`.

## 1. Autenticação — o que existe

```
POST /auth/login
{"username": "lumen", "password": "...", "client_type": "web"}
→ {"token": "jwt...", "expires_at": 1727800000, "username": "lumen"}
```

- Auth: JWT, `Authorization: Bearer <token>`, ou `?token=` em WebSocket / SSE.
- Expiração, verificada em `lauda-server/src/adapters/http.rs`:
  - `client_type: "web"` → 12 horas.
  - Outros / nativo (APK / Desktop) → 8760 horas, 1 ano.
- Verificado ao vivo em 2026-12-07: `GET /mailboxes` sem token → 401, "Header de autorização ausente". `POST /auth/login` com `{}` → 422, pedindo `username`.
- O login dá acesso total à conta. Não há, no código lido, token de escopo dedicado para a Blau, nem token só de leitura.

## 2. Rotas reais — `lauda-server/src/adapters/http.rs`

Base: `https://lauda.lohn.in`, via Caddy, pela Tailscale. Não há prefixo `/v1`.

### Leitura e busca

| Rota | Método | Uso |
| --- | --- | --- |
| `/mailboxes` | GET | Listar caixas: `{name, total_messages, unread_messages}` |
| `/messages?box=INBOX&limit=&offset=` | GET | Listar envelopes. Caixa padrão: `INBOX` |
| `/messages/{uid}?box=INBOX` | GET | Ler mensagem completa: envelope + `txt_auto`, `txt_original`, `html_sanitized` |
| `/messages/search?box=INBOX&q=` | GET | Buscar. Timeout de 10 s. Cabeçalhos: `x-lauda-index-synced`, `x-lauda-index-indexed`, `x-lauda-index-total`, `x-lauda-index-remaining` |
| `/mailboxes/{mailbox}/search?q=` | GET | Buscar em uma caixa específica |
| `/mailboxes/{mailbox}/index-slice?days=90` | GET | Fatia do índice dos últimos 90 dias, padrão |
| `/messages/{uid}/attachments/{id}?box=` | GET | Baixar anexo, binário, com `Content-Type` e `Content-Disposition` |

### Organização

| Rota | Método | Uso |
| --- | --- | --- |
| `/messages/{uid}/read?box=&read=true` | PATCH, POST | Marcar lida / não lida. Resposta `204` |
| `/messages/{uid}/flag?box=&flagged=true` | PATCH, POST | Marcar com estrela / flag |
| `/messages/{uid}/move?src=INBOX&dest=` | POST | Mover entre caixas. Resposta `204` |
| `/messages/{uid}?box=` | DELETE | Excluir mensagem. Resposta `204` |

Não há rótulos no Lauda. Classificar, aqui, é: ler / não ler, flag, mover de caixa, excluir. Arquivar é mover para uma caixa de arquivo — ver seção 8.4.

### Escrita

| Rota | Método | Uso |
| --- | --- | --- |
| `/compose` | POST | Enviar. Corpo `ComposeForm`: `from`, `to`, `cc`, `subject`, `body`. Resposta `201` |

Não há endpoint de rascunho no código lido. Não há `thread_id`, nem resposta encadeada por `In-Reply-To` na rota `/compose` — responder é enviar um e-mail novo, com o contexto montado no corpo pelo conector. Isso muda com a seção 8.

### Regras, contatos e calendário

| Rota | Método | Uso |
| --- | --- | --- |
| `/rules` | GET, PUT | Regras Sieve: `{raw_script, rules}` |
| `/contacts` | GET | Listar contatos |
| `/contacts/sync` | POST | Sincronizar contatos |
| CardDAV / CalDAV | — | Rotas mescladas no router, via `carddav_routes()` e `caldav_routes()` |

### Tempo real e push

| Rota | Método | Uso |
| --- | --- | --- |
| `/events` | GET | SSE com eventos `read_update`, `delete`, `flag_update`, `move`, `sent` |
| `/ws?token=` | GET | WebSocket, ping a cada 25 s |
| `/api/push/register` | POST | Registrar endpoint UnifiedPush |
| `/api/push/unregister` | DELETE | Remover endpoint |
| `/api/push/notify` | POST | Disparar notificação de push |

O `inotify` do Maildir dispara push ao detectar arquivo novo em `new/`, com timeout de 3 s.

## 3. Modelo de dados — real, e o que muda

### `MessageEnvelope` — existe

- `uid`, `subject`, `sender` (nome e e-mail), `date` ISO-8601, `is_read` (`\Seen`), `is_flagged` (`\Flagged`).

### `Message` — existe

- Todos os campos do envelope, mais `txt_auto`, `txt_original`, `html_sanitized`.
- `txt_auto` prioriza `html_sanitized` em `multipart/alternative`, preservando parágrafos, quebras, listas e acentuação.

### `MailboxInfo` — existe

- `{name, total_messages, unread_messages}`.

### `ComposeForm` — existe, e ganha campos

- `from` (com suporte a aliases), `to`, `cc` opcional, `bcc` opcional, `subject`, `body` em texto, `attachments` opcional.
- A implementar: `thread_id` opcional e `in_reply_to_message_id` opcional, ver seção 8.2. Sem eles, o envio continua sendo um e-mail novo.

### Campos novos — a implementar

- Envelope e mensagem ganham `thread_id`, `message_id` (o `Message-ID` original do cabeçalho) e `in_reply_to` quando houver.
- Itens retornados em `GET /threads/{thread_id}` incluem `mailbox` junto ao envelope para evitar ambiguidade de `(mailbox, uid)` entre caixas.
- Rascunho ganha o modelo da seção 8.3. Nenhum campo existente muda de nome ou de tipo.

## 4. Acesso da Blau — por fase, travado pela implementação

**Fase 0 — implementar, sem acesso da Blau:**
- Token de serviço, threads, rascunhos e caixa `Archive`, seção 8. Nada abaixo começa antes disso.

**Fase 1 — só leitura, primeiro teste:**
- Token de serviço com escopo `read`.
- `GET /mailboxes`, `GET /messages?box=INBOX&limit=20`, `GET /messages/{uid}`, `GET /messages/search?box=INBOX&q=`, `GET /threads/{thread_id}`.
- Verificar os cabeçalhos `x-lauda-index-*` na busca, para saber se o índice está sincronizado antes de concluir que algo não existe.
- Escrita com token `read` deve responder 403, nunca 401.

**Fase 2 — organizar, depois da leitura conferida:**
- Token com escopo `read` + `organize`.
- `PATCH /messages/{uid}/read`, `/flag`, `POST /messages/{uid}/move`, `DELETE /messages/{uid}`.
- Arquivar e lixeira com a semântica da seção 8.4, antes de liberar.

**Fase 3 — enviar, com aprovação:**
- Token com escopo `read` + `organize` + `send`, ou um token separado só para envio.
- `POST /compose` e `POST /drafts/{draft_id}/send`, sempre com o texto exato mostrado antes e com a sua aprovação, como já é feito no Gmail.

## 5. Erros e limites — verificados, e os novos

- Sem token ou token inválido / expirado: `401`, `Token inválido ou expirado`.
- Sem token: `GET /mailboxes` responde 401, "Header de autorização ausente" — verificado ao vivo.
- Mensagem não encontrada: `404`.
- Busca com mais de 10 s: `504 Gateway Timeout`, `Tempo limite de 10s excedido na busca de mensagens`.
- Marcar, mover e excluir com sucesso: `204`, sem corpo.
- Envio com sucesso: `201`.
- Corpo inválido: `422`, com o campo que falta — verificado ao vivo em `/auth/login` com `{}`: `missing field username`.
- **Novo:** token válido, mas sem escopo para a rota: `403`, com o escopo que falta. Não usar 401 para falta de escopo.
- **Novo:** rascunho ou thread inexistente: `404`. Enviar rascunho já enviado: `409`.

## 6. Correções em relação à v1 genérica

| v1 genérica | Lauda real |
| --- | --- |
| `GET /v1/capabilities`, `/v1/profile` | Não existe. Usar `/mailboxes` |
| `GET /v1/messages/{id}`, `threadId` | `GET /messages/{uid}`, sem thread — thread é implementação nova, seção 8.2 |
| Rótulos `INBOX`, `STARRED`, `ARCHIVE` | Caixas, `is_read`, `is_flagged`, mover de caixa |
| Rascunhos `/v1/drafts` | Não existe. `/compose` envia direto — rascunho é implementação nova, seção 8.3 |
| Histórico `/v1/history` | Não existe. Usar `/mailboxes/{mailbox}/index-slice?days=`, `/events` SSE e `/ws` |
| Cancelar inscrição `/v1/messages/{id}/unsubscribe` | Não existe no código lido |
| Token Bearer estático, revogável | JWT por login, 12 h web / 1 ano nativo — token de serviço é implementação nova, seção 8.1 |

## 7. Decisões de 2026-12-07

### Threads — sim, prever no Lauda

- Uma thread é uma conversa: a mensagem original e as respostas, juntas, em ordem cronológica.
- Agrupamento pelos cabeçalhos padrão `References` e `In-Reply-To`, como no Gmail.
- `thread_id` estável, derivado da primeira mensagem da conversa. Não muda quando a mensagem é lida, marcada ou movida de caixa.
- Responder é enviar com `thread_id` e `in_reply_to_message_id`. O Lauda monta `In-Reply-To` e `References` e prefixa `Re:` se ainda não tiver.
- **Por que `in_reply_to_message_id` e não `in_reply_to_uid`:** o `uid` do Maildir/Dovecot muda quando a mensagem é movida de caixa e só é único dentro de cada pasta. Usar `Message-ID` evita erro 404 caso a mensagem original seja arquivada entre a leitura e o envio da resposta.
- Sem threads, responder vira um e-mail solto. Por isso entram no Lauda, não só do lado da Blau.

### Rascunhos — sim, prever no Lauda

- Um rascunho é uma mensagem ainda não enviada, com `draft_id` próprio.
- Ciclo: criar, ler, editar, descartar, enviar. Editar nunca cria uma segunda cópia.
- Onde guardar: decidido em 2026-12-07 — caixa `Drafts` no Maildir, pasta `.Drafts` no disco. Ver seção 8.3.

### Rótulos — não

- Decisão sua: sem rótulos. Confunde na implementação e no uso.
- Classificar, no Lauda, é só: caixa, lida / não lida, flag, mover, excluir.
- Arquivar é mover para uma caixa de arquivo. Lixeira é mover para a caixa de lixeira. Nada de rótulo virtual por cima disso.

### Histórico — o que é, e por que não precisa dele aqui

- Histórico, no Gmail, é um marcador: "o que mudou desde a última vez que eu olhei". Com ele, o cliente baixa só as mudanças, não a caixa inteira.
- No Lauda, isso já existe de outro jeito:
  - `GET /mailboxes/{mailbox}/index-slice?days=90` — fatia recente do índice.
  - `GET /events` — SSE, avisa na hora quando algo muda.
  - `GET /ws` — WebSocket, mesmo papel.
  - `POST /api/push/register` — push quando chega e-mail novo.
- Decisão: não criar endpoint de histórico no Lauda. Usar index-slice + SSE / WS / push. Se um dia o polling ficar pesado, reavaliar com um exemplo real.

## 8. O que falta implementar — spec

### 8.1 Token de serviço

Problema: hoje só existe login JWT com acesso total. A Blau não pode usar a conta principal, e um JWT de 1 ano com acesso total não é um token de serviço.

Requisitos:

- **Criação:** só por quem administra o servidor — CLI local ou endpoint de admin com a senha da conta / JWT principal. Nunca criar token por `POST /auth/login`, e nunca devolver um token em uma rota pública.
- **Formato:** `lauda_svc_` + 32 bytes aleatórios em base64url. O valor completo aparece uma única vez, na criação. No servidor, guardar só o hash SHA-256 do token, nunca o valor.
- **Identidade:** cada token tem `id` (UUID), `name` (ex.: `blau-leitura`), `scope`, `created_at`, `expires_at`, `last_used_at`. O nome identifica o uso, não a pessoa.
- **Escopos, cumulativos:**
  - `read` — só GETs de leitura e busca, mais `/events` e `/ws`.
  - `organize` — inclui `read`, mais marcar, flag, mover e excluir (e CRUD de rascunhos sem envio).
  - `send` — inclui `read` e `organize`, mais `/compose` e envio de rascunho.
  - Um token `read` tentando escrever responde `403`.
- **Proteção de rotas fora do escopo de e-mail:**
  - `GET /auth/service-tokens`, `POST /auth/service-tokens` (se exposto) e `DELETE /auth/service-tokens/{id}` exigem **JWT da conta principal**; qualquer token de serviço recebe `403`.
  - Rotas de CardDAV e CalDAV rejeitam tokens de serviço de e-mail com `403`.
  - `ws_handler` deve usar a mesma validação unificada de `AuthUser` (ou helper compartilhado) para aceitar token de serviço com escopo `read`.
- **Expiração:** padrão 1 ano, configurável na criação. Sem token sem expiração.
- **Revogação:** `GET /auth/service-tokens` lista id, nome, escopo e expiração, sem o valor do token. `DELETE /auth/service-tokens/{id}` revoga na hora. Token revogado responde `401`.
- **Rotação:** criar o token novo antes de revogar o antigo. Os dois valem ao mesmo tempo até a revogação ou a expiração.
- **Autenticação:** o mesmo cabeçalho `Authorization: Bearer <token>` (e `?token=` no `/ws` e `/events`). O servidor distingue JWT de token de serviço pelo prefixo `lauda_svc_` e pelo hash guardado. Nenhuma rota muda de endereço por causa do token.
- **Auditoria:** registrar `token_id`, rota, método, hora e resultado. Não registrar corpo de e-mail, assunto ou destinatário no log de auditoria.
- **Fase 1 da Blau:** um token `blau-leitura`, escopo `read`, 1 ano. Só depois da leitura conferida, subir o escopo ou criar um segundo token.

### 8.2 Threads

Requisitos:

- **`thread_id`:** SHA-256 hexadecimal do `Message-ID` normalizado da primeira mensagem da conversa. Estável, não muda com leitura, flag ou movimento de caixa.
- **Agrupamento:** seguir a cadeia de `References` e `In-Reply-To` até a raiz. Se uma mensagem não tem nenhum dos dois, ela é raiz de uma thread nova.
- **Fallback, só quando não há cabeçalho:** mesmo assunto normalizado — tirar `Re:`, `Fwd:` e espaços — e mesmos participantes, em até 30 dias. Se não bater, é thread nova. O fallback pode juntar conversas diferentes com o mesmo assunto; por isso ele é último recurso, e nunca substitui os cabeçalhos.
- **Backfill:** calcular `thread_id`, `message_id` e `in_reply_to` no índice (`sqlite_index`), para as mensagens que já existem, não só para as que chegarem depois. Sem backfill, a Blau vê só metade das conversas.
- **Rotas novas:**
  - `GET /threads?box=INBOX&limit=&offset=` — lista threads: `thread_id`, assunto, participantes, `count`, `unread_count`, `last_date`, `last_uid`.
  - `GET /threads/{thread_id}` — a conversa inteira, mensagens em ordem cronológica, com `mailbox`, envelope (incluindo `thread_id` e `message_id`) + `txt_auto`.
  - `GET /messages/{uid}` continua existindo, para ler uma mensagem só, e passa a devolver `thread_id`, `message_id` e `in_reply_to`.
  - `GET /messages` e a busca passam a devolver `thread_id` e `message_id` em cada envelope.
- **Responder:**
  - `POST /compose` aceita `thread_id` e `in_reply_to_message_id`, opcionais.
  - Com eles, o Lauda busca a mensagem original pelo `message_id` (ou última da thread), monta `In-Reply-To` com o `Message-ID` da mensagem respondida, `References` com a cadeia completa, e prefixa `Re:` no assunto se ainda não tiver.
  - Sem eles, o envio continua sendo um e-mail novo, como hoje.
  - A resposta devolve `201` com `{"message_id": "...", "thread_id": "...", "uid": <u32 | null>}` (`uid` é `null` se o Dovecot ainda não tiver atribuído UID em `.Sent`).

### 8.3 Rascunhos

Requisitos:

- **Modelo:** `draft_id` (UUID v4), `thread_id` opcional, `in_reply_to_message_id` opcional, `from`, `to`, `cc`, `bcc`, `subject`, `body`, `created_at`, `updated_at`. Editar substitui o conteúdo inteiro e atualiza `updated_at`. Editar nunca cria uma segunda cópia.
- **Armazenamento — decidido em 2026-12-07:** caixa `Drafts` no Maildir, pasta `.Drafts` no disco — o ponto inicial é o nome da pasta no Maildir, o nome que a API e o IMAP veem é `Drafts`.
  - Motivo: não cria tabela nova, o Dovecot já dá UID e movimento de caixa, e o rascunho aparece em qualquer cliente IMAP. O `draft_id` vai no cabeçalho `X-Lauda-Draft-Id` da mensagem guardada.
  - **Substituição atômica na edição (`PUT /drafts/{draft_id}`):** como UIDs do IMAP/Dovecot são imutáveis para um mesmo conteúdo, editar grava o novo arquivo em `.Drafts/cur` com o mesmo `X-Lauda-Draft-Id` e remove o arquivo antigo (o UID IMAP muda, o `draft_id` permanece igual e nunca sobra cópia duplicada).
- **Rotas novas:**
  - `POST /drafts` — criar. Corpo igual ao `ComposeForm`, mais `thread_id` / `in_reply_to_message_id` opcionais. Resposta `201` com o rascunho.
  - `GET /drafts` — listar rascunhos, mais recentes primeiro.
  - `GET /drafts/{draft_id}` — ler um rascunho.
  - `PUT /drafts/{draft_id}` — substituir o conteúdo. Resposta `200` com o rascunho atualizado.
  - `DELETE /drafts/{draft_id}` — descartar. Resposta `204`.
  - `POST /drafts/{draft_id}/send` — enviar o rascunho, mantendo a thread. Resposta `201` com `{"message_id": "...", "thread_id": "...", "uid": <u32 | null>}`. Depois de enviado, o rascunho some de `Drafts` — não fica uma cópia em `Drafts` e outra em `Sent`.
- **Regras:**
  - Rascunho não conta como não lido e não aparece em `/messages/search`, salvo com `box=Drafts`.
  - Enviar rascunho já enviado (ou inexistente após envio) responde `409` se registrado como enviado recentemente, ou `404` se desconhecido.
  - Rascunho sem destinatário pode ser salvo, mas não pode ser enviado: o envio responde `422`.

### 8.4 Arquivar e lixeira

Requisitos:

- **Semântica:** arquivar é `POST /messages/{uid}/move` para a caixa de arquivo. Excluir é mover para a caixa de lixeira. Exclusão definitiva é `DELETE /messages/{uid}` com a mensagem já na lixeira, e só a Blau com escopo `organize` pode pedir isso — e só depois de a fase 2 estar conferida.
- **Lixeira — decidido em 2026-12-07:** caixa `Trash` na API, pasta `.Trash` no disco.
- **Arquivo — decidido em 2026-12-07:** caixa `Archive` na API, pasta `.Archive` no disco. A pasta ainda não existe — criar na implementação, antes da fase 2.

### 8.5 O que não vai ser implementado

- Rótulos, em nenhuma forma: nem campo, nem rota, nem filtro `label:`.
- Endpoint de histórico: usar index-slice + SSE / WS / push, seção 7.
- Login da Blau com a conta principal, em nenhuma fase.
- Token sem expiração ou sem revogação.

## 9. Checklist de aceite — como saber que está pronto

**Token de serviço:**
- [ ] Criar token `read` mostra o valor uma vez, e depois só id, nome, escopo e expiração.
- [ ] `GET /mailboxes` e `GET /ws` com o token `read` respondem 200 / 101.
- [ ] `POST /compose` com o token `read` responde 403.
- [ ] `GET /auth/service-tokens` e rotas CardDAV/CalDAV com token de serviço respondem 403.
- [ ] Revogar o token faz a próxima chamada responder 401.
- [ ] O hash guardado não é o valor do token, e o valor não aparece em log.

**Threads:**
- [ ] Responder a uma mensagem com `in_reply_to_message_id` devolve o mesmo `thread_id` da original.
- [ ] `GET /threads/{thread_id}` traz original + respostas em ordem cronológica, com `mailbox`, `uid` e `message_id`.
- [ ] Mover uma mensagem de caixa não muda o `thread_id`.
- [ ] Uma conversa antiga, já existente, aparece agrupada — backfill feito.

**Rascunhos:**
- [ ] Criar, editar e ler um rascunho não cria cópia duplicada em `.Drafts`.
- [ ] Enviar o rascunho some com ele de `Drafts` e devolve `message_id` e `thread_id`.
- [ ] Enviar o mesmo rascunho duas vezes responde 409 na segunda.
- [ ] Rascunho sem destinatário não envia: 422.

**Acesso da Blau, fase 1:**
- [ ] `/app` responde 200.
- [ ] `GET /mailboxes` sem token responde 401.
- [ ] `GET /mailboxes` com token `read` responde 200.
- [ ] Busca respeita os cabeçalhos `x-lauda-index-*`.

## 10. O que falta decidir — nada

Todas as decisões da spec estão fechadas em 2026-12-07:

- Base: `https://lauda.lohn.in`, via Caddy, pela Tailscale.
- Token de serviço: escopos `read` / `organize` / `send`, 1 ano, revogável.
- Threads: sim, com `in_reply_to_message_id` e `mailbox` no item da thread.
- Rascunhos: sim, na caixa `Drafts` / `.Drafts`, com substituição atômica na edição.
- Rótulos: não. Histórico: não.
- Arquivo: `Archive` / `.Archive`, a criar. Lixeira: `Trash` / `.Trash`.

O que falta agora é implementar, não decidir.
