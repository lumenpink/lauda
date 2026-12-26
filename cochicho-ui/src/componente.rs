//! O componente `Cochicho`: a superfície do cliente sobre a porta
//! de sessão — lista de conversas, fio, compositor e o painel de
//! dispositivos/confiança.
//!
//! O componente é função da [`InstantaneaCochicho`] que a casca
//! monta a partir da porta; as interações locais (abrir conversa,
//! eco do envio, marcação de confiança) vivem em sinais e a casca ao
//! vivo as liga às chamadas da porta. Nada aqui conhece transporte,
//! stanza ou OMEMO: só conversa, mensagem, device e confiança.

use std::collections::HashMap;

use cochicho_core::sessao::{
    CorpoMensagem, DispositivoInfo, EstadoConfianca, EstadoConexao, MensagemConversa,
};
use dioxus::prelude::*;
use jid::BareJid;

use crate::{
    ConfigCochicho, InstantaneaCochicho, formatar_fingerprint, texto_modelo_confianca,
};

/// A folha de estilo do componente: grade lista × fio no desktop e
/// uma coluna só no celular, sem estouro horizontal. O tema do
/// anfitrião entra pela classe `cochicho-escuro` no contêiner.
const CSS: &str = "
.cochicho { font-family: inherit; box-sizing: border-box; max-width: 100%; }
.cochicho * { box-sizing: border-box; }
.cochicho-corpo { display: grid; grid-template-columns: 280px minmax(0, 1fr); gap: 1rem; align-items: start; }
@media (max-width: 700px) { .cochicho-corpo { grid-template-columns: minmax(0, 1fr); } }
.cochicho-lista { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 0.4rem; }
.cochicho-conversa { border: 1px solid #999; padding: 0.5rem 0.6rem; cursor: pointer; background: transparent; text-align: left; width: 100%; font: inherit; }
.cochicho-conversa.aberta { border-width: 2px; border-color: currentColor; }
.cochicho-nao-lidas { background: #dc143c; color: #fff; border-radius: 999px; padding: 0 0.45rem; font-size: 0.75rem; font-weight: bold; }
.cochicho-fio { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 0.4rem; align-items: flex-start; }
.cochicho-msg { max-width: 85%; border: 1px solid #999; padding: 0.45rem 0.6rem; overflow-wrap: anywhere; }
.cochicho-msg.propria { align-self: flex-end; background: rgba(127, 127, 127, 0.14); }
.cochicho-msg.ilegivel { font-style: italic; opacity: 0.75; }
.cochicho-hora { display: block; font-size: 0.7rem; opacity: 0.7; margin-top: 0.2rem; }
.cochicho-compositor { display: flex; gap: 0.5rem; margin-top: 0.6rem; }
.cochicho-compositor input { flex: 1; min-width: 0; font: inherit; padding: 0.45rem; }
.cochicho-compositor button { font: inherit; padding: 0.45rem 0.9rem; cursor: pointer; }
.cochicho-fingerprint { font-family: monospace; font-size: 0.78rem; overflow-wrap: anywhere; display: block; margin: 0.2rem 0; }
.cochicho-previa { border: 2px solid #dc143c; color: #dc143c; padding: 0.5rem 0.7rem; font-weight: bold; margin-bottom: 0.8rem; }
.cochicho-escuro { background: #14161a; color: #ececec; }
";

fn rotulo_estado(estado: &EstadoConexao) -> String {
    match estado {
        EstadoConexao::Desconectado => "desconectado".to_owned(),
        EstadoConexao::Conectando => "conectando".to_owned(),
        EstadoConexao::Conectado => "conectado".to_owned(),
        EstadoConexao::Falha { estagio } => format!("falha: {estagio}"),
    }
}

fn rotulo_confianca(estado: EstadoConfianca) -> &'static str {
    match estado {
        EstadoConfianca::NaoVerificado => "não verificado",
        EstadoConfianca::Verificado => "verificado",
        EstadoConfianca::Revogado => "revogado",
    }
}

fn texto_corpo(corpo: &CorpoMensagem) -> String {
    match corpo {
        CorpoMensagem::Texto(texto) => texto.clone(),
        CorpoMensagem::CifradaParaOutroDevice => "cifrada pra outro device".to_owned(),
        CorpoMensagem::Recusada { estagio } => format!("decifragem recusada: {estagio}"),
    }
}

/// Hora `HH:MM` (UTC) a partir dos segundos Unix que o núcleo
/// entrega: o núcleo não formata hora (spec da porta), a casca sim.
fn formatar_hora(instante_unix: i64) -> String {
    let dia = instante_unix.rem_euclid(86_400);
    format!("{:02}:{:02}", dia / 3600, (dia % 3600) / 60)
}

fn chave_dispositivo(d: &DispositivoInfo) -> String {
    format!("{}#{}", d.jid, d.device_id)
}

/// O fio que a superfície mostra pra conversa selecionada: se ela é
/// a conversa aberta da instantânea, o fio é o dela (com os ecos
/// locais); se é outra, só a prévia que a lista conhece — o fio
/// completo de outra conversa é a casca ao vivo quem busca na porta
/// ao abrir. Função pura, separada do componente pra ser testável
/// sem renderizar.
pub fn fio_visivel(
    instantanea: &InstantaneaCochicho,
    selecionada: Option<&BareJid>,
    locais: &[MensagemConversa],
) -> Vec<MensagemConversa> {
    match selecionada {
        Some(id) if instantanea.aberta.as_ref() == Some(id) => locais.to_vec(),
        Some(id) => instantanea
            .conversas
            .iter()
            .find(|c| &c.id == id)
            .and_then(|c| c.ultima.clone())
            .into_iter()
            .collect(),
        None => Vec::new(),
    }
}

/// O componente do Cochicho.
///
/// - `config`: a configuração montada pela casca;
/// - `instantanea`: o retrato da sessão a renderizar;
/// - `previa`: se a casca está em modo prévia (backend ainda não
///   ligado) — a faixa é parte da superfície, não um aviso escondido.
#[component]
pub fn Cochicho(
    config: ConfigCochicho,
    instantanea: InstantaneaCochicho,
    #[props(default = false)] previa: bool,
) -> Element {
    let mut selecionada = use_signal(|| instantanea.aberta.clone());
    let mut mensagens = use_signal(|| instantanea.mensagens.clone());
    let mut rascunho = use_signal(String::new);
    let mut confiancas = use_signal(HashMap::<String, EstadoConfianca>::new);

    let aberta = selecionada.read().clone();
    let fio_visivel = fio_visivel(&instantanea, aberta.as_ref(), &mensagens.read());
    let titulo_aberta = aberta.as_ref().and_then(|id| {
        instantanea
            .conversas
            .iter()
            .find(|c| &c.id == id)
            .map(|c| c.titulo.clone())
    });
    let classe_tema = if config.tema.escuro {
        "cochicho cochicho-escuro"
    } else {
        "cochicho"
    };
    let conta = config.conta.clone();
    let modelo = texto_modelo_confianca(&config.backend);

    rsx! {
        div { class: "{classe_tema}",
            style { "{CSS}" }
            header {
                div {
                    strong { "Cochicho" }
                    span { " — {conta}" }
                }
                div {
                    span { "estado: {rotulo_estado(&instantanea.estado)}" }
                    span { " · tema do anfitrião: {config.tema.rotulo}" }
                }
                p { class: "cochicho-confianca-modelo", "{modelo}" }
            }
            if previa {
                div { class: "cochicho-previa",
                    "PRÉVIA — esta superfície roda sobre uma sessão de demonstração; o backend de verdade chega com o motor de sessão."
                }
            }
            div { class: "cochicho-corpo",
                nav {
                    ul { class: "cochicho-lista",
                        for conversa in instantanea.conversas.iter() {
                            li { key: "{conversa.id}",
                                button {
                                    class: if aberta.as_ref() == Some(&conversa.id) { "cochicho-conversa aberta" } else { "cochicho-conversa" },
                                    onclick: {
                                        let id = conversa.id.clone();
                                        let eh_aberta = instantanea.aberta.as_ref() == Some(&conversa.id);
                                        let mensagens_aberta = instantanea.mensagens.clone();
                                        move |_| {
                                            selecionada.set(Some(id.clone()));
                                            if eh_aberta {
                                                mensagens.set(mensagens_aberta.clone());
                                            }
                                        }
                                    },
                                    strong { "{conversa.titulo}" }
                                    if conversa.sala {
                                        span { " · sala" }
                                    }
                                    if let Some(ultima) = &conversa.ultima {
                                        div { "{texto_corpo(&ultima.corpo)}" }
                                    }
                                    if conversa.nao_lidas > 0 {
                                        span { class: "cochicho-nao-lidas", "{conversa.nao_lidas}" }
                                    }
                                }
                            }
                        }
                    }
                }
                main {
                    if let Some(titulo) = titulo_aberta {
                        h3 { "{titulo}" }
                        ul { class: "cochicho-fio",
                            for mensagem in fio_visivel.iter() {
                                li {
                                    key: "{mensagem.id}",
                                    class: if mensagem.propria { "cochicho-msg propria" } else if matches!(mensagem.corpo, CorpoMensagem::Texto(_)) { "cochicho-msg" } else { "cochicho-msg ilegivel" },
                                    span { "{texto_corpo(&mensagem.corpo)}" }
                                    span { class: "cochicho-hora", "{formatar_hora(mensagem.instante_unix)}" }
                                }
                            }
                        }
                        div { class: "cochicho-compositor",
                            input {
                                value: "{rascunho}",
                                placeholder: "Mensagem…",
                                oninput: move |e| rascunho.set(e.value()),
                            }
                            button {
                                onclick: {
                                    let destino = aberta.clone();
                                    move |_| {
                                        let texto = rascunho.read().clone();
                                        if texto.trim().is_empty() {
                                            return;
                                        }
                                        if let Some(destino) = &destino {
                                            let de: BareJid = conta.parse().unwrap_or_else(|_| destino.clone());
                                            let (instante, total) = {
                                                let fio = mensagens.read();
                                                (
                                                    fio.last().map(|m| m.instante_unix + 1).unwrap_or(0),
                                                    fio.len(),
                                                )
                                            };
                                            mensagens.write().push(cochicho_core::sessao::MensagemConversa {
                                                id: format!("local-ui-{total}"),
                                                de,
                                                propria: true,
                                                corpo: CorpoMensagem::Texto(texto),
                                                instante_unix: instante,
                                            });
                                        }
                                        rascunho.set(String::new());
                                    }
                                },
                                "Enviar"
                            }
                        }
                    } else {
                        p { "Escolha uma conversa." }
                    }
                    section { class: "cochicho-confianca",
                        h4 { "Dispositivos e confiança" }
                        p { "Confira o fingerprint por outro canal antes de marcar como verificado." }
                        ul { class: "cochicho-lista",
                            for dispositivo in instantanea.dispositivos.iter().chain(instantanea.proprios_dispositivos.iter()) {
                                {
                                    let chave = chave_dispositivo(dispositivo);
                                    let vigente = confiancas
                                        .read()
                                        .get(&chave)
                                        .copied()
                                        .unwrap_or(dispositivo.confianca);
                                    let chave_v = chave.clone();
                                    let chave_r = chave.clone();
                                    rsx! {
                                        li { key: "{chave}",
                                            div {
                                                strong { "{dispositivo.jid}" }
                                                span { " · device {dispositivo.device_id}" }
                                                if dispositivo.proprio {
                                                    span { " · deste navegador/conta" }
                                                }
                                            }
                                            span { class: "cochicho-fingerprint", "{formatar_fingerprint(&dispositivo.fingerprint)}" }
                                            span { "confiança: {rotulo_confianca(vigente)}" }
                                            if !dispositivo.proprio {
                                                div {
                                                    button {
                                                        onclick: move |_| {
                                                            confiancas.write().insert(chave_v.clone(), EstadoConfianca::Verificado);
                                                        },
                                                        "Marcar verificado"
                                                    }
                                                    button {
                                                        onclick: move |_| {
                                                            confiancas.write().insert(chave_r.clone(), EstadoConfianca::Revogado);
                                                        },
                                                        "Revogar"
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
