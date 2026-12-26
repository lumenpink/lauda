//! `cochicho-core`: o núcleo do Cochicho, cliente XMPP completo
//! (spec de desenho em `docs/dev/cochicho-core.md` do repo).
//!
//! Núcleo puro: sem runtime async concreto, sem rede, sem DOM — o
//! ambiente entra pelas portas. As entregas: a **porta de
//! transporte** do modo direto (lauda#269) — o contrato em nível de
//! stanza ([`porta`]), a costura de canal com a plataforma
//! ([`canal`]) e o transporte XMPP sobre WebSocket RFC 7395 com SASL
//! SCRAM e bind ([`transporte_ws`]). Sobre ela, a **porta de sessão**
//! (lauda#272): o contrato em nível de conversa que os dois modos
//! dividem e a casca consome ([`sessao`]), com o dublê em memória
//! ([`sessao_memoria`]). E o **adaptador Sereno** (lauda#271): os
//! tipos de fio da API do bouncer ([`sereno`]) e o cliente dela
//! sobre a porta HTTP ([`adaptador_sereno`]). E a **descoberta de
//! endpoint via host-meta** (lauda#279, [`descoberta`]), o passo da
//! casca que resolve a URL WebSocket do domínio antes de conectar.

pub mod adaptador_sereno;
pub mod canal;
pub mod descoberta;
pub mod porta;
pub mod sereno;
pub mod sessao;
pub mod sessao_memoria;
pub mod transporte_ws;

pub use adaptador_sereno::{
    AnalisadorSse, CanalTextos, ClienteSereno, ConfigSereno, ErroApi, ErroHttp, ErroSereno,
    EventoCruSse, EventoSessao, MetodoHttp, PedidoHttp, PortaHttp, RespostaFluxo, RespostaHttp,
};
pub use canal::{CanalMensagens, FabricaCanal};
pub use descoberta::{
    EndpointDescoberto, ErroBusca, ErroDescoberta, FormatoDocumento, PortaBusca, RespostaBusca,
    descobrir_endpoint,
};
pub use porta::{ConfigConexao, ErroTransporte, EventoFio, NonzaSm, RetomadaSm, TransporteXmpp};
pub use sessao_memoria::SessaoMemoria;
pub use transporte_ws::TransporteWebSocket;
