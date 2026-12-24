//! A fronteira minidom 0.18 × 0.19 (spec de implementação do
//! lauda#270, decisão 4): a dziber pinou o 0.18, o núcleo usa o
//! 0.19, e a conversão entre as duas `Element` — por serialização,
//! o expediente provado do spike — vive **só aqui**. Nenhum tipo
//! 0.18 cruza a superfície do módulo `omemo`.

use minidom::Element as ElementNucleo;
use minidom18::Element as ElementDziber;

use super::dispositivo::ErroOmemo;

/// Serializa um elemento do núcleo (0.19) e faz o parse como
/// elemento da dziber (0.18).
// O consumidor é o device, que entra na ph5; na ph4 (stub) as
// duas conversões ainda não têm chamada.
#[allow(dead_code)]
pub(crate) fn para_dziber(el: &ElementNucleo) -> Result<ElementDziber, ErroOmemo> {
    let texto = String::from(el);
    texto
        .parse::<ElementDziber>()
        .map_err(|e| ErroOmemo::FormatoInvalido(format!("elemento pro 0.18: {e}")))
}

/// Serializa um elemento da dziber (0.18) e faz o parse como
/// elemento do núcleo (0.19).
#[allow(dead_code)]
pub(crate) fn para_nucleo(el: &ElementDziber) -> Result<ElementNucleo, ErroOmemo> {
    let texto = String::from(el);
    texto
        .parse::<ElementNucleo>()
        .map_err(|e| ErroOmemo::FormatoInvalido(format!("elemento pro 0.19: {e}")))
}
