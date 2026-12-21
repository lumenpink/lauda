# Spec — deploy-apk sem a keystore real (ticket #253)

## Contexto e correção de desenho

Correção da Lumen (2026-12-21) sobre a migração do #240: **a
assinatura final do APK é do Kombinat na entrega (Pratilera)**. A
keystore real não vai pro GitHub e o job `deploy-apk` não pode
exigi-la. O desenho transplantado no #240 herdou do fluxo da forja
(lauda#15) um portão fail-fast: sem os secrets `LAUDA_KEYSTORE_B64`
e `LAUDA_KEYSTORE_PROPS_B64` materializados em `$HOME/.android`, o
job morre antes de empacotar. Sem os secrets registrados, essa é
uma das pernas bloqueadas do #240 — e o bloqueio é do desenho, não
da operação: o build nunca precisou da chave de release.

## Premissa provada (antes de mexer)

1. **No código do Kombinat** (`src/cd/pratilera.rs`, kombinat#75):
   a delivery (`deliver_mobile_from_gambi` → `publish_apk` →
   `prepare_apk_for_delivery`) classifica o APK que chega:
   - assinado pela fábrica (`FACTORY_SIGNER_SHA256`) → intocado;
   - **sem assinatura ou com a descartável do pipeline
     (`CN=Android Debug`, que o próprio código documenta como "a
     saída dos builds do GitHub")** → `zipalign` + `apksigner` com
     a keystore do servidor
     (`/etc/gossnab/keys/in_twolp_release.keystore`);
   - qualquer outro assinante → `ERR_APK_SIGNER_REFUSED`.
   Depois do preparo, a delivery re-inspeciona: o assinante final
   tem que ser o da fábrica, senão nada publica.
2. **No artefato publicado:** o APK da dev.316 na Pratilera
   (SHA-256 idêntico ao declarado no índice) carrega o certificado
   `CN=in.twolp` (O=Twolp) com SHA-256
   `7beec8b0a6c7946b04d538543d495a8210ad6cfc1859f42e7180bcfbd38fe582`
   — exatamente a constante `FACTORY_SIGNER_SHA256` do Kombinat e
   o campo `signer` do índice da Pratilera. O certificado entregue
   é o da assinatura de entrega.

Conclusão: o build pode (e deve) entregar o APK na classe
`Disposable` — sem assinatura ou com a assinatura de debug do
Gradle — e a entrega re-assina com a chave da fábrica. O
certificado final no aparelho não muda.

## Mudança (jobs `deploy-apk` e `deploy-web` do `.github/workflows/ci.yml`)

- No `deploy-apk`: remover o passo "Materializar keystore
  canônica (secrets da owner)" e o passo "Portão da keystore
  (fail-fast)".
- No `deploy-apk`: remover do passo de empacotamento o laço que
  roda `scripts/sign-release.sh` sobre os APKs (o job não assina
  com a chave de release); o passo passa a se chamar "Package
  Android APK".
- No `deploy-web`: remover o passo "Ensure Autonomous Keystore
  Signature on APKs", que assinava `site/*.apk` com a chave de
  release se uma keystore aparecesse em `$HOME/.android` (sem
  ela, era no-op com aviso). Decisão da Lumen (2026-12-21): o
  contrato vale pro arquivo inteiro — nenhum job do workflow do
  GitHub referencia a keystore de release.
- O APK sai do `package-all.sh --apk` → `publish-nightly.sh` →
  Gradle `assembleDebug`, ou seja, com a **assinatura descartável
  de debug** (`CN=Android Debug`) — a classe de entrada que a
  delivery aceita e re-assina. Nenhum secret novo; os dois secrets
  da keystore deixam de ser lidos pelo workflow.
- `docs/dev/ci-e-espelho-github.md` (contrato permanente) é
  atualizado: a seção do `deploy-apk` passa a registrar que a
  assinatura final é da delivery, e os dois secrets saem da lista
  de segredos do workflow.

## O que NÃO muda

- `scripts/sign-release.sh` e `scripts/publish-nightly.sh` ficam
  como estão: o fluxo local/de casa, onde a keystore existe, segue
  podendo assinar no build; no GitHub, sem a keystore, a tentativa
  do nightly é tolerada como aviso e o APK permanece descartável.
- Nenhum outro job do workflow muda além do passo da keystore
  removido do `deploy-web`.
- A spec do #240 não é reescrita: ela registra a decisão da época;
  esta spec registra a correção.

## Alternativas recusadas

Jogar a keystore real no build do GitHub (registrar os dois
secrets e manter o portão): recusada pela decisão da Lumen — a
chave de release não sai de casa; quem assina o artefato entregue
é o Kombinat.

Restringir a asserção do contrato ao trecho do job `deploy-apk`
e deixar o passo oportunista do `deploy-web` no lugar: recusada
pela decisão da Lumen (2026-12-21) — deixaria o padrão recusado
(chave de release passeando pelo build) vivo e quieto noutro job.
O passo do `deploy-web` sai junto.

## Validação

- Contrato em `lauda-types/tests/github_workflow_test.rs`: o
  teste do portão é substituído por um que trava o desenho novo —
  workflow sem `LAUDA_KEYSTORE_B64`, sem `LAUDA_KEYSTORE_PROPS_B64`
  e sem `in_twolp_release.keystore`, com o job `deploy-apk`
  presente e empacotando via `package-all.sh --apk`.
- Run do GitHub do PR com `test` verde no head exato (portão
  vigente pós-#240).
- Pós-merge: run da main com `deploy-apk` passando do ponto onde
  hoje morre (o portão da keystore), lido no run real.
