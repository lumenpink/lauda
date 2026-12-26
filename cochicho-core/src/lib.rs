//! `cochicho-core`: o núcleo do Cochicho, cliente XMPP completo
//! (spec de desenho em `docs/dev/cochicho-core.md` do repo).
//!
//! Núcleo puro: sem runtime async concreto, sem rede, sem DOM — o
//! ambiente entra pelas portas. Esta primeira entrega é a **porta de
//! transporte** do modo direto (lauda#269): o contrato em nível de
//! stanza ([`porta`]), a costura de canal com a plataforma
//! ([`canal`]) e o transporte XMPP sobre WebSocket RFC 7395 com SASL
//! SCRAM e bind ([`transporte_ws`]). Sobre ela, a **porta de sessão**
//! (lauda#272): o contrato em nível de conversa que os dois modos
//! dividem e a casca consome ([`sessao`]), com o dublê em memória
//! ([`sessao_memoria`]).

pub mod canal;
pub mod porta;
pub mod sessao;
pub mod sessao_memoria;
pub mod transporte_ws;

pub use canal::{CanalMensagens, FabricaCanal};
pub use porta::{ConfigConexao, ErroTransporte, EventoFio, NonzaSm, RetomadaSm, TransporteXmpp};
pub use sessao_memoria::SessaoMemoria;
pub use transporte_ws::TransporteWebSocket;
