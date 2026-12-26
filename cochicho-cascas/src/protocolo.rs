//! O protocolo `postMessage` entre o anfitrião e a casca iframe
//! (spec de implementação do lauda#273, decisão 5; spec de
//! desenho, §9): integração com a página **só** por aqui — tema,
//! abrir conversa, pronto, altura. Envelope JSON com `tipo`
//! fechado e origem conferida por igualdade exata: aceitar-e-
//! ignorar não existe neste protocolo.

/// Mensagem do anfitrião pra casca.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MensagemAnfitriao {
    /// O tema do anfitrião, pra casca não vazar estilo próprio.
    Tema {
        /// O rótulo do tema (ex.: o nome do tema do site).
        rotulo: String,
        /// Se o anfitrião está em tema escuro.
        escuro: bool,
    },
    /// Pedido pra abrir a conversa com o JID bare dado.
    AbrirConversa {
        /// O JID bare da conversa.
        jid: String,
    },
}

/// Mensagem da casca pro anfitrião.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MensagemCasca {
    /// A casca montou e está escutando o protocolo.
    Pronto,
    /// A altura atual do conteúdo, pra janela acompanhar.
    Altura {
        /// A altura em pixels.
        px: u32,
    },
}

/// Erro de protocolo, nomeado por estágio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ErroProtocolo {
    /// O corpo não é JSON válido.
    JsonInvalido,
    /// O `tipo` não é um dos tipos fechados do protocolo.
    TipoDesconhecido(String),
    /// Um campo obrigatório do tipo não veio.
    CampoFaltando(&'static str),
    /// A origem recebida não é a esperada.
    OrigemDivergente,
    /// A origem esperada contém curinga — recusada: a conferência
    /// é por igualdade exata.
    OrigemCuringa,
}

impl std::fmt::Display for ErroProtocolo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ErroProtocolo::JsonInvalido => write!(f, "mensagem-json-invalido"),
            ErroProtocolo::TipoDesconhecido(_) => write!(f, "mensagem-tipo-desconhecido"),
            ErroProtocolo::CampoFaltando(campo) => {
                write!(f, "mensagem-campo-faltando: {campo}")
            }
            ErroProtocolo::OrigemDivergente => write!(f, "origem-divergente"),
            ErroProtocolo::OrigemCuringa => write!(f, "origem-curinga-recusada"),
        }
    }
}

impl std::error::Error for ErroProtocolo {}

/// Analisa uma mensagem do anfitrião. Tipo desconhecido e campo
/// faltando são erros nomeados — nunca "ignora e segue".
pub fn analisar_mensagem_anfitriao(json: &str) -> Result<MensagemAnfitriao, ErroProtocolo> {
    let _ = json;
    unimplemented!()
}

/// Analisa uma mensagem da casca (o lado do anfitrião usa a mesma
/// disciplina).
pub fn analisar_mensagem_casca(json: &str) -> Result<MensagemCasca, ErroProtocolo> {
    let _ = json;
    unimplemented!()
}

/// Serializa uma mensagem da casca pro fio.
pub fn serializar_mensagem_casca(mensagem: &MensagemCasca) -> String {
    let _ = mensagem;
    unimplemented!()
}

/// Serializa uma mensagem do anfitrião pro fio.
pub fn serializar_mensagem_anfitriao(mensagem: &MensagemAnfitriao) -> String {
    let _ = mensagem;
    unimplemented!()
}

/// Confere a origem de uma mensagem contra a esperada, por
/// igualdade exata. Origem esperada com curinga é recusada antes
/// da comparação: `*` não é origem.
pub fn conferir_origem(esperada: &str, recebida: &str) -> Result<(), ErroProtocolo> {
    let _ = (esperada, recebida);
    unimplemented!()
}
