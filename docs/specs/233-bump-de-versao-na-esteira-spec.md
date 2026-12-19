# Spec 233 — Bump de versão dentro da esteira (pós-merge na main)

## Problema (resumo do ticket #233)

O `VERSION` da main congelou em `0.6.0-dev.262+20261212.d35409b` desde
2026-12-12, apesar dos merges do #215 e do #225. O bump morava no merge
local do cccp; com a adoção de merge só pela forja, o passo ficou órfão.
O `site/version.json` regenera dentro da CI e nunca volta ao repo, e o
APK é carimbado por fórmulas locais dos scripts, sem fonte única.

## Fatos provados na investigação (2026-12-18)

1. **Regra do cccp**: `cccp gen-version -f dev` produz
   `X.Y.Z-dev.NNN+AAAAMMDD.HASH`, onde `NNN` = número de commits desde a
   última tag de release (hoje: base `v0.5.1`, alvo `0.6.0`, NNN = 307 na
   main `6422224`). É determinístico por HEAD (a data é a do commit HEAD).
   `cccp gen-version -f dev -w` escreve o `VERSION` **e** sincroniza o
   campo `version` dos `Cargo.toml` do workspace.
2. **cccp está nas imagens**: todos os Dockerfiles de
   `lumen/gost-ci` (inclusive `gost-ci-wasm`, usada pelo job `test`)
   instalam o cccp na construção da imagem. Rodar o cccp num job novo é
   hermético — nada se instala em runtime.
3. **Push de volta tem precedente na mesma forja**: `joaju-web` commita
   na própria main a partir da CI com a credencial persistida do
   `actions/checkout` e `[skip ci]` na mensagem; `mandu`/`ayvu` empurram
   manifestos com laço de retry + `pull --rebase`. A protection da main
   (Opção A) convive com esse padrão no ecossistema.
4. **Carimbo atual do APK** (`scripts/publish-nightly.sh`, chamado por
   `package-all.sh --apk` no job `deploy-apk`): `versionName` = conteúdo
   cru do `VERSION`; `versionCode` = `date +%y%m%d%H` (ex.: `26121519`),
   ou seja, **não derivado da versão** — duas fontes.
5. **O "267" não existe em nenhuma superfície auditável**: o índice da
   Pratilera mostra `versionCode 262` para o Lauda (fallback do
   `gerar-pratilera.py` a partir do `VERSION`), o carimbo interno dos
   APKs do canal é o código de data (~26,1 milhões) e o app embarca a
   string do `VERSION`. Nenhuma superfície publicada carrega 267; o
   número que a Lumen lê no aparelho não foi reproduzido a partir da
   esteira. A derivação nova precisa vencer **todos** os códigos já
   publicados (262, 267 e ~26,1 milhões), não só o 267.

## Desenho

### 1. Job `version-bump` em `.forgejo/workflows/ci.yml`

- Dispara em `push` na `main` (o workflow já é acionado assim), com
  `needs: [test]`, na imagem `gost-ci-wasm` (tem cccp).
- Checkout com `fetch-depth: 0` (o `gen-version` precisa do histórico
  completo e das tags).
- Guarda anti-laço: se a mensagem do commit HEAD contiver `[skip ci]` ou
  o marcador do bump, sai com sucesso sem fazer nada.
- Passos:
  1. `cccp gen-version -f dev -w` (escreve `VERSION` + `Cargo.toml`s).
  2. `./scripts/sync-version-manifests.sh` (regenera `site/version.json`
     e `site/version-nightly.json` a partir do `VERSION` novo).
  3. Se `git status --porcelain` estiver vazio, termina (nada a bumpar).
  4. Commita como `Lauda Version Bot <bot@2lp.in>` com a mensagem
     `chore(version): bump para <VERSÃO> (ref #233) [skip ci]` e empurra
     para `origin main` com laço de retry + `pull --rebase` (precedente
     do mandu), até 5 tentativas; falhar o push é falhar o job (ruidoso,
     nunca silencioso).

### 2. Carimbo do APK derivado da versão (`scripts/publish-nightly.sh`)

- `versionName` continua = versão canônica (agora o `VERSION` bumpado
  pela esteira na main).
- `versionCode` passa a ser derivado da versão por uma função testável
  (`scripts/version-code.sh`): dada a string canônica
  `MAJOR.MINOR.PATCH-dev.NNN+...`, produz
  `AAMMDD * 1000 + (NNN mod 1000)` usando a **data do commit HEAD**
  (não o relógio da máquina), ex.: `261218 * 1000 + 307 = 261218307`.
  (Correção da fase 5: a redação original usava AAAAMMDD, cujo produto
  estoura o teto de 2.100.000.000 do Android — os testes da fase 4
  pegaram a conta errada antes de qualquer build.)
  - Maior que todos os códigos já publicados (262, 267, 26121519).
  - Monotônico: a data do HEAD nunca anda para trás entre merges e,
    dentro do mesmo dia, o NNN cresce a cada commit.
  - Abaixo do teto do Android (2.100.000.000).
- Sem `-dev.NNN` (build de tag estável): `NNN = 0` e a data do HEAD
  manda; o job de APK hoje só roda em push na main (canal dev), então o
  caso estável é apenas defensivo.

### 3. Superfícies

`VERSION` (fonte, via cccp) → `site/version.json` (gerado, commitado de
volta) → APK (`versionName` = fonte; `versionCode` = derivado da fonte).
Uma fonte, três superfícies.

## Decisões recusadas

- **`versionCode = NNN` puro (307)**: é o padrão dos irmãos (lacraia
  362, mocambo 107), mas seria *downgrade* frente aos APKs já publicados
  com código de data (~26,1 milhões, provado no índice da Banca de
  15/12). Recusado por violar a monotonicidade real, não a nominal.
- **`versionCode = MAJOR*100000 + MINOR*1000 + NNN` (60307)**: derivado
  só da versão, mas também menor que os códigos de data já publicados.
  Recusado pelo mesmo motivo.
- **Manter `date +%y%m%d%H`**: monotônico, mas é relógio da máquina de
  build, não a versão — duas fontes, que é a doença do #223/#233.
- **Rodar o bump antes dos deploys no mesmo run**: impossível sem mudar
  o desenho — os jobs do run enxergam o SHA do merge, não o commit de
  bump criado no meio do run. O APK coerente sai no publish seguinte ao
  bump, como aprovado no ticket.

## Testes (fase 4)

- `tests/test-version-code.sh`: tabela de casos da derivação
  (dev com NNN, dev com NNN ≥ 1000, estável sem dev, monotonicidade
  entre pares ordenados, teto do Android).
- `tests/test-version-bump-workflow.sh`: auditoria estática do workflow
  (job existe, roda só em push na main, usa imagem com cccp, contém
  `[skip ci]`, `fetch-depth: 0`, guarda anti-laço, e nenhum padrão
  proibido pelo `audit_cd_workflow.sh`).

## Prova na ponta (critério do ticket)

1. O merge deste ticket dispara o run; o job `version-bump` cria o
   commit de bump na main com `VERSION` novo (dev.NNN > 262) e
   `site/version.json` coerente, sem disparar um segundo run.
2. O publish seguinte (próximo merge) gera o APK com `versionName` =
   `VERSION` bumpado e `versionCode` derivado — registrado no laudo o
   que for provado nesta rodada e o que depende do próximo publish.
