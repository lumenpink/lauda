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
- Suíte existente verde.
