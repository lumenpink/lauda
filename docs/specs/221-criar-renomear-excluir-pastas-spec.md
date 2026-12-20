# Spec — lauda#221: criar, renomear e excluir pastas/caixas (API, interface e Sieve)

## Sintoma

Não existe caminho nenhum pra gerenciar pastas:

- A API só tem `GET /mailboxes`; a porta `MailBackend`
  (`lauda-server/src/domain/ports.rs`) só declara `list_mailboxes`.
- `MaildirBackend::list_mailboxes` lista só as seis caixas fixas
  (INBOX, Sent, Drafts, Trash, Junk, Archive) + a virtual `All`. Pasta
  customizada que exista em disco **não aparece** na listagem.
- O cliente (`lauda-client/src/ui/mailbox_nav.rs`) só lista e navega.

Escopo decidido pela Lumen (comentário 18961 no ticket, 2026-12-20):
criar, **renomear e excluir** entram neste ticket, e o acoplamento com o
Sieve é obrigatório — renomear reescreve as referências no script; excluir
não pode deixar regra apontando pra pasta inexistente em silêncio.

## Decisões

### 1. Nome da API × diretório em disco (Maildir++)

- O nome público da caixa usa `/` como separador de hierarquia
  (`Listas/Revistas`). É a forma que o próprio produto já gera no script
  Sieve (`fileinto "Listas/<tag>"` em
  `lauda-types/src/sieve.rs::predict_rule_from_envelope`) e que a árvore
  de pastas do cliente já reconhece (`lauda-client/src/domain/folders.rs`
  separa em `/` e `.`).
- Mapeamento pro disco, Maildir++ como o Dovecot/DMS de produção usa:
  `A/B/C` → `<base>/.A.B.C`, sempre com `cur/`, `new/`, `tmp/`.
  `canonical_mailbox_dir` passa a converter `/` → `.` no nome; nomes
  planos (sem `/`) produzem exatamente o mesmo caminho de hoje —
  compatível com tudo que já está em disco.
- `list_mailboxes` passa a varrer a base: todo diretório `.<nome>` com
  `cur/new/tmp` que não seja uma das seis padrão vira caixa pública com
  `.` → `/` no nome. Sem isso, a pasta criada não apareceria (aceite do
  ticket: "listar reflete a caixa nova").

### 2. Excluir pasta não vazia: recusar

`DELETE` de pasta com mensagens retorna **409** com a contagem. Excluir é
destrutivo e irreversível no Maildir; mover mensagens pra outra caixa já
é operação existente (`POST /messages/{uid}/move`). A usuária esvazia a
pasta conscientemente e exclui depois.

Recusado: mover as mensagens pra Trash automaticamente (mistura UIDs de
origens distintas e esconde destruição atrás de um clique) e excluir com
mensagens e tudo (perda silenciosa).

Excluir pasta **com subpastas** em disco também recusa (409 listando as
subpastas): cada subpasta é um diretório irmão (`.A.B`), e apagar `.A`
órfanaria a hierarquia exibida.

### 3. Pastas especiais protegidas

`INBOX`, `Sent`, `Drafts`, `Trash`, `Junk`, `Spam`, `Archive` e a virtual
`All`: renomear e excluir **proibidos** (422), e criar caixa com nome
reservado no topo (comparação case-insensitive) é recusado — são caixas
geridas pelo sistema/Dovecot. Segmento de subpasta com esses nomes é
permitido (`Cartas/Sent` é pasta comum; a proteção é do nome de topo
inteiro).

### 4. Nomes válidos (validação na borda, função pura)

`lauda_types::mailbox::validate_mailbox_name` — vale pra criar e pro
destino do rename:

- após `trim`: 1 a 128 caracteres;
- segmentos separados por `/`, cada um: não vazio; sem `.` (um ponto no
  segmento quebraria a bijeção nome↔diretório Maildir++ da decisão 1);
  sem caracteres de controle; sem `"` nem `\` (quebrariam a string do
  script Sieve); sem espaço nas pontas; diferente de `.` e `..`;
- nome reservado (decisão 3) recusado;
- duplicidade case-insensitive com caixa existente recusada (409);
- rename: destino ≠ origem e destino não pode ser descendente da origem.

Nome inválido retorna 422 (`BackendError::Unprocessable`, o mapeamento
da casa em `map_backend_error`) e **nada é criado/tocado em disco**.

### 5. Identidade (caixa, uid) na renomeação e o índice

- A renomeação é `rename(2)` do diretório inteiro: o `dovecot-uidlist`
  viaja junto, logo **os UIDs das mensagens são preservados**; a
  identidade composta (#197) muda só no componente caixa.
- O indexador contínuo só indexa as seis caixas padrão (que não são
  renomeáveis), mas mensagens **movidas** pra pasta custom entram no
  índice via `move_message` (`save_document_full` com a caixa destino).
  Pra não deixar órfãos: o rename migra as linhas de
  `indexed_documents`/`inverted_index` com `UPDATE` por prefixo de caixa
  (caixa exata e `caixa/...`), incluindo o índice vetorial em memória; o
  delete chama `clear_mailbox_index` da caixa removida.
  (`SqliteIndexStore::rename_mailbox` novo, no mesmo padrão transacional
  de `clear_mailbox_index`.)

### 6. Acoplamento Sieve e atomicidade

Funções puras novas em `lauda-types/src/sieve.rs`, sobre o script cru:

- `fileinto_references(script, folder) -> Vec<String>`: nomes das regras
  (`# rule:[Nome]`) com `fileinto` casando a pasta exata ou prefixo
  `pasta/`; `fileinto` fora de bloco de regra conta como referência de
  nome `"(script manual)"`.
- `rename_fileinto_references(script, old, new) -> (String, Vec<String>)`:
  reescrita **textual mínima** — só as linhas `fileinto`, preservando o
  resto do script byte a byte (regras desabilitadas, comentários e
  edições manuais incluídos). Recusado: parse + `generate_sieve_script`,
  que descarta conteúdo manual e regras desabilitadas no round-trip.
  A substituição dentro das aspas é segura porque a validação (decisão
  4) proíbe `"` e `\` em nomes de pasta.

Operações:

- **Criar**: não toca no Sieve (uma regra pode referenciar pasta ainda
  inexistente; criar a pasta a torna válida).
- **Renomear**: (a) monta o novo script em memória; (b) grava o script
  (`put_sieve_script`); (c) renomeia os diretórios (a pasta e cada
  subpasta, que são diretórios irmãos); (d) migra o índice (decisão 5).
  Se (c) falhar depois de (b), compensa regravando o script original; se
  a compensação também falhar, o erro retornado nomeia os dois estados
  (script já aponta pro nome novo, pasta segue no antigo). Erro visível
  sempre — nunca divergência silenciosa.
- **Excluir**: **não escreve no Sieve**. Antes de tocar no disco, coleta
  `fileinto_references`; se houver alguma, recusa com **409** listando
  os nomes das regras afetadas (resposta da API e, por ela, a
  interface) — a usuária ajusta as regras pela tela de regras e tenta de
  novo. Recusado: remover os `fileinto` automaticamente na exclusão
  (apagaria comportamento de regra sem a prévia que o #222 institui como
  espírito da casa).

### 7. API

Rotas de ação com o nome no **corpo** (nomes contêm `/`; path param
exigiria wildcard + encoding duplo — e o repo já usa POST de ação em
`/messages/{uid}/move`):

- `POST /mailboxes` — `{ "name": "Projetos" }` → **201** `MailboxInfo`.
- `POST /mailboxes/rename` — `{ "from": "Projetos", "to": "Projetos 2027" }`
  → **200** `MailboxMutationOutcome { name, previous_name, sieve_rules_updated }`.
- `POST /mailboxes/delete` — `{ "name": "Projetos" }`
  → **200** `MailboxMutationOutcome { name, sieve_rules_affected: [] }`.

Escopo de token: **Admin**, o mesmo de `PUT /rules` e
`POST /contacts/sync` (pedido do ticket: "escopo coerente com o das
regras/contatos"). JWT da conta passa sempre. Erros via
`map_backend_error`: `Unprocessable` → 422 (nome inválido, pasta
especial), `NotFound` → 404, `Conflict` → 409 (duplicada, não vazia,
subpastas, regras afetadas). Ao final de cada mutação, o handler emite o
evento `mailbox_updated` no `events_tx`, como as demais mutações.

Porta: `create_mailbox` / `rename_mailbox` / `delete_mailbox` entram em
`MailBackend` com implementação padrão que retorna erro "não suportado"
(padrão dos rascunhos), implementação real no `MaildirBackend` e no fake
`InMemoryMailBackend` (que guarda o script Sieve em memória e exerce as
mesmas regras — mesma suíte de contrato pros dois).

Tipos novos em `lauda-types/src/mailbox.rs`:
`CreateMailboxRequest`, `RenameMailboxRequest`, `DeleteMailboxRequest`,
`MailboxMutationOutcome`, `validate_mailbox_name`,
`is_special_mailbox`.

### 8. Interface (sem antecipar o redesenho do #229)

`mailbox_nav.rs`, no padrão visual existente (caixas de borda grossa):

- botão **"＋ Nova pasta"** no cabeçalho da seção PASTAS, com formulário
  inline (input + Criar/Cancelar);
- em cada pasta **customizada** (papel `Custom` de `folders.rs`): ações
  **✎** (renomear, formulário inline) e **🗑** (excluir, com confirmação
  em dois passos no próprio botão);
- erro da API aparece como texto visível no painel (inclui a lista de
  regras afetadas que o 409 da exclusão carrega);
- após qualquer mutação com sucesso, a lista de caixas é recarregada do
  servidor.

`MailApiClient` (porta do cliente) ganha `create_mailbox`,
`rename_mailbox`, `delete_mailbox`; `HttpApiClient` e o fake in-memory
do cliente implementam.

## Validação planejada

- `lauda-types`: unit tests de `validate_mailbox_name`,
  `fileinto_references` e `rename_fileinto_references` (incl. prefixo de
  subpasta, regra desabilitada, script manual).
- `lauda-server` (Maildir real em tmp): criar aparece na listagem e
  persiste; criar duplicada/inválida não cria nada em disco; renomear
  move o diretório, preserva mensagens/UIDs, reescreve o Sieve e migra o
  índice; excluir vazia some; excluir não vazia, com subpastas, com
  regras referenciando e de pasta especial são recusadas com as
  mensagens certas; criar em subpasta cria as pastas-mãe.
- API (fake in-memory + router): 201/200 felizes, 400/404/409/422 dos
  recusados, e token de serviço sem Admin recebendo 403 nas três rotas.
- Suíte completa, `cargo fmt --check` e clippy limpos (o warning
  pré-existente de `serde_json` sem uso em `lauda-types/Cargo.toml` é
  conhecido e fica fora do diff).
