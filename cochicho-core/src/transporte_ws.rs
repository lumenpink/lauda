//! O transporte direto: XMPP sobre WebSocket (RFC 7395) com SASL
//! SCRAM e bind, sobre a costura de canal. A negociação de stream, as
//! features e o framing vivem aqui; o SM é do motor — este módulo só
//! executa o handshake de retomada no `conectar` e entrega as nonzas
//! tipadas (spec de implementação do lauda#269, decisão 3).

use jid::FullJid;
use minidom::Element;

use crate::canal::FabricaCanal;
use crate::porta::{ConfigConexao, ErroTransporte, EventoFio, TransporteXmpp};

/// Transporte WebSocket genérico sobre a fábrica de canais da
/// plataforma.
pub struct TransporteWebSocket<F> {
    #[allow(dead_code)]
    fabrica: F,
}

impl<F: FabricaCanal> TransporteWebSocket<F> {
    /// Cria o transporte sobre a fábrica dada. Nenhum canal é aberto
    /// até o primeiro `conectar`.
    pub fn new(fabrica: F) -> Self {
        TransporteWebSocket { fabrica }
    }
}

impl<F: FabricaCanal> TransporteXmpp for TransporteWebSocket<F> {
    async fn conectar(&mut self, _cfg: &ConfigConexao) -> Result<FullJid, ErroTransporte> {
        Err(ErroTransporte::Protocolo(
            "transporte ainda não implementado".to_owned(),
        ))
    }

    async fn enviar(&mut self, _stanza: Element) -> Result<(), ErroTransporte> {
        Err(ErroTransporte::CanalFechado)
    }

    async fn proximo(&mut self) -> EventoFio {
        EventoFio::Caiu(ErroTransporte::Protocolo(
            "transporte ainda não implementado".to_owned(),
        ))
    }

    async fn fechar(&mut self) {}
}
