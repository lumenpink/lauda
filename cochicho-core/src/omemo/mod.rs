//! O device OMEMO local do modo direto (spec de desenho,
//! §5.3): identidade, prekeys, sessões e fan-out multi-device
//! sobre a cripto validada do spike (dziber-omemo, perfil legado
//! XEP-0384 0.3.0), com persistência pela porta de store e
//! fingerprints pra superfície da casca. Spec de implementação:
//! `docs/specs/270-device-omemo-local-spec.md`.

pub mod pep;

mod dispositivo;
mod fronteira;
mod store_memoria;

pub use dispositivo::{
    Cobertura, Confianca, DispositivoOmemo, ErroOmemo, Fingerprint, ParDispositivo,
};
pub use store_memoria::StoreMemoria;
