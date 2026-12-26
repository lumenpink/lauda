//! A aba do Cochicho no Lauda (lauda#272): a casca que estreia o
//! componente. A aba monta a configuração da casca Lauda — backend
//! direto, credenciais da sessão dela, tema do anfitrião — e entrega
//! o componente sobre a porta de sessão.
//!
//! Nesta rodada a aba nasce em **modo prévia**, dito na própria
//! superfície: a sessão por trás é a `SessaoMemoria` de demonstração.
//! A `SessaoDireta` (motor XMPP + device OMEMO) depende do merge do
//! PR #282 (device do lauda#270) e de ticket próprio do motor; o
//! endpoint explícito da casca vence a descoberta, e a descoberta
//! host-meta em si é o lauda#279 — aqui ela entra pelo ponto de
//! integração (`resolver_endpoint`), sem endpoint presumido.

use cochicho_ui::{
    BackendCochicho, Cochicho, ConfigCochicho, OrigemCredenciais, TemaCasca,
    instantanea_demonstracao, resolver_endpoint,
};
use dioxus::prelude::*;

use crate::domain::session::SessionConfig;
use crate::ui::state::Screen;

/// A configuração da casca Lauda pro componente. A conta exibida é a
/// da sessão de demonstração enquanto a prévia durar; com a
/// `SessaoDireta`, ela passa a ser o JID da sessão real.
fn config_casca(session: &SessionConfig) -> ConfigCochicho {
    let _ = session;
    ConfigCochicho {
        backend: BackendCochicho::Direto { endpoint: None },
        credenciais: OrigemCredenciais::SessaoInjetada,
        tema: TemaCasca {
            rotulo: "lauda".to_string(),
            escuro: false,
        },
        conta: "hi@lumen.pink".to_string(),
    }
}

/// A view da aba: voltar pra caixa de entrada + o componente.
#[component]
pub fn CochichoView(mut screen: Signal<Screen>, session: Signal<SessionConfig>) -> Element {
    let config = config_casca(&session.read());
    // O ponto de integração da descoberta (lauda#279): sem endpoint
    // explícito e sem resultado de descoberta, a resolução nomeia a
    // falta em vez de presumir um caminho — a prévia não conecta.
    let estado_endpoint = match resolver_endpoint(None, None) {
        Ok(resolvido) => format!("endpoint {} ({:?})", resolvido.url, resolvido.origem),
        Err(erro) => format!("endpoint: {erro} — descoberta host-meta é o lauda#279"),
    };
    rsx! {
        div {
            button {
                style: "background: #fff; color: #0a0a0a; border: 2px solid #0a0a0a; padding: 0.4rem 0.8rem; font-weight: bold; cursor: pointer; box-shadow: 2px 2px 0 #0a0a0a; margin-bottom: 1rem;",
                onclick: move |_| screen.set(Screen::Inbox),
                "← VOLTAR"
            }
            p { style: "font-size: 0.8rem; color: #666;", "{estado_endpoint}" }
            Cochicho {
                config,
                instantanea: instantanea_demonstracao(),
                previa: true,
            }
        }
    }
}
