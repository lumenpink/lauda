//! O protocolo `postMessage` entre o anfitrião e a casca iframe
//! (spec de implementação do lauda#273, decisão 5; spec de
//! desenho, §9): integração com a página **só** por aqui — tema,
//! abrir conversa, pronto, altura. Envelope JSON com `tipo`
//! fechado e origem conferida por igualdade exata: aceitar-e-
//! ignorar não existe neste protocolo.

use serde_json::{Map, Value};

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
    /// Um campo obrigatório do tipo não veio — ou veio em tipo
    /// que o protocolo não aceita, o que pra quem recebe é a
    /// mesma ausência.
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

/// O envelope aberto: o objeto e o `tipo` já conferido como
/// texto. As duas direções dividem esta abertura — o que muda é
/// o conjunto fechado de tipos de cada uma.
fn abrir_envelope(json: &str) -> Result<(Map<String, Value>, String), ErroProtocolo> {
    let valor: Value = serde_json::from_str(json).map_err(|_| ErroProtocolo::JsonInvalido)?;
    let objeto = valor
        .as_object()
        .ok_or(ErroProtocolo::JsonInvalido)?
        .clone();
    let tipo_valor = objeto
        .get("tipo")
        .ok_or(ErroProtocolo::CampoFaltando("tipo"))?;
    let tipo = tipo_valor
        .as_str()
        .ok_or_else(|| ErroProtocolo::TipoDesconhecido(tipo_valor.to_string()))?
        .to_owned();
    Ok((objeto, tipo))
}

/// Um campo de texto obrigatório do envelope.
fn campo_texto(objeto: &Map<String, Value>, campo: &'static str) -> Result<String, ErroProtocolo> {
    objeto
        .get(campo)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or(ErroProtocolo::CampoFaltando(campo))
}

/// Um campo booleano obrigatório do envelope.
fn campo_bool(objeto: &Map<String, Value>, campo: &'static str) -> Result<bool, ErroProtocolo> {
    objeto
        .get(campo)
        .and_then(Value::as_bool)
        .ok_or(ErroProtocolo::CampoFaltando(campo))
}

/// Um campo numérico (u32) obrigatório do envelope.
fn campo_u32(objeto: &Map<String, Value>, campo: &'static str) -> Result<u32, ErroProtocolo> {
    objeto
        .get(campo)
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .ok_or(ErroProtocolo::CampoFaltando(campo))
}

/// Analisa uma mensagem do anfitrião. Tipo desconhecido e campo
/// faltando são erros nomeados — nunca "ignora e segue".
pub fn analisar_mensagem_anfitriao(json: &str) -> Result<MensagemAnfitriao, ErroProtocolo> {
    let (objeto, tipo) = abrir_envelope(json)?;
    match tipo.as_str() {
        "tema" => Ok(MensagemAnfitriao::Tema {
            rotulo: campo_texto(&objeto, "rotulo")?,
            escuro: campo_bool(&objeto, "escuro")?,
        }),
        "abrir-conversa" => Ok(MensagemAnfitriao::AbrirConversa {
            jid: campo_texto(&objeto, "jid")?,
        }),
        _ => Err(ErroProtocolo::TipoDesconhecido(tipo)),
    }
}

/// Analisa uma mensagem da casca (o lado do anfitrião usa a mesma
/// disciplina).
pub fn analisar_mensagem_casca(json: &str) -> Result<MensagemCasca, ErroProtocolo> {
    let (objeto, tipo) = abrir_envelope(json)?;
    match tipo.as_str() {
        "pronto" => Ok(MensagemCasca::Pronto),
        "altura" => Ok(MensagemCasca::Altura {
            px: campo_u32(&objeto, "px")?,
        }),
        _ => Err(ErroProtocolo::TipoDesconhecido(tipo)),
    }
}

/// Serializa uma mensagem da casca pro fio.
pub fn serializar_mensagem_casca(mensagem: &MensagemCasca) -> String {
    let valor = match mensagem {
        MensagemCasca::Pronto => serde_json::json!({"tipo": "pronto"}),
        MensagemCasca::Altura { px } => serde_json::json!({"tipo": "altura", "px": px}),
    };
    valor.to_string()
}

/// Serializa uma mensagem do anfitrião pro fio.
pub fn serializar_mensagem_anfitriao(mensagem: &MensagemAnfitriao) -> String {
    let valor = match mensagem {
        MensagemAnfitriao::Tema { rotulo, escuro } => {
            serde_json::json!({"tipo": "tema", "rotulo": rotulo, "escuro": escuro})
        }
        MensagemAnfitriao::AbrirConversa { jid } => {
            serde_json::json!({"tipo": "abrir-conversa", "jid": jid})
        }
    };
    valor.to_string()
}

/// Confere a origem de uma mensagem contra a esperada, por
/// igualdade exata. Origem esperada com curinga é recusada antes
/// da comparação: `*` não é origem.
pub fn conferir_origem(esperada: &str, recebida: &str) -> Result<(), ErroProtocolo> {
    if esperada.contains('*') {
        return Err(ErroProtocolo::OrigemCuringa);
    }
    if esperada == recebida {
        Ok(())
    } else {
        Err(ErroProtocolo::OrigemDivergente)
    }
}
