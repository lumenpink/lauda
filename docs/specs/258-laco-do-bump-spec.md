# Spec — o laço do bump se fecha no GitHub (ticket #258)

## Sintoma provado

Desde a migração da CI pro GitHub (#240), o `version-bump`
entrega o bump pela rota do PR curto (gost#85) mas depende do
`merge_when_checks_succeed` da forja pra fechar o laço. A forja
não lê os checks do GitHub (o status combinado do head fica
vazio, 0 contextos), então o agendamento não tem gatilho
confiável:

- PR #255 (bump dev.350): agendado em ~10:2x, mergeado só às
  13:24:55-03, segundos depois de um merge alheio (o #257)
  atualizar a base — ~3h de atraso, sem relação com veredito
  nenhum, e com o conteúdo já defasado (a main tinha andado;
  o `VERSION` pousou com sufixo do commit errado).
- PR #259 (bump dev.357): o próprio agendamento devolveu
  HTTP 405 ("Please try again later") e o job morreu com
  ERR_BUMP_PUSH, PR aberto.

Ou seja: o laço nativo fecha tarde, falha sem padrão, ou não
fecha. O veredito existe — no GitHub. Quem tem que lê-lo é o
próprio job.

## Desenho

O job `version-bump` fecha o laço na própria execução:

1. Calcula a versão, empurra a branch curta e abre/reutiliza
   o PR de bump — como hoje (gost#85, sem push direto, sem
   whitelist). Se já existir PR **mergeado** pra branch, sai
   verde (idempotência).
2. **Poll do veredito no GitHub**: consulta
   `GET /repos/{github.repository}/actions/runs?branch=<branch>`
   com `github.token`, filtra o run de `head_sha` igual ao head
   exato da branch de bump e espera (60s entre consultas,
   teto de 75 min — medido: `test` ~4 min + `android-compile`
   ~13,5 min no run da branch, mais a latência do espelho).
3. Run `completed` com `conclusion: success` → **merge pela
   API da forja** (`POST /pulls/{n}/merge`, `Do: merge`,
   `head_commit_id` preso, `delete_branch_after_merge`), **sem**
   `merge_when_checks_succeed`, com `[skip ci]` no título do
   merge — e lê o PR de volta exigindo `merged: true`.
4. Veredito diferente de success, teto do poll estourado ou
   merge recusado/não confirmado → **ERR_BUMP_PUSH** ruidoso e
   `exit 1`, PR deixado aberto pra diagnóstico.

## Desacoplamento (regra de 2026-12-21; #251)

- As coordenadas da forja saem das constantes e passam a vir
  de **variáveis do repo**: `vars.FORGE_URL` (ex.:
  `https://gambi.2lp.in`) e `vars.FORGE_REPO` (ex.:
  `lumen/lauda`). Delas derivam `API_ROOT`
  (`${FORGE_URL}/api/v1`), o caminho do repo
  (`/repos/${FORGE_REPO}`), a URL git e o remote autenticado.
  As coordenadas do GitHub vêm do contexto
  (`github.repository`, `github.token`).
- **Sem as variáveis, o job pula como verde** (clone fora da
  fábrica não tem bump pra entregar; skip ≠ falha — molde
  gossnab#124). Com as variáveis setadas e a credencial
  quebrada, segue o ERR_BUMP_PUSH ruidoso de hoje: fábrica
  configurada + falha = barulho, nunca silêncio.
- Escopo: só o job `version-bump`. Imagens, registro, deploys,
  nome do secret e e-mail do bot seguem no #251.

## Pré-requisito de operação (nomeado)

`FORGE_URL` e `FORGE_REPO` precisam existir nas variáveis do
repo `lumenpink/lauda` **antes** do merge desta correção —
sem elas o job novo pula como verde e o bump congela em
silêncio (a doença do #233 com sinal trocado). O PAT da Blau
não alcança a API de variáveis (403 provado, listagem e
leitura individual); o cadastro é da owner ou da AGY
(`gh variable set`, a rota do tulipa-infra#232).

## Tratamento dos PRs abertos (pelo nome)

- **PR #255**: mergeado pelo mecanismo nativo (tarde, com
  conteúdo defasado) — registro no ticket, sem ação.
- **PR #259** (`chore/version-bump-357`): bump calculado sobre
  a main `c241776`; a main já tem o merge do #255, então o
  bump correto é o seguinte. Quando o laço novo pousar e
  gerar o bump certo, o #259 se fecha como **superseded**,
  com comentário. Nada de merge manual solto fora do
  mecanismo.

## Aceite

- Contrato atualizado e verde nos três lugares
  (`github_workflow_test.rs`,
  `lauda-client/tests/version_bump_contract_test.rs`,
  `tests/test-version-bump-workflow.sh`): sem
  `merge_when_checks_succeed` no workflow; endereços por
  variável; poll + merge presentes; skip verde travado.
- `docs/dev/ci-e-espelho-github.md` atualizado.
- PR verde no run do GitHub do head exato; merge pela forja
  **com as variáveis setadas** (pré-requisito acima).
- Prova na ponta: no run da main pós-merge, o `version-bump`
  abre o PR de bump novo, lê o verde no GitHub e mergeia
  sozinho; `VERSION` da main lido de volta na forja avançou
  pelo mecanismo novo; PR #259 fechado como superseded.
- O que faltar pra Pratilera publicar (deploy-server/
  Dockerfile, ticket próprio ainda não aberto) nomeado no
  laudo, sem executar.
