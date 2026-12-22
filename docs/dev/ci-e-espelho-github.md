# CI no GitHub e a forja canônica

Contrato permanente de onde a CI do lauda roda e o que continua na
Gambi. Nasceu como "CI e espelho" na onda 2 (ticket #217, checks
duplicados nas duas forjas) e foi substituído pela migração completa
do ticket #240 (2026-12-20): **toda a CI — teste e deploy — roda no
GitHub Actions; a Gambi guarda tickets, PRs, merge e releases.**

## Quem faz o quê

- **Gambi** (`gambi.2lp.in/lumen/lauda`): forja canônica. Tickets,
  PRs, ciclo cccp, merge e releases nascem e fecham lá. Merge é ato
  exclusivo da forja.
- **GitHub** (`github.com/lumenpink/lauda`): espelho público
  alimentado por push mirror da Gambi **e único executor de CI**.
  Não existe mais `.forgejo/workflows/` no repo: nenhum workflow
  roda no runner local.

## O workflow único: `.github/workflows/ci.yml`

Nome `CI / CD Pipeline`, nas imagens herméticas da família gost-ci
publicadas no GHCR (`gost-ci-wasm`, `gost-ci-cross`,
`gost-ci-android`, tag `latest`). Nada se instala em runtime.

Gatilhos: `push` em todas as branches e em tags `v*`,
`pull_request` e `workflow_dispatch`. Como os PRs vivem na forja, é
o push da branch espelhada que dá check a branch de PR no GitHub —
sem PR cenográfico no GitHub.

Todos os jobs carregam a guarda
`if: github.server_url == 'https://github.com'`.

Jobs:

- `test` — os checks: sync de manifestos de versão,
  `cargo fmt --check`, `cargo clippy --workspace -- -D warnings`,
  `cargo test --workspace`, auditoria do workflow de CD
  (`tests/audit_cd_workflow.sh`) e metadados de APK.
- `android-compile` — o portão de compilação Android (ticket
  #256): roda em qualquer branch e em `pull_request`, na imagem
  `gost-ci-android`, e empacota pelo mesmo caminho do
  `deploy-apk` (`package-all.sh --apk` → Gradle `assembleDebug`).
  Existe porque teste estrutural não compila Kotlin: sem ele, um
  `.kt` com referência não resolvida mergeia verde e só quebra
  no deploy da main.
- `version-bump` — devolve o `VERSION` calculado pelo cccp à main
  pela rota do PR curto (gost#85, ticket #233). O ator é este job,
  rodando no GitHub. Desde o #258 o laço se fecha no próprio job:
  ele abre o PR de bump, lê o veredito do run deste workflow no
  GitHub pro head exato da branch e, verde, mergeia ele mesmo
  pela API da forja — o auto-merge nativo da forja não lê os
  checks do GitHub (o #255 mergeou 3h atrasado num evento alheio,
  com conteúdo defasado; o agendamento do #259 devolveu 405).
  As coordenadas da forja vêm de variáveis do repo
  (`vars.FORGE_URL`, `vars.FORGE_REPO`), porque no GitHub
  `github.server_url` e `github.repository` apontam pro GitHub,
  não pra Gambi; **sem as variáveis, o job pula como verde**
  (desacoplamento, #251). A branch de bump é empurrada pra forja
  por um remote `forge` autenticado com a credencial sondada.
  Com as variáveis setadas e sem credencial válida da forja, o
  job morre ruidoso na sonda (ERR_BUMP_PUSH) e nada se publica
  sem bump (gost#87).
- `deploy-web` — build Dioxus WebAssembly e o artefato
  `lauda-site-bundle`.
- `deploy-apk` — build do APK Android e o artefato `lauda-apks`.
  **Sem a keystore real** (correção do #253): a assinatura final
  do APK é do Kombinat na entrega (Pratilera), que re-assina com a
  chave da fábrica o APK sem assinatura ou com a descartável do
  pipeline (`CN=Android Debug`, a saída do `assembleDebug`) —
  kombinat#75. O job só empacota; a chave de release não sai de
  casa e nenhum secret de keystore é lido pelo workflow.
- `deploy-banca` — compila os binários multiarch e publica tudo
  (pacotes, APKs, site) via `cccp package upload` nos Generic
  Packages da Gambi, pra consumo do Kombinat. O `cccp package
  upload` resolve host, owner e token a partir do remote `origin`
  do checkout — que no GitHub é o github.com, onde o job não tem
  token —, então o passo de publicação aponta o `origin` pras
  coordenadas da forja antes do upload (correção do #264), com
  `FORGE_URL`/`FORGE_REPO` de variáveis do repo, no padrão do
  #258; **sem as variáveis, o passo pula como verde**
  (desacoplamento, #251).
- `deploy-server` — build da imagem do servidor e push pro registry
  `gambi.2lp.in`. Nenhum job fala com o obizero: o swap em produção
  é do Kombinat, a partir do que a Banca/registry recebem. O
  `Dockerfile` do servidor não usa recurso só de casa (correção do
  #261): builder é a gêmea GHCR da imagem hermética
  (`ghcr.io/lumenpink/gost-ci-cross`), o estágio de execução é o
  `debian:bookworm-slim` público, e a fonte de crates dentro do
  build é a vigente do #217 (crates.io direto + registro `gambi`
  declarado, sem replacement), gravada por cima da config do
  `CARGO_HOME` da imagem. O push pro registro de casa é o destino
  da entrega, não insumo do build.

## Segredos (GitHub, registrados pela owner)

O workflow lê estes secrets do repo no GitHub — nomes apenas; os
valores nunca passam por ticket, log ou conversa:

- `GAMBI_2LP_IN_TOKEN` — credencial da esteira pra API da forja,
  Generic Packages e registry de contêineres.

Job que depende de segredo ausente falha ruidoso nomeando a
credencial; nenhum degrada em silêncio.

## Fonte de crates (do ticket #217, continua valendo)

- Consumo é **crates.io direto** + registro `gambi`
  (`sparse+https://gambi.2lp.in/api/packages/lumen/cargo/`, leitura
  anônima, sem token), sem source replacement. O `crates.2lp.in`
  foi descomissionado como fonte (só respondia pela tailnet).
- Em job de contêiner no GitHub, o `HOME` é temporário e o cargo lê
  o `$CARGO_HOME` da imagem: quem configura o registro o grava nos
  **dois** lugares (`$HOME/.cargo/config.toml` e
  `$CARGO_HOME/config.toml`). Sem a gravação dupla, o build morre
  com `registry index was not found: gambi` (armadilha do quati#26).
- Job de contêiner também registra o workspace como
  `safe.directory` logo após o checkout: o registro que o checkout
  faz vale só pra HOME temporária dele, e sem o novo registro o git
  do contêiner recusa o workspace por *dubious ownership*.

## Env e o par no_proxy/NO_PROXY

Só o `no_proxy` minúsculo, no `env` do workflow. O compilador de
workflows do GitHub trata chaves de `env` sem distinguir maiúsculas
de minúsculas e rejeita o arquivo inteiro quando `no_proxy` e
`NO_PROXY` aparecem juntos no mesmo mapa.

## Contrato travado em teste

`lauda-types/tests/github_workflow_test.rs` trava o desenho: arquivo
único em `.github/workflows/ci.yml` com os seis jobs, guarda de
`server_url` em todos, `.forgejo/workflows` ausente, imagens
herméticas do GHCR, `safe.directory` e registro gambi nos dois
`CARGO_HOME` onde o desenho pede, sem o par `no_proxy`/`NO_PROXY` e
sem fonte `crates.2lp.in` no `.cargo/config.toml`. O contrato do job
`version-bump` vive em
`lauda-client/tests/version_bump_contract_test.rs` e em
`tests/test-version-bump-workflow.sh`.
