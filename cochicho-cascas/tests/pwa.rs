//! A embalagem PWA (spec do lauda#273, decisão 7): manifesto
//! gerado por função pura e o contrato do esqueleto.

use cochicho_cascas::pwa::{ConfigPwa, ESQUELETO, NOME_CACHE, manifesto};

#[test]
fn manifesto_padrao_e_o_do_cochicho() {
    let texto = manifesto(&ConfigPwa::padrao());
    let valor: serde_json::Value = serde_json::from_str(&texto).expect("manifesto é JSON");
    assert_eq!(valor["name"], "Cochicho");
    assert_eq!(valor["short_name"], "Cochicho");
    assert_eq!(valor["display"], "standalone");
    // start_url e scope na raiz da origem do Cochicho: o
    // manifesto não amarra a casca a um caminho de deploy.
    assert_eq!(valor["start_url"], "/");
    assert_eq!(valor["scope"], "/");
}

#[test]
fn manifesto_declara_os_dois_icones() {
    let texto = manifesto(&ConfigPwa::padrao());
    let valor: serde_json::Value = serde_json::from_str(&texto).expect("manifesto é JSON");
    let icones = valor["icons"].as_array().expect("icons é lista");
    let srcs: Vec<&str> = icones.iter().filter_map(|i| i["src"].as_str()).collect();
    assert!(srcs.contains(&"/icones/cochicho-192.png"), "{srcs:?}");
    assert!(srcs.contains(&"/icones/cochicho-512.png"), "{srcs:?}");
    let tamanhos: Vec<&str> = icones.iter().filter_map(|i| i["sizes"].as_str()).collect();
    assert!(tamanhos.contains(&"192x192"), "{tamanhos:?}");
    assert!(tamanhos.contains(&"512x512"), "{tamanhos:?}");
}

#[test]
fn esqueleto_e_so_o_esqueleto() {
    assert_eq!(NOME_CACHE, "cochicho-casca-v1");
    // O esqueleto é a casca e o bundle — nada de conversa,
    // nada de API.
    for esperado in [
        "/",
        "/autonomo.html",
        "/iframe.html",
        "/manifest.webmanifest",
        "/cochicho.js",
        "/cochicho_bg.wasm",
        "/icones/cochicho-192.png",
        "/icones/cochicho-512.png",
    ] {
        assert!(ESQUELETO.contains(&esperado), "{esperado}");
    }
    for proibido in ["/api", "/xmpp", "/conversas"] {
        assert!(!ESQUELETO.contains(&proibido), "{proibido}");
    }
}
