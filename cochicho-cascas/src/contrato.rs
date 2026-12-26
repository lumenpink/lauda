//! O contrato de montagem único das três embalagens (spec de
//! implementação do lauda#273, decisão 3): o mesmo bundle, a
//! mesma entrada, o mesmo elemento. As páginas e o carregador
//! referenciam estas constantes — e a suíte de contrato confere
//! que referenciam **identicamente**, pra "o mesmo componente sem
//! fork" ser um fato mecânico, não uma intenção.

/// O arquivo do bundle do componente (o artefato do `cochicho-ui`
/// compilado pra web, servido da origem do Cochicho).
pub const ARQUIVO_BUNDLE: &str = "cochicho.js";

/// O módulo WASM que acompanha o bundle.
pub const ARQUIVO_BUNDLE_WASM: &str = "cochicho_bg.wasm";

/// O objeto global que o bundle expõe.
pub const OBJETO_GLOBAL: &str = "Cochicho";

/// O id do elemento onde o componente monta, em qualquer página.
pub const ID_ELEMENTO: &str = "cochicho";

/// A chamada de montagem, na forma exata que as embalagens
/// executam: monta o componente no elemento padrão, com a
/// configuração que a casca montou (spec de desenho, §3.2).
pub const CHAMADA_MONTAGEM: &str =
    "Cochicho.montar(document.getElementById('cochicho'), config)";

/// O objeto global do carregador in-page (o que o anfitrião
/// inclui e chama; por dentro, ele executa a
/// [`CHAMADA_MONTAGEM`]).
pub const OBJETO_CARREGADOR: &str = "CochichoEmbutido";
