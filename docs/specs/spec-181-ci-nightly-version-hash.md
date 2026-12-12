# Spec 181 — Atualização do hash de commit na versão nightly do `ci.yml`

- **Ticket:** `#181`

## Contexto
No `.forgejo/workflows/ci.yml` (`deploy-banca`), quando `VERSION` já continha `-dev.` de um commit anterior (ex.: `0.6.0-dev.254+20261211.86846b9`), o workflow mantinha `NIGHTLY_VER="$RAW_VER"` sem atualizar `DATE_TAG` e `COMMIT_HASH`. Como o `gossnabd` dispara `kn delivery` por nova versão de pacote na Gambi, pushes subsequentes na `main` sem bump manual de `VERSION` não acionavam o CD.

## Desenho
- Se `RAW_VER` já terminar com `.${COMMIT_HASH}`, reutilizar `RAW_VER`.
- Se `RAW_VER` contiver `-dev.` de outro commit, preservar o prefixo (`${RAW_VER%%+*}`) e recompor `+${DATE_TAG}.${COMMIT_HASH}`.
- Caso contrário, compor `${RAW_VER}-dev.${DATE_TAG}.${COMMIT_HASH}`.
