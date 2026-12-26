//! O contrato de injeção de credenciais do embutido (spec de
//! implementação do lauda#273, decisão 4; spec de desenho, §11):
//! o anfitrião injeta sessão/credenciais, entrega um token OIDC,
//! ou não injeta nada e a casca mostra o login próprio. A
//! validação é pura e a forma errada é erro nomeado por estágio.
//!
//! A credencial que sai daqui é **só-em-memória por construção**
//! (§11.4): o tipo não tem caminho de serialização pra
//! armazenamento. Persistir credencial é outra decisão — a
//! política da casca ([`crate::casca::Casca::politica_credencial`])
//! — e não se confunde com o estado do device (§8 da spec de
//! desenho), que continua persistido.

use jid::BareJid;
use serde_json::Value;

/// A forma da credencial entregue (spec de desenho, §11.1–11.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormaCredencial {
    /// O anfitrião injetou a sessão: JID + segredo, ou JID +
    /// token de sessão já negociado (o equivalente ao prebind).
    SessaoInjetada,
    /// O anfitrião entregou um token OIDC; a conta vem do token
    /// (o JID, quando presente, é declaração conferível).
    TokenOidc,
    /// Nada foi injetado: a casca apresenta o login próprio.
    LoginProprio,
}

/// A credencial pronta que o núcleo consome. Só-em-memória: vive
/// no valor, morre com a página.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CredencialPronta {
    /// A forma da credencial.
    pub forma: FormaCredencial,
    /// O JID bare da conta, quando a forma o declara.
    pub jid: Option<BareJid>,
    /// O segredo injetado (só [`FormaCredencial::SessaoInjetada`]).
    pub segredo: Option<String>,
    /// O token (de sessão injetada ou OIDC, conforme a forma).
    pub token: Option<String>,
}

/// Erro de injeção, nomeado por estágio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ErroInjecao {
    /// O corpo não é JSON válido — ou não é um objeto.
    JsonInvalido,
    /// A forma pede JID e ele não veio.
    SemJid,
    /// O JID veio e não é um JID bare válido.
    JidInvalido,
    /// Mais de uma forma de credencial no mesmo corpo — a
    /// injeção é uma forma só.
    Ambigua,
    /// JID sem segredo nem token: declaração sem credencial.
    SemCredencial,
}

impl std::fmt::Display for ErroInjecao {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ErroInjecao::JsonInvalido => write!(f, "injecao-json-invalido"),
            ErroInjecao::SemJid => write!(f, "injecao-sem-jid"),
            ErroInjecao::JidInvalido => write!(f, "injecao-jid-invalido"),
            ErroInjecao::Ambigua => write!(f, "injecao-ambigua"),
            ErroInjecao::SemCredencial => write!(f, "injecao-sem-credencial"),
        }
    }
}

impl std::error::Error for ErroInjecao {}

/// Um campo de texto do corpo: texto vazio conta como ausente,
/// e campo em outro tipo não é texto — também ausente.
fn campo(objeto: &serde_json::Map<String, Value>, nome: &str) -> Option<String> {
    objeto
        .get(nome)
        .and_then(Value::as_str)
        .filter(|texto| !texto.is_empty())
        .map(str::to_owned)
}

/// O JID declarado, conferido como JID bare.
fn jid_declarado(texto: Option<String>) -> Result<Option<BareJid>, ErroInjecao> {
    texto
        .map(|t| t.parse::<BareJid>().map_err(|_| ErroInjecao::JidInvalido))
        .transpose()
}

/// Valida o corpo de injeção que o anfitrião entregou (JSON) e
/// devolve a credencial pronta. Campos de texto vazios contam
/// como ausentes. Sem corpo de credencial nenhuma, a forma é
/// [`FormaCredencial::LoginProprio`].
pub fn validar_injecao(json: &str) -> Result<CredencialPronta, ErroInjecao> {
    let valor: Value = serde_json::from_str(json).map_err(|_| ErroInjecao::JsonInvalido)?;
    let objeto = valor.as_object().ok_or(ErroInjecao::JsonInvalido)?;

    let jid = campo(objeto, "jid");
    let segredo = campo(objeto, "segredo");
    let token_sessao = campo(objeto, "token_sessao");
    let token_oidc = campo(objeto, "token_oidc");

    // A injeção é uma forma só: duas credenciais no mesmo corpo
    // é ambiguidade do anfitrião, não escolha da casca.
    let formas_presentes = [
        segredo.is_some(),
        token_sessao.is_some(),
        token_oidc.is_some(),
    ]
    .into_iter()
    .filter(|presente| *presente)
    .count();
    if formas_presentes > 1 {
        return Err(ErroInjecao::Ambigua);
    }

    if let Some(token) = token_oidc {
        // §11.3: a conta vem do token; o JID, quando declarado,
        // é conferido como JID bare válido.
        return Ok(CredencialPronta {
            forma: FormaCredencial::TokenOidc,
            jid: jid_declarado(jid)?,
            segredo: None,
            token: Some(token),
        });
    }

    if segredo.is_some() || token_sessao.is_some() {
        // §11.1: sessão injetada é JID + segredo/token — sem
        // JID, não há sessão pra injetar.
        let jid = jid.ok_or(ErroInjecao::SemJid)?;
        let jid = jid
            .parse::<BareJid>()
            .map_err(|_| ErroInjecao::JidInvalido)?;
        return Ok(CredencialPronta {
            forma: FormaCredencial::SessaoInjetada,
            jid: Some(jid),
            segredo,
            token: token_sessao,
        });
    }

    if jid.is_some() {
        // JID declarado sem credencial nenhuma: a declaração
        // não abre sessão.
        return Err(ErroInjecao::SemCredencial);
    }

    // §11.2: nada injetado — a casca mostra o login próprio.
    Ok(CredencialPronta {
        forma: FormaCredencial::LoginProprio,
        jid: None,
        segredo: None,
        token: None,
    })
}
