# Spec — lauda#222: aplicar as regras aos e-mails que já estão na caixa

## Sintoma (provado no código, 2026-12-17)

- As regras do Lauda são um script **Sieve** (`lauda-types::sieve`),
  persistido como `active.sieve` (`GET/PUT /rules`); quem executa é o
  **Dovecot, só na entrega**. O Lauda não tem motor de aplicação de
  regras, nenhuma rota de "aplicar regras" e nada que percorra mensagens
  já entregues.
- Resultado: regra nova só vale pra e-mail futuro; a caixa acumulada não
  se organiza.

## Fatos de base (conferidos no código neste ciclo)

- `lauda-types::sieve::parse_sieve_script` já devolve o script ativo
  parseado em `SieveRule`s (condições sobre cabeçalhos, `:contains` /
  `:is` / `:matches`; ações `fileinto`, `setflag \Seen`, `discard`,
  `keep`, `stop`). Regras desabilitadas **não** voltam do parse: o
  `generate_sieve_script` as emite como comentário puro
  (`# disabled-rule:[...]`, sem corpo) e o parse as ignora — fato
  pré-existente do formato, fora do escopo deste ticket. No conjunto
  avaliado, regra com `enabled = false` nunca é aplicada (defesa no
  motor, coberta por teste).
- Os metadados indexados por mensagem (`lauda_index::IndexedDoc` e
  `MessageEnvelope`) carregam **remetente, assunto, destinatários To e
  Cc** — e **não** carregam `List-Id` nem cabeçalhos arbitrários.
- A camada de movimentação existente já é consistente com o índice:
  `MaildirBackend::move_message` renomeia o arquivo e atualiza o índice
  SQLite (remove da origem, salva no destino); `delete_message` manda
  pra **Trash** (só apaga de verdade quando a origem já é a Trash);
  `mark_message_read` ajusta a flag `\Seen`. São as mesmas operações que
  a interface usa hoje, herdadas do desenho do #221.

## Decisões

### 1. Avaliar as condições sobre os metadados indexados (não rodar o Sieve do Dovecot)

O motor de avaliação é **puro**, em `lauda-types` (módulo novo
`rule_apply`), e avalia cada regra sobre o envelope indexado
(remetente/assunto/To). Recusado: tentar executar o interpretador Sieve
do Dovecot sobre mensagens antigas — o Dovecot não oferece esse caminho
para mensagens já entregues, e acoplar o Lauda a um interpretador Sieve
completo (corpo, extensões, endereços) é uma dependência nova desproporcional
ao subconjunto que o próprio produto gera.

**Subconjunto declarado de condições suportadas:** campos `From`, `To` e
`Subject`, com os três tipos de casamento:

- `:contains` — substring, sem distinguir caixa;
- `:is` — igualdade do valor inteiro, sem distinguir caixa, com espaços
  das pontas aparados;
- `:matches` — glob Sieve (`*` = qualquer sequência, `?` = um caractere),
  ancorado nas duas pontas, sem distinguir caixa.

Combinação: `allof`/`anyof` conforme `match_all` da regra; regra sem
condições casa com tudo (catch-all, como no script gerado).

**Regra não aplicável retroativamente:** qualquer regra com condição
sobre campo fora do subconjunto (`List-Id` ou cabeçalho customizado) é
**listada na prévia** como não aplicável, com o motivo nomeado
(`campo_nao_indexado:<campo>`). Nunca é pulada em silêncio nem avaliada
"mais ou menos". Regras desabilitadas são listadas como desabilitadas e
não entram na contagem.

### 2. Semântica de disposição por mensagem (adaptação retroativa declarada)

As regras são avaliadas **na ordem do script**, por mensagem:

- Efeitos de uma regra que casa acumulam na ordem das ações:
  `MarkRead` marca a mensagem pra ganhar `\Seen`; `Keep` não faz nada
  (a mensagem fica onde está, salvo disposição posterior).
- **Primeira disposição vence:** o primeiro `FileInto` ou `Discard` de
  uma regra que casa decide o destino da mensagem e **encerra a
  avaliação** dela (equivale ao padrão dominante que o produto gera,
  `fileinto` + `stop`, e impede contar a mesma mensagem pra dois
  destinos). `Stop` explícito também encerra a avaliação, sem disposição.
- Regra que casa sem disposição e sem `stop` (só `MarkRead`/`Keep`) não
  encerra: os efeitos acumulam e a avaliação continua.
- `FileInto` pra **própria caixa de origem**: não move; a mensagem conta
  como `ja_no_destino` no relatório da regra.
- `FileInto` pra caixa inexistente: a camada de movimentação existente
  cria o diretório de destino sob demanda (comportamento atual de
  `move_message`); a prévia não promete criar nada — quem cria é a
  movimentação, como já acontece na interface.

### 3. Descarte retroativo = Trash, destacado e com um limite nomeado

`Discard` na aplicação retroativa usa a operação de exclusão existente
(`delete_message`), que **manda a mensagem pra Trash** — recuperável.
Recusado: exclusão permanente (irreversível e desproporcional pra uma
operação em massa disparada por uma prévia).

- Na prévia e no relatório, os descartes aparecem **separados e
  destacados** das movimentações (seção própria por regra, com o selo
  `descartar_para_lixeira`).
- **Limite nomeado:** se a caixa de origem for a própria `Trash`,
  `delete_message` apagaria de verdade; nesse caso, regras com
  `Discard` são listadas na prévia como **não aplicáveis** com o motivo
  `descarte_a_partir_da_lixeira_seria_permanente`.

### 4. Prévia síncrona e pura; aplicação como job com progresso e cancelamento

Rotas novas (escopo **Admin**, o mesmo de `PUT /rules` — a operação
muta correio em massa):

- `POST /rules/apply/preview` `{ mailbox }` → varre os envelopes da
  caixa (listagem paginada da porta existente) e devolve a prévia:
  por regra aplicável, destino e **contagem** de mensagens que ela
  decidiria (movimentações, marcações de leitura e descartes contados
  em campos separados); regras não aplicáveis com motivos; total
  varrido e quantas mensagens **nenhuma regra alcança** (ficam onde
  estão). A prévia **não move nada** — é leitura.
- `POST /rules/apply` `{ mailbox }` → recalcula o plano na largada
  (retrato do momento) e executa em **job de fundo** (tarefa tokio),
  devolvendo `job_id`. Um job por usuária+caixa por vez: segundo início
  com job em curso na mesma caixa → **409**.
- `GET /rules/apply/{job_id}` → estado (`running` / `finished` /
  `cancelled` / `failed`), progresso (`processadas`/`total`) e o
  relatório parcial ou final.
- `POST /rules/apply/{job_id}/cancel` → marca o cancelamento; o job
  para na próxima fronteira (entre mensagens), e o relatório parcial
  diz onde parou (`interrompido: true`, `processadas`).

O registro de jobs mora no `AppState` (mapa em memória, como o registro
de push); job não sobrevive a reinício do servidor — declarado, sem
persistência fingida.

**Caixa virtual `All` como origem: recusada com erro nomeado** (422,
`caixa_virtual_nao_suportada`): aplicar regras exige caixa concreta de
origem. Qualquer outra caixa concreta pode ser origem, inclusive
`Trash` (com o limite do descarte acima).

### 5. Nada silencioso: falhas e divergências nomeadas no relatório

- Cada mensagem é movida pela camada existente numa operação atômica
  por mensagem (rename + índice): cancelar no meio deixa cada mensagem
  **ou** movida **ou** no lugar — nunca duplicada nem perdida.
- Mensagem que some entre o plano e a movimentação, ou cuja
  movimentação falha, entra no relatório em `falhas` com `uid` e o erro
  nomeado do backend — nunca é absorvida em silêncio.
- O relatório final traz, por regra: `movidas`, `marcadas_lidas`,
  `descartadas`, `ja_no_destino`; e os totais: `varridas`,
  `processadas`, `sem_regra`, `falhas`. Se os executados divergirem do
  plano do próprio job, a divergência é exatamente a lista de `falhas`
  (cada divergência tem nome e uid) — não existe ajuste escondido.

### 6. Cliente

A porta `MailApiClient` ganha `preview_rule_apply`,
`start_rule_apply`, `get_rule_apply_status` e `cancel_rule_apply`
(HTTP real + fake em memória), e a `RulesView` ganha a seção "Aplicar
às mensagens existentes": escolher a caixa, pedir a prévia (com
descartes destacados e regras não aplicáveis listadas), confirmar a
aplicação, acompanhar o progresso, cancelar e ler o relatório — no
padrão visual existente da tela de regras.

## Critérios de aceite (do ticket)

- Regra "de X → pasta Y": prévia na INBOX com contagem batendo com a
  busca equivalente; aplicar e conferir as mensagens em Y, fora da
  INBOX, com o relatório mostrando o mesmo número.
- Prévia não move nada (contagens antes/depois idênticas).
- Interromper no meio: estado consistente (nada duplicado nem perdido)
  e relatório parcial dizendo onde parou.
- Testes com Maildir em tmp cobrindo prévia, aplicação e interrupção.
- Suíte, fmt e clippy limpos.
