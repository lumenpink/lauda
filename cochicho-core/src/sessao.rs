//! A porta de sessão do núcleo (spec de desenho, §4.2): o contrato
//! em nível de conversa que **os dois modos** dividem e que a casca
//! consome. A casca enxerga conversas, mensagens, devices e
//! confiança por esta interface só; quem cifra (o device local, no
//! modo direto, ou o Sereno) é problema da implementação, nunca da
//! chamada.
//!
//! Duas implementações previstas pela spec: `SessaoDireta` (motor
//! XMPP + device local) e `SessaoSereno` (cliente da API do Sereno).
//! Esta entrega traz o contrato e o dublê em memória
//! ([`crate::SessaoMemoria`]); os adaptadores são tickets próprios.

use std::fmt;

use async_trait::async_trait;
use jid::BareJid;

/// Estado da conexão da sessão, como a casca exibe. `Falha` carrega
/// o estágio nomeado — "não conectou" sem estágio é o defeito que o
/// lauda#231 cobrou da decifragem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EstadoConexao {
    /// Sessão fechada (ou nunca aberta).
    Desconectado,
    /// Abertura em curso.
    Conectando,
    /// Sessão aberta e utilizável.
    Conectado,
    /// A abertura (ou a sessão) falhou neste estágio nomeado.
    Falha {
        /// O estágio da falha, em texto curto e sem segredo.
        estagio: String,
    },
}

/// O corpo de uma mensagem como a conversa o conhece. Mensagem
/// ilegível é **estado próprio**, nunca erro nem ausência (spec de
/// desenho, §5.3): o histórico cifrado pra outro device e a
/// decifragem recusada aparecem no fio como o que são.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CorpoMensagem {
    /// Texto claro, já decifrado por quem de direito.
    Texto(String),
    /// Cifrada pra um device que não é este (ex.: histórico anterior
    /// ao nascimento deste device).
    CifradaParaOutroDevice,
    /// A decifragem foi recusada neste estágio nomeado.
    Recusada {
        /// O estágio da recusa, no vocabulário da implementação.
        estagio: String,
    },
}

/// Uma mensagem dentro de uma conversa.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MensagemConversa {
    /// Id da mensagem na conversa (do servidor ou local, conforme a
    /// implementação).
    pub id: String,
    /// Quem enviou (JID bare).
    pub de: BareJid,
    /// Se a mensagem é da própria conta.
    pub propria: bool,
    /// O corpo, com o estado de legibilidade.
    pub corpo: CorpoMensagem,
    /// O instante da mensagem, em segundos Unix. O núcleo não
    /// formata hora: quem formata é a casca.
    pub instante_unix: i64,
}

/// Uma conversa da lista: 1:1 ou sala.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conversa {
    /// O JID bare do par ou da sala.
    pub id: BareJid,
    /// O título exibido (nome do contato ou da sala).
    pub titulo: String,
    /// Se é sala (MUC) em vez de conversa 1:1.
    pub sala: bool,
    /// A última mensagem conhecida, pra prévia da lista.
    pub ultima: Option<MensagemConversa>,
    /// Quantas mensagens não lidas a conversa acumula.
    pub nao_lidas: usize,
}

/// O estado de confiança de um device, como a superfície exibe e a
/// porta altera (spec de desenho, §4.2 e §10).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EstadoConfianca {
    /// Fingerprint ainda não conferido pela dona da conta.
    NaoVerificado,
    /// Fingerprint conferido e aceito.
    Verificado,
    /// Device revogado: não recebe mais cifra.
    Revogado,
}

/// Um device conhecido (da própria conta ou de um contato), com o
/// fingerprint que a verificação compara.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispositivoInfo {
    /// A conta dona do device.
    pub jid: BareJid,
    /// O id do device OMEMO.
    pub device_id: u32,
    /// O fingerprint da chave de identidade, em hexadecimal.
    pub fingerprint: String,
    /// O estado de confiança atual.
    pub confianca: EstadoConfianca,
    /// Se o device é da própria conta.
    pub proprio: bool,
}

/// Erro da porta de sessão, nomeado por estágio, no molde do
/// `ErroTransporte`: a casca mostra o estágio, nunca um "falhou"
/// genérico. O detalhe em texto nunca carrega segredo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ErroSessao {
    /// A operação exige sessão aberta e ela está fechada.
    SessaoFechada,
    /// A conversa pedida não existe nesta sessão.
    ConversaInexistente(String),
    /// O device pedido não existe pra conta indicada.
    DispositivoInexistente(u32),
    /// O backend recusou num estágio nomeado.
    Backend(String),
}

impl fmt::Display for ErroSessao {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ErroSessao::SessaoFechada => write!(f, "sessao-fechada"),
            ErroSessao::ConversaInexistente(id) => {
                write!(f, "conversa-inexistente: {id}")
            }
            ErroSessao::DispositivoInexistente(id) => {
                write!(f, "dispositivo-inexistente: {id}")
            }
            ErroSessao::Backend(estagio) => write!(f, "backend: {estagio}"),
        }
    }
}

impl std::error::Error for ErroSessao {}

/// A porta de sessão: a interface que a casca consome (spec de
/// desenho, §4.2). `?Send` porque a casca web é single-thread e as
/// implementações guardam estado do ambiente (WebSocket do
/// navegador, IndexedDB) que não atravessa threads.
#[async_trait(?Send)]
pub trait PortaSessao {
    /// Abre a sessão com a credencial que a casca obteve (spec de
    /// desenho, §11). Abrir uma sessão já aberta é no-op.
    async fn abrir(&mut self) -> Result<(), ErroSessao>;

    /// Fecha a sessão. Fechar é sempre possível.
    async fn fechar(&mut self);

    /// O estado atual da conexão, sem efeito colateral.
    fn estado_conexao(&self) -> EstadoConexao;

    /// Lista as conversas da sessão.
    async fn conversas(&mut self) -> Result<Vec<Conversa>, ErroSessao>;

    /// Lê as mensagens de uma conversa (e a marca como lida). Pedir
    /// mais histórico é assunto da implementação (MAM no direto, a
    /// superfície equivalente no Sereno).
    async fn mensagens(
        &mut self,
        conversa: &BareJid,
    ) -> Result<Vec<MensagemConversa>, ErroSessao>;

    /// Envia texto pra uma conversa. A cifra é problema do modo:
    /// a chamada é a mesma nos dois.
    async fn enviar_texto(
        &mut self,
        conversa: &BareJid,
        texto: &str,
    ) -> Result<MensagemConversa, ErroSessao>;

    /// Lista os devices conhecidos de uma conta (a própria ou um
    /// contato), com fingerprint e confiança.
    async fn dispositivos(
        &mut self,
        jid: &BareJid,
    ) -> Result<Vec<DispositivoInfo>, ErroSessao>;

    /// Marca a confiança de um device (verificar ou revogar, e o
    /// caminho de volta).
    async fn marcar_confianca(
        &mut self,
        jid: &BareJid,
        device_id: u32,
        estado: EstadoConfianca,
    ) -> Result<(), ErroSessao>;
}
