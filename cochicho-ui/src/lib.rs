//! `cochicho-ui`: o componente Dioxus do Cochicho (spec de
//! implementação do lauda#272 sobre a spec de desenho do lauda#268).
//!
//! A crate é a superfície reutilizável das três cascas (Lauda,
//! autônomo, embutido): ela consome **só a porta de sessão** do
//! `cochicho-core` (§4.2 da spec de desenho) e a configuração que a
//! casca monta (§3.2). Nenhuma casca é dona do componente.

pub mod componente;

use cochicho_core::SessaoMemoria;
use cochicho_core::sessao::{
    Conversa, DispositivoInfo, EstadoConexao, MensagemConversa, PortaSessao,
};
use jid::BareJid;

pub use componente::{Cochicho, fio_visivel};

/// O backend que a casca escolheu (spec de desenho, §4.2): a cifra é
/// problema do modo, nunca da chamada — mas o modelo de confiança
/// exibido sai daqui, não se esconde dele (§10).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackendCochicho {
    /// Modo direto: o device OMEMO é o próprio navegador. O
    /// `endpoint` explícito, quando presente, vence a descoberta
    /// host-meta (lauda#279).
    Direto { endpoint: Option<String> },
    /// Modo Sereno: quem cifra é o bouncer, na API dele.
    Sereno { url_api: String },
}

/// Como a casca obtém a credencial (spec de desenho, §11): o núcleo
/// consome credencial pronta; a origem é fato declarado da casca.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrigemCredenciais {
    /// O anfitrião injeta a sessão (o caso da aba do Lauda).
    SessaoInjetada,
    /// A casca mostra o próprio formulário de login.
    LoginProprio,
    /// Token (OIDC do anfitrião ou da API do Sereno).
    Token,
}

/// O tema que o anfitrião declara pra casca não vazar estilo próprio
/// por cima do componente.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemaCasca {
    /// Rótulo do tema do anfitrião (ex.: o nome do tema do Lauda).
    pub rotulo: String,
    /// Se o anfitrião está em tema escuro.
    pub escuro: bool,
}

/// A configuração que a casca monta e o componente só lê (spec de
/// implementação do #272, decisão 2.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigCochicho {
    /// O backend escolhido.
    pub backend: BackendCochicho,
    /// A origem declarada das credenciais.
    pub credenciais: OrigemCredenciais,
    /// O tema do anfitrião.
    pub tema: TemaCasca,
    /// O JID bare da conta dona da sessão.
    pub conta: String,
}

/// De onde veio o endpoint em uso — a precedência faz parte do
/// contrato com a casca (spec de desenho, §5.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrigemEndpoint {
    /// Configurado na casca: vence a descoberta.
    Explicita,
    /// Veio da descoberta host-meta (lauda#279).
    Descoberta,
}

/// O endpoint resolvido e a origem dele.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EndpointResolvido {
    /// A URL `wss://` pronta pro núcleo.
    pub url: String,
    /// Quem forneceu o endpoint.
    pub origem: OrigemEndpoint,
}

/// Erro de resolução de endpoint, nomeado (spec de implementação do
/// #272, decisão 2.6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ErroEndpoint {
    /// Nem endpoint explícito nem descoberta: não há pra onde ligar.
    SemEndpoint,
}

impl std::fmt::Display for ErroEndpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ErroEndpoint::SemEndpoint => {
                write!(f, "sem-endpoint: nem explícito nem descoberto")
            }
        }
    }
}

impl std::error::Error for ErroEndpoint {}

/// Resolve o endpoint do modo direto: **explícito vence a
/// descoberta** (spec de desenho, §5.2.3). A busca host-meta em si é
/// o lauda#279; aqui pousa o resultado dela, entregue pela casca.
pub fn resolver_endpoint(
    explicito: Option<&str>,
    descoberto: Option<&str>,
) -> Result<EndpointResolvido, ErroEndpoint> {
    if let Some(url) = explicito {
        return Ok(EndpointResolvido {
            url: url.to_owned(),
            origem: OrigemEndpoint::Explicita,
        });
    }
    if let Some(url) = descoberto {
        return Ok(EndpointResolvido {
            url: url.to_owned(),
            origem: OrigemEndpoint::Descoberta,
        });
    }
    Err(ErroEndpoint::SemEndpoint)
}

/// O texto do modelo de confiança que a superfície exibe a partir do
/// modo (spec de desenho, §10): declarado, nunca escondido.
pub fn texto_modelo_confianca(backend: &BackendCochicho) -> &'static str {
    match backend {
        BackendCochicho::Direto { .. } => {
            "Modo direto: quem cifra é este navegador — o device OMEMO mora aqui e a chave não sai dele."
        }
        BackendCochicho::Sereno { .. } => {
            "Modo Sereno: quem cifra é o Sereno — verificar um contato aqui é verificar a visão que o Sereno tem dele."
        }
    }
}

/// Formata um fingerprint hexadecimal (64 caracteres) em 8 blocos de
/// 8, maiúsculas, separados por espaço — a forma de conferência que a
/// superfície mostra.
pub fn formatar_fingerprint(bruto: &str) -> String {
    let maiusculo = bruto.to_uppercase();
    let mut saida = String::with_capacity(maiusculo.len() + 8);
    for (i, c) in maiusculo.chars().enumerate() {
        if i > 0 && i % 8 == 0 {
            saida.push(' ');
        }
        saida.push(c);
    }
    saida
}

/// O retrato da sessão que o componente renderiza: a casca (ou o
/// laço ao vivo dela) monta a instantânea a partir da porta de
/// sessão; o componente é função dela.
#[derive(Debug, Clone, PartialEq)]
pub struct InstantaneaCochicho {
    /// Estado da conexão.
    pub estado: EstadoConexao,
    /// As conversas, na ordem da porta.
    pub conversas: Vec<Conversa>,
    /// A conversa aberta, se alguma.
    pub aberta: Option<BareJid>,
    /// As mensagens da conversa aberta.
    pub mensagens: Vec<MensagemConversa>,
    /// Os devices do contato da conversa aberta.
    pub dispositivos: Vec<DispositivoInfo>,
    /// Os devices da própria conta.
    pub proprios_dispositivos: Vec<DispositivoInfo>,
}

/// Monta a instantânea de demonstração a partir da
/// [`SessaoMemoria::demonstracao`]: a mesma massa da prévia visual,
/// dos testes e da aba em modo prévia.
pub fn instantanea_demonstracao() -> InstantaneaCochicho {
    let sessao = SessaoMemoria::demonstracao();
    let conversas = sessao.conversas_sync();
    let aberta = conversas.iter().find(|c| !c.sala).map(|c| c.id.clone());
    let mensagens = aberta
        .as_ref()
        .map(|id| sessao.mensagens_sync(id))
        .unwrap_or_default();
    let dispositivos = aberta
        .as_ref()
        .map(|id| sessao.dispositivos_sync(id))
        .unwrap_or_default();
    let proprios_dispositivos = sessao.dispositivos_sync(sessao.conta());
    InstantaneaCochicho {
        estado: sessao.estado_conexao(),
        conversas,
        aberta,
        mensagens,
        dispositivos,
        proprios_dispositivos,
    }
}
