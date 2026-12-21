# Spec — lauda#240: migração completa da CI pro GitHub

## Contexto e decisão

Decisão da Lumen (ticket #240 e esclarecimento 18766, 2026-12-20):
**toda a CI roda no GitHub — teste E deploy.** O destino dos jobs de
publish/deploy é o próprio GitHub Actions. O `.forgejo/workflows/` é
removido por inteiro; a Gambi segue canônica pra tickets, PRs e merge.

O estado herdado do #217 era aditivo, não substitutivo: o espelho do
GitHub duplicava os checks e a publicação/deploy só existia em casa,
com todo PR pagando a fila do runner local (medido em 2026-12-20:
~3h no PR #242, ~1h15 no PR #248).

## Inventário (evidência de 2026-12-20, sobre a main `75ae8d4`)

Jobs de `.forgejo/workflows/ci.yml` e os recursos que cada um usa:

| job | imagem | segredos | saída / destino |
|---|---|---|---|
| `test` | gost-ci-wasm | nenhum | — |
| `version-bump` | gost-ci-wasm | `GAMBI_2LP_IN_TOKEN` (fallback: token automático da forja) | API da forja (`github.server_url` da forja) + push git na forja |
| `deploy-web` | gost-ci-wasm | nenhum | artefato `lauda-site-bundle` |
| `deploy-banca` | gost-ci-cross | `GAMBI_2LP_IN_TOKEN` (+ fallbacks `REGISTRY_TOKEN`/`FORGEJO_TOKEN` no publish) | `cccp package upload` pra `gambi.2lp.in` (HTTPS) |
| `deploy-apk` | gost-ci-android | nenhum de workflow; **keystore de release em `$HOME/.android` do runner de casa** | artefato `lauda-apks` |
| `deploy-server` | sem contêiner | `GAMBI_2LP_IN_TOKEN` | docker build/push pra `gambi.2lp.in` |

Fatos que decidem o desenho:

- **Nenhum job usa SSH/Tailscale nem alcança o obizero diretamente.**
  Toda saída é HTTPS pra `gambi.2lp.in` (API, Generic Packages,
  registry de contêiner). O swap no obizero é do Kombinat, fora deste
  workflow. E runner do GitHub já alcança `gambi.2lp.in` por HTTPS:
  o job `test` do espelho lê o registro cargo da Gambi a cada run.
- **Keystore (deploy-apk):** o APK nasce `assembleDebug` e é
  reassinado pelo `scripts/sign-release.sh` com a keystore canônica
  `in_twolp_release` de `$HOME/.android`. Sem ela, o script degrada
  com aviso e o APK sai com **assinatura de debug** — que o Android
  recusa como atualização do app instalado. Em runner do GitHub a
  keystore não existe: é o recurso "só de casa" do comentário 18766.
- **Secrets do GitHub não são verificáveis daqui:** a API de secrets
  responde 403 ao PAT da conta `blau` (mesma família do 403 de
  dispatch registrado no comentário 19474). A existência de qualquer
  secret no repo `lumenpink/lauda` é ato de owner, fora do alcance
  desta execução.

## Desenho — workflow único em `.github/workflows/ci.yml`

- Nome `CI / CD Pipeline`. Gatilhos: `push` em **todas** as branches
  (`branches: ["**"]`) e tags `v*`, `pull_request`,
  `workflow_dispatch`. Branch de PR (que vive na forja e é espelhada)
  ganha check no GitHub pelo push, sem PR cenográfico.
- `env` de workflow só com `no_proxy` minúsculo (o GitHub rejeita o
  arquivo inteiro se `no_proxy` e `NO_PROXY` dividem o mapa).
- **Todos** os jobs com a guarda
  `if: github.server_url == 'https://github.com'`.
- Jobs de contêiner ganham o passo de `safe.directory` pós-checkout;
  os que usam cargo com o registro gambi (`test`, `deploy-banca`)
  gravam o registro nos dois lugares (`$HOME/.cargo` e `$CARGO_HOME`,
  armadilha do quati#26).
- `actions/upload-artifact` e `actions/download-artifact` sobem de
  **v3 pra v4**: o GitHub desligou a v3; é adaptação mecânica de
  transplante, registrada aqui, sem mudança de desenho.
- `test`: idêntico ao espelho atual, que já é a cópia fiel dos checks
  do canônico.
- `version-bump`: **o mecanismo não muda** (#233, gost#85): cálculo
  pela regra do cccp, branch curta `chore/version-bump-<NNN>`, PR na
  forja, auto-merge nativo preso ao head exato, `[skip ci]` só na
  mensagem do merge, publicação barrada sem bump (gost#87). Mudam só
  os endereços, que na forja vinham do contexto e no GitHub seriam os
  errados:
  - `API_ROOT` vira a constante `https://gambi.2lp.in/api/v1`
    (no GitHub, `github.server_url` é `https://github.com`);
  - `REPO_PATH` vira `/repos/lumen/lauda` (o repo da forja; no
    GitHub, `github.repository` é `lumenpink/lauda`);
  - a sonda de credencial roda **antes** do push e o push/fetch/
    ls-remote da branch de bump usa um remote `forge` autenticado
    (login do ator devolvido pela sonda + token), não o `origin`
    (que no GitHub é o espelho);
  - sem credencial válida da forja, o job morre ruidoso na sonda —
    é o ERR_BUMP_PUSH: nada é publicado sem bump.
- `deploy-apk`: ganha passo de materialização da keystore a partir
  dos secrets `LAUDA_KEYSTORE_B64` e `LAUDA_KEYSTORE_PROPS_B64`
  (base64 do `.keystore` e do `.properties`, registrados pela owner)
  e um **portão fail-fast**: sem a keystore materializada em
  `$HOME/.android`, o job falha antes de empacotar. Nunca publicar
  APK com assinatura de debug no lugar da canônica.
- `deploy-web`, `deploy-banca`, `deploy-server`: transplante direto
  (sem `NO_PROXY`), com as adaptações comuns acima.

## Bloqueios nomeados (atos de owner, fora desta execução)

1. **Secret `GAMBI_2LP_IN_TOKEN` no GitHub** (repo `lumenpink/lauda`):
   sem ele, o `version-bump` falha na sonda, o `deploy-banca` não
   publica e o `deploy-server` não autentica no registry. A
   existência dele não é verificável com as credenciais disponíveis
   (403 na API de secrets).
2. **Secrets `LAUDA_KEYSTORE_B64` + `LAUDA_KEYSTORE_PROPS_B64`**:
   sem eles, o `deploy-apk` falha no portão (de propósito) e o
   `deploy-banca` fica skipped atrás dele.

Os dois bloqueios se anunciam sozinhos no primeiro ciclo real da
main: os jobs afetados falham ruidosos, nomeando a credencial.

## Superfície de testes que muda de contrato

- `lauda-types/tests/github_workflow_test.rs`: reescrito pro contrato
  novo — arquivo único canônico com todos os jobs, guarda em todos,
  `.forgejo/workflows` ausente, imagens do GHCR, sem o par de proxy.
- `lauda-client/tests/version_bump_contract_test.rs`: mesmo contrato,
  caminho novo (`.github/workflows/ci.yml`).
- `lauda-client/tests/wasm_ui_contract_test.rs`: caminho novo.
- `lauda-server/tests/e2e_apk_test.rs`: caminho novo; o teste de
  `no_proxy` é reescrito (só o minúsculo, no arquivo inteiro, com os
  domínios locais; `NO_PROXY` ausente).
- `tests/audit_cd_workflow.sh`, `tests/test-apk-metadata.sh`,
  `tests/test-ci-android-deploy.sh`,
  `tests/test-version-bump-workflow.sh`,
  `tests/test_ci_nightly_version_hash.sh`: caminho novo.
- `tests/test-ci-permissions.sh`: **aposentado e removido**. Ele
  auditava a ausência de `permissions:` nos workflows da Forgejo
  (incompatibilidade do parser dela); sem workflow na forja, o
  contrato perde o objeto. No GitHub, `permissions:` é válido.
- `docs/dev/ci-e-espelho-github.md`: contrato permanente reescrito
  (a CI canônica passa a ser o workflow do GitHub; a forja guarda
  tickets, PRs e merge).

## Aceite e prova

- Portão de merge deste PR: checks verdes lidos no **run do GitHub
  Actions do head exato** (aceite do ticket). O run da forja deste
  PR, se houver, é lido e reportado como o último do desenho antigo.
- Pós-merge: run da main nova verde no GitHub; a perna do bump se
  prova no primeiro ciclo real (o job do GitHub abrindo o PR de bump
  na forja). Perna que esbarrar nos bloqueios nomeados fica
  registrada em destaque no laudo — a migração não se declara
  completa sem a ponta provada.
