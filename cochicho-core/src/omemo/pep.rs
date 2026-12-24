//! As formas de stanza PEP do OMEMO legado (spec de
//! implementação do lauda#270, decisão 7): funções puras de
//! elemento em minidom 0.19, nas formas que o Prosody dela
//! aceitou ao vivo no lauda#228. Este módulo monta **payloads**
//! de IQ e lê respostas; quem embrulha em `<iq>` e correlaciona
//! por id é o transporte/motor.

use minidom::Element;
use rxml::xml_ncname;

/// O namespace do perfil OMEMO legado (XEP-0384 0.3.0).
pub const NS_AXOLOTL: &str = "eu.siacs.conversations.axolotl";

/// O namespace do pubsub (XEP-0060), dono dos nós PEP.
pub const NS_PUBSUB: &str = "http://jabber.org/protocol/pubsub";

const NS_XDATA: &str = "jabber:x:data";

/// O nó PEP da devicelist.
pub fn no_devicelist() -> String {
    format!("{NS_AXOLOTL}.devicelist")
}

/// O nó PEP do bundle de um device.
pub fn no_bundle(device_id: u32) -> String {
    format!("{NS_AXOLOTL}.bundles:{device_id}")
}

/// O `<pubsub>` de publish da devicelist com os ids dados:
/// item `current` e publish-options nas formas provadas
/// (`access_model=open`, `persist_items=true`, `max_items=1`).
pub fn publicar_devicelist(dispositivos: &[u32]) -> Element {
    let mut lista = Element::builder("list", NS_AXOLOTL).build();
    for id in dispositivos {
        let device = Element::builder("device", NS_AXOLOTL)
            .attr(xml_ncname!("id").to_owned(), id.to_string())
            .build();
        lista.append_child(device);
    }
    publicar(no_devicelist(), lista, Some("1"))
}

/// O `<pubsub>` de publish do bundle de um device: item
/// `current` no nó do device, publish-options provadas (sem
/// `max_items` — o nó guarda um item só por desenho do PEP).
pub fn publicar_bundle(device_id: u32, bundle: &Element) -> Element {
    publicar(no_bundle(device_id), bundle.clone(), None)
}

/// O `<pubsub>` de pedido de items de um nó, item `current`.
pub fn pedir_items(no: &str) -> Element {
    let item = Element::builder("item", NS_PUBSUB)
        .attr(xml_ncname!("id").to_owned(), "current")
        .build();
    let mut items = Element::builder("items", NS_PUBSUB)
        .attr(xml_ncname!("node").to_owned(), no.to_owned())
        .build();
    items.append_child(item);
    let mut pubsub = Element::builder("pubsub", NS_PUBSUB).build();
    pubsub.append_child(items);
    pubsub
}

/// Extrai o elemento payload (list/bundle) do item `current` de
/// uma resposta de items do nó dado. `None` se a resposta não
/// traz o nó ou o item.
pub fn extrair_payload(resposta: &Element, no: &str) -> Option<Element> {
    let pubsub = if resposta.is("pubsub", NS_PUBSUB) {
        resposta.clone()
    } else {
        resposta.get_child("pubsub", NS_PUBSUB)?.clone()
    };
    let items = pubsub
        .children()
        .find(|c| c.is("items", NS_PUBSUB) && c.attr("node") == Some(no))?;
    let item = items.children().find(|c| c.is("item", NS_PUBSUB))?;
    item.children().next().cloned()
}

/// O que um IQ de erro de publish diz, classificado (spec de
/// desenho §5.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ErroPublicacao {
    /// `precondition-not-met`: o nó não existe com as opções
    /// pedidas — criar o nó com as opções certas e republicar.
    /// Não é erro fatal; é o fluxo normal de primeiro publish.
    PrecondicaoFaltante,
    /// Outra condition do servidor, pelo nome.
    RecusaDoServidor(String),
}

/// Classifica o IQ de erro de um publish. `None` se o elemento
/// não é um IQ de erro com `<error>`.
pub fn erro_de_publicacao(iq: &Element) -> Option<ErroPublicacao> {
    if iq.attr("type") != Some("error") {
        return None;
    }
    let erro = iq.children().find(|c| c.name() == "error")?;
    let condicao = erro.children().next()?;
    if condicao.name() == "precondition-not-met" {
        Some(ErroPublicacao::PrecondicaoFaltante)
    } else {
        Some(ErroPublicacao::RecusaDoServidor(
            condicao.name().to_owned(),
        ))
    }
}

/// Monta o `<pubsub>` de publish de um payload num nó, com as
/// publish-options provadas do spike.
fn publicar(no: String, payload: Element, max_items: Option<&str>) -> Element {
    let mut item = Element::builder("item", NS_PUBSUB)
        .attr(xml_ncname!("id").to_owned(), "current")
        .build();
    item.append_child(payload);
    let mut publish = Element::builder("publish", NS_PUBSUB)
        .attr(xml_ncname!("node").to_owned(), no)
        .build();
    publish.append_child(item);
    let mut pubsub = Element::builder("pubsub", NS_PUBSUB).build();
    pubsub.append_child(publish);
    pubsub.append_child(opcoes_de_publicacao(max_items));
    pubsub
}

/// As `<publish-options>`: o formulário `jabber:x:data` de
/// submit com o `FORM_TYPE` do pubsub e as opções da forma
/// provada — `access_model=open` e `persist_items=true`
/// sempre; `max_items` quando o nó é de item único nomeado
/// (a devicelist).
fn opcoes_de_publicacao(max_items: Option<&str>) -> Element {
    let mut formulario = Element::builder("x", NS_XDATA)
        .attr(xml_ncname!("type").to_owned(), "submit")
        .build();
    let tipo = campo(
        "FORM_TYPE",
        Some("hidden"),
        "http://jabber.org/protocol/pubsub#publish-options",
    );
    formulario.append_child(tipo);
    formulario.append_child(campo("pubsub#access_model", None, "open"));
    formulario.append_child(campo("pubsub#persist_items", None, "true"));
    if let Some(max) = max_items {
        formulario.append_child(campo("pubsub#max_items", None, max));
    }
    let mut opcoes = Element::builder("publish-options", NS_PUBSUB).build();
    opcoes.append_child(formulario);
    opcoes
}

/// Um `<field>` de formulário com um `<value>` só.
fn campo(var: &str, tipo: Option<&str>, valor: &str) -> Element {
    let valor_el = Element::builder("value", NS_XDATA)
        .append(valor.to_owned())
        .build();
    let mut campo = Element::builder("field", NS_XDATA)
        .attr(xml_ncname!("var").to_owned(), var.to_owned());
    if let Some(tipo) = tipo {
        campo = campo.attr(xml_ncname!("type").to_owned(), tipo.to_owned());
    }
    let mut campo = campo.build();
    campo.append_child(valor_el);
    campo
}
