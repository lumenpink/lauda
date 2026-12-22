//! A costura de canal (spec de implementação do lauda#269,
//! decisão 2): o transporte não abre socket. Quem sabe abrir um
//! WebSocket de verdade é a plataforma — no navegador, o `WebSocket`
//! via web-sys dirigido pela casca; fora dele, um cliente nativo que
//! mora fora do núcleo. Aqui dentro só existe a forma do canal.

use crate::porta::ErroTransporte;

/// Um canal orientado a mensagem de texto inteira: a forma do
/// WebSocket e do framing da RFC 7395, onde cada mensagem carrega um
/// elemento completo.
///
/// `async fn` em trait pelo mesmo motivo da porta de transporte
/// (`porta::TransporteXmpp`): implementações só desta casa, futuros
/// dirigidos pelo executor da borda, sem impor `Send`.
#[allow(async_fn_in_trait)]
pub trait CanalMensagens {
    /// Envia uma mensagem de texto (um elemento serializado).
    async fn enviar(&mut self, texto: String) -> Result<(), ErroTransporte>;

    /// A próxima mensagem de texto, ou `None` se o canal fechou.
    async fn receber(&mut self) -> Option<String>;

    /// Fecha o canal.
    async fn fechar(&mut self);
}

/// Fábrica de canais: cada `conectar` do transporte pede um canal
/// novo, o que torna a reconexão uma segunda chamada à mesma porta.
#[allow(async_fn_in_trait)]
pub trait FabricaCanal {
    /// O canal que esta fábrica produz.
    type Canal: CanalMensagens;

    /// Abre um canal pro endpoint dado. Erros de abertura já nascem
    /// classificados nos estágios da porta (`Dns`,
    /// `WebSocketRecusado`, `Tls`): quem abre é quem viu o erro.
    async fn abrir(&mut self, endpoint: &str) -> Result<Self::Canal, ErroTransporte>;
}
