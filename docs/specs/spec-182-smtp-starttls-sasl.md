# Spec 182 — Despacho SMTP autenticado (STARTTLS + SASL)

- **Ticket:** `#182`

## Contexto

O Lauda despachava e-mail por SMTP puro sem autenticação para `mailserver:25`.
O Postfix da stack mail exige SASL para relay externo
(`smtpd_relay_restrictions = permit_sasl_authenticated, reject_unauth_destination`,
hardening zero-trust), então todo destinatário externo recebia
`554 5.7.1 Relay access denied`; só entrega interna funcionava.
Decisão da Lumen em 2026-12-13: autenticar o Lauda, sem exceção de rede.

## Desenho

- `SmtpConfig` concentra host, porta, username, senha, exigência de STARTTLS
  e nome TLS do servidor. Lida do ambiente em `MaildirBackend::new`:
  `LAUDA_SMTP_HOST`, `LAUDA_SMTP_PORT`, `LAUDA_SMTP_USERNAME`,
  `LAUDA_SMTP_PASSWORD`, `LAUDA_SMTP_STARTTLS`, `LAUDA_SMTP_TLS_SERVER_NAME`.
- Com username configurado, STARTTLS é exigido por padrão
  (`LAUDA_SMTP_STARTTLS` pode desligar explicitamente, ex.: testes locais).
  O diálogo é: banner, EHLO, STARTTLS (extensão precisa estar anunciada),
  verificação de certificado com raízes webpki contra
  `LAUDA_SMTP_TLS_SERVER_NAME` (padrão: o host; em produção `mail.lohn.in`
  enquanto o TCP vai para o container `mailserver`), EHLO de novo,
  AUTH PLAIN (extensão precisa anunciar PLAIN), só então MAIL FROM.
- Falha fechada: username sem senha, STARTTLS exigido mas não anunciado,
  certificado inválido ou AUTH recusado abortam o envio. Nunca cai para
  texto puro nem envia credencial sem TLS quando ele é exigido.
- Sem username, o comportamento anterior é preservado (entrega interna sem
  auth), o que mantém testes e uso local funcionando.
- A senha nunca aparece em log nem em mensagem de erro.
- Produção (ticket tulipa-infra#127): porta 587, username da conta
  principal, senha só no `.env` da stack.

## Testes

Mock SMTP em `tests/smtp_dispatch_test.rs`:

- AUTH PLAIN aceito (235) antes do MAIL FROM, com a credencial correta.
- AUTH recusado (535) aborta sem MAIL FROM.
- STARTTLS exigido mas não anunciado aborta sem enviar AUTH.
- STARTTLS real contra mock com TLS local: handshake completo e AUTH
  PLAIN já criptografado (#211; ver a seção de decisão abaixo).
- Suíte existente verde.

## Decisão #211 — CryptoProvider do rustls fixado em ring (2026-12-15)

**Problema.** Em produção, todo despacho autenticado derrubava o
processo com panic em `rustls::ClientConfig::builder()`:
"Could not automatically determine the process-level CryptoProvider"
(`rustls-0.23.45/src/crypto/mod.rs:249`). A conexão morria no meio do
STARTTLS e nenhum e-mail externo saía.

**Causa raiz (árvore de decisão).**

1. `smtp_starttls` usava `ClientConfig::builder()`, que exige provider
   único detectável pelas features compiladas do rustls.
2. O grafo tinha **dois** providers ativos: ring (declarado pelo
   próprio lauda-server) e aws-lc-rs. Mapeando com
   `cargo tree -e features -i rustls`, o aws-lc-rs vinha de **um único
   caminho**: a feature `default` do `tokio-rustls` (que liga
   `aws_lc_rs`), ativada pela declaração `tokio-rustls = "0.26"` do
   lauda-server. Os demais consumidores já eram ring-only: o reqwest
   0.12.28 usa `__rustls-ring` +
   `rustls-tls-webpki-roots-no-provider` (escolhe o provider
   explicitamente) e o hyper-rustls pede `ring`.
3. Responder à pergunta "não é exagero ter dois providers?" — era, e
   dava pra resolver na raiz: a unificação em provider único era
   alcançável sem quebrar nenhum consumidor, porque nenhum outro
   crate do workspace forçava aws-lc-rs.

**Correção em duas camadas (defesa em profundidade).**

- **Dependências:** `tokio-rustls` passou a
  `default-features = false, features = ["ring", "tls12", "logging"]`
  no `lauda-server/Cargo.toml`. Resultado conferido no `Cargo.lock`:
  `aws-lc-rs`, `aws-lc-sys` (e o `cmake` da build dele) **saíram do
  grafo**; o rustls do lauda-server compila só com ring.
- **Código:** `smtp_starttls` monta o `ClientConfig` com
  `builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))`,
  a forma recomendada pelo próprio rustls. Mesmo que uma dependência
  futura volte a ligar outro provider por unificação de features, o
  despacho não depende mais dessa detecção implícita.
- **`install_default()` no boot: não aplicado.** Com as duas camadas
  acima, nenhum caminho do binário chama o builder implícito: o
  `smtp_starttls` fixa o provider e o reqwest já fixa ring por conta
  própria (feature `no-provider`). Estado global protegeria um caminho
  que a evidência mostra inexistente.
- **Seam de teste:** `SmtpConfig.tls_extra_roots` soma raízes DER às
  webpki na verificação. `from_env`/`plain` nunca preenchem (vazio em
  produção); serve para o teste de STARTTLS validar contra a CA local
  do mock sem enfraquecer a verificação — cadeia e nome seguem
  exigidos.

**Regressão.** O teste novo reproduziu o panic de produção antes da
correção (mesma mensagem e mesmo ponto do rustls) e, depois dela,
completa STARTTLS + AUTH PLAIN contra o mock TLS local gerado com
`rcgen` (dev-dependency). Se um dia o aws-lc-rs voltar ao lock, o
provider explícito mantém o despacho de pé — e este teste é quem
prova.
