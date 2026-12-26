//! `cochicho-cascas`: a lógica das cascas do Cochicho (spec de
//! implementação do lauda#273 sobre a spec de desenho do lauda#268).
//!
//! A crate é a borda: ela **não** conhece Dioxus nem DOM. O que ela
//! guarda é a parte das cascas que é decisão — a política de cada
//! embalagem (credencial, armazenamento, promessa de device), o
//! protocolo `postMessage` com o anfitrião, o contrato de injeção
//! de credenciais e os artefatos de embalagem (manifesto, service
//! worker, páginas) — tudo puro e testável sem navegador. O
//! componente `cochicho-ui` entra pelo contrato de montagem
//! ([`contrato`]), nunca por dependência de código: é o que faz as
//! três embalagens dividirem um componente só, sem fork.

pub mod casca;
pub mod contrato;
pub mod injecao;
pub mod protocolo;
pub mod pwa;
