//! `cochicho-core`: o núcleo do Cochicho, cliente XMPP completo
//! (spec de desenho em `docs/dev/cochicho-core.md` do repo).
//!
//! Núcleo puro: sem runtime async concreto, sem rede, sem DOM — o
//! ambiente entra pelas portas. Esta primeira entrega é a **porta de
//! transporte** do modo direto (lauda#269): o contrato em nível de
//! stanza ([`porta`]), a costura de canal com a plataforma
//! ([`canal`]) e o transporte XMPP sobre WebSocket RFC 7395 com SASL
//! SCRAM e bind ([`transporte_ws`]).

pub mod canal;
pub mod omemo;
pub mod porta;
pub mod transporte_ws;

pub use canal::{CanalMensagens, FabricaCanal};
pub use omemo::{Confianca, DispositivoOmemo, ErroOmemo, Fingerprint, StoreMemoria};
pub use porta::{ConfigConexao, ErroTransporte, EventoFio, NonzaSm, RetomadaSm, TransporteXmpp};
pub use transporte_ws::TransporteWebSocket;
