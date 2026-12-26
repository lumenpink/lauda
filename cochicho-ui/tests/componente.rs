//! Suíte do `cochicho-ui`: precedência de endpoint, modelo de
//! confiança, formatação de fingerprint e a renderização SSR do
//! componente (lista, fio, fingerprints, confiança, ilegível).

use std::str::FromStr;

use cochicho_core::sessao::{
    Conversa, CorpoMensagem, DispositivoInfo, EstadoConexao, EstadoConfianca, MensagemConversa,
};
use cochicho_ui::{
    BackendCochicho, Cochicho, ConfigCochicho, ErroEndpoint, InstantaneaCochicho,
    OrigemCredenciais, OrigemEndpoint, TemaCasca, fio_visivel, formatar_fingerprint,
    instantanea_demonstracao, resolver_endpoint, texto_modelo_confianca,
};
use dioxus::prelude::*;
use jid::BareJid;

fn jid(s: &str) -> BareJid {
    BareJid::from_str(s).expect("jid válido")
}

#[test]
fn explicito_vence_a_descoberta() {
    let r = resolver_endpoint(
        Some("wss://explicito.example/xmpp"),
        Some("wss://descoberto.example/xmpp"),
    )
    .expect("resolve");
    assert_eq!(r.url, "wss://explicito.example/xmpp");
    assert_eq!(r.origem, OrigemEndpoint::Explicita);
}

#[test]
fn descoberta_quando_nao_ha_explicito() {
    let r = resolver_endpoint(None, Some("wss://descoberto.example/xmpp")).expect("resolve");
    assert_eq!(r.origem, OrigemEndpoint::Descoberta);
}

#[test]
fn sem_nenhum_dos_dois_e_erro_nomeado() {
    assert_eq!(
        resolver_endpoint(None, None),
        Err(ErroEndpoint::SemEndpoint)
    );
}

#[test]
fn modelo_de_confianca_diz_quem_cifra() {
    let direto = texto_modelo_confianca(&BackendCochicho::Direto { endpoint: None });
    assert!(direto.contains("navegador"), "direto: {direto}");
    let sereno = texto_modelo_confianca(&BackendCochicho::Sereno {
        url_api: "https://sereno.example".to_owned(),
    });
    assert!(sereno.contains("Sereno"), "sereno: {sereno}");
    assert_ne!(direto, sereno);
}

#[test]
fn fingerprint_em_blocos_de_oito() {
    let bruto = "0123456789abcdef".repeat(4);
    assert_eq!(
        formatar_fingerprint(&bruto),
        "01234567 89ABCDEF 01234567 89ABCDEF 01234567 89ABCDEF 01234567 89ABCDEF"
    );
}

fn instantanea() -> InstantaneaCochicho {
    InstantaneaCochicho {
        estado: EstadoConexao::Conectado,
        conversas: vec![Conversa {
            id: jid("lab@lumen.pink"),
            titulo: "Laboratório".to_owned(),
            sala: false,
            ultima: None,
            nao_lidas: 2,
        }],
        aberta: Some(jid("lab@lumen.pink")),
        mensagens: vec![
            MensagemConversa {
                id: "m1".to_owned(),
                de: jid("lab@lumen.pink"),
                propria: false,
                corpo: CorpoMensagem::Texto("oi, chegou?".to_owned()),
                instante_unix: 1_766_000_000,
            },
            MensagemConversa {
                id: "m2".to_owned(),
                de: jid("hi@lumen.pink"),
                propria: true,
                corpo: CorpoMensagem::Texto("chegou sim".to_owned()),
                instante_unix: 1_766_000_060,
            },
            MensagemConversa {
                id: "m3".to_owned(),
                de: jid("lab@lumen.pink"),
                propria: false,
                corpo: CorpoMensagem::CifradaParaOutroDevice,
                instante_unix: 1_766_000_120,
            },
        ],
        dispositivos: vec![DispositivoInfo {
            jid: jid("lab@lumen.pink"),
            device_id: 4326,
            fingerprint: "0123456789abcdef".repeat(4),
            confianca: EstadoConfianca::NaoVerificado,
            proprio: false,
        }],
        proprios_dispositivos: vec![DispositivoInfo {
            jid: jid("hi@lumen.pink"),
            device_id: 23101,
            fingerprint: "fedcba9876543210".repeat(4),
            confianca: EstadoConfianca::Verificado,
            proprio: true,
        }],
    }
}

fn config() -> ConfigCochicho {
    ConfigCochicho {
        backend: BackendCochicho::Direto {
            endpoint: Some("wss://xmpp.lumen.pink:5281/xmpp-websocket".to_owned()),
        },
        credenciais: OrigemCredenciais::SessaoInjetada,
        tema: TemaCasca {
            rotulo: "lauda".to_owned(),
            escuro: false,
        },
        conta: "hi@lumen.pink".to_owned(),
    }
}

#[component]
fn Palco(previa: bool) -> Element {
    rsx! {
        Cochicho {
            config: config(),
            instantanea: instantanea(),
            previa,
        }
    }
}

fn renderizar(previa: bool) -> String {
    let mut dom = VirtualDom::new_with_props(Palco, PalcoProps { previa });
    dom.rebuild_in_place();
    dioxus_ssr::render(&dom)
}

#[test]
fn render_traz_lista_fio_e_estado() {
    let html = renderizar(false);
    assert!(html.contains("Laboratório"), "{html}");
    assert!(html.contains("oi, chegou?"), "{html}");
    assert!(html.contains("chegou sim"), "{html}");
    assert!(html.contains("conectado"), "{html}");
    assert!(html.contains("cifrada pra outro device"), "{html}");
}

#[test]
fn render_traz_fingerprints_e_confianca() {
    let html = renderizar(false);
    assert!(html.contains("01234567 89ABCDEF"), "{html}");
    assert!(html.contains("FEDCBA98 76543210"), "{html}");
    assert!(html.contains("não verificado"), "{html}");
    assert!(html.contains("verificado"), "{html}");
    assert!(html.contains("navegador"), "{html}");
}

#[test]
fn demonstracao_abre_a_conversa_um_a_um_nao_a_sala() {
    let inst = instantanea_demonstracao();
    assert_eq!(inst.aberta, Some(jid("lab@lumen.pink")));
    assert_eq!(inst.mensagens.len(), 3);
    assert_eq!(inst.dispositivos.len(), 1);
    assert_eq!(inst.proprios_dispositivos.len(), 1);
}

#[test]
fn fio_visivel_da_aberta_e_o_fio_dela() {
    let inst = instantanea();
    let locais = inst.mensagens.clone();
    let fio = fio_visivel(&inst, Some(&jid("lab@lumen.pink")), &locais);
    assert_eq!(fio, locais);
}

#[test]
fn fio_visivel_de_outra_conversa_e_so_a_previa_dela() {
    let mut inst = instantanea();
    inst.conversas.push(Conversa {
        id: jid("geral@conference.lumen.pink"),
        titulo: "Sala geral".to_owned(),
        sala: true,
        ultima: Some(MensagemConversa {
            id: "s1".to_owned(),
            de: jid("lab@lumen.pink"),
            propria: false,
            corpo: CorpoMensagem::Texto("prévia da sala".to_owned()),
            instante_unix: 1_765_999_000,
        }),
        nao_lidas: 0,
    });
    let fio = fio_visivel(
        &inst,
        Some(&jid("geral@conference.lumen.pink")),
        &inst.mensagens.clone(),
    );
    assert_eq!(fio.len(), 1);
    assert_eq!(fio[0].id, "s1");
}

#[test]
fn fio_visivel_sem_selecao_e_vazio() {
    let inst = instantanea();
    assert!(fio_visivel(&inst, None, &inst.mensagens).is_empty());
}

#[test]
fn previa_e_dita_na_superficie() {
    let html = renderizar(true);
    assert!(html.contains("PRÉVIA"), "{html}");
    let sem_previa = renderizar(false);
    assert!(!sem_previa.contains("PRÉVIA"), "{sem_previa}");
}
