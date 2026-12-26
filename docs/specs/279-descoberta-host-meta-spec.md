# Spec — lauda#279: descoberta de endpoint via host-meta (XEP-0156) nas cascas

## Contexto

As specs vigentes são duas, e este arquivo não redefine nenhuma:

- **Spec de desenho** — `docs/dev/cochicho-core.md` (lauda#268):
  §5.2 (descoberta e conexão): host-meta (XEP-0156) sobre o domínio
  do JID é o **caminho padrão** (item 1), endpoint explícito na
  configuração da casca **vence** a descoberta (item 3, §5.2.3), e
  BOSH fica fora da v1 (item 4). A descoberta é passo **da casca**,
  antes de conectar: o núcleo recebe o endpoint pronto
  (`porta.rs`: `ConfigConexao.endpoint` é "a URL `wss://` já
  resolvida — a descoberta por host-meta (XEP-0156) é passo da
  casca", spec de implementação do lauda#269, decisão 4).
- **Prova viva do lauda#269** (tulipa-infra#314, 2026-12-22): o
  endpoint real do Prosody dela é o anunciado no host-meta —
  `wss://xmpp.lumen.pink:5281/xmpp-websocket`; o caminho presumido
  no domínio principal é 404. Os dois documentos dela foram lidos
  ao vivo nesta rodada e são a referência de formato da suíte
  (decisão 7): o XRD e o JRD servem os mesmos dois links, com o
  `xbosh` **antes** do `websocket` — a preferência não é posicional.

Escopo do ticket: a busca host-meta em si — buscar
`/.well-known/host-meta` (XRD) e a variante JSON
(`/.well-known/host-meta.json`, JRD) do domínio do JID, extrair o
link `urn:xmpp:alt-connections:websocket` (com o
`urn:xmpp:alt-connections:xbosh` nomeado como secundário), com
falha nomeada por estágio — e o resultado alimentando a precedência
da spec: explícito > descoberto > `SemEndpoint`.

**Fronteira desta rodada (dependência nomeada):** o ponto de
integração — `resolver_endpoint(explicito, descoberto)` e
`BackendCochicho::Direto { endpoint }` — está na branch do
**PR #300** (lauda#272), ainda não mergeada. Esta rodada **não
copia a branch**: entrega a descoberta completa contra a spec, na
forma exata que o `resolver_endpoint` consome (a URL descoberta),
e a fiação casca → descoberta → `resolver_endpoint` pousa sobre o
#300 quando ele mergear (decisão 7). A precedência em si já é do
#300 e já tem suíte lá; o que se prova aqui é a descoberta.

## Decisões

### 1. Um módulo novo no `cochicho-core`, sem crate nova: `descoberta.rs`

A descoberta é passo da casca, mas a peça é do núcleo pelo mesmo
desenho das outras fronteiras desta casa: o **parsing e a seleção
são puros** e a **busca entra por porta** (decisão 2) — quem faz
I/O é a plataforma, implementando a porta; o núcleo continua sem
rede, sem DOM e sem runtime (spec de desenho, §3.3). É o molde da
costura de canal do #269 (`canal.rs`) e da porta HTTP do #271
(`adaptador_sereno.rs`): a lógica mora no núcleo, testável sem
navegador; a plataforma só sabe buscar texto numa URL.

Alternativa recusada: nascer direto na `cochicho-ui`. A crate é a
superfície das cascas, mas está na branch do #300 (fronteira
acima); e a descoberta serve a qualquer casca — inclusive a
autônoma e a embutida do #273, que ainda não existem — pelo mesmo
motivo que o transporte e o adaptador Sereno moram no núcleo.

### 2. A porta de busca: GET de texto, classificado por quem buscou

```rust
#[allow(async_fn_in_trait)]
pub trait PortaBusca {
    /// Busca o documento no URL dado e devolve status e corpo.
    /// Erro de transporte já nasce classificado por quem buscou.
    async fn buscar(&mut self, url: &str) -> Result<RespostaBusca, ErroBusca>;
}

pub struct RespostaBusca {
    pub status: u16,
    pub corpo: String,
}

pub enum ErroBusca {
    Dns(String),
    Tls(String),
    Recusada(String),
    Protocolo(String),
}
```

- Só GET, só texto: host-meta é um documento por URL, sem
  cabeçalhos de pedido nem corpo. A porta não conhece XMPP nem
  host-meta — é a forma mínima da busca, como o `CanalMensagens`
  é a forma mínima do WebSocket.
- `ErroBusca` nomeado por estágio, no molde do `ErroTransporte`:
  quem abre a conexão é quem viu o erro; a descoberta traduz o
  erro da porta pro estágio `Busca` (decisão 4) sem inventar
  detalhe.
- `async fn` em trait e sem `Send`, pelo mesmo motivo das portas
  existentes: implementações só desta casa, futuros dirigidos
  pelo executor da casca, ambiente de thread única do navegador.

### 3. Ordem das variantes e o que conta como ausência

1. `https://{dominio}/.well-known/host-meta` (XRD) primeiro: é o
   recurso canônico da RFC 6415, o que a XEP-0156 referencia e o
   que o Prosody dela serve.
2. `https://{dominio}/.well-known/host-meta.json` (JRD) só se o
   XRD estiver **ausente**: status fora de 2xx (404 inclusive)
   conta como ausência da variante e a busca segue.
3. As duas variantes ausentes → estágio `SemDocumento`.
4. Documento presente (2xx) mas **malformado não cai pra outra
   variante**: é `DocumentoInvalido` direto (decisão 4).
   Documento servido errado é fato do servidor, não ausência —
   fail-fast, sem fallback que esconda o defeito.
5. Erro de transporte da porta (DNS/TLS/recusa) aborta na hora
   no estágio `Busca`: não é ausência de variante, é a rede.
6. O esquema é sempre `https`, sem variante `http`: host-meta é
   a declaração pública do domínio, buscada com a mesma
   confiança que se pede do endpoint que ela anuncia.

### 4. Erros nomeados por estágio: `ErroDescoberta`

```rust
pub enum ErroDescoberta {
    /// A busca falhou no transporte (a porta classificou).
    Busca(ErroBusca),
    /// Nenhuma variante respondeu com documento.
    SemDocumento { dominio: String },
    /// Um documento respondeu mas não parseia.
    DocumentoInvalido { formato: FormatoDocumento, detalhe: String },
    /// Documento válido sem link WebSocket; o xbosh, se havia,
    /// vai nomeado — a casca decide o que dizer com ele na mão.
    SemLinkCompativel { bosh: Option<String> },
}

pub enum FormatoDocumento { Xrd, Jrd }
```

Display no molde da casa (`estagio: detalhe`, kebab): `busca:`,
`sem-documento:`, `documento-invalido:`, `sem-link-compativel:`.
"Não descobriu" sem estágio é o mesmo defeito que o lauda#231
cobrou da decifragem e o #269 cobrou do transporte: cada estágio
diz onde a descoberta morreu e o que a casca pode fazer com isso.

### 5. Parsing e seleção: puros, por `rel`, nunca por posição

- **XRD**: `minidom` (já é dependência do núcleo). Raiz `XRD` no
  namespace `http://docs.oasis-open.org/ns/xri/xrd-1.0`; filhos
  `Link` com atributos `rel` e `href`. XML que não parseia, ou
  raiz fora dessa forma, é `DocumentoInvalido { Xrd }`. Elementos
  e links de outros relacionamentos são ignorados.
- **JRD**: `serde_json` (dependência nova do `cochicho-core`,
  decisão 8). Objeto com `links`: array de objetos com `rel` e
  `href` em texto. JSON que não parseia, topo que não é objeto,
  ou `links` presente fora dessa forma é
  `DocumentoInvalido { Jrd }`; `links` ausente é documento válido
  sem links (cai em `SemLinkCompativel`).
- **Seleção**: o primeiro `href` não vazio com
  `rel = urn:xmpp:alt-connections:websocket` é o endpoint; o
  primeiro com `rel = urn:xmpp:alt-connections:xbosh` é guardado
  como secundário nomeado. Link sem `href` ou com `href` vazio é
  ignorado (não é declaração). A ordem no documento não decide
  nada: no documento real dela o `xbosh` vem **antes** — a suíte
  fixa esse formato (decisão 7).
- O `href` do link WebSocket é devolvido como o servidor o
  declarou: validar esquema é da `ConfigConexao` na conexão
  (spec de desenho, §5.1: `wss://` obrigatório é regra do
  transporte), não da descoberta.

### 6. A função e o resultado

```rust
pub struct EndpointDescoberto {
    /// O endpoint WebSocket (`urn:xmpp:alt-connections:websocket`).
    pub websocket: String,
    /// O endpoint BOSH anunciado, se havia — nomeado, fora da v1
    /// como transporte (spec de desenho, §5.2.4), presente aqui
    /// pra casca não precisar re-parsear o documento.
    pub bosh: Option<String>,
}

pub async fn descobrir_endpoint(
    busca: &mut impl PortaBusca,
    conta: &BareJid,
) -> Result<EndpointDescoberto, ErroDescoberta>
```

- A entrada é o JID bare da conta: o domínio sai dele
  (`conta.domain()`), que é a forma que a casca tem na mão ao
  montar a `ConfigConexao`.
- Com endpoint explícito configurado, **a descoberta nem roda**:
  é a casca que só chama esta função sem explícito — o aceite do
  ticket ("com endpoint explícito configurado, a descoberta nem
  roda") é esse padrão de chamada, e a precedência formal segue
  no `resolver_endpoint` do #300 (fronteira nomeada acima). A
  suíte prova o padrão compondo as duas peças na forma delas:
  explícito presente → zero buscas no dublê.
- O aceite contra o domínio real ("de `lab@lumen.pink` descobrir
  `wss://xmpp.lumen.pink:5281/xmpp-websocket` sem URL digitada")
  se prova nesta rodada contra o dublê com a **fixture do formato
  real** (decisão 7); a prova ao vivo com a casca
  montada pousa com a fiação do #300, nomeada na decisão 7.

### 7. Suíte: dublê de busca + fixtures do formato real

- Dublê `PortaBusca` em memória: tabela URL → resposta/erro,
  **registrando os URLs pedidos** (prova a ordem das variantes,
  que a segunda não é buscada quando a primeira serve, e que
  explícito = zero buscas).
- Fixtures espelhando os documentos reais dela lidos ao vivo,
  **anonimizadas**: domínio `exemplo.org`, host
  `xmpp.exemplo.org`, mesmos elementos, mesma ordem (xbosh
  antes), mesmas portas e caminhos de forma — o formato é o
  dela; a conta, não.
- Roteiros: XRD válido completo; JRD válido (XRD ausente);
  documento só com xbosh (`SemLinkCompativel` com o bosh
  nomeado); documento sem link nenhum; XRD malformado
  (`DocumentoInvalido`, sem cair pro JRD); JRD malformado;
  ausência nas duas variantes (`SemDocumento`); erro de
  transporte (`Busca`); link WebSocket sem `href` ignorado com
  o segundo válido valendo; múltiplos links WebSocket (o
  primeiro vale).
- Async na suíte dirigido pelo mesmo executor mínimo dos testes
  do transporte (sem runtime novo no núcleo).

### 8. Dependências e o que esta rodada muda

- `serde_json = "1.0"` entra nas dependências do `cochicho-core`
  (o parsing JRD). `serde` com derive **não** entra: o JRD se lê
  como `serde_json::Value`, sem tipo espelho — o documento é
  declaração de terceiro, lida com tolerância de forma, não
  contrato type-first (o type-first é pros contratos da casa,
  como o do Sereno no #271).
- Nenhum outro crate muda: a fiação na `cochicho-ui` (chamar a
  descoberta e entregar o resultado ao `resolver_endpoint`) é
  passo nomeado pós-merge do #300, não desta branch.
