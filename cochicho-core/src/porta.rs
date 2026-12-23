//! A porta de transporte do núcleo (spec de desenho, §4.1): o contrato
//! em nível de stanza que só o modo direto usa. O motor XMPP fala com
//! o transporte por esta trait; o transporte é cano burro que entrega
//! stanzas e nonzas de SM tipadas, e reporta a queda uma vez.

use std::fmt;

use jid::{BareJid, FullJid};
use minidom::Element;

/// Configuração de uma conexão, montada pela casca (spec de desenho,
/// §3.2 e §11): o núcleo recebe os valores prontos e não sabe de onde
/// vieram. O `endpoint` é a URL `wss://` já resolvida — a descoberta
/// por host-meta (XEP-0156) é passo da casca (spec de implementação
/// do lauda#269, decisão 4).
///
/// Não deriva `Debug` de propósito: carrega a senha, e segredo não
/// aparece em log nem em erro (spec de implementação, decisão 6).
pub struct ConfigConexao {
    /// JID bare da conta (quem autentica).
    pub jid: BareJid,
    /// Senha da conta, entregue pela casca. Nunca logar.
    pub senha: String,
    /// URL WebSocket do servidor, esquema `wss://` obrigatório.
    pub endpoint: String,
    /// Recurso pedido no bind; `None` deixa o servidor alocar.
    pub recurso: Option<String>,
    /// Token de retomada SM (XEP-0198) que o motor guardou de uma
    /// sessão anterior; `None` é conexão nova, sem retomada.
    pub retomada: Option<RetomadaSm>,
}

/// O token de retomada que o motor entrega ao `conectar`: os
/// contadores e a fila de não-confirmadas são do motor (spec de
/// desenho, §4.1); o transporte só executa o handshake `<resume/>`,
/// que ocupa o slot do bind na negociação de stream (spec de
/// implementação do lauda#269, decisão 3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetomadaSm {
    /// O `id` da sessão SM, devolvido pelo `<enabled/>` original.
    pub previd: String,
    /// Quantas stanzas nossas o servidor confirmou ter recebido.
    pub h: u32,
    /// O JID completo da sessão anterior (a retomada não faz bind).
    pub jid_completo: FullJid,
}

/// Erro de transporte, nomeado por estágio (spec de desenho, §4.1):
/// "não conectou" sem estágio é o mesmo defeito que o lauda#231
/// cobrou da decifragem. O detalhe em texto nunca carrega segredo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ErroTransporte {
    /// Resolução de nome do endpoint falhou.
    Dns(String),
    /// O WebSocket foi recusado (HTTP de upgrade, subprotocolo…).
    WebSocketRecusado(String),
    /// A negociação TLS do `wss` falhou.
    Tls(String),
    /// SASL recusado: mecanismo ausente, `<failure/>` do servidor ou
    /// assinatura do servidor inválida no `<success/>`.
    SaslRecusado(String),
    /// Bind (ou o IQ de sessão obrigatório) recusado pelo servidor.
    BindRecusado(String),
    /// O servidor encerrou o stream (`<close/>` ou erro de stream).
    StreamEncerrado(String),
    /// O canal de mensagens fechou sem `<close/>` (queda).
    CanalFechado,
    /// O fio trouxe algo fora do protocolo esperado.
    Protocolo(String),
    /// A configuração da conexão é inválida antes de abrir canal.
    Configuracao(String),
}

impl fmt::Display for ErroTransporte {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ErroTransporte::Dns(d) => write!(f, "dns: {d}"),
            ErroTransporte::WebSocketRecusado(d) => write!(f, "websocket-recusado: {d}"),
            ErroTransporte::Tls(d) => write!(f, "tls: {d}"),
            ErroTransporte::SaslRecusado(d) => write!(f, "sasl-recusado: {d}"),
            ErroTransporte::BindRecusado(d) => write!(f, "bind-recusado: {d}"),
            ErroTransporte::StreamEncerrado(d) => write!(f, "stream-encerrado: {d}"),
            ErroTransporte::CanalFechado => write!(f, "canal-fechado"),
            ErroTransporte::Protocolo(d) => write!(f, "protocolo: {d}"),
            ErroTransporte::Configuracao(d) => write!(f, "configuracao: {d}"),
        }
    }
}

impl std::error::Error for ErroTransporte {}

/// Nonza de Stream Management (XEP-0198) entregue tipada ao motor.
/// O transporte não conta stanza nenhuma: quem conta, enfileira e
/// decide é o motor (spec de desenho, §4.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NonzaSm {
    /// `<r/>`: o servidor pede um ack do que recebeu de nós.
    PedidoAck,
    /// `<a h='n'/>`: o servidor confirma `h` stanzas nossas.
    Ack {
        /// Contador do servidor.
        h: u32,
    },
    /// `<enabled/>`: resposta ao `<enable/>` que o motor enviou.
    Ativado {
        /// O `id` da sessão SM (o `previd` de uma retomada futura).
        id: Option<String>,
        /// Se a sessão é retomável (`resume='true'`).
        retomavel: bool,
    },
    /// `<resumed/>`: a retomada pedida no `conectar` foi aceita; o
    /// evento é entregue como o primeiro do `proximo` pra o motor
    /// saber o `h` do servidor sem perguntar de novo.
    Retomado {
        /// Contador do servidor no momento da retomada.
        h: u32,
    },
    /// `<failed/>`: a retomada (ou um `<enable/>`) foi recusada; a
    /// sessão SM anterior morreu e o motor decide o que reenviar.
    Falhou,
}

/// Um item do fio, na ordem em que o servidor mandou.
#[derive(Debug)]
pub enum EventoFio {
    /// Uma stanza (`<message/>`, `<presence/>` ou `<iq/>`).
    Stanza(Element),
    /// Uma nonza de SM.
    NonzaSm(NonzaSm),
    /// O fio caiu. É entregue uma vez; depois disso, só um novo
    /// `conectar` revive o transporte.
    Caiu(ErroTransporte),
}

/// A porta de transporte (spec de desenho, §4.1). Assinaturas como a
/// spec as nomeia.
///
/// `async fn` em trait é deliberado: a porta só tem implementações
/// desta casa (o transporte WebSocket e os dublês de teste), e os
/// futuros são dirigidos pelo executor da casca — impor `Send` aqui
/// fecharia a porta pro ambiente de thread única do navegador, que é
/// o destino do modo direto.
#[allow(async_fn_in_trait)]
pub trait TransporteXmpp {
    /// Abre o WebSocket, negocia o stream, autentica (SASL) e faz
    /// bind — ou retoma a sessão SM, se a configuração trouxer o
    /// token. Devolve o JID completo alocado.
    async fn conectar(&mut self, cfg: &ConfigConexao) -> Result<FullJid, ErroTransporte>;

    /// Envia uma stanza já montada pelo motor. A ordem de chamada é
    /// a ordem do fio.
    async fn enviar(&mut self, stanza: Element) -> Result<(), ErroTransporte>;

    /// Próximo item do fio: stanza, nonza de SM ou o evento de
    /// queda.
    async fn proximo(&mut self) -> EventoFio;

    /// Encerra: manda `<close/>` (RFC 7395) e fecha o canal.
    async fn fechar(&mut self);
}
