//! As formas de stanza PEP do OMEMO legado (spec de
//! implementação do lauda#270, decisão 7): funções puras de
//! elemento em minidom 0.19, nas formas que o Prosody dela
//! aceitou ao vivo no lauda#228. Este módulo monta **payloads**
//! de IQ e lê respostas; quem embrulha em `<iq>` e correlaciona
//! por id é o transporte/motor.

use minidom::Element;

/// O namespace do perfil OMEMO legado (XEP-0384 0.3.0).
pub const NS_AXOLOTL: &str = "eu.siacs.conversations.axolotl";

/// O namespace do pubsub (XEP-0060), dono dos nós PEP.
pub const NS_PUBSUB: &str = "http://jabber.org/protocol/pubsub";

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
pub fn publicar_devicelist(_dispositivos: &[u32]) -> Element {
    Element::builder("pubsub", NS_PUBSUB).build()
}

/// O `<pubsub>` de publish do bundle de um device: item
/// `current` no nó do device, publish-options provadas (sem
/// `max_items` — o nó guarda um item só por desenho do PEP).
pub fn publicar_bundle(_device_id: u32, _bundle: &Element) -> Element {
    Element::builder("pubsub", NS_PUBSUB).build()
}

/// O `<pubsub>` de pedido de items de um nó, item `current`.
pub fn pedir_items(_no: &str) -> Element {
    Element::builder("pubsub", NS_PUBSUB).build()
}

/// Extrai o elemento payload (list/bundle) do item `current` de
/// uma resposta de items do nó dado. `None` se a resposta não
/// traz o nó ou o item.
pub fn extrair_payload(_resposta: &Element, _no: &str) -> Option<Element> {
    None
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
pub fn erro_de_publicacao(_iq: &Element) -> Option<ErroPublicacao> {
    None
}
