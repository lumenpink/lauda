//! A embalagem PWA da casca autônoma (spec de implementação do
//! lauda#273, decisão 7): o manifesto sai de função pura — e a
//! suíte confere o manifesto servido contra o gerado — e o
//! service worker segue o contrato de esqueleto nomeado aqui:
//! cache-first **só** do esqueleto, rede-sempre pra todo o
//! resto. Offline a casca abre e declara o estado; a conversa
//! exige conexão, e nada nesta embalagem finge o contrário.

/// A configuração da embalagem PWA.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigPwa {
    /// O nome do aplicativo no manifesto.
    pub nome: String,
    /// O nome curto (tela inicial).
    pub nome_curto: String,
    /// A cor de fundo do manifesto (CSS).
    pub fundo: String,
    /// A cor de tema do manifesto (CSS).
    pub tema: String,
}

impl ConfigPwa {
    /// A configuração padrão da casca autônoma.
    pub fn padrao() -> Self {
        Self {
            nome: "Cochicho".to_owned(),
            nome_curto: "Cochicho".to_owned(),
            fundo: "#f4efe6".to_owned(),
            tema: "#14161a".to_owned(),
        }
    }
}

/// O nome do cache do esqueleto, versionado: trocar a versão é
/// o que aposenta o esqueleto velho na ativação.
pub const NOME_CACHE: &str = "cochicho-casca-v1";

/// O esqueleto: os únicos caminhos que o service worker serve
/// do cache. Tudo fora desta lista é rede-sempre — em especial,
/// nenhum tráfego XMPP/API e nenhuma resposta de conversa.
pub const ESQUELETO: &[&str] = &[
    "/",
    "/autonomo.html",
    "/iframe.html",
    "/manifest.webmanifest",
    "/sw.js",
    "/cochicho.js",
    "/cochicho_bg.wasm",
    "/icones/cochicho-192.png",
    "/icones/cochicho-512.png",
];

/// Gera o manifesto (`manifest.webmanifest`) da casca autônoma:
/// `start_url` e `scope` na raiz da origem do Cochicho,
/// `display: standalone`, ícones declarados.
pub fn manifesto(config: &ConfigPwa) -> String {
    let valor = serde_json::json!({
        "name": config.nome,
        "short_name": config.nome_curto,
        "start_url": "/",
        "scope": "/",
        "display": "standalone",
        "background_color": config.fundo,
        "theme_color": config.tema,
        "icons": [
            {"src": "/icones/cochicho-192.png", "sizes": "192x192", "type": "image/png"},
            {"src": "/icones/cochicho-512.png", "sizes": "512x512", "type": "image/png"},
        ],
    });
    serde_json::to_string_pretty(&valor).expect("o manifesto é sempre serializável")
}
