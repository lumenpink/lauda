# Spec — Dockerfile do deploy-server sem recurso só de casa (ticket #261)

## Sintoma provado

Desde a migração da CI pro GitHub (#240), o job `deploy-server`
não conclui: o `docker build` do `Dockerfile` do servidor fica
preso por mais de 1h no passo de build da imagem (run da main
50713252909 e seguintes, sem desfecho). O bloqueio é do
Dockerfile, uma camada abaixo do workflow:

- Estágio builder: `FROM gambi.2lp.in/lumen/gost-ci-cross:latest`
  — base hospedada no registro da Gambi, recurso só de casa.
- Estágio de execução: `FROM gambi.2lp.in/lumen/mirror-debian:bookworm-slim`
  — idem.
- O build grava um `.cargo/config.toml` próprio com
  `[source.crates-io] replace-with = "sovereign-crates"`
  apontando pra `sparse+https://crates.2lp.in/index/` — registro
  descomissionado, que só respondia pela tailnet (#217). De um
  runner do GitHub, o cargo tenta essa fonte e não anda: é o
  passo que congela.

Os demais jobs rodam no GitHub normalmente — inclusive o `test`,
que consome crates.io direto + registro `gambi` com o
`.cargo/config.toml` do próprio repo.

## Investigação

- O `Cargo.lock` tem 712 pacotes do crates.io e exatamente 1 do
  registro `gambi`: a `urupema` (dependência de `lauda-index` e
  `lauda-server`). A fonte vigente (#217) dá conta dos dois:
  crates.io direto + `[registries.gambi]` com leitura anônima,
  sem source replacement.
- O `.cargo/config.toml` do repo já está nesse desenho — é o
  Dockerfile que injeta uma config divergente e venenosa por
  cima.
- Padrão dos repos irmãos já migrados (trama, gossnab, mocambo):
  Dockerfiles com bases públicas do Docker Hub (`rust:1-bookworm`,
  `debian:bookworm-slim`, `rust:alpine`). E a família hermética
  gost-ci já é publicada no GHCR — o próprio workflow lê
  `ghcr.io/lumenpink/gost-ci-cross:latest` no job `deploy-banca`.

## Desenho

Troca mínima no `Dockerfile`, sem tocar no job nem no restante
do build (mesmos `COPY`, mesmo `cargo build --release
--bin lauda-server`, mesmos `ENV`/`USER`/`ENTRYPOINT`):

1. **Builder**: `FROM ghcr.io/lumenpink/gost-ci-cross:latest` —
   a gêmea no GHCR da base atual, a mesma imagem hermética que
   a esteira já consome fora da fábrica. Preserva o toolchain
   que compilava a imagem na era da forja (o aceite pede o
   mesmo comportamento do servidor publicado).
2. **Execução**: `FROM debian:bookworm-slim` (Docker Hub) — é
   exatamente a imagem que o `mirror-debian:bookworm-slim`
   espelha; trama e gossnab usam a mesma base pública.
3. **Fonte de crates**: sai a config escrita à mão com o
   replacement. No lugar, o build grava só a declaração
   vigente do #217 — `[registries.gambi]` com o índice sparse
   da Gambi, idêntica à que o workflow grava — em
   `/root/.cargo/config.toml` e, quando o `CARGO_HOME` da
   imagem aponta pra outro lugar, também nele (a lição do
   quati#26 aplicada ao build da imagem: quem lê o cargo é o
   `CARGO_HOME` da imagem, e a gravação sobrescreve qualquer
   config que a base traga de fábrica — inclusive um
   replacement herdado). Crates.io volta a ser a fonte direta
   dos outros 712 pacotes.
4. **Contrato travado em teste**: o
   `lauda-types/tests/github_workflow_test.rs` — que já trava
   o workflow e o `.cargo/config.toml` — passa a travar também
   o `Dockerfile`: nenhuma referência a `crates.2lp.in`,
   `sovereign-crates` ou `replace-with`; nenhum `FROM` vindo
   do registro da Gambi; bases fixadas nas duas escolhidas; a
   declaração do registro `gambi` presente no build.
5. **Contrato permanente**: `docs/dev/ci-e-espelho-github.md`
   registra o desenho na seção do `deploy-server`.

## Alternativas recusadas

- **`rust:1-bookworm` como builder** (padrão trama/gossnab):
  funciona, mas troca o toolchain sem necessidade — a gêmea
  GHCR da base atual existe e já é consumida pela esteira;
  trocar a ferramenta aumentaria o risco de divergência no
  binário publicado sem ganho pro aceite.
- **Copiar o `.cargo/config.toml` do repo pro build** em vez
  de gravar a declaração: a cópia não remove um eventual
  `replace-with` que a imagem base traga no `CARGO_HOME` —
  configs do cargo se mesclam, e o replacement de qualquer
  camada vale. Gravar por cima do arquivo do `CARGO_HOME` é o
  gesto determinístico, o mesmo que o workflow faz nos jobs
  de contêiner.
- **Mexer no job `deploy-server`**: o job (checkout, login,
  build, push pro registro da Gambi) é a entrega — o push pro
  registro de casa é o destino que o Kombinat consome, não
  insumo de build. O defeito nomeado pelo ticket é só do
  Dockerfile.

## Aceite (do ticket)

- O job `deploy-server` conclui com sucesso num run do GitHub
  da main, lido no run real.
- O build não acessa recurso só de casa (bases e fontes
  conferidas no Dockerfile final).
- O servidor publicado por esse caminho é o mesmo
  comportamento de antes (prova na ponta do deploy, como nos
  demais jobs).
