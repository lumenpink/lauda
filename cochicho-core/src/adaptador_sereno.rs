//! O adaptador Sereno do núcleo (spec de desenho, §6; spec de
//! implementação do lauda#271): o cliente da API do bouncer que
//! alimenta o mesmo modelo de conversa do modo direto. Aqui moram
//! a **porta HTTP** (o núcleo não abre socket — quem implementa é
//! a plataforma, no molde da costura de canal do #269), o
//! **`ClienteSereno`** com as operações do contrato (sereno#14) e o
//! **parser SSE** dos eventos.
//!
//! Fronteira (spec de desenho, §3.3): tipo da API não vaza pra fora
//! deste módulo e do [`crate::sereno`]; a implementação da porta de
//! sessão (`SessaoSereno` sobre este cliente) pousa quando o PR
//! #300 mergear, com o mapeamento de erros da decisão 7 da spec de
//! implementação.

use std::collections::VecDeque;
use std::fmt;

use jid::BareJid;

use crate::sereno::{
    Casca, CodigoErro, Confianca, Contato, Conversa, Dispositivo, DispositivoContato,
    DispositivoProprio, Escopo, Mensagem, PaginaMensagens, Sala, SessaoCriada, SessaoRenovada,
    SessaoResumo,
};

/// Método HTTP dos pedidos da porta (só os que a API usa).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetodoHttp {
    /// `GET`
    Get,
    /// `POST`
    Post,
    /// `DELETE`
    Delete,
}

/// Um pedido HTTP montado pelo cliente: caminho completo (base +
/// recurso), cabeçalhos em ordem e corpo JSON em texto, quando há.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PedidoHttp {
    /// O método.
    pub metodo: MetodoHttp,
    /// A URL completa do recurso.
    pub caminho: String,
    /// Cabeçalhos `(nome, valor)`, na ordem de envio.
    pub cabecalhos: Vec<(String, String)>,
    /// O corpo JSON, quando o pedido tem corpo.
    pub corpo: Option<String>,
}

/// Uma resposta HTTP comum, inteira em memória.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RespostaHttp {
    /// O status HTTP.
    pub status: u16,
    /// O corpo em texto (JSON, nos endpoints da API).
    pub corpo: String,
}

/// A abertura de um fluxo (o SSE do `/v1/eventos`): o status vem
/// antes do primeiro pedaço, porque status de erro é envelope JSON,
/// não fluxo — o cliente drena o fluxo pra montar o erro.
#[derive(Debug)]
pub struct RespostaFluxo<F: CanalTextos> {
    /// O status HTTP da abertura.
    pub status: u16,
    /// O fluxo de pedaços de texto.
    pub fluxo: F,
}

/// Erro da porta HTTP, nomeado por estágio (no molde do
/// `ErroTransporte`): quem abre a conexão é quem viu o erro — a
/// porta classifica, o cliente não inventa estágio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ErroHttp {
    /// Resolução de nome da base falhou.
    Dns(String),
    /// A negociação TLS falhou.
    Tls(String),
    /// Conexão recusada ou host inacessível.
    Recusado(String),
    /// O canal/fluxo fechou.
    CanalFechado,
    /// A plataforma devolveu algo fora do esperado da porta.
    Protocolo(String),
}

impl fmt::Display for ErroHttp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ErroHttp::Dns(d) => write!(f, "dns: {d}"),
            ErroHttp::Tls(d) => write!(f, "tls: {d}"),
            ErroHttp::Recusado(d) => write!(f, "recusado: {d}"),
            ErroHttp::CanalFechado => write!(f, "canal-fechado"),
            ErroHttp::Protocolo(d) => write!(f, "protocolo: {d}"),
        }
    }
}

impl std::error::Error for ErroHttp {}

/// Um canal de pedaços de texto: a forma de um corpo em fluxo (o
/// `ReadableStream` do fetch, no navegador). Pedaço não é frame: o
/// corte pode cair em qualquer ponto, e quem monta frames é o
/// parser SSE do núcleo.
#[allow(async_fn_in_trait)]
pub trait CanalTextos {
    /// O próximo pedaço, ou `None` se o fluxo fechou.
    async fn receber(&mut self) -> Option<String>;

    /// Fecha o canal.
    async fn fechar(&mut self);
}

/// A porta HTTP do núcleo (spec de implementação do lauda#271,
/// decisão 2). `async fn` em trait e sem `Send` pelo mesmo motivo
/// das outras portas: implementações só desta casa, futuros
/// dirigidos pelo executor da casca, thread única do navegador.
#[allow(async_fn_in_trait)]
pub trait PortaHttp {
    /// O fluxo que `abrir_fluxo` produz.
    type Fluxo: CanalTextos;

    /// Executa um pedido comum e devolve a resposta inteira.
    async fn executar(&mut self, pedido: PedidoHttp) -> Result<RespostaHttp, ErroHttp>;

    /// Abre um pedido em fluxo (o SSE): devolve o status e o canal
    /// de pedaços, sem esperar o corpo.
    async fn abrir_fluxo(&mut self, pedido: PedidoHttp) -> Result<RespostaFluxo<Self::Fluxo>, ErroHttp>;
}

/// O erro da API já interpretado: o envelope do contrato
/// atravessou intacto — código nomeado (inclusive desconhecido,
/// preservado), status e o escopo faltante, quando nomeado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErroApi {
    /// O status HTTP da resposta.
    pub status: u16,
    /// O código nomeado do contrato.
    pub codigo: CodigoErro,
    /// A mensagem do envelope (texto pra log; quem decide é o
    /// código).
    pub mensagem: String,
    /// O escopo faltante, só em `token-escopo-insuficiente`.
    pub escopo_faltante: Option<Escopo>,
}

/// Erro do adaptador Sereno, nomeado por estágio (spec de
/// implementação, decisão 7). O detalhe nunca carrega o token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ErroSereno {
    /// O Sereno respondeu com o envelope do contrato.
    Api(ErroApi),
    /// A porta HTTP falhou, com o estágio dela.
    Transporte(ErroHttp),
    /// Resposta fora do contrato: JSON malformado, campo
    /// obrigatório faltando, status sem envelope, `dados` de
    /// evento fora da forma.
    Protocolo(String),
    /// Operação autenticada sem sessão emitida (o análogo do
    /// `ErroSessao::SessaoFechada` da porta de sessão).
    SessaoAusente,
    /// Configuração local inválida, antes de qualquer pedido.
    Configuracao(String),
}

impl fmt::Display for ErroSereno {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ErroSereno::Api(e) => {
                write!(f, "api: {} (http {})", e.codigo.texto(), e.status)
            }
            ErroSereno::Transporte(e) => write!(f, "transporte: {e}"),
            ErroSereno::Protocolo(d) => write!(f, "protocolo: {d}"),
            ErroSereno::SessaoAusente => write!(f, "sessao-ausente"),
            ErroSereno::Configuracao(d) => write!(f, "configuracao: {d}"),
        }
    }
}

impl std::error::Error for ErroSereno {}

/// Um evento cru do fluxo SSE, como o parser o entrega: os campos
/// do frame, sem interpretação do payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventoCruSse {
    /// O `id:` do frame (o cursor de reconexão).
    pub id: Option<String>,
    /// O `event:` do frame (o tipo, duplicado no payload por
    /// contrato).
    pub evento: Option<String>,
    /// O `data:` do frame, com as linhas juntas por `\n`.
    pub dados: String,
}

/// O parser SSE (spec de implementação, decisão 5): máquina pura
/// texto → frames. Acumula pedaços (o corte pode cair em qualquer
/// ponto), separa frames por linha em branco, ignora comentários e
/// campos desconhecidos — a forma da especificação do SSE.
// ph4: os campos só passam a ser lidos na implementação (ph5).
#[allow(dead_code)]
#[derive(Debug, Default)]
pub struct AnalisadorSse {
    /// Texto recebido ainda sem frame completo.
    buffer: String,
    /// O `id:` em montagem no frame corrente.
    id: Option<String>,
    /// O `event:` em montagem no frame corrente.
    evento: Option<String>,
    /// As linhas `data:` do frame corrente.
    dados: Vec<String>,
}

impl AnalisadorSse {
    /// Um parser novo, sem nada acumulado.
    pub fn new() -> Self {
        AnalisadorSse::default()
    }

    /// Alimenta um pedaço e devolve os frames que ele completou.
    /// Frame sem `data:` não é despachado (a regra do SSE); frame
    /// incompleto no fim do fluxo é descartado, não meio-entregue.
    pub fn empurrar(&mut self, _pedaco: &str) -> Vec<EventoCruSse> {
        unimplemented!("ph4: stub do adaptador Sereno (lauda#271)")
    }
}

/// Um evento da sessão já tipado pelo cliente (spec de
/// implementação, decisão 5): a forma de `dados` interpretada pelo
/// `tipo`. Tipo fora do vocabulário pousa em `Desconhecido` sem
/// derrubar o fluxo (o contrato evolui aditivo — api.md §7).
#[derive(Debug, Clone, PartialEq)]
pub enum EventoSessao {
    /// `mensagem.nova`: chegou mensagem (decifrada ou ilegível).
    MensagemNova(Mensagem),
    /// `mensagem.estado`: a saída mudou de estado, ou a cobertura
    /// do fan-out fechou.
    MensagemEstado {
        /// O `id` da mensagem.
        id: String,
        /// O estado novo, quando o evento o traz.
        estado: Option<crate::sereno::EstadoMensagem>,
        /// A cobertura do fan-out, quando o evento a traz.
        cobertura: Option<crate::sereno::Cobertura>,
        /// O estágio da falha, quando o evento o nomeia (api.md
        /// §4.5: `falha` com estágio).
        estagio: Option<String>,
    },
    /// `presenca.mudanca`: a presença de um contato mudou.
    PresencaMudanca {
        /// O contato.
        jid: String,
        /// A presença nova.
        presenca: crate::sereno::Presenca,
    },
    /// `dispositivos.mudanca`: a devicelist da conta ou de um
    /// contato mudou.
    DispositivosMudanca {
        /// O JID afetado.
        jid: String,
    },
    /// `confianca.mudanca`: a confiança de um device mudou (em
    /// qualquer sessão).
    ConfiancaMudanca {
        /// O contato dono do device.
        jid: String,
        /// O device.
        device_id: u32,
        /// A confiança nova.
        confianca: Confianca,
    },
    /// `sereno.conexao`: o device conectou/desconectou do Prosody.
    SerenoConexao {
        /// Se conectou (`true`) ou desconectou (`false`).
        conectado: bool,
        /// Desde quando, ISO-8601 UTC, quando o evento o traz.
        desde: Option<String>,
    },
    /// `sincronizacao.necessaria`: o cursor caiu fora da retenção
    /// — quem reage (refazer os `GET`) é a casca, não o cliente.
    SincronizacaoNecessaria,
    /// Tipo fora do vocabulário deste cliente: preservado, com a
    /// carga crua, e o fluxo segue.
    Desconhecido {
        /// O tipo como veio do fio.
        tipo: String,
        /// A carga crua.
        dados: serde_json::Value,
    },
}

/// Configuração do cliente, montada pela casca (spec de desenho,
/// §3.2): o núcleo recebe os valores prontos.
///
/// Não deriva `Debug` de propósito: a `origem` e a `casca` são
/// metade da autenticação (o vínculo da §2.6 do contrato), e o
/// cliente inteiro evita `Debug` pelo mesmo motivo do
/// `ConfigConexao` — segredo e credencial não aparecem em log.
pub struct ConfigSereno {
    /// A URL base do serviço, com o prefixo de deploy (o `/sereno`
    /// do OpenAPI é configuração de implantação).
    pub url_base: String,
    /// A casca que este cliente é.
    pub casca: Casca,
    /// A origem desta casca, apresentada no `Origin` de todo
    /// pedido (a emissão a exige; as chamadas autenticadas são
    /// conferidas contra ela pelo vínculo).
    pub origem: String,
}

/// A sessão ativa guardada no cliente: o token e o registro da
/// emissão. **Só em memória** — persistir credencial é decisão
/// visível da casca (spec de desenho, §11.4), nunca default do
/// núcleo.
#[allow(dead_code)]
struct SessaoAtiva {
    token: String,
    criada: SessaoCriada,
}

/// O fluxo de eventos aberto: o canal, o parser e os frames já
/// parseados ainda não entregues.
#[allow(dead_code)]
struct FluxoEventos<F: CanalTextos> {
    canal: F,
    analisador: AnalisadorSse,
    fila: VecDeque<EventoCruSse>,
}

/// O cliente da API do Sereno sobre a porta HTTP. Não deriva
/// `Debug`: guarda o token da sessão.
#[allow(dead_code)]
pub struct ClienteSereno<P: PortaHttp> {
    porta: P,
    config: ConfigSereno,
    sessao: Option<SessaoAtiva>,
    eventos: Option<FluxoEventos<P::Fluxo>>,
    ultimo_evento_id: Option<String>,
}

impl<P: PortaHttp> ClienteSereno<P> {
    /// Cria o cliente sobre a porta e a configuração dadas.
    /// Valida a forma local (decisão 4 da spec de implementação):
    /// `url_base` vazia, sem esquema ou em claro fora de host local
    /// de bancada é `Configuracao`, antes de qualquer pedido.
    pub fn new(_porta: P, _config: ConfigSereno) -> Result<Self, ErroSereno> {
        unimplemented!("ph4: stub do adaptador Sereno (lauda#271)")
    }

    /// A sessão ativa, se há uma emitida e vigente neste cliente.
    pub fn sessao(&self) -> Option<&SessaoCriada> {
        unimplemented!("ph4: stub do adaptador Sereno (lauda#271)")
    }

    /// Emite a sessão pela troca OIDC (api.md §3): devolve o
    /// registro com o token — a única vez em que ele aparece — e o
    /// guarda em memória pras chamadas seguintes.
    pub async fn emitir_sessao(
        &mut self,
        _token_oidc: &str,
        _escopos: &[Escopo],
    ) -> Result<SessaoCriada, ErroSereno> {
        unimplemented!("ph4: stub do adaptador Sereno (lauda#271)")
    }

    /// Renova a sessão do token apresentado (api.md §2.5): estende
    /// a expiração sem mudar escopo, casca nem origem.
    pub async fn renovar_sessao(&mut self) -> Result<SessaoRenovada, ErroSereno> {
        unimplemented!("ph4: stub do adaptador Sereno (lauda#271)")
    }

    /// Lista os registros de sessão da conta (escopo `sessoes`).
    pub async fn listar_sessoes(&mut self) -> Result<Vec<SessaoResumo>, ErroSereno> {
        unimplemented!("ph4: stub do adaptador Sereno (lauda#271)")
    }

    /// Revoga uma sessão pelo id (escopo `sessoes`).
    pub async fn revogar_sessao(&mut self, _sessao_id: &str) -> Result<(), ErroSereno> {
        unimplemented!("ph4: stub do adaptador Sereno (lauda#271)")
    }

    /// Revoga todas as sessões de uma casca de uma vez (escopo
    /// `sessoes`) — a resposta a "o token daquela casca vazou".
    pub async fn revogar_sessoes_da_casca(&mut self, _casca: Casca) -> Result<(), ErroSereno> {
        unimplemented!("ph4: stub do adaptador Sereno (lauda#271)")
    }

    /// Revoga a própria sessão (qualquer sessão pode, sem escopo
    /// extra) e a esquece localmente.
    pub async fn revogar_a_propria_sessao(&mut self) -> Result<(), ErroSereno> {
        unimplemented!("ph4: stub do adaptador Sereno (lauda#271)")
    }

    /// O estado do device do Sereno (escopo `leitura`).
    pub async fn dispositivo(&mut self) -> Result<Dispositivo, ErroSereno> {
        unimplemented!("ph4: stub do adaptador Sereno (lauda#271)")
    }

    /// Os devices da conta, o do Sereno marcado (escopo `leitura`).
    pub async fn dispositivos_da_conta(&mut self) -> Result<Vec<DispositivoProprio>, ErroSereno> {
        unimplemented!("ph4: stub do adaptador Sereno (lauda#271)")
    }

    /// As conversas 1:1 com última mensagem, não lidas e presença
    /// (escopo `leitura`).
    pub async fn conversas(&mut self) -> Result<Vec<Conversa>, ErroSereno> {
        unimplemented!("ph4: stub do adaptador Sereno (lauda#271)")
    }

    /// Uma página de mensagens da conversa, da mais recente pra
    /// trás (escopo `leitura`): `antes_de` é o cursor (`id` de uma
    /// mensagem) e `limite` o tamanho da página (contrato: padrão
    /// 50, teto 100 — quem valida é o servidor).
    pub async fn mensagens(
        &mut self,
        _conversa: &BareJid,
        _antes_de: Option<&str>,
        _limite: Option<u16>,
    ) -> Result<PaginaMensagens, ErroSereno> {
        unimplemented!("ph4: stub do adaptador Sereno (lauda#271)")
    }

    /// Envia texto pra conversa (escopo `envio`): o Sereno cifra
    /// com fan-out e a resposta é a mensagem `pendente` do `202`;
    /// o desfecho chega pelo evento `mensagem.estado`.
    pub async fn enviar_mensagem(
        &mut self,
        _conversa: &BareJid,
        _texto: &str,
    ) -> Result<Mensagem, ErroSereno> {
        unimplemented!("ph4: stub do adaptador Sereno (lauda#271)")
    }

    /// Marca a conversa lida até a mensagem indicada (escopo
    /// `leitura`; a leitura é da conta, não da sessão).
    pub async fn marcar_lida(&mut self, _conversa: &BareJid, _ate_id: &str) -> Result<(), ErroSereno> {
        unimplemented!("ph4: stub do adaptador Sereno (lauda#271)")
    }

    /// Confirma que a casca processou/exibiu a mensagem — o ack
    /// que move `entregue → confirmada` na entrada (escopo
    /// `leitura`).
    pub async fn confirmar_mensagem(&mut self, _mensagem_id: &str) -> Result<(), ErroSereno> {
        unimplemented!("ph4: stub do adaptador Sereno (lauda#271)")
    }

    /// O contato e a presença básica dele (escopo `leitura`).
    pub async fn contato(&mut self, _jid: &BareJid) -> Result<Contato, ErroSereno> {
        unimplemented!("ph4: stub do adaptador Sereno (lauda#271)")
    }

    /// Os devices conhecidos do contato, com fingerprint e
    /// confiança (escopo `leitura`).
    pub async fn dispositivos_do_contato(
        &mut self,
        _jid: &BareJid,
    ) -> Result<Vec<DispositivoContato>, ErroSereno> {
        unimplemented!("ph4: stub do adaptador Sereno (lauda#271)")
    }

    /// Marca a confiança de um device do contato (escopo
    /// `confianca`): revogar exclui o device do fan-out.
    pub async fn marcar_confianca(
        &mut self,
        _jid: &BareJid,
        _device_id: u32,
        _estado: Confianca,
    ) -> Result<DispositivoContato, ErroSereno> {
        unimplemented!("ph4: stub do adaptador Sereno (lauda#271)")
    }

    /// Os bookmarks de salas da conta (escopo `leitura`; leitura
    /// na v1).
    pub async fn salas(&mut self) -> Result<Vec<Sala>, ErroSereno> {
        unimplemented!("ph4: stub do adaptador Sereno (lauda#271)")
    }

    /// Abre o fluxo de eventos da sessão (escopo `leitura`),
    /// retomando do último cursor conhecido (`Last-Event-ID`),
    /// quando há um.
    pub async fn abrir_eventos(&mut self) -> Result<(), ErroSereno> {
        unimplemented!("ph4: stub do adaptador Sereno (lauda#271)")
    }

    /// O próximo evento do fluxo, já tipado. Fluxo fechado é
    /// `Transporte(CanalFechado)` — reportado uma vez; reconectar
    /// (com o cursor guardado) é política de quem chama.
    pub async fn proximo_evento(&mut self) -> Result<EventoSessao, ErroSereno> {
        unimplemented!("ph4: stub do adaptador Sereno (lauda#271)")
    }

    /// Fecha o fluxo de eventos, se aberto. O cursor fica guardado
    /// pra próxima abertura.
    pub async fn fechar_eventos(&mut self) {
        unimplemented!("ph4: stub do adaptador Sereno (lauda#271)")
    }
}
