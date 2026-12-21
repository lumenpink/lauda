# Spec — Kotlin do #238 não compila + portão de compilação Android (ticket #256)

## Sintoma provado (run real)

No run da main 50797770229 (GitHub, 2026-12-21, pós-merge do #253),
o job `deploy-apk` passou do antigo portão da keystore, rodou o
Gradle e falhou em `:app:compileDebugKotlin` com 3 erros em
`lauda-client/android/LaudaCalendarSync.kt` (código do #238):

- `LaudaCalendarSync.kt:142` — `CalendarContract.Calendars.ACCESS_OWNER`:
  o nome `ACCESS_OWNER` não existe. **Correção de diagnóstico
  (provada pelo portão novo, run 50834128265):** o palpite inicial
  deste ticket (`CalendarAccessLevels`) também não existe — não há
  essa classe na API. As constantes de acesso são `CAL_ACCESS_*`,
  definidas na interface `CalendarContract.CalendarColumns`
  (referência oficial da API Android) e herdadas por `Calendars`;
  a certa é `CalendarContract.Calendars.CAL_ACCESS_OWNER` (700,
  acesso total ao calendário).
- `LaudaCalendarSync.kt:240` e `:259` — `context` fora de escopo:
  os dois usos estão em `pushLocalChanges(...)`, cuja assinatura
  recebe `resolver`, `account`, `calendarId`, `serverUrl`, `token`
  e `syncResult` — mas não o `Context` que
  `LaudaSyncSupport.invalidateToken(context, token)` exige. Quem
  chama (`reconcile`) tem o `Context`; a função intermediária não
  o recebe.

## Por que só apareceu agora (a lacuna)

O #238 foi validado por testes estruturais/contrato que **não
compilam o Kotlin** — nenhum passo do portão de PR (`test`) tem
toolchain Android. E desde o #238 o `deploy-apk` nunca tinha
chegado ao empacotamento: na forja o job morria antes; no GitHub
(pós-#240) morria em <1s no portão da keystore. Removido o portão
(#253), o primeiro build Gradle de verdade expôs o erro. Não é
regressão do #253: o diff dele não toca em `.kt`.

## Correção (fonte, sem mudar o comportamento do #238)

Em `lauda-client/android/LaudaCalendarSync.kt` (os `.kt` são
copiados pro projeto Android gerado pelo `publish-nightly.sh` —
a fonte é este arquivo, como nos ciclos #225/#238):

1. `CalendarContract.Calendars.ACCESS_OWNER` →
   `CalendarContract.Calendars.CAL_ACCESS_OWNER` (constante
   herdada de `CalendarContract.CalendarColumns`).
2. `pushLocalChanges` ganha o parâmetro `context: Context`
   (primeiro parâmetro, no padrão das demais funções do arquivo)
   e a chamada em `reconcile` passa o seu `context`. Os dois usos
   de `invalidateToken(context, token)` ficam como estão.

## O portão novo (a lacuna fechada)

Novo job dedicado **`android-compile`** no
`.github/workflows/ci.yml`:

- **Sem trava de ref**: roda em push de qualquer branch e em
  `pull_request` — é portão de PR, não deploy. Mantém a guarda
  `if: github.server_url == 'https://github.com'`.
- **Imagem hermética** `ghcr.io/lumenpink/gost-ci-android:latest`
  — a mesma do `deploy-apk`, que já provou ter o toolchain
  (SDK/NDK/dx/Gradle) sem instalar nada em runtime. Sem imagem
  nova, sem passo de instalação.
- **Passos**: checkout, `safe.directory` (armadilha do job de
  contêiner), `sync-version-manifests.sh` e
  `./scripts/package-all.sh --apk` — exatamente o passo de
  empacotamento do `deploy-apk`. O caminho é o real:
  `package-all` → `publish-nightly` (dx gera o projeto, copia os
  `.kt`, injeta manifest/gradle) → `./gradlew clean assembleDebug`,
  que inclui `:app:compileDebugKotlin`. Se um `.kt` quebrar, a
  branch fica vermelha **antes** do merge — não no deploy da main.
- `deploy-apk` não muda: na main ele segue empacotando e
  publicando; o portão novo só antecipa a mesma compilação pro
  ciclo do PR.

### Alternativas recusadas

- **Compilar dentro do job `test`**: a imagem `gost-ci-wasm` não
  tem toolchain Android; enfiar o SDK nela mistura duas imagens
  herméticas com donos diferentes. Job dedicado na imagem que já
  existe é o desenho limpo.
- **Só `compileDebugKotlin` com projeto montado à mão**: montar o
  projeto gerado fora do `publish-nightly.sh` duplicaria a lógica
  de injeção (manifest, gradle, cópia dos `.kt`) e o portão
  divergiria do build real. O portão roda o caminho de verdade.
- **Teste estrutural mais esperto (grep de referências)**: grep
  não resolve referência; no máximo pega os erros de hoje. Entram
  duas travas estruturais baratas no `test-android-sync.sh`
  (qualificador do `ACCESS_OWNER`) como defesa em profundidade,
  mas o portão é a compilação.

## Resíduo do #253 que o portão expôs (no caminho do aceite)

Com o Kotlin compilando (run 50836928250, `:app:compileDebugKotlin`
verde, APK de 16M gerado), o `package-all.sh --apk` avançou até o
passo final e caiu em outra contradição latente: o
`tests/test-apk-metadata.sh` ainda exigia o digest da **chave
canônica** (`7beec8b0…`) no APK do pipeline — mas o #253 tirou a
keystore real do pipeline de propósito: o build entrega a
assinatura descartável (CN=Android Debug, digest `666f5f1d…` na
imagem hermética) e quem re-assina é o Kombinat na entrega.
Nenhum run pós-#253 tinha chegado ao fim do empacotamento (o do
#253 pulou o deploy-apk na branch; o da main morreu no Kotlin),
então a contradição ficou invisível. Correção neste ticket, no
desenho do #253: o teste aceita exatamente dois assinantes — a
canônica (pelo digest) ou a descartável do pipeline (pelo DN
`CN=Android Debug`; o digest da debug.keystore é efêmero por
runner e muda a cada run — 666f5f1d… e 60721e2d… em runs
consecutivos) — e rejeita qualquer outro (fail-fast preservado).
Sem isso, o aceite deste ticket (`deploy-apk` verde na main) é
impossível por construção.

## O que não muda

- Comportamento dos adaptadores do #238: nenhum — só referências
  corrigidas e um parâmetro a mais numa função privada.
- `sign-release.sh`/`publish-nightly.sh`: intactos.
- Os demais jobs do workflow: intactos (o laço do bump é a
  frente seguinte, ticket próprio).

## Aceite

- As 3 referências corrigidas na fonte.
- Run do PR verde no head exato, com o job `android-compile`
  verde (a branch compila o Kotlin antes do merge).
- Run da main pós-merge com `deploy-apk` verde lido no run real
  (o APK empacota com a assinatura descartável; a de release é
  do Kombinat na entrega, #253/kombinat#75).
- Contrato atualizado: `github_workflow_test.rs` trava o job
  novo; `docs/dev/ci-e-espelho-github.md` registra o portão.
