# CI e espelho no GitHub

Contrato permanente de como a CI do lauda se divide entre as duas forjas.
Parte da migração de CI externa (onda 2, ticket #217), no desenho fechado
da fábrica: checks fora de casa, publicação em casa.

## Canônica

A forja canônica é a Gambi (`gambi.2lp.in/lumen/lauda`): tickets, PRs,
ciclo cccp e releases nascem e fecham lá. O GitHub
(`github.com/lumenpink/lauda`) é espelho público (vitrine) e runner
externo de checks, alimentado por push mirror da Gambi.

Issues e PRs vivem na Gambi; merge é ato exclusivo da forja.

## Fonte de crates (troca do ticket #217)

Até este ticket, o `.cargo/config.toml` fazia source replacement do
crates.io pelo registro soberano `crates.2lp.in`, que só responde pela
tailnet e não resolve em runner externo. A troca:

- Removidos `[source.crates-io]` e `[registries.sovereign-crates]` do
  `.cargo/config.toml`.
- Consumo passa a ser **crates.io direto** + registro `gambi`
  (`sparse+https://gambi.2lp.in/api/packages/lumen/cargo/`, leitura
  anônima, sem token), sem source replacement.
- Mantidos `[registries.gambi]` e os `rustflags` de musl.

A troca é segura porque o `Cargo.lock` sempre registrou as dependências
públicas com o ID canônico do crates.io
(`registry+https://github.com/rust-lang/crates.io-index`): o replacement
só mudava o espelho de download, não versões nem checksums. O único
pacote fora do crates.io é o `urupema`, servido pelo registro gambi.
Vale pros dois workflows: a CI de casa também consome crates.io + gambi,
em linha com o descomissionamento do `crates.2lp.in`.

## Workflows

- `.forgejo/workflows/ci.yml` — workflow canônico da Gambi, com cinco
  jobs nas imagens herméticas da família gost-ci:
  - `test` — os checks: sync de manifestos de versão,
    `cargo fmt --check`, `cargo clippy --workspace -- -D warnings`,
    `cargo test --workspace`, auditoria do workflow de CD
    (`tests/audit_cd_workflow.sh`) e metadados de APK.
  - `deploy-web`, `deploy-banca`, `deploy-apk`, `deploy-server` —
    publicação e CD (Cloudflare, Banca/Pratilera, APK, contêiner pro
    obizero), só em push pra main ou tag, com credenciais da fábrica.
    Exclusivos deste arquivo.
- `.github/workflows/ci.yml` — espelho de checks pro GitHub Actions.
  Contém **somente** os passos de verificação do job `test` canônico,
  com os mesmos comandos, rodando no contêiner
  `ghcr.io/lumenpink/gost-ci-wasm:latest` (a mesma imagem hermética,
  publicada no GHCR pela família gost-ci), sem segredos e sem nenhum
  passo de publicação ou deploy. O job tem a guarda
  `if: github.server_url == 'https://github.com'`: se a Forgejo ler
  este arquivo pelo fallback, o job é pulado sem custo. Logo após o
  checkout, o passo
  `git config --global --add safe.directory "$GITHUB_WORKSPACE"`
  registra o workspace pro git do contêiner (sem isso ele recusa o
  diretório por *dubious ownership*).

As imagens do workflow canônico também passam a ser lidas do GHCR
(`ghcr.io/lumenpink/gost-ci-wasm:latest`,
`ghcr.io/lumenpink/gost-ci-cross:latest`,
`ghcr.io/lumenpink/gost-ci-android:latest`, mesma tag `latest`): o host
muda, a imagem é a mesma, e o publish continua em casa.

## Registro cargo no espelho

Em job de contêiner no GitHub, `HOME` é temporário e o cargo lê
`$CARGO_HOME`: o passo de registro grava a definição do registro
`gambi` nos **dois** lugares (`$HOME/.cargo/config.toml` e
`$CARGO_HOME/config.toml`), sem token — a leitura do registro é
anônima. Sem a gravação dupla, o build morre com
`registry index was not found: gambi` (armadilha do quati#26).

## Env e o par no_proxy/NO_PROXY

O workflow canônico mantém o par `no_proxy`/`NO_PROXY` nos `env` dos
jobs (a Forgejo aceita). No espelho do GitHub fica **só** o `no_proxy`
minúsculo: o compilador de workflows do GitHub trata chaves de `env`
sem distinguir maiúsculas de minúsculas e rejeita o arquivo inteiro
quando os dois aparecem no mesmo mapa.

## Actions no espelho

O Actions do espelho precisa estar habilitado no GitHub (repo criado
por push mirror nasce com Actions desabilitado; habilitado via API em
2026-12-16, no ticket #217).

## Validação da troca (ticket #217)

Provada sobre o conteúdo da main com `CARGO_HOME` limpo, do zero:
`cargo fetch --locked` verde com o `Cargo.lock` inalterado,
`cargo fmt --check` verde e `cargo test --workspace` com 108 suítes,
436 testes passados e 0 falhas (após o passo de sync de versões que a
própria CI executa antes dos testes). Nenhuma dependência exclusiva do
registro soberano foi encontrada.

## Contrato travado em teste

`lauda-types/tests/github_workflow_test.rs` trava a equivalência entre
o canônico e o espelho: imagens herméticas vindas do GHCR nos dois,
guarda de `server_url` no espelho, `safe.directory` após o checkout,
registro cargo em `$HOME/.cargo` e `$CARGO_HOME`, espelho só com os
checks do job `test`, sem segredos, sem passos de publicação, sem o
par `no_proxy`/`NO_PROXY` junto e sem fonte `crates.2lp.in` no
`.cargo/config.toml`.
