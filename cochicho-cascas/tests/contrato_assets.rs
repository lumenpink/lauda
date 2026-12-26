//! O contrato dos artefatos de embalagem (spec do lauda#273,
//! decisões 3, 5 e 7): as páginas, o carregador, o manifesto e
//! o service worker que a crate serve dizem exatamente o que a
//! lógica promete — um componente só, um protocolo só, um
//! esqueleto só.

use std::path::PathBuf;

use cochicho_cascas::contrato::{ARQUIVO_BUNDLE, CHAMADA_MONTAGEM, OBJETO_CARREGADOR};
use cochicho_cascas::pwa::{ConfigPwa, ESQUELETO, NOME_CACHE, manifesto};

fn asset(caminho: &str) -> String {
    let raiz = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets");
    std::fs::read_to_string(raiz.join(caminho))
        .unwrap_or_else(|e| panic!("asset {caminho} ilegível: {e}"))
}

#[test]
fn manifesto_servido_e_o_gerado() {
    let servido: serde_json::Value =
        serde_json::from_str(&asset("manifest.webmanifest")).expect("manifesto servido é JSON");
    let gerado: serde_json::Value =
        serde_json::from_str(&manifesto(&ConfigPwa::padrao())).expect("manifesto gerado é JSON");
    assert_eq!(servido, gerado);
}

#[test]
fn service_worker_segue_o_contrato_do_esqueleto() {
    let sw = asset("sw.js");
    // O nome do cache é o do contrato, versionado.
    assert!(sw.contains(NOME_CACHE), "sw.js sem o nome do cache");
    // Todo caminho do esqueleto é servido do cache…
    for caminho in ESQUELETO {
        assert!(sw.contains(caminho), "sw.js sem o caminho {caminho}");
    }
    // …e a estratégia está declarada no próprio arquivo: o que
    // não é esqueleto é rede-sempre.
    assert!(
        sw.contains("rede-sempre"),
        "sw.js sem a declaração rede-sempre"
    );
}

#[test]
fn paginas_montam_pelo_contrato_unico() {
    // Autônoma e iframe chamam a montagem na forma exata do
    // contrato, sobre o mesmo bundle.
    for pagina in ["autonomo.html", "iframe.html"] {
        let html = asset(pagina);
        assert!(html.contains(ARQUIVO_BUNDLE), "{pagina} sem o bundle");
        assert!(
            html.contains(CHAMADA_MONTAGEM),
            "{pagina} sem a chamada de montagem"
        );
        assert!(
            html.contains(r#"id="cochicho""#),
            "{pagina} sem o elemento de montagem"
        );
    }
    // O carregador in-page expõe o objeto do anfitrião e, por
    // dentro, executa a mesma chamada.
    let carregador = asset("embutido.js");
    assert!(
        carregador.contains(OBJETO_CARREGADOR),
        "embutido.js sem o objeto do carregador"
    );
    assert!(
        carregador.contains(CHAMADA_MONTAGEM),
        "embutido.js sem a chamada de montagem"
    );
}

#[test]
fn autonoma_liga_manifesto_e_service_worker() {
    let html = asset("autonomo.html");
    assert!(
        html.contains(r#"rel="manifest""#),
        "autonomo.html sem o link do manifesto"
    );
    assert!(
        html.contains("manifest.webmanifest"),
        "autonomo.html sem o manifesto"
    );
    assert!(
        html.contains("serviceWorker"),
        "autonomo.html sem o registro do service worker"
    );
    assert!(html.contains("sw.js"), "autonomo.html sem o sw.js");
    // A casca autônoma pede o armazenamento persistente (§8.3).
    assert!(
        html.contains("storage.persist"),
        "autonomo.html sem o pedido de persistência"
    );
}

#[test]
fn iframe_fala_postmessage_e_pede_concessao_no_gesto() {
    let html = asset("iframe.html");
    // A integração com a página é só postMessage.
    assert!(
        html.contains(r#"addEventListener("message""#),
        "iframe.html sem escutar message"
    );
    assert!(html.contains("postMessage"), "iframe.html sem postMessage");
    // O fluxo do estudo: consultar o acesso e pedir a concessão
    // no gesto da usuária.
    assert!(
        html.contains("hasStorageAccess"),
        "iframe.html sem hasStorageAccess"
    );
    assert!(
        html.contains("requestStorageAccess"),
        "iframe.html sem requestStorageAccess"
    );
}

#[test]
fn pagina_de_demonstracao_monta_as_tres_embalagens() {
    let html = asset("anfitriao.html");
    // O iframe, servido da origem do Cochicho…
    assert!(html.contains("<iframe"), "anfitriao.html sem o iframe");
    assert!(
        html.contains("iframe.html"),
        "anfitriao.html sem a página do iframe"
    );
    // …o in-page, pelo carregador…
    assert!(
        html.contains("embutido.js"),
        "anfitriao.html sem o carregador"
    );
    assert!(
        html.contains(OBJETO_CARREGADOR),
        "anfitriao.html sem chamar o carregador"
    );
    // …e a autônoma, linkada como PWA.
    assert!(
        html.contains("autonomo.html"),
        "anfitriao.html sem a autônoma"
    );
    // A matriz de confiança acompanha as embalagens (§10).
    assert!(
        html.contains("janela"),
        "anfitriao.html sem a linha do iframe na matriz"
    );
    assert!(
        html.contains("anfitrião"),
        "anfitriao.html sem a matriz de confiança"
    );
}

#[test]
fn icones_do_manifesto_existem() {
    let raiz = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets");
    for icone in ["icones/cochicho-192.png", "icones/cochicho-512.png"] {
        let bytes = std::fs::read(raiz.join(icone))
            .unwrap_or_else(|e| panic!("ícone {icone} ilegível: {e}"));
        // Assinatura PNG: os arquivos são imagens de verdade,
        // não caminhos prometidos.
        assert!(
            bytes.starts_with(&[0x89, b'P', b'N', b'G']),
            "{icone} não é PNG"
        );
    }
}
