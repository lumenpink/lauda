//! `cochicho-ui`: o componente Dioxus do Cochicho (spec de
//! implementação do lauda#272 sobre a spec de desenho do lauda#268).
//!
//! A crate é a superfície reutilizável das três cascas (Lauda,
//! autônomo, embutido): ela consome **só a porta de sessão** do
//! `cochicho-core` (§4.2 da spec de desenho) e a configuração que a
//! casca monta (§3.2). Nenhuma casca é dona do componente.

use cochicho_core::sessao::{Conversa, DispositivoInfo, EstadoConexao, MensagemConversa};
use dioxus::prelude::*;
use jid::BareJid;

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
    _explicito: Option<&str>,
    _descoberto: Option<&str>,
) -> Result<EndpointResolvido, ErroEndpoint> {
    Err(ErroEndpoint::SemEndpoint)
}

/// O texto do modelo de confiança que a superfície exibe a partir do
/// modo (spec de desenho, §10): declarado, nunca escondido.
pub fn texto_modelo_confianca(_backend: &BackendCochicho) -> &'static str {
    ""
}

/// Formata um fingerprint hexadecimal (64 caracteres) em 8 blocos de
/// 8, maiúsculas, separados por espaço — a forma de conferência que a
/// superfície mostra.
pub fn formatar_fingerprint(bruto: &str) -> String {
    bruto.to_owned()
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

/// O componente do Cochicho: lista de conversas, fio, compositor e o
/// painel de fingerprints/confiança, sobre a porta de sessão.
///
/// - `config`: a configuração montada pela casca;
/// - `instantanea`: o retrato da sessão a renderizar;
/// - `previa`: se a casca está em modo prévia (backend ainda não
///   ligado) — a faixa é parte da superfície, não um aviso escondido.
#[component]
pub fn Cochicho(
    config: ConfigCochicho,
    instantanea: InstantaneaCochicho,
    #[props(default = false)] previa: bool,
) -> Element {
    let _ = (config, instantanea, previa);
    rsx! {
        div { class: "cochicho" }
    }
}
