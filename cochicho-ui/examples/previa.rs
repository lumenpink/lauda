//! Prévia SSR do componente `Cochicho`: renderiza a mesma árvore
//! que a casca monta, sobre a sessão de demonstração, e escreve uma
//! página HTML completa no caminho dado (padrão:
//! `/tmp/cochicho-previa.html`). É o instrumento da inspeção visual
//! do lauda#272 — o que se vê aqui é o componente, não uma maquete.

use cochicho_ui::{
    BackendCochicho, Cochicho, ConfigCochicho, OrigemCredenciais, TemaCasca,
    instantanea_demonstracao,
};
use dioxus::prelude::*;

#[component]
fn Palco() -> Element {
    rsx! {
        Cochicho {
            config: ConfigCochicho {
                backend: BackendCochicho::Direto { endpoint: None },
                credenciais: OrigemCredenciais::SessaoInjetada,
                tema: TemaCasca {
                    rotulo: "lauda".to_owned(),
                    escuro: false,
                },
                conta: "hi@lumen.pink".to_owned(),
            },
            instantanea: instantanea_demonstracao(),
            previa: true,
        }
    }
}

fn main() {
    let destino = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "/tmp/cochicho-previa.html".to_owned());
    let mut dom = VirtualDom::new(Palco);
    dom.rebuild_in_place();
    let corpo = dioxus_ssr::render(&dom);
    let pagina = format!(
        "<!DOCTYPE html>\n<html lang=\"pt-BR\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<title>Cochicho — prévia</title>\n</head>\n<body style=\"margin:0; padding:1rem; font-family: monospace; background:#f4efe6; color:#0a0a0a;\">\n{corpo}\n</body>\n</html>\n"
    );
    std::fs::write(&destino, pagina).expect("escrever a prévia");
    println!("{destino}");
}
