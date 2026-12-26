//! A descoberta de endpoint via host-meta (XEP-0156): o passo da
//! casca que resolve a URL WebSocket do domínio do JID antes de
//! conectar (spec de desenho, §5.2; spec de implementação do
//! lauda#279).
//!
//! O núcleo não faz I/O: o **parsing e a seleção são puros** e a
//! busca entra pela [`PortaBusca`], que a plataforma implementa —
//! no molde da costura de canal (`canal`) e da porta HTTP do
//! adaptador Sereno (`adaptador_sereno`). O resultado alimenta a
//! precedência da spec (explícito > descoberto > `SemEndpoint`),
//! cuja resolução formal mora na casca (`resolver_endpoint` da
//! `cochicho-ui`, lauda#272): com endpoint explícito configurado, a
//! casca nem chama [`descobrir_endpoint`].

use std::fmt;

use jid::BareJid;
use minidom::Element;

/// O namespace do XRD (RFC 6415): a raiz e os `Link` do host-meta
/// moram nele.
const NS_XRD: &str = "http://docs.oasis-open.org/ns/xri/xrd-1.0";

/// O `rel` do link WebSocket (XEP-0156): o endpoint do modo direto.
const REL_WEBSOCKET: &str = "urn:xmpp:alt-connections:websocket";

/// O `rel` do link BOSH (XEP-0156): nomeado como secundário —
/// transporte fora da v1 (spec de desenho, §5.2.4), mas a
/// descoberta o devolve pra casca não re-parsear o documento.
const REL_BOSH: &str = "urn:xmpp:alt-connections:xbosh";

/// A porta de busca da descoberta: GET de texto, sem cabeçalhos
/// nem corpo — host-meta é um documento por URL. A porta não
/// conhece XMPP nem host-meta; é a forma mínima da busca, como o
/// `CanalMensagens` é a forma mínima do WebSocket.
///
/// `async fn` em trait e sem `Send` pelo mesmo motivo das outras
/// portas da casa: implementações só desta casa, futuros dirigidos
/// pelo executor da casca, ambiente de thread única do navegador.
#[allow(async_fn_in_trait)]
pub trait PortaBusca {
    /// Busca o documento no URL dado. Erros de transporte já
    /// nascem classificados por quem buscou ([`ErroBusca`]).
    async fn buscar(&mut self, url: &str) -> Result<RespostaBusca, ErroBusca>;
}

/// A resposta de uma busca: o status HTTP e o corpo em texto. O
/// que o status significa pra descoberta (2xx = documento, o
/// resto = variante ausente) é leitura da descoberta, não da
/// porta (spec de implementação, decisão 3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RespostaBusca {
    /// O status HTTP da resposta.
    pub status: u16,
    /// O corpo do documento, em texto.
    pub corpo: String,
}

/// Erro da porta de busca, nomeado por estágio: quem abre a
/// conexão é quem viu o erro — a descoberta traduz pro estágio
/// `Busca` sem inventar detalhe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ErroBusca {
    /// Resolução de nome do host falhou.
    Dns(String),
    /// A negociação TLS falhou.
    Tls(String),
    /// A conexão foi recusada ou o host está inacessível.
    Recusada(String),
    /// A resposta veio fora do esperado (HTTP quebrado, corpo
    /// ilegível como texto…).
    Protocolo(String),
}

impl fmt::Display for ErroBusca {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ErroBusca::Dns(d) => write!(f, "dns: {d}"),
            ErroBusca::Tls(d) => write!(f, "tls: {d}"),
            ErroBusca::Recusada(d) => write!(f, "recusada: {d}"),
            ErroBusca::Protocolo(d) => write!(f, "protocolo: {d}"),
        }
    }
}

impl std::error::Error for ErroBusca {}

/// O formato de um documento host-meta: XRD (XML, o recurso
/// canônico da RFC 6415) ou JRD (JSON, a variante
/// `host-meta.json`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormatoDocumento {
    /// XRD: `/.well-known/host-meta`.
    Xrd,
    /// JRD: `/.well-known/host-meta.json`.
    Jrd,
}

impl fmt::Display for FormatoDocumento {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FormatoDocumento::Xrd => write!(f, "xrd"),
            FormatoDocumento::Jrd => write!(f, "jrd"),
        }
    }
}

/// Erro da descoberta, nomeado por estágio (spec de
/// implementação, decisão 4): cada variante diz onde a descoberta
/// morreu e o que a casca pode fazer com isso.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ErroDescoberta {
    /// A busca falhou no transporte (a porta classificou).
    Busca(ErroBusca),
    /// Nenhuma das duas variantes respondeu com documento.
    SemDocumento {
        /// O domínio onde se buscou.
        dominio: String,
    },
    /// Um documento respondeu mas não parseia — fato do servidor,
    /// sem fallback pra outra variante (decisão 3).
    DocumentoInvalido {
        /// Qual variante serviu o documento inválido.
        formato: FormatoDocumento,
        /// O detalhe do defeito de forma.
        detalhe: String,
    },
    /// Documento válido sem link WebSocket. O `xbosh`, se havia,
    /// vai nomeado: a casca decide o que dizer com ele na mão.
    SemLinkCompativel {
        /// O endpoint BOSH anunciado, se havia.
        bosh: Option<String>,
    },
}

impl fmt::Display for ErroDescoberta {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ErroDescoberta::Busca(e) => write!(f, "busca: {e}"),
            ErroDescoberta::SemDocumento { dominio } => {
                write!(
                    f,
                    "sem-documento: nenhuma variante de host-meta respondeu em {dominio}"
                )
            }
            ErroDescoberta::DocumentoInvalido { formato, detalhe } => {
                write!(f, "documento-invalido: {formato}: {detalhe}")
            }
            ErroDescoberta::SemLinkCompativel { bosh: Some(b) } => {
                write!(
                    f,
                    "sem-link-compativel: documento sem link websocket (xbosh presente: {b})"
                )
            }
            ErroDescoberta::SemLinkCompativel { bosh: None } => {
                write!(
                    f,
                    "sem-link-compativel: documento sem link websocket nem xbosh"
                )
            }
        }
    }
}

impl std::error::Error for ErroDescoberta {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ErroDescoberta::Busca(e) => Some(e),
            _ => None,
        }
    }
}

impl From<ErroBusca> for ErroDescoberta {
    fn from(erro: ErroBusca) -> Self {
        ErroDescoberta::Busca(erro)
    }
}

/// O endpoint descoberto: a URL WebSocket pronta pra
/// `ConfigConexao` e o BOSH anunciado, quando havia.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EndpointDescoberto {
    /// O endpoint WebSocket (`urn:xmpp:alt-connections:websocket`).
    pub websocket: String,
    /// O endpoint BOSH (`urn:xmpp:alt-connections:xbosh`), se o
    /// documento o anunciava.
    pub bosh: Option<String>,
}

/// Um link extraído do documento: o par (`rel`, `href`) cru, antes
/// da seleção. Links sem `rel` ou sem `href` nem chegam aqui — não
/// são declaração (decisão 5).
struct LinkDescoberto {
    rel: String,
    href: String,
}

/// Descobre o endpoint do domínio da conta: busca o XRD, cai pro
/// JRD se o XRD estiver ausente, e seleciona o link WebSocket por
/// `rel` (decisões 3 e 5). A ordem das variantes e os estágios de
/// falha são os da spec de implementação.
pub async fn descobrir_endpoint(
    busca: &mut impl PortaBusca,
    conta: &BareJid,
) -> Result<EndpointDescoberto, ErroDescoberta> {
    let dominio = conta.domain().as_str().to_owned();
    let tentativas = [
        (
            format!("https://{dominio}/.well-known/host-meta"),
            FormatoDocumento::Xrd,
        ),
        (
            format!("https://{dominio}/.well-known/host-meta.json"),
            FormatoDocumento::Jrd,
        ),
    ];
    for (url, formato) in tentativas {
        let resposta = busca.buscar(&url).await?;
        if !(200..300).contains(&resposta.status) {
            continue;
        }
        let links = match formato {
            FormatoDocumento::Xrd => analisar_xrd(&resposta.corpo)?,
            FormatoDocumento::Jrd => analisar_jrd(&resposta.corpo)?,
        };
        return selecionar(links);
    }
    Err(ErroDescoberta::SemDocumento { dominio })
}

/// Seleciona o endpoint entre os links do documento: o primeiro
/// WebSocket vale; o primeiro BOSH é guardado como secundário.
/// Link com `href` vazio é ignorado — não é declaração.
fn selecionar(links: Vec<LinkDescoberto>) -> Result<EndpointDescoberto, ErroDescoberta> {
    let mut websocket: Option<String> = None;
    let mut bosh: Option<String> = None;
    for link in links {
        if link.href.is_empty() {
            continue;
        }
        if link.rel == REL_WEBSOCKET && websocket.is_none() {
            websocket = Some(link.href);
        } else if link.rel == REL_BOSH && bosh.is_none() {
            bosh = Some(link.href);
        }
    }
    match websocket {
        Some(websocket) => Ok(EndpointDescoberto { websocket, bosh }),
        None => Err(ErroDescoberta::SemLinkCompativel { bosh }),
    }
}

/// Lê o XRD: raiz `XRD` no namespace da RFC 6415, filhos `Link`
/// com `rel` e `href`. Fora dessa forma é `DocumentoInvalido`.
fn analisar_xrd(corpo: &str) -> Result<Vec<LinkDescoberto>, ErroDescoberta> {
    let raiz: Element = corpo
        .parse()
        .map_err(|e| ErroDescoberta::DocumentoInvalido {
            formato: FormatoDocumento::Xrd,
            detalhe: format!("xml não parseia: {e}"),
        })?;
    if raiz.name() != "XRD" || raiz.ns() != NS_XRD {
        return Err(ErroDescoberta::DocumentoInvalido {
            formato: FormatoDocumento::Xrd,
            detalhe: format!("raiz <{}> fora do namespace XRD ({NS_XRD})", raiz.name()),
        });
    }
    let mut links = Vec::new();
    for filho in raiz.children() {
        if filho.name() == "Link"
            && filho.ns() == NS_XRD
            && let (Some(rel), Some(href)) = (filho.attr("rel"), filho.attr("href"))
        {
            links.push(LinkDescoberto {
                rel: rel.to_owned(),
                href: href.to_owned(),
            });
        }
    }
    Ok(links)
}

/// Lê o JRD como `serde_json::Value` (decisão 8): objeto com
/// `links`, array de objetos com `rel` e `href` em texto. Entrada
/// sem `rel` ou `href` em texto é ignorada, na mesma tolerância
/// do XRD; `links` presente fora da forma de array é
/// `DocumentoInvalido`, e `links` ausente é documento válido sem
/// links.
fn analisar_jrd(corpo: &str) -> Result<Vec<LinkDescoberto>, ErroDescoberta> {
    let valor: serde_json::Value =
        serde_json::from_str(corpo).map_err(|e| ErroDescoberta::DocumentoInvalido {
            formato: FormatoDocumento::Jrd,
            detalhe: format!("json não parseia: {e}"),
        })?;
    let objeto = valor
        .as_object()
        .ok_or_else(|| ErroDescoberta::DocumentoInvalido {
            formato: FormatoDocumento::Jrd,
            detalhe: "o topo do documento não é um objeto".to_owned(),
        })?;
    let mut links = Vec::new();
    if let Some(membro) = objeto.get("links") {
        let itens = membro
            .as_array()
            .ok_or_else(|| ErroDescoberta::DocumentoInvalido {
                formato: FormatoDocumento::Jrd,
                detalhe: "\"links\" não é um array".to_owned(),
            })?;
        for item in itens {
            if let (Some(rel), Some(href)) = (
                item.get("rel").and_then(serde_json::Value::as_str),
                item.get("href").and_then(serde_json::Value::as_str),
            ) {
                links.push(LinkDescoberto {
                    rel: rel.to_owned(),
                    href: href.to_owned(),
                });
            }
        }
    }
    Ok(links)
}
