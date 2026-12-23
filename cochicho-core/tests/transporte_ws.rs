//! Suíte do transporte direto contra o servidor XMPP falso
//! (harness em `comum`): framing RFC 7395, SASL SCRAM de verdade,
//! bind, SM (XEP-0198) e reconexão com retomada.

mod comum;

use std::str::FromStr;

use cochicho_core::{
    ConfigConexao, ErroTransporte, EventoFio, NonzaSm, RetomadaSm, TransporteWebSocket,
    TransporteXmpp,
};
use comum::{ConfigServidorFalso, cenario, executar};
use jid::{BareJid, FullJid};
use minidom::Element;
use rxml::xml_ncname;

const NS_SM: &str = "urn:xmpp:sm:3";
const NS_CLIENT: &str = "jabber:client";

fn config() -> ConfigConexao {
    ConfigConexao {
        jid: BareJid::from_str("lab@lumen.pink").expect("jid válido"),
        senha: "senha-da-lab".to_owned(),
        endpoint: "wss://lumen.pink/xmpp-websocket".to_owned(),
        recurso: Some("cochicho-teste".to_owned()),
        retomada: None,
    }
}

fn elemento_enable() -> Element {
    Element::builder("enable", NS_SM)
        .attr(xml_ncname!("resume").to_owned(), "true")
        .build()
}

fn elemento_mensagem(texto: &str) -> Element {
    let corpo = Element::builder("body", NS_CLIENT).append(texto).build();
    Element::builder("message", NS_CLIENT)
        .attr(xml_ncname!("to").to_owned(), "spike@lumen.pink")
        .attr(xml_ncname!("type").to_owned(), "chat")
        .append(corpo)
        .build()
}

fn elemento_r() -> Element {
    Element::builder("r", NS_SM).build()
}

#[test]
fn conecta_com_scram_sha256_e_bind_com_recurso_pedido() {
    let (fabrica, servidor) = cenario(ConfigServidorFalso::default());
    let mut transporte = TransporteWebSocket::new(fabrica);
    let jid = executar(transporte.conectar(&config())).expect("conexão deve completar");
    assert_eq!(
        jid,
        FullJid::from_str("lab@lumen.pink/cochicho-teste").expect("jid válido")
    );
    let srv = servidor.borrow();
    assert_eq!(
        srv.ultimo_endpoint.as_deref(),
        Some("wss://lumen.pink/xmpp-websocket")
    );
    assert_eq!(srv.aberturas, 1);
}

#[test]
fn conecta_sem_recurso_usa_o_alocado_pelo_servidor() {
    let (fabrica, _servidor) = cenario(ConfigServidorFalso::default());
    let mut transporte = TransporteWebSocket::new(fabrica);
    let mut cfg = config();
    cfg.recurso = None;
    let jid = executar(transporte.conectar(&cfg)).expect("conexão deve completar");
    assert_eq!(
        jid,
        FullJid::from_str("lab@lumen.pink/recurso-do-servidor").expect("jid válido")
    );
}

#[test]
fn senha_errada_e_recusada_no_sasl_com_a_condition() {
    let (fabrica, _servidor) = cenario(ConfigServidorFalso::default());
    let mut transporte = TransporteWebSocket::new(fabrica);
    let mut cfg = config();
    cfg.senha = "senha-errada".to_owned();
    let erro = executar(transporte.conectar(&cfg)).expect_err("senha errada não conecta");
    match erro {
        ErroTransporte::SaslRecusado(detalhe) => {
            assert!(
                detalhe.contains("not-authorized"),
                "detalhe deve trazer a condition: {detalhe}"
            );
        }
        outra => panic!("esperava SaslRecusado, veio {outra:?}"),
    }
}

#[test]
fn assinatura_do_servidor_errada_e_recusada() {
    let cfg_srv = ConfigServidorFalso {
        adultera_assinatura: true,
        ..ConfigServidorFalso::default()
    };
    let (fabrica, _servidor) = cenario(cfg_srv);
    let mut transporte = TransporteWebSocket::new(fabrica);
    let erro = executar(transporte.conectar(&config()))
        .expect_err("assinatura adulterada não pode virar sucesso");
    // A recusa tem que ser pela assinatura errada depois de
    // decodificar o frame — não pelo "no signature" que era o
    // sintoma do cliente sem decodificar o <success> (prova viva
    // do #314 contra o Prosody real).
    assert!(
        matches!(&erro, ErroTransporte::SaslRecusado(m) if m.contains("invalid signature in success response")),
        "esperava SaslRecusado por assinatura inválida, veio {erro:?}"
    );
}

#[test]
fn servidor_sem_scram_e_recusado() {
    let cfg_srv = ConfigServidorFalso {
        mecanismos: vec!["PLAIN".to_owned()],
        ..ConfigServidorFalso::default()
    };
    let (fabrica, _servidor) = cenario(cfg_srv);
    let mut transporte = TransporteWebSocket::new(fabrica);
    let erro = executar(transporte.conectar(&config())).expect_err("PLAIN não é aceito");
    assert!(
        matches!(erro, ErroTransporte::SaslRecusado(_)),
        "esperava SaslRecusado, veio {erro:?}"
    );
}

#[test]
fn servidor_so_com_scram_plus_e_recusado() {
    let cfg_srv = ConfigServidorFalso {
        mecanismos: vec!["SCRAM-SHA-256-PLUS".to_owned()],
        ..ConfigServidorFalso::default()
    };
    let (fabrica, _servidor) = cenario(cfg_srv);
    let mut transporte = TransporteWebSocket::new(fabrica);
    let erro = executar(transporte.conectar(&config()))
        .expect_err("PLUS sem channel binding exposto é recusado");
    assert!(
        matches!(erro, ErroTransporte::SaslRecusado(_)),
        "esperava SaslRecusado, veio {erro:?}"
    );
}

#[test]
fn scram_sha1_quando_e_o_unico_oferecido() {
    let cfg_srv = ConfigServidorFalso {
        mecanismos: vec!["SCRAM-SHA-1".to_owned()],
        ..ConfigServidorFalso::default()
    };
    let (fabrica, _servidor) = cenario(cfg_srv);
    let mut transporte = TransporteWebSocket::new(fabrica);
    let jid = executar(transporte.conectar(&config())).expect("SCRAM-SHA-1 deve conectar");
    assert_eq!(jid.to_string(), "lab@lumen.pink/cochicho-teste");
}

#[test]
fn prosody_real_anuncia_plus_e_exige_gs2_n_no_scram_sha1() {
    // A lista de mecanismos do Prosody dela, como anunciada na
    // prova viva do #314: PLUS primeiro, sem SCRAM-SHA-256. O
    // núcleo escolhe o SCRAM-SHA-1 da lista e, como a costura de
    // canal não expõe channel binding, o gs2 do client-first tem
    // que declarar "n" (não suporta) — com "y" o Prosody recusa
    // malformed-request antes de olhar a credencial (RFC 5802 §6).
    let cfg_srv = ConfigServidorFalso {
        mecanismos: vec![
            "SCRAM-SHA-1-PLUS".to_owned(),
            "PLAIN".to_owned(),
            "OAUTHBEARER".to_owned(),
            "SCRAM-SHA-1".to_owned(),
        ],
        ..ConfigServidorFalso::default()
    };
    let (fabrica, servidor) = cenario(cfg_srv);
    let mut transporte = TransporteWebSocket::new(fabrica);
    let jid = executar(transporte.conectar(&config()))
        .expect("contra a lista do Prosody real, o SCRAM-SHA-1 deve conectar");
    assert_eq!(jid.to_string(), "lab@lumen.pink/cochicho-teste");
    let srv = servidor.borrow();
    let auth = srv
        .registro
        .iter()
        .find(|m| m.contains("<auth"))
        .expect("o <auth> foi ao fio");
    assert!(
        auth.contains("mechanism='SCRAM-SHA-1'"),
        "o mecanismo escolhido devia ser o SCRAM-SHA-1 da lista: {auth}"
    );
    let b64 = auth
        .split('>')
        .nth(1)
        .and_then(|r| r.split('<').next())
        .expect("auth tem corpo base64");
    let client_first = String::from_utf8(
        base64::Engine::decode(&base64::engine::general_purpose::STANDARD, b64)
            .expect("client-first em base64"),
    )
    .expect("client-first em UTF-8");
    assert!(
        client_first.starts_with("n,,n=lab,r="),
        "gs2 devia ser 'n,,n=lab,r=...', veio: {client_first}"
    );
}

#[test]
fn sessao_obrigatoria_nas_features_e_estabelecida() {
    let cfg_srv = ConfigServidorFalso {
        sessao_obrigatoria: true,
        ..ConfigServidorFalso::default()
    };
    let (fabrica, servidor) = cenario(cfg_srv);
    let mut transporte = TransporteWebSocket::new(fabrica);
    executar(transporte.conectar(&config())).expect("conexão com sessão obrigatória");
    let srv = servidor.borrow();
    assert!(
        srv.registro.iter().any(|m| m.contains("<session")),
        "o IQ de sessão devia ter ido ao fio: {:?}",
        srv.registro
    );
    // Bind e sessão são dois IQs distintos: cada um com seu id,
    // senão a resposta de um casa com a pergunta do outro.
    let ids = ids_dos_iqs(&srv.registro);
    assert_eq!(ids.len(), 2, "bind + sessão = dois IQs: {:?}", srv.registro);
    assert_ne!(ids[0], ids[1], "cada IQ leva um id próprio");
}

/// Extrai os `id` dos IQs que o cliente pôs no fio, na ordem.
fn ids_dos_iqs(registro: &[String]) -> Vec<String> {
    registro
        .iter()
        .filter(|m| m.contains("<iq"))
        .filter_map(|m| {
            m.split("id='")
                .nth(1)
                .and_then(|resto| resto.split('\'').next())
                .map(str::to_owned)
        })
        .collect()
}

#[test]
fn open_e_features_na_mesma_mensagem_sao_tolerados() {
    let cfg_srv = ConfigServidorFalso {
        junta_open_e_features: true,
        ..ConfigServidorFalso::default()
    };
    let (fabrica, _servidor) = cenario(cfg_srv);
    let mut transporte = TransporteWebSocket::new(fabrica);
    executar(transporte.conectar(&config()))
        .expect("open+features juntos não podem travar o framing");
}

#[test]
fn sm_enable_ack_e_stanza_do_servidor() {
    let (fabrica, servidor) = cenario(ConfigServidorFalso::default());
    let mut transporte = TransporteWebSocket::new(fabrica);
    executar(transporte.conectar(&config())).expect("conexão deve completar");

    // O motor (aqui, o teste) pede o enable; o transporte só entrega
    // a nonza tipada — quem conta é o motor.
    executar(transporte.enviar(elemento_enable())).expect("enable sai");
    match executar(transporte.proximo()) {
        EventoFio::NonzaSm(NonzaSm::Ativado { id, retomavel }) => {
            assert_eq!(id.as_deref(), Some("sessao-sm-1"));
            assert!(retomavel);
        }
        outra => panic!("esperava NonzaSm::Ativado, veio {outra:?}"),
    }

    executar(transporte.enviar(elemento_mensagem("oi"))).expect("mensagem sai");
    executar(transporte.enviar(elemento_r())).expect("<r/> sai");
    match executar(transporte.proximo()) {
        EventoFio::NonzaSm(NonzaSm::Ack { h }) => assert_eq!(h, 1),
        outra => panic!("esperava NonzaSm::Ack h=1, veio {outra:?}"),
    }

    servidor.borrow_mut().injetar(
        "<message xmlns='jabber:client' from='spike@lumen.pink' type='chat'>\
         <body>resposta</body></message>",
    );
    match executar(transporte.proximo()) {
        EventoFio::Stanza(el) => {
            assert_eq!(el.name(), "message");
            let corpo = el.get_child("body", NS_CLIENT).expect("mensagem tem corpo");
            assert_eq!(corpo.text(), "resposta");
        }
        outra => panic!("esperava Stanza, veio {outra:?}"),
    }
}

#[test]
fn queda_e_reportada_e_reconexao_com_retomada_funciona() {
    let (fabrica, servidor) = cenario(ConfigServidorFalso::default());
    let mut transporte = TransporteWebSocket::new(fabrica);
    let jid = executar(transporte.conectar(&config())).expect("conexão deve completar");
    executar(transporte.enviar(elemento_enable())).expect("enable sai");
    match executar(transporte.proximo()) {
        EventoFio::NonzaSm(NonzaSm::Ativado { .. }) => {}
        outra => panic!("esperava Ativado, veio {outra:?}"),
    }
    executar(transporte.enviar(elemento_mensagem("antes da queda"))).expect("mensagem sai");

    servidor.borrow_mut().derrubar();
    match executar(transporte.proximo()) {
        EventoFio::Caiu(ErroTransporte::CanalFechado) => {}
        outra => panic!("esperava Caiu(CanalFechado), veio {outra:?}"),
    }

    // O motor decide retomar e entrega o token ao novo conectar.
    let mut cfg = config();
    cfg.retomada = Some(RetomadaSm {
        previd: "sessao-sm-1".to_owned(),
        h: 1,
        jid_completo: jid.clone(),
    });
    let jid2 = executar(transporte.conectar(&cfg)).expect("retomada deve completar");
    assert_eq!(jid2, jid);
    match executar(transporte.proximo()) {
        EventoFio::NonzaSm(NonzaSm::Retomado { h }) => assert_eq!(h, 1),
        outra => panic!("esperava NonzaSm::Retomado h=1, veio {outra:?}"),
    }
}

#[test]
fn retomada_recusada_cai_pro_bind_e_avisa_o_motor() {
    let cfg_srv = ConfigServidorFalso {
        aceita_retomada: false,
        ..ConfigServidorFalso::default()
    };
    let (fabrica, servidor) = cenario(cfg_srv);
    let mut transporte = TransporteWebSocket::new(fabrica);
    let jid = executar(transporte.conectar(&config())).expect("conexão deve completar");
    executar(transporte.enviar(elemento_enable())).expect("enable sai");
    match executar(transporte.proximo()) {
        EventoFio::NonzaSm(NonzaSm::Ativado { .. }) => {}
        outra => panic!("esperava Ativado, veio {outra:?}"),
    }
    servidor.borrow_mut().derrubar();
    match executar(transporte.proximo()) {
        EventoFio::Caiu(_) => {}
        outra => panic!("esperava Caiu, veio {outra:?}"),
    }

    let mut cfg = config();
    cfg.retomada = Some(RetomadaSm {
        previd: "sessao-sm-1".to_owned(),
        h: 0,
        jid_completo: jid,
    });
    let jid2 = executar(transporte.conectar(&cfg))
        .expect("retomada recusada deve cair pro bind, não pra erro");
    assert_eq!(jid2.to_string(), "lab@lumen.pink/cochicho-teste");
    match executar(transporte.proximo()) {
        EventoFio::NonzaSm(NonzaSm::Falhou) => {}
        outra => panic!("esperava NonzaSm::Falhou, veio {outra:?}"),
    }
}

#[test]
fn fechar_envia_close_no_fio() {
    let (fabrica, servidor) = cenario(ConfigServidorFalso::default());
    let mut transporte = TransporteWebSocket::new(fabrica);
    executar(transporte.conectar(&config())).expect("conexão deve completar");
    executar(transporte.fechar());
    let srv = servidor.borrow();
    assert!(
        srv.registro.iter().any(|m| m.contains("<close")),
        "o <close/> da RFC 7395 devia ter ido ao fio: {:?}",
        srv.registro
    );
    match executar(transporte.proximo()) {
        EventoFio::Caiu(_) => {}
        outra => panic!("depois de fechar, esperava Caiu; veio {outra:?}"),
    }
}

#[test]
fn endpoint_sem_wss_e_recusado_sem_abrir_canal() {
    let (fabrica, servidor) = cenario(ConfigServidorFalso::default());
    let mut transporte = TransporteWebSocket::new(fabrica);
    let mut cfg = config();
    cfg.endpoint = "ws://lumen.pink/xmpp-websocket".to_owned();
    let erro = executar(transporte.conectar(&cfg)).expect_err("ws em claro não conecta");
    assert!(
        matches!(erro, ErroTransporte::Configuracao(_)),
        "esperava Configuracao, veio {erro:?}"
    );
    assert_eq!(servidor.borrow().aberturas, 0);
}

#[test]
fn iq_com_id_alheio_e_ignorado_durante_o_bind() {
    let cfg_srv = ConfigServidorFalso {
        isca_iq: true,
        ..ConfigServidorFalso::default()
    };
    let (fabrica, _servidor) = cenario(cfg_srv);
    let mut transporte = TransporteWebSocket::new(fabrica);
    let jid = executar(transporte.conectar(&config())).expect("a isca não pode sequestrar o bind");
    assert_eq!(jid.to_string(), "lab@lumen.pink/cochicho-teste");
    // A isca não some: IQ que chega no meio da negociação é stanza
    // e pertence ao motor, na ordem do fio.
    match executar(transporte.proximo()) {
        EventoFio::Stanza(el) => {
            assert_eq!(el.name(), "iq");
            assert_eq!(el.attr("id"), Some("isca-0"));
        }
        outra => panic!("esperava a isca como Stanza, veio {outra:?}"),
    }
}

#[test]
fn close_do_servidor_encerra_o_stream() {
    let (fabrica, servidor) = cenario(ConfigServidorFalso::default());
    let mut transporte = TransporteWebSocket::new(fabrica);
    executar(transporte.conectar(&config())).expect("conexão deve completar");
    servidor
        .borrow_mut()
        .injetar("<close xmlns='urn:ietf:params:xml:ns:xmpp-framing'/>");
    match executar(transporte.proximo()) {
        EventoFio::Caiu(ErroTransporte::StreamEncerrado(_)) => {}
        outra => panic!("esperava Caiu(StreamEncerrado), veio {outra:?}"),
    }
}

#[test]
fn erro_de_stream_vira_stream_encerrado_com_a_condition() {
    let (fabrica, servidor) = cenario(ConfigServidorFalso::default());
    let mut transporte = TransporteWebSocket::new(fabrica);
    executar(transporte.conectar(&config())).expect("conexão deve completar");
    servidor.borrow_mut().injetar(
        "<error xmlns='http://etherx.jabber.org/streams'>\
         <reset xmlns='urn:ietf:params:xml:ns:xmpp-streams'/></error>",
    );
    match executar(transporte.proximo()) {
        EventoFio::Caiu(ErroTransporte::StreamEncerrado(condition)) => {
            assert_eq!(condition, "reset");
        }
        outra => panic!("esperava Caiu(StreamEncerrado), veio {outra:?}"),
    }
}

#[test]
fn elemento_desconhecido_no_fio_e_protocolo_nomeado() {
    let (fabrica, servidor) = cenario(ConfigServidorFalso::default());
    let mut transporte = TransporteWebSocket::new(fabrica);
    executar(transporte.conectar(&config())).expect("conexão deve completar");
    servidor
        .borrow_mut()
        .injetar("<foo xmlns='jabber:client'/>");
    match executar(transporte.proximo()) {
        EventoFio::Caiu(ErroTransporte::Protocolo(detalhe)) => {
            assert!(
                detalhe.contains("elemento inesperado no fio"),
                "a recusa deve nomear o elemento: {detalhe}"
            );
        }
        outra => panic!("esperava Caiu(Protocolo), veio {outra:?}"),
    }
}

#[test]
fn enviar_antes_de_conectar_falha() {
    let (fabrica, _servidor) = cenario(ConfigServidorFalso::default());
    let mut transporte = TransporteWebSocket::new(fabrica);
    let resultado = executar(transporte.enviar(elemento_mensagem("cedo demais")));
    assert!(resultado.is_err(), "enviar sem conexão deve falhar");
}
