# Spec — lauda#269: transporte direto do cochicho-core (WebSocket RFC 7395 + SASL)

## Contexto

A spec vigente é a do desenho: `docs/dev/cochicho-core.md` (lauda#268),
§4.1 (a porta de transporte), §5.1 (a pilha) e §5.2 (descoberta e
conexão). Este arquivo é a spec de **implementação** do lauda#269: o que
a spec de desenho deixou como contrato, aqui vira módulo, costura e
plano de teste. Onde este arquivo decide o que a spec de desenho não
nomeava, a decisão está registrada com o porquê.

Escopo do ticket: transporte cliente XMPP sobre WebSocket (RFC 7395) —
framing, abertura de stream, features, TLS via wss, SASL (SCRAM), bind,
Stream Management (XEP-0198) e reconexão. Stanzas como `minidom`, na
disciplina do sereno#4: sem `xmpp-parsers`, sem `tokio-xmpp`, sem
`chrono`.

## Decisões

### 1. Crate nova `cochicho-core`, núcleo puro

O código nasce numa crate nova na raiz do workspace (ao lado de
`lauda-types`), membro do workspace, edição 2024, `GPL-3.0`, lints do
workspace (`-D warnings`). Núcleo puro no sentido da spec de desenho
§3.1: **sem runtime async concreto, sem rede, sem DOM**. A suíte roda
nativa, sem navegador e sem rede — o teste mecânico da fronteira
(spec de desenho §3.3) aplicado a esta crate desde o nascimento.

### 2. A costura de canal: `CanalMensagens` + `FabricaCanal`

O transporte não abre socket. Ele fala com a plataforma por duas
traits pequenas:

- `CanalMensagens`: canal orientado a **mensagem de texto inteira**
  (`enviar(texto)`, `receber() -> Option<String>`, `fechar()`). É a
  forma do WebSocket: a RFC 7395 amarra um elemento completo por
  mensagem, então o framing não precisa de parser incremental de
  bytes — cada mensagem recebida é parseada como um ou mais elementos
  `minidom` completos (o laço tolera mais de um elemento por mensagem;
  elemento cortado no meio é erro de protocolo nomeado).
- `FabricaCanal`: `abrir(endpoint) -> Canal`. Cada `conectar` pede um
  canal novo à fábrica. É isso que torna a reconexão possível sem
  trocar o objeto transporte — e é a plataforma (web-sys no navegador;
  cliente nativo fora do núcleo) quem sabe abrir WebSocket de verdade.

Erros de abertura do canal são classificados pela fábrica nos
estágios nomeados da spec (§4.1 da spec de desenho): DNS, WebSocket
recusado, TLS. O núcleo não inventa estágio pra erro que não viu.

### 3. SM é do motor; o handshake de retomada é do `conectar`

A spec de desenho é explícita: contadores, fila de não-confirmadas e
política de resume são do **motor** (§4.1). Este ticket não move um
contador pro transporte. Mas o `<resume/>` da XEP-0198 ocupa, na
negociação de stream, o slot do bind: ele vai depois do restart
pós-SASL e **antes** de qualquer stanza — não existe como chamá-lo
depois que o `conectar` devolveu. Por isso:

- `ConfigConexao` aceita `retomada: Option<RetomadaSm>`, onde
  `RetomadaSm { previd, h, jid_completo }` é o token que o motor
  guardou da sessão anterior. Com retomada presente, o `conectar`
  envia o `<resume/>` nesse slot; `<resumed/>` devolve o JID completo
  sem bind; `<failed/>` cai pro bind normal, sem erro — quem decide
  se a sessão SM morreu é o motor, ao comparar o desfecho.
- Pós-conexão, o transporte é cano burro com nonzas tipadas:
  `EventoFio::NonzaSm` entrega `<r/>` (`PedidoAck`), `<a/>` (`Ack`),
  `<enabled/>` (`Ativado`) e `<failed/>` (`Falhou`) pro motor contar,
  enfileirar e pedir ack como quiser. O transporte não conta stanza
  nenhuma.
- O desfecho da retomada do `conectar` também chega ao motor como
  primeiro evento do `proximo`: `Retomado { h }` com o contador do
  servidor (pra o motor ressincronizar sem rodada extra) ou `Falhou`
  quando o `<resume/>` foi recusado e o `conectar` caiu pro bind —
  a morte da sessão SM é fato do motor, não detalhe do handshake.

### 4. Endpoint resolvido vem na configuração; host-meta é da casca

`ConfigConexao.endpoint` (URL `wss://`) é obrigatório. A descoberta
por host-meta (XEP-0156, §5.2 da spec de desenho) exige um cliente
HTTP — I/O que o núcleo não tem (decisão 1) — e o escopo do ticket
não a lista; a §5.2.3 da spec de desenho já prevê que endpoint
explícito vence a descoberta. Descoberta fica nomeada como passo da
casca/adaptador, fora deste ticket. Esquema diferente de `wss://` é
recusado na configuração (`ErroTransporte::Configuracao`): modo
direto com senha não anda em claro por desenho desta frente.

### 5. SASL: só SCRAM, pela crate `sasl` 0.5

- Mecanismos aceitos: `SCRAM-SHA-256` (preferido) e `SCRAM-SHA-1`,
  dirigidos pela crate `sasl` 0.5 — a referência que a spec de
  desenho §5.1 nomeia. A assinatura do servidor no `<success>` é
  verificada sempre (`Mechanism::success`); assinatura errada é
  `SaslRecusado`, não sucesso.
- `PLAIN` é recusado: não é a senha em claro que o wss protege mal —
  é que esta frente não tem caso de uso pra PLAIN e cada mecanismo
  aceito é superfície. Servidor sem SCRAM = `SaslRecusado` nomeando
  o que foi oferecido.
- Mecanismos `-PLUS` exigem o dado de channel binding do TLS, que a
  costura de canal (decisão 2) não expõe — expor é decisão futura
  nomeada, não improviso. Se o servidor só oferecer PLUS, o erro é
  `SaslRecusado` dizendo isso.
- O ponto de verificação da spec de desenho §5.1/§12 (a crate `sasl`
  em wasm32) é conferido nesta rodada como compilação
  (`cargo check --target wasm32-unknown-unknown` da crate, se o
  target estiver instalado) e o resultado entra no laudo parcial.

### 6. Erros nomeados por estágio, sem segredo

`ErroTransporte` com os estágios da spec de desenho §4.1 —
`Dns`, `WebSocketRecusado`, `Tls`, `SaslRecusado`, `BindRecusado`,
`StreamEncerrado` — mais `CanalFechado`, `Protocolo` e
`Configuracao` pros fatos que os seis não cobrem. Cada variante
carrega um detalhe em texto (a condition do erro XMPP, quando há).
**A senha nunca entra em erro, log ou Debug**: `ConfigConexao` não
deriva `Debug`.

### 7. Vocabulário da spec de desenho

Os identificadores seguem os nomes que a spec vigente dá à porta:
`TransporteXmpp`, `conectar`, `enviar`, `proximo`, `fechar`,
`EventoFio`, `ConfigConexao`, `ErroTransporte`, `NonzaSm`. A crate
nasce colada ao vocabulário da spec que a governa — quem lê um lê o
outro.

### 8. Bind e sessão

- Bind (RFC 6120 §7): IQ `set` com `<bind/>`; recurso da configuração
  quando dado, ausente quando o servidor deve alocar. O JID completo
  devolvido é o do `<jid>` da resposta, parseado como `jid::FullJid`.
  IQ de erro vira `BindRecusado` com a condition do `<error/>`.
- `<session/>` nas features: se **obrigatório**, o IQ de sessão é
  enviado após o bind; se opcional ou ausente, é pulado (o Prosody
  dela anuncia opcional). Correlação por `id` de IQ em tudo.

### 9. O servidor falso dos testes é de verdade no SCRAM

A suíte roda contra um servidor XMPP falso: máquina de estados
reativa sobre um canal em memória (responde sincronamente ao que o
cliente envia — os dublês nunca pendem, e o executor de teste é um
`block_on` mínimo de `std` com `Waker::noop`, sem tokio no núcleo).
O falso:

- fala o framing da RFC 7395 (`<open/>`, features pré/pós-auth);
- faz **SCRAM-SHA-256 de verdade**: confere a prova do cliente com
  PBKDF2/HMAC/SHA-256 (crates `sha2`/`hmac`/`pbkdf2`/`base64` só como
  dev-dependencies do harness) e assina o `<success>` — senha errada
  e assinatura adulterada têm testes negativos próprios;
- faz bind, enable de SM com contagem, `<r/>`/`<a/>`, retomada
  (`<resumed/>`/`<failed/>`), injeção de stanza e queda abrupta do
  canal, por roteiro.

## Fora desta rodada (passos nomeados)

- **Prova viva contra o Prosody dela** (aceite do ticket: ciclo vivo
  com a conta de laboratório — conectar, autenticar, trocar stanza,
  retomar com SM). Exige a senha da `lab@`, que só existe no obione e
  não viaja, e um canal de plataforma (adaptador nativo fora do
  núcleo ou a casca do lauda#272 no navegador). Fica pendente nomeada
  no PR e no laudo parcial; **o ticket não fecha nesta rodada**.
- Descoberta host-meta (decisão 4).
- O motor XMPP (SM de verdade, presença, roster, MAM, carbons) e o
  device OMEMO: tickets seguintes do plano. Aqui o transporte entrega
  stanza crua e nonza tipada, nada mais.
