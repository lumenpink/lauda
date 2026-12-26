//! O protocolo postMessage (spec do lauda#273, decisão 5):
//! tipos fechados, erros nomeados, origem por igualdade exata.

use cochicho_cascas::protocolo::{
    ErroProtocolo, MensagemAnfitriao, MensagemCasca, analisar_mensagem_anfitriao,
    analisar_mensagem_casca, conferir_origem, serializar_mensagem_anfitriao,
    serializar_mensagem_casca,
};

#[test]
fn tema_do_anfitriao_e_aceito() {
    let mensagem =
        analisar_mensagem_anfitriao(r#"{"tipo":"tema","rotulo":"site-claro","escuro":false}"#)
            .expect("tema válido");
    assert_eq!(
        mensagem,
        MensagemAnfitriao::Tema {
            rotulo: "site-claro".to_owned(),
            escuro: false,
        }
    );
}

#[test]
fn abrir_conversa_do_anfitriao_e_aceito() {
    let mensagem =
        analisar_mensagem_anfitriao(r#"{"tipo":"abrir-conversa","jid":"maria@lumen.pink"}"#)
            .expect("abrir-conversa válido");
    assert_eq!(
        mensagem,
        MensagemAnfitriao::AbrirConversa {
            jid: "maria@lumen.pink".to_owned(),
        }
    );
}

#[test]
fn tipo_desconhecido_e_erro_nomeado() {
    let erro = analisar_mensagem_anfitriao(r#"{"tipo":"espionar"}"#).unwrap_err();
    assert_eq!(
        erro,
        ErroProtocolo::TipoDesconhecido("espionar".to_owned())
    );
    assert_eq!(erro.to_string(), "mensagem-tipo-desconhecido");
}

#[test]
fn campo_faltando_e_erro_nomeado() {
    let erro = analisar_mensagem_anfitriao(r#"{"tipo":"tema","rotulo":"x"}"#).unwrap_err();
    assert_eq!(erro, ErroProtocolo::CampoFaltando("escuro"));
    assert_eq!(erro.to_string(), "mensagem-campo-faltando: escuro");

    let erro = analisar_mensagem_anfitriao(r#"{"tipo":"abrir-conversa"}"#).unwrap_err();
    assert_eq!(erro, ErroProtocolo::CampoFaltando("jid"));
}

#[test]
fn json_invalido_e_erro_nomeado() {
    let erro = analisar_mensagem_casca("isto não é json").unwrap_err();
    assert_eq!(erro, ErroProtocolo::JsonInvalido);
    assert_eq!(erro.to_string(), "mensagem-json-invalido");

    // Sem o campo `tipo`, não há mensagem: é campo faltando, não
    // tipo desconhecido.
    let erro = analisar_mensagem_anfitriao(r#"{"rotulo":"x"}"#).unwrap_err();
    assert_eq!(erro, ErroProtocolo::CampoFaltando("tipo"));
}

#[test]
fn mensagens_da_casca_serializam_e_voltam() {
    let pronto = serializar_mensagem_casca(&MensagemCasca::Pronto);
    assert_eq!(pronto, r#"{"tipo":"pronto"}"#);
    assert_eq!(
        analisar_mensagem_casca(&pronto).expect("pronto válido"),
        MensagemCasca::Pronto
    );

    let altura = serializar_mensagem_casca(&MensagemCasca::Altura { px: 480 });
    assert_eq!(
        analisar_mensagem_casca(&altura).expect("altura válida"),
        MensagemCasca::Altura { px: 480 }
    );
}

#[test]
fn mensagens_do_anfitriao_serializam_e_voltam() {
    let tema = MensagemAnfitriao::Tema {
        rotulo: "site-escuro".to_owned(),
        escuro: true,
    };
    let fio = serializar_mensagem_anfitriao(&tema);
    assert_eq!(analisar_mensagem_anfitriao(&fio).expect("tema válido"), tema);
}

#[test]
fn origem_e_conferida_por_igualdade_exata() {
    assert!(
        conferir_origem("https://cochicho.2lp.in", "https://cochicho.2lp.in").is_ok()
    );
    let erro = conferir_origem("https://cochicho.2lp.in", "https://evil.exemplo").unwrap_err();
    assert_eq!(erro, ErroProtocolo::OrigemDivergente);
    assert_eq!(erro.to_string(), "origem-divergente");
}

#[test]
fn origem_com_curinga_e_recusada() {
    for curinga in ["*", "https://*.exemplo", "https://cochicho.*"] {
        let erro = conferir_origem(curinga, "https://cochicho.2lp.in").unwrap_err();
        assert_eq!(erro, ErroProtocolo::OrigemCuringa, "{curinga}");
        assert_eq!(erro.to_string(), "origem-curinga-recusada");
    }
}
