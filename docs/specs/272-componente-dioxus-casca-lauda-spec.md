# Spec de implementação — lauda#272: componente Dioxus do Cochicho e a casca do Lauda

**Ticket:** lauda#272 (`feat(cochicho): componente Dioxus e a casca do
Lauda (a aba, que estreia primeiro)`)
**Spec de desenho:** `docs/dev/cochicho-core.md` (lauda#268) — em
especial a §3 (fronteira núcleo × casca), a §4.2 (porta de sessão), a
§5.2 (descoberta e conexão) e a §10 (modelo de confiança declarado).
**Natureza:** spec de implementação deste ticket, no molde da spec do
lauda#270. A spec de desenho permanente segue em `docs/dev/`.

## 1. O requisito

O Cochicho ganha a sua primeira superfície: um **componente Dioxus
reutilizável** (lista de conversas, fio de mensagens, envio e
recebimento, estado de conexão, fingerprints e confiança) e a **aba do
Lauda** que o estreia, com o contexto de login dela, mobile-first.

O componente consome **só a porta de sessão** (§4.2 da spec de
desenho): conversas, mensagens, devices e confiança por uma interface
só, sem saber se quem cifra é o device local (modo direto) ou o
Sereno. Transporte cru (§4.1) não aparece na UI.

## 2. Decisões

### 2.1 A porta de sessão vira código no `cochicho-core`

A §4.2 existe como texto desde o #268 mas não como código: a main tem
a porta de transporte (#269) e o device OMEMO está na branch do #270
(PR #282, ainda não mergeado). Este ticket entrega o contrato em
código, no módulo `sessao` do núcleo:

- modelo de conversa: `Conversa` (id, título, sala ou 1:1, prévia da
  última mensagem, não lidas), `MensagemConversa` (id, remetente,
  própria ou do par, corpo, instante em segundos Unix);
- corpo com estado próprio pra ilegível: `CorpoMensagem::Texto`,
  `CorpoMensagem::CifradaParaOutroDevice` e
  `CorpoMensagem::Recusada { estagio }` — mensagem ilegível é estado,
  nunca erro nem ausência (spec de desenho, §5.3);
- `DispositivoInfo` (JID, id do device, fingerprint, confiança,
  próprio ou do par) e `EstadoConfianca`
  (`NaoVerificado | Verificado | Revogado`);
- `EstadoConexao` (`Desconectado | Conectando | Conectado |
  Falha { estagio }`);
- a trait assíncrona `PortaSessao` (`async-trait`, `?Send`: a casca
  web é single-thread) com abrir/fechar sessão, listar conversas, ler
  mensagens, pedir histórico, enviar texto, listar devices e
  marcar confiança (verificar/revogar);
- `ErroSessao` nomeado por estágio, no molde do `ErroTransporte`.

### 2.2 `SessaoMemoria`: o dublê da porta

Implementação em memória da porta, no núcleo, análoga ao
`StoreMemoria` do #270: semeável com conversas, mensagens e devices,
registra envios e aceita injeção de mensagens recebidas. Serve aos
testes do componente, à prévia visual (§2.7) e à aba (§2.6) enquanto a
`SessaoDireta` não pousa. Não finge ser rede: o estado de conexão dela
é declarado pela semeadura.

### 2.3 O componente mora numa crate nova, `cochicho-ui`

Nova crate no workspace, Dioxus pinado `=0.7.10` (o pino exato que o
#288 travou no `lauda-client`). Motivo: o componente é de **três
cascas** (Lauda, autônomo, embutido — #273) e nenhuma delas é dona
dele; dentro do `lauda-client` ele nasceria acoplado ao correio.
Depende de `cochicho-core` e de Dioxus, e de mais nada da casa.

### 2.4 Configuração da casca é valor, não I/O

`ConfigCochicho` carrega: o backend (`Direto { endpoint: Option }` ou
`Sereno { url_api }`), a origem das credenciais (sessão injetada pelo
anfitrião, login próprio ou token — spec de desenho, §11) e o tema do
anfitrião (claro/escuro, rótulo). A casca monta a config; o componente
só a lê e a exibe onde ela importa (o modo e o modelo de confiança,
§2.5).

### 2.5 O modelo de confiança é exibido, não escondido

A superfície mostra, a partir do modo: no direto, "quem cifra é este
navegador" (device local); no Sereno, "quem cifra é o Sereno" e
verificar um contato é verificar a visão do bouncer (spec de desenho,
§6 e §10). O painel de devices lista os próprios devices e os do
contato da conversa aberta, com fingerprint formatado em blocos e a
ação de marcar verificado/revogado **pela porta**.

### 2.6 Descoberta host-meta: ponto de integração, não a busca

Conforme a anotação de escopo do #272 (comentário 22229) e a decisão
de fronteira deste ciclo: a casca nasce com o **ponto de integração**
da descoberta e o **caminho de endpoint explícito funcionando**. A
resolução é função pura em `cochicho-ui`:

```
resolver_endpoint(explicito, descoberto) -> Result<EndpointResolvido, ErroEndpoint>
```

- endpoint explícito presente → ele vence (origem `Explicita`);
- senão, o valor descoberto entregue pela casca → origem `Descoberta`;
- nenhum dos dois → `ErroEndpoint::SemEndpoint` nomeado.

A busca host-meta em si (HTTP, parsing do XRD/JRD, os erros dela) é o
**lauda#279** e não entra neste PR; o que entra é o lugar onde o
resultado dela pousa e a precedência provada por teste.

### 2.7 A aba do Lauda estreia em modo prévia, dito em voz alta

A aba (`Screen::Cochicho` + entrada de navegação + view própria no
`lauda-client`) monta o componente com a configuração da casca Lauda
(backend direto, credenciais da sessão dela quando existirem) sobre a
`SessaoMemoria` semeada — **com faixa visível de "prévia"** na própria
aba. A sessão direta de verdade (`SessaoDireta`: motor XMPP + device)
depende do merge do PR #282 (device OMEMO do #270) e de ticket próprio
do motor; copiar código da branch do #270 pra cá está fora de questão.
A dependência fica nomeada aqui, no laudo e no PR.

### 2.8 Inspeção visual antes do merge

O componente renderiza por SSR (`dioxus-ssr`) num binário de prévia
da `cochicho-ui` que monta a mesma árvore com a `SessaoMemoria`
semeada e escreve uma página HTML completa. Capturas em **1280px**
(desktop) e **390px** (celular) com chromium headless entram no laudo
parcial do #272, e os pontos conferidos são: lista × fio lado a lado
no desktop, empilhados no celular sem estouro horizontal, painel de
fingerprints legível nas duas larguras, faixa de prévia visível.

## 3. Fora de escopo

- `SessaoDireta` (motor XMPP sobre o transporte do #269 + device do
  #270) e `SessaoSereno` (contrato do sereno#14, ainda aberto);
- a busca host-meta (lauda#279) — aqui só o ponto de integração;
- MAM real, roster/presença reais, salas com afiliação de verdade —
  o modelo da porta os representa; as implementações são dos
  adaptadores;
- as cascas autônoma e embutida (lauda#273).

## 4. Aceite interno desta rodada

- suíte verde: porta de sessão sobre o dublê (abrir/fechar, listar,
  enviar, receber, devices/confiança, recusas nomeadas), precedência
  do endpoint, e renderização SSR do componente cobrindo lista, fio,
  fingerprints, confiança, mensagem ilegível e modelo de confiança;
- `cargo check` do workspace, fmt e clippy `-D warnings` verdes;
- inspeção visual nas duas larguras registrada no laudo (§2.8);
- PR aberto atribuído a `lumen`, sem merge: o aceite do ticket pede a
  aba contra o backend escolhido, e o backend direto real depende das
  dependências nomeadas em §2.7.
