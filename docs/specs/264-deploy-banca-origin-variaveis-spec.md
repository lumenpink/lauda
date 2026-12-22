# Spec — deploy-banca: origin apontado pra forja pelas variáveis do repo (ticket #264)

## Sintoma provado

No run da main 50944105309 (2026-12-21), o job `deploy-banca`
falhou no passo 11, "Publish All Artifacts Atomically to Forgejo
Generic Packages", e nenhum pacote novo pousou no Generic
Packages — o mais recente segue sendo o da dev.316, de
2026-12-19. Bloqueio registrado no #261, comentário 21001.

A causa não é a credencial nem o glob dos APKs:

- O `cccp package upload` resolve host, owner e token a partir
  do remote `origin` do checkout.
- No GitHub, o `origin` é `github.com/lumenpink/lauda` (é o que
  o `actions/checkout` grava). O cccp procura então um token do
  GitHub (`GITHUB_COM_TOKEN`/`GITHUB_TOKEN`), que o job não tem
  — o job carrega só o `GAMBI_2LP_IN_TOKEN` — e morre com
  "Nenhum token encontrado para a forja 'github.com'" antes de
  subir qualquer pacote.
- Reproduzido localmente com o cccp 3.2.2 e um remote do
  GitHub: mesma falha, mesma mensagem.
- Não é a credencial: o `deploy-server`, com a mesma credencial
  recadastrada (tulipa-infra#280), passou no mesmo run. Na forja
  o defeito nunca aparecia porque o `origin` de lá já apontava
  pra casa.

## Desenho

Mesmo padrão do laço do bump (#258), aplicado ao passo de
publicação do `deploy-banca`:

1. O job `deploy-banca` ganha o env `FORGE_URL`/`FORGE_REPO`
   lido de `vars.FORGE_URL`/`vars.FORGE_REPO` — as coordenadas
   da forja vêm de variáveis do repo, nunca de constante no
   workflow (desacoplamento, #251).
2. No passo "Publish All Artifacts Atomically to Forgejo
   Generic Packages", antes do laço de upload:
   - normaliza a URL (`FORGE_URL="${FORGE_URL%/}"`, como o
     `version-bump` já faz);
   - **sem as variáveis setadas, o passo pula como verde**
     (echo explicativo e `exit 0`): clone fora da fábrica não é
     a fábrica e não publica — skip ≠ falha;
   - com as variáveis, aponta o remote pras coordenadas da
     forja: `git remote set-url origin "${FORGE_URL}/${FORGE_REPO}.git"`.
     Aí o `cccp package upload` resolve host e owner pela forja
     e o token pelo `GAMBI_2LP_IN_TOKEN` do env do passo, como
     já fazia quando rodava em casa.

Nada mais muda no job: compilação multiarch, empacotamento,
downloads e o portão `UPLOADED=0` seguem como estão.

## Decisões recusadas

- **O cccp ganhar `--host`/`--owner` explícitos no
  `package upload`** (como o notify ganhou `--repo` no
  cccp#239): desenho mais limpo a longo prazo, mas mexe no
  cccp e na imagem de CI e não destrava a publicação agora.
  Fica como caminho estrutural futuro, fora deste ticket.
- **Endereço da forja hardcoded no workflow**: viola o
  desacoplamento (#251) e o contrato que o #258 já trava no
  `version-bump` (nada de constante de forja no job).
- **Remote `forge` autenticado separado, como o
  `version-bump` usa pra empurrar a branch**: desnecessário
  aqui — o cccp só precisa resolver host/owner pelo `origin`;
  o token continua vindo do env do passo, sem URL com
  credencial gravada no `.git/config` além do host público.

## Contrato

- Teste novo em `lauda-types/tests/github_workflow_test.rs`
  sobre a seção do job `deploy-banca`: lê `vars.FORGE_URL` e
  `vars.FORGE_REPO`; o passo de publicação normaliza a URL,
  tem a guarda de pulo verde sem variáveis e executa o
  `git remote set-url origin` com as coordenadas das variáveis
  **antes** do primeiro `cccp package upload`; nenhum endereço
  da forja como constante na seção do job.
- Contrato permanente atualizado em
  `docs/dev/ci-e-espelho-github.md`, na descrição do
  `deploy-banca`.

## Aceite

Run da main pós-merge com o `deploy-banca` publicando de
verdade: pacote novo no Generic Packages da forja com a versão
corrente, lido de volta pela API.
