# Spec — lauda#271: adaptador Sereno do cochicho-core (cliente da API do bouncer)

## Contexto

As specs vigentes são duas, e este arquivo não redefine nenhuma:

- **Spec de desenho** — `docs/dev/cochicho-core.md` (lauda#268): §4.2
  (a porta de sessão, nível de conversa, dos dois modos), §6 (o
  adaptador via Sereno) e §3.3 (o teste mecânico da fronteira: o
  núcleo compila e a suíte roda sem navegador, sem Dioxus e sem
  rede).
- **Contrato do Sereno** — sereno#14, **mergeado em 2026-12-25**:
  `docs/dev/api.md` + `docs/openapi.yaml` no repo `lumen/sereno`. É
  type-first: os tipos do fio nascem do OpenAPI; a semântica (ciclo
  de vida da sessão, tetos de escopo, erros nomeados, eventos) é a
  do `api.md`. A §9 do `api.md` declara o contrato fechado pro
  lauda#271, sem decisão de contrato em aberto.

Escopo do ticket: o adaptador que implementa a porta de sessão
consumindo a API do Sereno — sessões de cliente com token de escopo
por casca, conversas, envio/recebimento, estado de devices e
fingerprints, eventos SSE com `Last-Event-ID`. O núcleo não sabe
que está falando com um bouncer: mesma UI, mesmo modelo de conversa
(§4.2 da spec de desenho).

**Fronteira desta rodada (dependência nomeada):** a porta de sessão
em código (`sessao.rs`: `PortaSessao`, `ErroSessao`, modelo de
conversa) está na branch do **PR #300** (lauda#272), ainda não
mergeada. Esta rodada **não copia a branch**: entrega o cliente da
API completo contra o contrato + os tipos existentes da main, e a
implementação da trait `PortaSessao` (`SessaoSereno`) pousa sobre
este cliente assim que o #300 mergear — é casca fina sobre o que
aqui se constrói, com o mapeamento de erros da decisão 7 já fixado
nesta spec. O aceite pleno do ticket (ciclo vivo Cochicho → Sereno →
Prosody) depende ainda da **implementação da API no Sereno**, que é
frente própria; o que se prova aqui é o cliente contra o contrato,
com dublê fiel (decisão 6).

## Decisões

### 1. Dois módulos novos no `cochicho-core`, sem crate nova

- `sereno.rs` — os **tipos de fio** da API (serde, espelho do
  OpenAPI), o vocabulário de erros nomeados e as funções puras de
  forma (instante ISO-8601 → Unix).
- `adaptador_sereno.rs` — a **porta HTTP** (decisão 2), o
  **`ClienteSereno`** (decisão 4) e o **parser SSE** (decisão 5).

Sem crate nova: o adaptador é peça do núcleo (spec de desenho,
§3.1: "Cliente da API do Sereno (modo Sereno)" é área do núcleo) e
a fronteira da §3.3 vale em dobro aqui — tipo da API não vaza pra
fora do adaptador (§6 da spec de desenho). A `SessaoSereno` futura
é o único consumidor dos tipos de fio fora destes dois módulos.

### 2. A porta HTTP: o núcleo não abre socket, de novo

No molde da costura de canal do #269 (`canal.rs`), o HTTP entra por
porta e quem implementa é a plataforma (fetch + streams no
navegador; cliente nativo fora do núcleo):

```rust
pub trait PortaHttp {
    type Fluxo: CanalTextos;
    async fn executar(&mut self, pedido: PedidoHttp)
        -> Result<RespostaHttp, ErroHttp>;
    async fn abrir_fluxo(&mut self, pedido: PedidoHttp)
        -> Result<RespostaFluxo, ErroHttp>;
}

pub trait CanalTextos {
    async fn receber(&mut self) -> Option<String>;
    async fn fechar(&mut self);
}
```

- `PedidoHttp { metodo, caminho, cabecalhos, corpo }`: caminho já
  completo (base + recurso), corpo JSON em texto. `RespostaHttp
  { status, corpo }` é a resposta inteira dos endpoints comuns;
  `RespostaFluxo { status, fluxo }` é a do SSE — o status vem antes
  do primeiro pedaço, porque `401` no `/v1/eventos` é envelope JSON,
  não fluxo (o cliente drena o fluxo pra montar o erro, decisão 5).
- `ErroHttp` nomeado por estágio, no molde do `ErroTransporte`:
  `Dns`, `Tls`, `Recusado` (conexão recusada/inacessível),
  `CanalFechado`, `Protocolo`. Quem abre a conexão é quem viu o
  erro: a porta classifica, o cliente não inventa estágio.
- `async fn` em trait e sem `Send`, pelo mesmo motivo das portas
  existentes: implementações só desta casa, futuros dirigidos pelo
  executor da casca, ambiente de thread única do navegador.

### 3. Tipos de fio: type-first, com a evolução aditiva do contrato

- Cada schema do OpenAPI vira um tipo serde com os nomes do JSON
  (snake_case do contrato, sem renomear campo). Campos fora do
  `required` são `Option` com `#[serde(default)]`.
- **Sem `deny_unknown_fields`**: o contrato (api.md §7) promete
  dentro da v1 só mudança aditiva — campo novo opcional é
  compatível por desenho, e um cliente que recusa campo novo quebra
  numa mudança que o contrato declara segura. (Diferença nomeada
  pro GOSPLAN §6: lá o consumidor versiona snapshot de provedor
  externo e desserializa estrito; aqui o contrato é da casa,
  versionado no caminho, e a regra de evolução dele é a §7.)
- **Estrutura é estrita**: campo obrigatório faltando, tipo errado
  ou JSON malformado é `ErroSereno::Protocolo` nomeado — fail-fast
  na forma, tolerante na extensão.
- **Enums de resposta preservam o nome desconhecido**: o contrato
  admite valor novo em enum de resposta que a casca trate como
  desconhecido sem quebrar (api.md §7). Cada enum de fio tem a
  variante `Desconhecido(String)` com o texto cru preservado
  (desserialização via `String`, nos dois sentidos). Vale em dobro
  pro `CodigoErro`: código fora dos 13 é fato nomeado
  (`Desconhecido`), nunca erro genérico nem perda do nome.
- `Evento.dados` entra como `serde_json::Value` no tipo de fio e é
  interpretado pelo cliente no tipo de evento (decisão 5): a forma
  de `dados` varia por `tipo`, e fingir uma forma única seria
  inventar contrato.
- Carimbos (`criada_em`, `expira_em`, `enviada_em`) ficam `String`
  ISO-8601 no fio; a conversão pra segundos Unix — que o modelo de
  conversa usa (`instante_unix`) — é a função pura
  `sereno::instante_unix`, com validação completa de calendário
  (mês/dia/bissexto, sem `chrono`, na disciplina da pilha) e `None`
  nomeado pra texto fora da forma. Sem ela, cada conversor futuro
  reimplementaria data.

### 4. `ClienteSereno`: sessão, token e as 17 operações

- `ConfigSereno { url_base, casca, origem }`, montada pela casca
  (spec de desenho §3.2): a URL base já inclui o prefixo de deploy
  do serviço (o `/sereno` do OpenAPI é configuração); `origem` é a
  origem desta casca, que o cliente apresenta no cabeçalho `Origin`
  — na emissão (parâmetro obrigatório do contrato) e em toda
  chamada autenticada (o vínculo `(casca, origem)` da §2.6 do
  api.md é conferido pelo servidor a cada chamada). No navegador o
  `Origin` é do navegador; a porta o carrega porque a porta não é
  só navegador.
- **Token só em memória**: a emissão guarda `{ token, SessaoCriada }`
  no cliente e mais nada persiste — persistir credencial é decisão
  visível da casca (spec de desenho §11.4/§11.5), nunca default do
  núcleo. `ClienteSereno` e `ConfigSereno` não derivam `Debug`
  (segredo não aparece em log nem em erro, no molde do
  `ConfigConexao` do #269).
- Toda chamada autenticada leva `Authorization: Bearer <token>`.
  Chamada autenticada sem sessão emitida é
  `ErroSereno::SessaoAusente` local, sem tocar na porta — o análogo
  do `ErroSessao::SessaoFechada` da porta de sessão.
- As operações, uma por endpoint do contrato: `emitir_sessao`
  (troca OIDC; devolve e guarda a `SessaoCriada`), `renovar_sessao`,
  `listar_sessoes`, `revogar_sessao(id)`, `revogar_sessoes_da_casca`,
  `revogar_a_propria_sessao`, `dispositivo`, `dispositivos_da_conta`,
  `conversas`, `mensagens(jid, antes_de, limite)`,
  `enviar_mensagem(jid, texto)` (o `202` com a `Mensagem` pendente),
  `marcar_lida(jid, ate_id)`, `confirmar_mensagem(id)`,
  `contato(jid)`, `dispositivos_do_contato(jid)`,
  `marcar_confianca(jid, device_id, estado)`, `salas`.
- **Validação é do servidor**: texto vazio, texto > 64 KiB e
  confiança fora do vocabulário voltam como os erros nomeados do
  contrato (`mensagem-vazia`, `mensagem-muito-grande`,
  `confianca-invalida`) e o cliente os mapeia (decisão 7) — o
  cliente não duplica a regra que o contrato já tem dono. O que o
  cliente valida é forma local: `url_base` vazia ou sem esquema
  `https` é `ErroSereno::Configuracao` (modo Sereno com token não
  anda em claro, espelho da decisão 4 do #269; exceção nomeada:
  `http://` em host local de bancada — `localhost`/`127.0.0.1` —
  porque a prova viva contra o Sereno de desenvolvimento não tem
  TLS, e a exceção é nomeada em vez de silenciosa).
- JID no caminho vai **percent-encoded** (tudo fora de
  `[A-Za-z0-9\-._~@]`; o `@` é `pchar` válido e fica legível). JID
  bare é o que o contrato pede nos caminhos; JID malformado é erro
  de quem chama, não do cliente.

### 5. Eventos SSE: parser puro + cursor

- `AnalisadorSse`: máquina pura texto → eventos crus. Acumula
  pedaços (frame pode vir partido em qualquer ponto), separa frames
  por linha em branco, lê `id:`/`event:`/`data:` (multi-linha junta
  com `\n`), ignora comentários (`:`) e campos desconhecidos — a
  forma da especificação do SSE, sem atalho.
- O cliente abre o fluxo com `abrir_eventos()` e lê com
  `proximo_evento()`. O cursor de reconexão é o `id` **do frame
  SSE** (é ele o `Last-Event-ID` do protocolo), guardado a cada
  evento entregue e reenviado no cabeçalho ao reabrir; o `id` de
  dentro do JSON é o mesmo valor por contrato, mas a fonte do
  cursor é o transporte, não o payload.
- `proximo_evento` devolve o evento **tipado** (`EventoSessao`):
  `MensagemNova(Mensagem)`, `MensagemEstado { id, estado,
  cobertura }`, `PresencaMudanca { jid, presenca }`,
  `DispositivosMudanca { jid }`, `ConfiancaMudanca { jid,
  device_id, confianca }`, `SerenoConexao { conectado, desde }`,
  `SincronizacaoNecessaria`, e `Desconhecido { tipo, dados }` pra
  tipo fora do vocabulário (aditivo, §7 do contrato: ignora quem
  não conhece, sem derrubar o fluxo). Tipo conhecido com `dados`
  fora da forma é `ErroSereno::Protocolo`.
- `sincronizacao.necessaria` é evento como outro qualquer: quem
  reage (refazer `GET` de conversas/mensagens) é a casca/sessão,
  não o cliente — o cliente reporta, não decide.
- Status não-200 na abertura: o cliente drena o fluxo, monta o
  envelope e devolve o `ErroSereno::Api` correspondente. Fluxo que
  fecha no meio é `ErroSereno::Transporte(CanalFechado)`: queda
  reportada uma vez, reconexão é política de quem chama (espelho
  da porta de transporte, §4.1 da spec de desenho).

### 6. O dublê da API na suíte

`ApiSerenoFalsa` em `cochicho-core/tests/comum/`, implementando
`PortaHttp` em memória, no molde do servidor XMPP falso do #269
(reativo, sem pendurar futuro; o mesmo executor mínimo
`executar`). O dublê **é o contrato em miniatura**, não um gravador
de respostas:

- emissão com o teto por casca da §2.4 do api.md (embutido corta
  `confianca`/`sessoes`), origem fora da lista da casca →
  `origem-nao-permitida`, OIDC vazio → `credencial-recusada`, `sub`
  divergente simulado → `conta-divergente`;
- chamadas sem/com token errado → `sessao-invalida`; escopo
  faltante → `token-escopo-insuficiente` com `escopo_faltante`;
  origem divergente da sessão → `origem-divergente`;
- conversa desconhecida → `conversa-inexistente`; device
  desconhecido → `dispositivo-inexistente`; texto vazio/grande →
  `422`; confiança fora do vocabulário → `confianca-invalida`;
  sessão revogada/expirada → `sessao-invalida`;
- envio responde `202` pendente e o desfecho (com cobertura do
  fan-out) chega pelo fluxo de eventos; o fluxo honra
  `Last-Event-ID` e abre com `sincronizacao.necessaria` pra cursor
  fora da retenção;
- o dublê **registra os pedidos** (método, caminho, cabeçalhos,
  corpo) pras asserções de fio: `Authorization`, `Origin`, caminho
  percent-encoded, corpo JSON exato da emissão e do envio.

Divergência dublê × contrato se resolve pelo contrato (api.md +
OpenAPI) e se nomeia no laudo — o dublê é réu, nunca fonte.

### 7. Erros: os 13 nomeados, sem perda do nome

`ErroSereno`:

| Variante | Quando |
|---|---|
| `Api(ErroApi)` | O Sereno respondeu com o envelope do contrato. `ErroApi { status, codigo: CodigoErro, mensagem, escopo_faltante }` — o código atravessa intacto, inclusive `Desconhecido(String)` |
| `Transporte(ErroHttp)` | A porta HTTP falhou, com o estágio dela |
| `Protocolo(String)` | Resposta fora do contrato: JSON malformado, campo obrigatório faltando, status sem envelope, `dados` de evento fora da forma |
| `SessaoAusente` | Operação autenticada sem sessão emitida |
| `Configuracao(String)` | Configuração local inválida (decisão 4) |

Mapeamento **fixado** pra `ErroSessao` (porta de sessão, PR #300),
que a `SessaoSereno` aplicará quando pousar — registrado aqui pra o
nome nunca se perder na tradução:

| Código da API | `ErroSessao` |
|---|---|
| `conversa-inexistente` | `ConversaInexistente(jid)` |
| `dispositivo-inexistente` | `DispositivoInexistente(device_id)` |
| `sessao-invalida` | `SessaoFechada` (e a sessão se marca morta) |
| demais códigos | `Backend("<codigo>")` — o texto **é** o código do contrato |
| `Transporte`/`Protocolo`/`Configuracao` | `Backend("<estagio>")` pelo `Display` |

### 8. Fora desta rodada (nomeado)

- `impl PortaSessao for SessaoSereno` e as conversões fio → modelo
  de conversa: dependem do merge do **PR #300** (decisão de
  fronteira, no Contexto). O cliente desta rodada é a superfície
  inteira que esse impl consome.
- Prova viva contra um Sereno de verdade: depende da implementação
  da API no Sereno (frente própria) — é o aceite pleno do ticket e
  fica nomeado no laudo parcial como pendência, com o caminho
  (Sereno de bancada + este cliente + Prosody + cliente real dela).
- Emissão OIDC de verdade (JWKS, Authelia) é do **servidor**; aqui a
  troca é um POST com o token que a casca obteve (spec de desenho
  §11: a casca obtém, o núcleo consome credencial pronta).

## Plano de fases

- **ph4** — a suíte do adaptador contra stubs: tipos, cliente e
  parser como esqueleto que compila e **falha por construção**
  (vermelho provado), com o dublê da decisão 6 já de pé.
- **ph5** — a implementação das decisões 1–7.
- **ph7** — mutação restrita ao diff (módulos novos), testes
  endurecidos pros sobreviventes.
- **ph8** — `cccp hygiene` (fmt + clippy `-D warnings`) e
  `cargo check --target wasm32-unknown-unknown` da crate (o núcleo
  compila pra web, como nas rodadas anteriores).
