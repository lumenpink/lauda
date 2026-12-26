# Spec — Desenho do cochicho-core

**Ticket:** lauda#268 (`docs(cochicho): desenho do cochicho-core —
núcleo, porta de transporte e os dois adaptadores`)
**Produto:** Cochicho, o cliente XMPP completo (ticket de desenho:
lauda#229; o bouncer que ele pode ou não usar é o Sereno, lauda#249)
**Natureza:** documentação permanente (GOSPLAN: a spec vive em `docs/`,
não em arquivo efêmero por ticket). Este arquivo é a spec vigente do
cochicho-core; a implementação é ticket posterior a ela.
**Status:** spec vigente, aprovada pela Lumen em 2026-12-22, pronta
pra virar tickets de implementação

## Fontes e âncoras

Cada escolha desta spec está ancorada numa fonte, citada no ponto:

- **[D] Decisões da Lumen** — lauda#229 (desenho v1, comentário 17369;
  renomeação pra Cochicho, 21132; decisões de arquitetura de
  2026-12-22, 21211; fronteira de origem, 21216; embutido nos dois
  modos, 21229) e lauda#227 (modelo de ameaça e decisões originais,
  17334/17335; revisão parcial de 2026-12-22, 21210).
- **[M] Mapa das três situações** —
  `~/workspace/proactivity/cochicho-tres-modos/DECISAO-TRES-MODOS.md`
  (2026-12-22), com a prova de compilação WASM da cripto
  (`wasm-check.log` ao lado dele).
- **[S] Prova do spike** — crates `omemo`, `probe`, `omemo2` e
  `probe2` em `~/workspace/spikes/lauda-bouncer/`, READMEs de fase e o
  diagnóstico `DIAGNOSTICO-DECIFRAGEM-231.md`. O que o spike demonstrou
  em bancada e ao vivo vira requisito aqui; o que era andaime de
  bancada está nomeado como andaime (§7).
- **[P] Disciplina de pilha do Sereno** — `docs/dev/pilha-xmpp.md` do
  repo `lumen/sereno` (sereno#4): minidom + rxml + jid, transporte
  cliente próprio e fino, sem `xmpp-parsers`/`tokio-xmpp`/`chrono`.
  O Cochicho herda a disciplina; onde o ambiente (navegador) muda a
  conta, a spec diz (§5.1).
- **[R] Referência de protocolo** — `docs/dev/referencia-protocolo.md`
  do repo `lumen/sereno` (sereno#5): PEP/MAM/SM pelo lado do cliente,
  com o que está provado, presumido e em lacuna no Prosody dela.
- **[C] Contrato do Sereno** — sereno#14 (spec da API e do modelo de
  sessão, aberta), incluindo os insumos das três cascas no comentário
  21215 (CORS por casca, token com escopo por casca, sessão nomeando
  casca e origem). O adaptador via Sereno (§6) consome esse contrato;
  esta spec não o redefine.

## 1. O requisito

O Cochicho é um cliente XMPP **completo**, que pode ou não usar o
Sereno como suporte [D — lauda#229, 21211], e nasce pensado pra três
situações ao mesmo tempo:

1. **Aba do Lauda** — a casca que estreia primeiro [D];
2. **Cliente autônomo** — o mesmo componente numa casca própria (PWA);
3. **Web embutível** — componente Dioxus que qualquer site monta, em
   dois modos de embalagem: in-page e iframe [D — 21229].

"Completo" tem consequência técnica precisa: no modo sem Sereno, o
Cochicho é ele mesmo um **endpoint OMEMO** — identidade, sessões e
ratchet moram no navegador [D — lauda#227, 21210]. Isso não é hipótese
de pilha: a cripto do spike (dziber-omemo 0.0.3 e sua árvore)
**compila pra wasm32** com um ajuste de uma linha no `getrandom`
(feature `js`), provado em 2026-12-22 [M]. Compilar não é rodar: a
prova viva no navegador (entropia via WebCrypto, armazenamento da
chave, ciclo completo contra servidor real) é critério de aceite do
ticket de implementação do modo direto, não desta spec — registrado
pra não virar presunção (§12).

E "três situações ao mesmo tempo" também tem consequência precisa:
**armazenamento de navegador é chaveado por origem**. Cada origem
onde o Cochicho roda é, pro OMEMO, um device distinto — com
identidade, sessões e destino de fan-out próprios. O desenho que
ignora isso promete um device e entrega sprawl (o problema que o
Sereno nasceu pra evitar, [D — lauda#227, 17334]). O mapa de estado
por casca/origem é a §9 desta spec, não um detalhe de implementação.

Fora de escopo desta spec: a UI (desenho do lauda#229, comentário
17369 — abas, pilhas por seção, regras de toque), a API do Sereno
(sereno#14 [C]), o OMEMO 2 (§7.3, §12) e o Burburinho (servidor
futuro, fora desta frente por ora [D — lauda#227, 21134]).

## 2. Princípios

1. **Núcleo puro, casca fina.** O `cochicho-core` é Rust sem UI e sem
   I/O próprio [D — 21211]: não conhece Dioxus, não conhece DOM, não
   abre socket nem IndexedDB. Tudo que é ambiente entra por porta
   (§4, §8.1) ou por valor de configuração (§3).
2. **Um núcleo, três cascas, dois modos — e a casca não vaza pro
   núcleo.** Qual casca está rodando (Lauda, autônomo, embutido) é
   fato da borda: vira configuração e escopo de credencial, nunca um
   `if` dentro do protocolo.
3. **O mesmo modelo de conversa nos dois modos.** A casca enxerga
   conversas, mensagens, devices e confiança por uma interface só
   (§4.2), quer o texto claro tenha sido decifrado localmente (modo
   direto) ou entregue pelo Sereno (modo Sereno). O que muda entre os
   modos é **quem cifra e onde mora a chave** — nunca a forma do
   produto.
4. **OMEMO inegociável nos dois modos** [D — lauda#227, 17335,
   mantido em 21210]. Não existe modo "sem cripto por enquanto": no
   direto, o device é o navegador; no Sereno, o device é o bouncer.
5. **Estado de sessão grava antes do efeito externo.** Herdado da
   spec do store do Sereno (sereno#3, §5) e da lição do lauda#231:
   decifrou/cifrou → o estado novo do ratchet está persistido →
   só então a stanza sai ou a mensagem é exibida como processada.
   No navegador, "persistido" = a transação do IndexedDB confirmou
   (§8.2). Inverter a ordem reabre a janela do #231 em qualquer
   plataforma.
6. **Um device por origem; estado OMEMO nunca se sincroniza entre
   stores.** Sincronizar identidade + ratchet entre contextos
   simultâneos corrompe as sessões (reuso de chave de mensagem, fora
   de ordem) [D — lauda#227, 17334]. Dois contextos, dois devices —
   e o fan-out multi-device [D — lauda#227, decisão 5] é quem faz
   os dois receberem tudo.
7. **Recusa de decifragem é evento nomeado, nunca crash nem silêncio.**
   O vocabulário de estágios do Sereno (sereno#3, §3.5) é a
   referência; o núcleo emite o evento com estágio e segue escutando
   [S — comportamento corrigido do receiver do spike na bancada do
   #231].

## 3. Fronteira núcleo × casca

### 3.1 O que é núcleo (`cochicho-core`)

| Área | Conteúdo |
|---|---|
| Modelo de conversa | Conversas (1:1 e salas), mensagens, estados de entrega, marcadores de leitura — os tipos que a casca renderiza, idênticos nos dois modos (princípio 3) |
| Motor XMPP (modo direto) | Máquina de sessão c2s sobre a porta de transporte (§4.1): features, SASL, bind, presença, SM cliente (XEP-0198) [R §3.4], carbons (XEP-0280) |
| Protocolo de aplicação | Roster, MAM cliente (consulta e paginação) [R §2], salas/MUC, bookmarks (XEP-0402 sobre PEP), devicelist e bundles de contatos |
| Device OMEMO local (modo direto) | Identidade, bundles próprios e de contatos, sessões, fan-out, confiança (fingerprints, verificação) — sobre a cripto do spike (§7.1) e a porta de persistência (§8.1) |
| Cliente da API do Sereno (modo Sereno) | O adaptador da §6: consome o contrato [C] e alimenta o mesmo modelo de conversa |
| Eventos | O fluxo único de eventos pro casca: mensagem nova, estado de conexão, recusa de decifragem com estágio (princípio 7), mudança de confiança |

O núcleo **não** depende de runtime async concreto: quem dirige o
laço de eventos é a borda (no navegador, o executor WASM da casca;
em teste nativo, o que o teste quiser). É o que permite o mesmo
núcleo compilar pra wasm32 e rodar a suíte nativa sem dois desenhos.

### 3.2 O que é casca

| Área | Conteúdo |
|---|---|
| UI Dioxus | O componente e suas telas (desenho no lauda#229); recebe o modelo e os eventos do núcleo, devolve intenções (enviar, abrir conversa, verificar device) |
| Embalagem | Como o componente é montado: aba do Lauda, PWA autônomo, in-page num site, iframe [D — 21229] (§9) |
| Autenticação | As formas de obter credencial (§11): sessão injetada pelo anfitrião, login próprio, token OIDC, token da API do Sereno. A casca obtém; o núcleo consome credencial pronta |
| Adaptadores de ambiente | As implementações concretas das portas do núcleo pro navegador: transporte WebSocket (§5) e persistência IndexedDB (§8) — código de plataforma, fora do núcleo |
| Tema e configuração de montagem | Endereço do servidor/Sereno, origem das credenciais, tema — valores que o anfitrião passa e o núcleo recebe como configuração, sem saber de onde vieram |

### 3.3 A regra da fronteira

Teste mecânico da fronteira, pra revisão de código: **o núcleo
compila e sua suíte roda sem navegador, sem Dioxus e sem rede**
(transporte e persistência entram por fakes em memória — o mesmo
desenho de portas do Sereno, sereno#3 §3.3.1). Se um módulo do núcleo
precisa de `window`, de um handle de IndexedDB ou de um tipo da API
do Sereno fora do adaptador da §6, a fronteira vazou e o defeito é
do desenho, não do módulo.

## 4. As portas

Os dois adaptadores **não falam a mesma língua**: o direto fala
stanza XMPP; o Sereno fala a API dele [C]. Forçar os dois por uma
porta única em nível de stanza obrigaria o adaptador Sereno a
inventar stanzas falsas — recusado na §13.3. O desenho tem, então,
duas portas em níveis diferentes:

### 4.1 Porta de transporte (nível de stanza, só do modo direto)

Contrato semântico (assinaturas ilustrativo-normativas, como o DDL
da spec do store):

```rust
pub trait TransporteXmpp {
    /// Abre o WebSocket, negocia stream/TLS-na-prática (wss),
    /// autentica (SASL) e faz bind. Devolve o JID completo alocado.
    async fn conectar(&mut self, cfg: &ConfigConexao)
        -> Result<JidCompleto, ErroTransporte>;
    /// Envia uma stanza já montada pelo motor. A ordem de chamada
    /// é a ordem do fio.
    async fn enviar(&mut self, stanza: Element) -> Result<(), ErroTransporte>;
    /// Próximo item do fio: stanza recebida, nonza de SM, ou o
    /// evento de queda (uma vez — depois, só via `conectar` de novo).
    async fn proximo(&mut self) -> EventoFio;
    async fn fechar(&mut self);
}
```

O que a porta garante e o que ela não faz:

- **Stanzas são `minidom::Element`** [P]: o motor monta e lê XML à
  mão, como o spike já fazia pra tudo que é PEP/OMEMO [S — `live.rs`]
  e como a referência descreve o fio [R]. Não há tipo de stanza de
  parser tipado atravessando a porta.
- **SM (XEP-0198) mora no motor, não no transporte**: enable após o
  bind, contadores, fila de não-confirmadas e resume são lógica de
  protocolo com estado próprio [R §3.4]; o transporte é cano burro
  que entrega nonzas junto. É o espelho da decisão do Sereno de não
  confundir estado de stream com estado de sessão (sereno#3, §2.6).
- **Reconexão é política do motor**: backoff, quando tentar resume e
  quando desistir pra sessão nova são decisões com semântica de
  protocolo; o transporte só reporta a queda.
- **Erros são nomeados** (`ErroTransporte` com estágios: DNS,
  WebSocket recusado, TLS, SASL recusado, bind recusado, stream
  encerrado pelo servidor) — "não conectou" sem estágio é o mesmo
  defeito que o #231 cobrou da decifragem [S].

### 4.2 Porta de sessão (nível de conversa, dos dois modos)

É a interface que a casca consome, e a garantia do princípio 3:

- abrir/fechar sessão (com a credencial que a casca obteve, §11);
- listar conversas e ler mensagens (incl. pedir histórico — no
  direto, MAM [R §2]; no Sereno, a superfície equivalente de [C]);
- enviar texto (a cifra é problema do modo, não da chamada);
- listar devices (próprios e de contatos) e o estado de confiança,
  verificar/revogar;
- o fluxo de eventos da §3.1.

Duas implementações: `SessaoDireta` (motor XMPP + device local, §5)
e `SessaoSereno` (cliente da API, §6). A casca não sabe qual está
rodando além do que a configuração diz — e o **modelo de confiança
declarado** (§10) é exibido a partir do modo, não escondido dele.


## 5. Adaptador direto — XMPP sobre WebSocket + OMEMO local

### 5.1 Pilha

A disciplina é a do Sereno [P]: **`minidom` + `rxml` + `jid`, sem
`xmpp-parsers`, sem `tokio-xmpp`, sem `chrono` na árvore**. Os
motivos do Sereno valem aqui (o `chrono` não-opcional e sem
manutenção, RUSTSEC-2026-0543; o uso medido da pilha pronta é
mínimo) e o navegador acrescenta o dele: o transporte é WebSocket
do navegador, não socket TCP — a peça central do `tokio-xmpp` nem
tem onde pousar. Diferenças honestas em relação ao Sereno:

- O transporte concreto é o `WebSocket` da plataforma (via
  `web-sys`), dirigido pelo laço de eventos da casca (§3.1); o
  framing de subprotocolo é o da RFC 7395 (`xmpp` como subprotocolo,
  `<open/>`/`<close/>` em vez de tags de stream).
- SASL/SCRAM: a crate `sasl` 0.5 é a referência de cliente SCRAM
  independente [P]. Se ela compila e roda em wasm32 é **ponto de
  verificação nomeado** do ticket de implementação (como a prova
  WASM da cripto foi [M]); se não passar, o SCRAM é escrito no
  adaptador — a matemática é a mesma, espelhada, e o custo já foi
  medido no análogo do Sereno [P §4]. Não se assume nem um desfecho
  nem outro nesta spec.
- A fricção `minidom` 0.18 (dziber-omemo) × 0.19 (transporte)
  **persiste** enquanto a dziber pinar 0.18 [P — condições e
  ressalvas]: a conversão entre as duas `Element` fica contida num
  único ponto, a fronteira do módulo OMEMO (§7.1), em vez de
  espalhada como no spike [S — `to_x`/`to_d` em `live.rs`].

### 5.2 Descoberta e conexão

1. **Host-meta (XEP-0156)** sobre o domínio do JID devolve o
   endpoint WebSocket — é o caminho padrão e o que dispensa config
   manual na casca genérica.
2. O Prosody dela já serve **WebSocket, BOSH e host-meta** desde o
   tulipa-infra#216 (fechado em 2026-12-21) [M]: o modo direto contra
   o servidor dela não espera infraestrutura nenhuma.
3. Endpoint explícito na configuração da casca **vence** a
   descoberta (é como a aba do Lauda e o autônomo apontam pra casa
   sem depender de host-meta de terceiro).
4. BOSH fica fora da v1 (§13.5): a porta (§4.1) admite um segundo
   adaptador de transporte sem tocar no motor, quando um servidor
   que importe só falar BOSH.

### 5.3 O device OMEMO local

- A cripto é a **dziber-omemo 0.0.3** (perfil legado, XEP-0384 v0):
  X3DH, Double Ratchet, bundles, payload v0 — a perna que provou
  interop ao vivo com o Conversations real nos dois sentidos
  (lauda#228) [S] e que compila pra WASM [M].
- O núcleo usa o `OmemoManager` da crate sobre a **porta de
  persistência** (§8.1) — o mesmo trait `Store` que o spike usa com
  `MemoryStore` e que o Sereno implementa sobre SQLite (sereno#3,
  §3.3.1). Três implementações do mesmo contrato: memória (spike e
  testes), SQLite (Sereno), IndexedDB (Cochicho).
- **Fan-out é requisito, não efeito colateral** [D — lauda#227,
  decisão 5]: cifrar é iterar a devicelist do contato **e** os
  outros devices da própria conta, uma sessão por device. A
  devicelist é cache persistido e auditável, como no store do
  Sereno (sereno#3, §3.3).
- **Publicação**: devicelist e bundle próprios via PEP, na forma
  exata da referência [R §1] — incluindo o `precondition-not-met`
  tratado como "criar o nó com as opções certas e republicar", não
  como erro fatal.
- **O caminho da resposta não consulta o PEP do par** [S —
  README-FASE1, correção 2 da fase 2]: quem recebe uma PreKeyMessage
  responde pela sessão que a própria decifragem criou, com o device
  de origem vindo do `sid` do header. O desenho original (buscar
  bundle do remetente pra responder) morreu em bancada contra PEP
  com `access_model=presence` — está recusado na §13.9 pra não
  voltar como "otimização".
- Histórico via MAM [R §2] chega **cifrado pro device que o
  pediu**: backlog anterior ao nascimento deste device é ilegível
  nele, por protocolo, não por defeito [D — lauda#227, 17334]. O
  núcleo representa mensagem ilegível como estado próprio
  ("cifrada pra outro device"), nunca como erro nem como ausência.

## 6. Adaptador via Sereno

- Consome o contrato do sereno#14 [C]: `docs/dev/api.md` +
  `docs/openapi.yaml` do repo do Sereno, type-first. **Esta spec não
  define endpoint nenhum** — define o que o núcleo pede do contrato:
  a superfície da §4.2 (sessões de cliente, conversas, envio com
  fan-out feito pelo bouncer, histórico, devices/confiança) e os
  três insumos das cascas (CORS por casca, token com escopo por
  casca, sessão nomeando casca e origem) [C — 21215].
- Neste modo o núcleo **não tem** motor XMPP ativo nem device OMEMO:
  quem cifra é o Sereno [D — lauda#227, decisões 2 e 4, mantidas em
  21210]. O `SessaoSereno` traduz a API pro modelo de conversa da
  §4.2 e mais nada — a fronteira da §3.3 vale em dobro aqui: tipo da
  API não vaza pra fora do adaptador.
- Confiança neste modo: os fingerprints que a casca mostra são os
  do **device do Sereno** e os dos contatos, conforme a API expuser
  [C — fronteira de segredo do sereno#14: a API nunca expõe chave
  nem estado cru além do que a verificação de fingerprint exige].
  Verificar um contato no modo Sereno é verificar a visão que o
  bouncer tem dele — o modelo de confiança da §10 diz isso em voz
  alta em vez de fingir equivalência com o modo direto.
- O Sereno roda sem Cochicho e o Cochicho (em modo direto) roda sem
  Sereno [D — lauda#227, decisão 4]: nenhum dos dois é dono do
  outro, e esta spec não cria acoplamento novo entre eles além do
  contrato [C].

## 7. Reuso do spike

O spike (`~/workspace/spikes/lauda-bouncer/`) é protótipo com
dispositivos descartáveis e contas de teste [S]. Nada dele entra no
produto como estado; o que migra é código provado e conhecimento de
fio. Inventário honesto, crate a crate:

### 7.1 Migra (código e formas provadas)

| Peça | De onde | Pra onde |
|---|---|---|
| Uso da dziber-omemo: `OmemoManager`, `build_bundle_element_v0`, `build_device_list_element_v0`, `build_message_stanza`, `parse_bundle`, `parse_encrypted_message` | `omemo/src/main.rs` (ciclo local completo: identidade, bundle ida-e-volta em XML, X3DH, ratchet bidirecional, resposta do receiver sem bundle do remetente) | Módulo OMEMO legado do núcleo — o `main.rs` é andaime de teste; o que migra é o **uso validado** da API da crate, reescrito como módulo |
| Formas de stanza PEP: publish/fetch de devicelist e bundle (`publish_iq`, `items_iq`, `extract_item_payload`, `publish_identity`, `fetch_device_list`, `fetch_bundle`) | `probe/src/bin/live.rs` | Motor XMPP do núcleo, remontadas em `minidom` 0.19 — as formas de fio são as que o Prosody dela aceitou ao vivo (lauda#228) e as que a referência registra [R §1] |
| Comportamento do receiver: decifrar rastreado com estágio, responder sem PEP do par, seguir escutando após recusa | `probe`/`probe2` pós-correções do #231 [S] | Requisitos do motor e do módulo OMEMO (princípio 7; §5.3) — migram como comportamento especificado, não como código de probe |
| Cenários das fases vivas (sender/receiver, contas de teste, roteiros) | READMEs de fase, `probe`/`probe2` | Viram os roteiros de aceite dos tickets de implementação (a reprova viva é o padrão desta frente desde o lauda#228) |

### 7.2 Reescreve (a peça fica, o código não)

| Peça | Por que reescreve |
|---|---|
| Transporte dos probes (`tokio-xmpp` `Client`, TCP+STARTTLS) | O Cochicho fala WebSocket de navegador sobre a pilha [P] (§5.1). O transporte do spike provou a **semântica** (conectar, publicar, trocar, receber); o código é de outra plataforma e de outra pilha — descartado como código, reprovado como comportamento |
| Laços principais dos probes (config por `SPIKE_*`, códigos de saída, texto de resposta com hora local) | São andaime de bancada: a configuração vira a configuração da casca (§3.2) e os cenários viram testes (§7.1) |
| Conversões `to_x`/`to_d` (minidom 0.18↔0.19) espalhadas no `live.rs` | A fricção persiste [P], mas contida num ponto só (§5.1), não como funções utilitárias copiadas por quem precisa |

### 7.3 Fica no spike (não migra na v1)

| Peça | Motivo |
|---|---|
| Crate `omemo2` (perfil OMEMO 2, XEP-0384 ≥ 0.8 — 1.524 linhas com `Session2`, `Device2`, protobuf v2, SCE) e `probe2`/`live2.rs` | OMEMO 2 está **fora da v1** [C — escopo do sereno#14] e o lauda#231 (reteste vivo contra cliente real) segue aberto: o desenho provou autoconsistência, não interop. O que migra é só a **costura de perfil**: o módulo OMEMO do núcleo nasce atrás de uma interface de perfil (legado hoje) pra o v2 entrar sem redesenho — o mesmo desenho de `perfil` como dado, não convenção, do store do Sereno (sereno#3, §3.2) |
| `export_state`/`import_state` em texto (hex linha a linha) da `omemo2` | Ferramenta de bancada que provou a garantia de bundle entre encarnações [S]; como formato de produto está recusada pelos mesmos motivos do Sereno (sereno#3, §10.1): sem transação, com segredo em texto legível. A persistência do Cochicho é a §8 |
| `probe/src/main.rs`, `netprobe.rs`, devices fixos (23101/23102, 11111…), contas `spike@`/`spike2@` | Andaime e massa de teste descartáveis por desenho |

## 8. Persistência do device no navegador

Vale pro modo direto (no modo Sereno, o núcleo não guarda estado
OMEMO nenhum — §6). É o análogo, no navegador, do store do Sereno —
e herda dele as regras, traduzidas de plataforma.

### 8.1 A porta de persistência

O núcleo persiste por uma porta só, com duas metades:

- **O trait `Store` da dziber-omemo** (identidade, prekeys, sessões
  da crate) — implementado sobre IndexedDB (§7.1, §3.3.1 do
  sereno#3 pro mesmo contrato em SQLite).
- **O estado do próprio núcleo** que não é da crate: cache de
  devicelists, confiança por device (verificado, revogado), fila de
  saída pendente e o log de eventos de decifragem (princípio 7) —
  nas mesmas regras da §8.2.

### 8.2 As regras (herdadas do sereno#3, §5 e §7)

1. **Carrega tudo na abertura da sessão**: identidade e sessões são
   lidas do IndexedDB pro estado em memória antes de qualquer
   stanza. O volume é o de uma usuária (sessões por device de
   contato), não o de um servidor — carregar inteiro é o desenho,
   não uma otimização prematura.
2. **Write-through por mutação, antes do efeito externo**
   (princípio 5): toda mutação de estado OMEMO (consumo de prekey,
   nascimento de sessão, avanço de ratchet, marcação de confiança)
   é gravada e a transação do IndexedDB **confirma** antes de a
   stanza correspondente sair ou de a mensagem ser dada como
   processada. É a regra §5.2 do store do Sereno com "fsync"
   trocado por "commit da transação" — a janela que ela fecha é a
   mesma.
3. **Nascimento de sessão é atômico**: consumo de prekey + sessão
   nova + evento, numa transação só do IndexedDB, ou tudo ou nada
   (sereno#3, §5.1, traduzido).
4. **Formato em repouso são bytes serializados**, com versão de
   formato por registro e recusa nomeada pra versão desconhecida
   (`estado-formato-desconhecido`, vocabulário do sereno#3, §3.5).
   Nada de hex/base64 de depuração (§7.3).
5. **Nada disso aparece em log**: log do núcleo carrega ids,
   contadores e estágios — nunca segredo, estado de sessão ou
   conteúdo (sereno#3, §7.1, mesma fronteira).

### 8.3 O que a plataforma faz com esse desenho (declarado, não descoberto depois)

- **A guarda é a origem**: IndexedDB é acessível a qualquer script
  da mesma origem. Não há criptografia em repouso na v1 (§13.8): a
  proteção real é isolamento de origem + o mapa da §9. Quem roda
  in-page em origem alheia entregou a chave ao anfitrião (§10) —
  declarado, nunca implícito.
- **Evicção é morte do device**: navegador pode despejar o
  armazenamento (limpeza manual, pressão de disco, modo privado).
  Mitigações da v1: pedir armazenamento persistente
  (`navigator.storage.persist()`) na casca autônoma e na do Lauda,
  e tratar a perda como o que ela é — device novo, contatos
  verificam de novo, backlog MAM anterior ilegível (§5.3). Exportar
  o estado como backup é decisão futura nomeada, não promessa
  desta spec (o paralelo exato é o §10.4 do sereno#3: arquivo que
  sai da máquina muda o modelo de ameaça e reabre a decisão).
- **A garantia de restart tem teste mecânico**, análogo ao do
  sereno#3 (§6.1): gerar device, abrir sessão, processar mensagem,
  **destruir o contexto** (reload da página), reabrir do mesmo
  IndexedDB e afirmar bundle byte a byte idêntico + próxima
  mensagem do ratchet processada + prekey consumida ainda
  consumida. Sem esse teste na suíte, a persistência não está
  provada — está presumida, e presunção de persistência foi o
  defeito do #231 [S].

## 9. Mapa de estado por casca/origem

Armazenamento é por origem; device OMEMO (modo direto) é por store;
credencial é por casca. O mapa completo:

| Casca | Embalagem | Origem do armazenamento | Device OMEMO (direto) | Credencial | Notas |
|---|---|---|---|---|---|
| Aba do Lauda | In-page, na origem do Lauda | A do Lauda | Um device "do Lauda" | Sessão do Lauda injeta [M] | Casca que estreia [D]. No uso real dela, o modo é **Sereno** (o device é o bouncer e esta coluna nem se aplica) — o direto aqui existe pra completude do cliente, não pro fluxo principal dela |
| Autônomo (PWA) | Página própria, origem do Cochicho | A do Cochicho | Um device | Login próprio (§11) | Origem única e dela: o device mais estável do modo direto |
| Embutido em site dela | In-page | A do site anfitrião | Um device **por site** | Anfitrião confiável injeta, ou login próprio | Cada site é uma origem: embutir em dois sites = dois devices (§13.6 aceita isso em vez de sincronizar) |
| Embutido em site de terceiro | In-page | A do terceiro | Um device por site, **na casa do terceiro** | Idem | Modelo de confiança recusado como recomendação (§10, §13.10): o anfitrião alcança chave, token e texto claro. Existe porque a Lumen decidiu os dois modos [D — 21229]; a recomendação registrada é iframe |
| Embutido em site de terceiro | **Iframe**, servido da origem do Cochicho | A do Cochicho (particionada por site anfitrião em contexto de terceiro — veredito abaixo) | Um device **por site anfitrião** em contexto de terceiro; um device só em primeira parte | Login próprio dentro do iframe; anfitrião nunca vê senha/token [M] | O anfitrião ganha a janela, não as chaves [D — 21216]. Integração com a página só via `postMessage` (tema, altura, abrir conversa) [M] |

**Veredito medido (lauda#273, 2026-12-26 — adendo que resolve a
ressalva que esta seção carregava):** a bancada do lauda#273
(Chromium 161 real, dirigido por CDP, três origens locais
distintas; instrumento e valores em
`cochicho-cascas/bancada-particionamento/`, `RESULTADO.md`)
provou o desfecho que era hipótese:

- O IndexedDB da origem do Cochicho dentro de um iframe de
  terceiro **é particionado** por (site anfitrião × origem): a
  escrita feita no iframe não aparece na origem em primeira
  parte, nem no mesmo iframe embutido por um segundo
  anfitrião; dentro da própria partição, a leitura é
  consistente (o iframe lê o que gravou). O "um device só" da
  última linha **não se sustenta em contexto de terceiro**: o
  comportamento medido é um device por site anfitrião — o
  "comportamento degradado" que esta spec previa, operando
  como o caso normal, sem vazamento entre sites.
- A concessão da **Storage Access API**, pedida num gesto real
  e concedida, **não troca o balde do IndexedDB**: depois da
  recarga, o iframe continua lendo a partição original (a
  escrita pré-concessão aparece ao lado da pós-concessão) e
  nada do que ele grava aparece em primeira parte. Neste
  navegador, a API concede **cookies**, não o armazenamento da
  origem. A concessão entra na casca como continuidade de
  sessão — nunca como promessa de device.
- `document.hasStorageAccess()` respondeu `true` durante toda
  a bancada, com o IndexedDB particionado: **não é sonda da
  partição** (mede acesso a cookies). A casca não pode escolher
  a promessa de device por essa resposta; a declaração sai do
  contexto (embutido × janela de topo).

A decisão que os dados sustentam, e que a casca iframe
implementa (lauda#273): em qualquer contexto de terceiro, a
promessa é **um device por site anfitrião**, com ou sem
concessão, e a casca **recusa** prometer device único via
concessão. Onde o navegador der mais que o piso medido, o
device funciona do mesmo jeito — a promessa é piso, não teto.
Firefox e Safari seguem **documentados, não medidos** (o
Firefox particiona o armazenamento por origem de topo; o
Safari bloqueia armazenamento de terceiro fora da mesma API):
os dois estatutos ficam separados, aqui e na bancada.

## 10. Modelo de confiança por modo

Declarado por desenho [D — lauda#227, 17334 e 21210]: os modos não
são equivalentes e o produto não finge que são.

| Modo / situação | Quem cifra | Onde mora a chave | Quem mais enxerga texto claro | O custo aceito |
|---|---|---|---|---|
| Direto, origem dela (autônomo, aba, site dela) | O navegador | IndexedDB da origem | Ninguém por desenho; o servidor XMPP só vê cifra | XSS na origem = device comprometido; evicção = device morto (§8.3) |
| Direto, in-page em terceiro | O navegador | IndexedDB **do terceiro** | O JS do anfitrião alcança chave e texto | Aceito por decisão dela pros dois modos existirem [D — 21229]; **não recomendado**, e a casca de terceiro indicada é o iframe |
| Direto, iframe de terceiro | O navegador, na origem do Cochicho | IndexedDB do Cochicho | Ninguém; o anfitrião vê a janela | Partição de armazenamento pode multiplicar devices (§9, ressalva) |
| Sereno (qualquer casca) | O Sereno | O store do Sereno (sereno#3) | O Sereno, por desenho — operado por ela | O modelo original do #227: quem opera o servidor lê tudo, e a operadora é ela. Contatos veem **um device só**; histórico legível de qualquer login |
| Sereno, in-page em terceiro | O Sereno | Idem | O Sereno **e o JS do anfitrião** (texto claro e token pousam na origem dele) [M] | O bouncer protege a chave, não o texto, nessa embalagem — por isso token com escopo por casca e sessão revogável por casca são pedidos do contrato [C] |

A frase que resume pra usuária, e que a casca pode mostrar sem
mentir: **no modo direto, confia-se no navegador e na origem; no
modo Sereno, confia-se no servidor dela; embutido in-page em site
dos outros, confia-se também nos outros.**

## 11. Autenticação e credenciais

Modelo Converse.js [D — 21211], com os dois acréscimos dela:

1. **Anfitrião injeta sessão/credenciais** (o equivalente ao
   prebind): a aba do Lauda injeta a sessão dela; um site anfitrião
   pode injetar a do visitante dele. No modo direto, "injetar" é
   entregar JID + segredo (ou token de sessão já negociado) ao
   núcleo na abertura; no modo Sereno, é entregar o token da API
   com o escopo daquela casca [C].
2. **Login próprio**: sem injeção, a casca apresenta o formulário
   (JID + senha no direto; o fluxo de sessão do [C] no Sereno).
   É o único caminho no iframe de terceiros — anfitrião não injeta
   nada lá dentro [M].
3. **Token OIDC do anfitrião** (acréscimo 1): onde o anfitrião já
   autenticou a usuária por OIDC, o token pode ser a credencial de
   abertura — no modo Sereno, pela validação que o contrato [C]
   definir; no modo direto, só onde o servidor XMPP aceitar o
   mecanismo SASL correspondente (fora da v1 se o servidor dela não
   aceitar — nomeado pra não virar promessa).
4. **Credenciais só em memória** (acréscimo 2): opção de não
   persistir senha/token em armazenamento nenhum — a cada reload,
   login de novo. Vale pra **credencial**; o estado do device
   (identidade e sessões) continua persistido pela §8, senão cada
   reload é um device novo e o modo direto não funciona. Confundir
   os dois é o erro que esta seção existe pra prevenir.
5. **Padrão por casca**: em casca de terceiro (in-page ou iframe),
   o padrão é **não persistir** credencial; nas origens dela, o
   padrão é a sessão injetada ou o login lembrado, conforme a casca
   declarar. Persistência de credencial é decisão visível da casca,
   nunca default silencioso do núcleo.


## 12. Dependências (decisões de outros tickets, não desta spec)

- **sereno#14 — API e modelo de sessão do Sereno** [C]: o adaptador
  da §6 consome esse contrato. Se o contrato mudar de forma, muda o
  adaptador, não o núcleo nem a porta da §4.2.
- **sereno#4 / sereno#5 (mergeados)**: a disciplina de pilha [P] e a
  referência de protocolo [R] são entradas desta spec, não saídas.
- **lauda#231 — reteste vivo do OMEMO 2**: não bloqueia esta spec
  nem a v1 (que é legado). Bloqueia só o dia em que o perfil v2
  (§7.3) sair do spike — a costura de perfil é o que esta spec
  deixa pronto pra ele.
- **Provas vivas que são aceite de implementação, não desta spec**:
  (a) o ciclo OMEMO completo **no navegador** contra servidor real
  (a cripto compila pra WASM [M]; rodar com entropia e armazenamento
  reais é a prova que falta); (b) a partição de armazenamento do
  iframe de terceiros (§9) — **provada no lauda#273**, com o
  veredito registrado na §9 (bancada com Chromium real; Firefox e
  Safari documentados, não medidos); (c) a crate `sasl` em wasm32
  (§5.1).
  As três estão nomeadas aqui pra nascerem como critérios dos
  tickets de implementação, não como descobertas no meio deles.
- **Repo e Dia Zero do Cochicho**: o Cochicho ainda não tem repo
  próprio; esta spec vive no repo do Lauda (onde vive o lauda#229)
  e os tickets de implementação referenciam as seções dela onde
  quer que o código nasça. Criar repo é decisão dela, fora desta
  spec.
- **Infraestrutura**: nenhuma nova. O modo direto contra o servidor
  dela usa o que o tulipa-infra#216 já entregou [M]; o modo Sereno
  usa o deploy do Sereno (lauda#249).

## 13. Decisões recusadas

Registro no formato de sempre: o que foi considerado, o que foi
escolhido no lugar, e o porquê — pra quem retomar isto daqui a seis
meses não precisar re-derivar (nem re-cometer) nada.

1. **Converse.js como o cliente** (em qualquer das três situações).
   Recusado — decisão dela anterior ao Cochicho existir [D —
   lauda#227, 17335, decisão 3]: era a opção barata, joga uma
   segunda stack de UI (JS) no meio de um produto Dioxus e devolvia
   o OMEMO pro navegador sem desenho. O que se aproveita dele é o
   **modelo de autenticação** (§11), que é uma ideia, não código.
2. **Manter o "sem OMEMO local no cliente" do lauda#227 original.**
   Recusado pela revisão parcial dela [D — 21210]: um cliente
   completo que "pode ou não usar o Sereno" sem OMEMO local é um
   cliente que, sem Sereno, não cifra — e OMEMO é inegociável
   (princípio 4). O trecho cai; o resto do #227 fica, incluindo o
   modo Sereno inteiro.
3. **Uma porta única em nível de stanza pros dois adaptadores.**
   Recusada: a API do Sereno não é XMPP [C]. Forçar o adaptador
   Sereno a falar stanza inventa um protocolo falso dentro de casa
   (stanzas que nenhum servidor veria), e o vazamento apareceria na
   §4.2 do mesmo jeito, só que disfarçado. Duas portas em níveis
   honestos (§4) custam uma interface a mais e nenhum fingimento.
4. **`tokio-xmpp`/`xmpp-parsers` no núcleo "porque o spike usou".**
   Recusado [P]: a cadeia arrasta o `chrono` sem manutenção e sem
   feature que o desligue (RUSTSEC-2026-0543), e a peça central
   (transporte TCP) não existe no navegador. O spike usou a API
   simples deles; o que ele provou de verdade — cripto e formas de
   stanza — não depende deles (§7). Permanecer seria herdar a
   exceção de auditoria eterna por uma conveniência que o ambiente
   nem oferece.
5. **BOSH como transporte da v1 (junto ou em vez do WebSocket).**
   Recusado por ora: o servidor dela serve WebSocket desde o
   tulipa-infra#216 [M], e dois transportes são duas superfícies de
   sessão/SM pra provar. A porta da §4.1 admite o adaptador BOSH
   depois, sem tocar no motor, no dia em que um servidor que
   importe só falar BOSH. Reabre por necessidade nomeada, não por
   completismo.
6. **Um device só sincronizado entre origens** (exportar/importar o
   estado do device entre o autônomo, a aba e os embutidos pra
   "parecer um device"). Recusado [D — lauda#227, 17334]: estado
   OMEMO sincronizado entre contextos que rodam ao mesmo tempo
   corrompe sessões (reuso de chave de mensagem, ratchet fora de
   ordem) — não é limitação da implementação, é do protocolo. O
   desenho aceita um device por origem (§9) e usa o fan-out
   multi-device, que é o mecanismo que o OMEMO já tem pra isso.
7. **Persistir credencial por padrão em toda casca.** Recusado
   (§11.5): em origem de terceiro, credencial gravada é credencial
   entregue ao anfitrião junto com todo o resto. O padrão é por
   casca e declarado; "lembrar de mim" silencioso e universal é o
   tipo de default que vira incidente.
8. **Criptografia em repouso do IndexedDB na v1** (cifrar o estado
   do device com chave derivada da senha). Recusada por ora, pelo
   paralelo exato do sereno#3 (§10.4): a chave derivada teria de
   estar em memória, no mesmo contexto JS, enquanto o cliente roda —
   protege contra leitura offline do perfil do navegador, não
   contra o comprometimento do contexto, que é o caminho realista
   numa origem web. O custo (superfície de perda total por senha
   esquecida, recuperação) compra pouco na v1. Proteção da v1:
   isolamento de origem + o mapa da §9. **Reabre** se um desenho de
   backup/export do device existir (§8.3) ou se chaves
   não-extraíveis de WebCrypto/passkey-PRF virarem base comum —
   aí a conta muda.
9. **Receiver buscar o bundle do remetente pra responder.**
   Recusado [S — README-FASE1, correção 2]: morreu em bancada
   contra PEP `access_model=presence` (o receiver não tem acesso ao
   PEP do par e a resposta abortava). A sessão criada pela própria
   PreKeyMessage é o caminho (§5.3). Registrar porque "buscar o
   bundle antes de responder" é a intuição óbvia de quem escreve o
   próximo receiver — e está errada por experiência, não por gosto.
10. **Shadow DOM como fronteira de segurança do embutido.**
    Recusado [M]: shadow DOM organiza estilo e encapsula marcação;
    não isola script, armazenamento nem chave. Quem desenha o
    embutido de terceiros contando com ele constrói a §10 errada.
    A fronteira que existe é a de origem — daí o iframe (§9).
11. **Reescrever a cripto OMEMO do zero pro cliente** (ou esperar o
    OMEMO 2 pra começar). Recusado: a prova cara desta frente —
    interop legado com cliente real, nos dois sentidos — vive na
    dziber-omemo [S, lauda#228]; reescrever joga a prova fora e
    troca protocolo provado por protocolo novo em duas frentes ao
    mesmo tempo. O v2 tem spike próprio, ticket próprio (lauda#231)
    e costura própria (§7.3).

## 14. Rastreabilidade do aceite (lauda#268)

| Item do escopo do ticket | Onde esta spec responde |
|---|---|
| Fronteira núcleo × casca: o que é `cochicho-core` e o que é casca | §3 (com o teste mecânico da fronteira em §3.3) |
| A porta de transporte | §4.1 (contrato e garantias) + §4.2 (a porta de sessão que os dois modos dividem, e por que são duas) |
| Adaptador direto (WebSocket RFC 7395 + SASL, OMEMO local) | §5 (pilha §5.1, descoberta §5.2, device §5.3) |
| Adaptador via Sereno (contrato no sereno#14) | §6 |
| Reuso do spike: o que migra | §7.1 |
| Reuso do spike: o que se reescreve | §7.2 |
| Reuso do spike: o que se descarta / fica no spike | §7.2 (andaime) e §7.3 (OMEMO 2, formato texto) |
| Persistência do device no navegador | §8 (porta §8.1, regras §8.2, plataforma §8.3) |
| Modelo de confiança do modo direto | §10 (+ §8.3) |
| Mapa de estado por casca/origem (iframe de terceiros = device próprio) | §9 (com a ressalva de partição de armazenamento nomeada) |
| Decisões recusadas com porquê | §13 (11 recusas) |
| Autenticação modelo Converse + OIDC + só-em-memória | §11 (decisões de 2026-12-22 no lauda#229) |
| Pronta pra virar implementação sem decisão pendente | §12 lista só dependências de **outros** tickets e as três provas vivas nomeadas como aceite de implementação; nenhuma decisão desta spec fica em aberto |
