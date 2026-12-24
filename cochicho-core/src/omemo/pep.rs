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
    publicar(no_devicelist(), lista_devicelist(dispositivos), Some("1"))
}

/// O `<list>` da devicelist com os devices dados.
fn lista_devicelist(dispositivos: &[u32]) -> Element {
    let mut lista = Element::builder("list", NS_AXOLOTL).build();
    for id in dispositivos {
        let device = Element::builder("device", NS_AXOLOTL)
            .attr(xml_ncname!("id").to_owned(), id.to_string())
            .build();
        lista.append_child(device);
    }
    lista
}

/// O `<pubsub>` de publish do bundle de um device: item
/// `current` no nó do device, publish-options provadas (sem
/// `max_items` — o nó guarda um item só por desenho do PEP).
pub fn publicar_bundle(device_id: u32, bundle: &Element) -> Element {
    publicar(no_bundle(device_id), bundle.clone(), None)
}

/// O `<pubsub>` de publish da devicelist **sem** publish-options:
/// a republicação que responde ao `conflict` (ver
/// `ErroPublicacao::ConflitoDeOpcoes`). Mesmo nó, mesmo item
/// `current`, mesmo payload — sem o formulário de opções, porque
/// o nó existente impõe a configuração dele.
pub fn publicar_devicelist_sem_opcoes(dispositivos: &[u32]) -> Element {
    publicar_sem_opcoes(no_devicelist(), lista_devicelist(dispositivos))
}

/// O `<pubsub>` de publish do bundle **sem** publish-options:
/// o par de `publicar_devicelist_sem_opcoes` pro nó do device.
pub fn publicar_bundle_sem_opcoes(device_id: u32, bundle: &Element) -> Element {
    publicar_sem_opcoes(no_bundle(device_id), bundle.clone())
}

/// O `<pubsub>` de pedido de items de um nó: **todos** os items,
/// sem filtro por id. Os nós OMEMO guardam um item só por
/// desenho, mas nem todo cliente publica esse item com o id
/// `current` — pedir por id faz o serviço responder `<items/>`
/// vazio pra um item que existe com outro id (prova viva do
/// lauda#270, 2026-12-24: a devicelist da conta principal
/// "sumia" com os devices vivos e publicados). A leitura
/// considera o item presente no nó, qualquer que seja o id.
pub fn pedir_items(no: &str) -> Element {
    let items = Element::builder("items", NS_PUBSUB)
        .attr(xml_ncname!("node").to_owned(), no.to_owned())
        .build();
    let mut pubsub = Element::builder("pubsub", NS_PUBSUB).build();
    pubsub.append_child(items);
    pubsub
}

/// Extrai o elemento payload (list/bundle) do item presente
/// numa resposta de items do nó dado — **qualquer que seja o id
/// do item**: os nós OMEMO guardam um item só por desenho, e
/// nem todo cliente o publica como `current` (a auditoria do
/// tulipa-infra#440 achou a devicelist da conta principal sob
/// um id UUID, publicada pelos clientes dela). Se o nó trouxer
/// mais de um item, vale o **mais recente** — o último na ordem
/// de publicação em que o serviço devolve o resultado. `None`
/// se a resposta não traz o nó ou o nó veio sem item (nó
/// vazio). Um IQ de **erro** não é entrada desta função: quem
/// chama classifica o erro antes (`erro_de_publicacao`, ou o
/// erro nomeado do transporte) — erro e vazio são fatos
/// diferentes e nunca se confundem.
pub fn extrair_payload(resposta: &Element, no: &str) -> Option<Element> {
    let pubsub = if resposta.is("pubsub", NS_PUBSUB) {
        resposta.clone()
    } else {
        resposta.get_child("pubsub", NS_PUBSUB)?.clone()
    };
    let items = pubsub
        .children()
        .find(|c| c.is("items", NS_PUBSUB) && c.attr("node") == Some(no))?;
    let item = items
        .children()
        .filter(|c| c.is("item", NS_PUBSUB))
        .last()?;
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
    /// `conflict`: o nó **já existe** com configuração própria
    /// (criado por outro cliente) e as publish-options enviadas
    /// não casam com ela — o XEP-0060 manda o serviço recusar
    /// nesse caso. Não é erro fatal: republicar **sem**
    /// publish-options (`publicar_devicelist_sem_opcoes` /
    /// `publicar_bundle_sem_opcoes`), porque o nó existente
    /// impõe a configuração dele. Prova viva do lauda#270
    /// (2026-12-24): a devicelist da conta de bancada, criada na
    /// era de outro cliente, recusou o publish com `conflict` e
    /// o device ficou invisível pros outros clientes.
    ConflitoDeOpcoes,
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
    match condicao.name() {
        "precondition-not-met" => Some(ErroPublicacao::PrecondicaoFaltante),
        "conflict" => Some(ErroPublicacao::ConflitoDeOpcoes),
        outro => Some(ErroPublicacao::RecusaDoServidor(outro.to_owned())),
    }
}

/// Monta o `<pubsub>` de publish de um payload num nó, com as
/// publish-options provadas do spike.
fn publicar(no: String, payload: Element, max_items: Option<&str>) -> Element {
    publicar_interno(no, payload, Some(opcoes_de_publicacao(max_items)))
}

/// Monta o `<pubsub>` de publish de um payload num nó **sem**
/// publish-options: a forma da republicação pós-`conflict`.
fn publicar_sem_opcoes(no: String, payload: Element) -> Element {
    publicar_interno(no, payload, None)
}

fn publicar_interno(no: String, payload: Element, opcoes: Option<Element>) -> Element {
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
    if let Some(opcoes) = opcoes {
        pubsub.append_child(opcoes);
    }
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
    let mut campo =
        Element::builder("field", NS_XDATA).attr(xml_ncname!("var").to_owned(), var.to_owned());
    if let Some(tipo) = tipo {
        campo = campo.attr(xml_ncname!("type").to_owned(), tipo.to_owned());
    }
    let mut campo = campo.build();
    campo.append_child(valor_el);
    campo
}
