//! Suíte da porta de sessão (§4.2 da spec de desenho) sobre o dublê
//! em memória (`SessaoMemoria`): abrir/fechar, conversas, envio e
//! recebimento, devices e confiança, recusas nomeadas.

use std::future::Future;
use std::str::FromStr;
use std::task::{Context, Poll, Wake};
use std::sync::Arc;

use cochicho_core::sessao::{
    Conversa, CorpoMensagem, DispositivoInfo, ErroSessao, EstadoConfianca, EstadoConexao,
    MensagemConversa, PortaSessao,
};
use cochicho_core::SessaoMemoria;
use jid::BareJid;

struct Acordador;

impl Wake for Acordador {
    fn wake(self: Arc<Self>) {}
}

/// `block_on` mínimo, no molde do harness do transporte: o dublê
/// conclui na hora, sem runtime.
fn executar<F: Future>(fut: F) -> F::Output {
    let waker = Arc::new(Acordador).into();
    let mut ctx = Context::from_waker(&waker);
    let mut fut = Box::pin(fut);
    for _ in 0..10_000 {
        if let Poll::Ready(v) = fut.as_mut().poll(&mut ctx) {
            return v;
        }
    }
    panic!("o futuro não concluiu");
}

fn jid(s: &str) -> BareJid {
    BareJid::from_str(s).expect("jid válido")
}

fn mensagem(id: &str, de: &str, propria: bool, corpo: CorpoMensagem) -> MensagemConversa {
    MensagemConversa {
        id: id.to_owned(),
        de: jid(de),
        propria,
        corpo,
        instante_unix: 1_766_000_000,
    }
}

fn sessao_semeada() -> SessaoMemoria {
    let mut s = SessaoMemoria::nova(jid("hi@lumen.pink"));
    s.semear_conversa(
        Conversa {
            id: jid("lab@lumen.pink"),
            titulo: "Laboratório".to_owned(),
            sala: false,
            ultima: None,
            nao_lidas: 0,
        },
        vec![mensagem(
            "m1",
            "lab@lumen.pink",
            false,
            CorpoMensagem::Texto("oi, chegou?".to_owned()),
        )],
    );
    s.semear_dispositivo(DispositivoInfo {
        jid: jid("lab@lumen.pink"),
        device_id: 4326,
        fingerprint: "a".repeat(64),
        confianca: EstadoConfianca::NaoVerificado,
        proprio: false,
    });
    s.semear_dispositivo(DispositivoInfo {
        jid: jid("hi@lumen.pink"),
        device_id: 23101,
        fingerprint: "b".repeat(64),
        confianca: EstadoConfianca::Verificado,
        proprio: true,
    });
    s
}

#[test]
fn enviar_sem_abrir_e_recusa_nomeada() {
    let mut s = sessao_semeada();
    let r = executar(s.enviar_texto(&jid("lab@lumen.pink"), "oi"));
    assert_eq!(r, Err(ErroSessao::SessaoFechada));
    assert_eq!(s.estado_conexao(), EstadoConexao::Desconectado);
}

#[test]
fn abrir_enviar_e_receber_no_fio() {
    let mut s = sessao_semeada();
    executar(s.abrir()).expect("abrir");
    assert_eq!(s.estado_conexao(), EstadoConexao::Conectado);

    let enviada = executar(s.enviar_texto(&jid("lab@lumen.pink"), "chegou sim"))
        .expect("enviar");
    assert!(enviada.propria);
    assert_eq!(enviada.corpo, CorpoMensagem::Texto("chegou sim".to_owned()));
    assert_eq!(
        s.enviadas(),
        vec![(jid("lab@lumen.pink"), "chegou sim".to_owned())]
    );

    s.injetar_recebida(
        &jid("lab@lumen.pink"),
        mensagem(
            "m2",
            "lab@lumen.pink",
            false,
            CorpoMensagem::CifradaParaOutroDevice,
        ),
    );
    let fio = executar(s.mensagens(&jid("lab@lumen.pink"))).expect("fio");
    assert_eq!(fio.len(), 3);
    assert_eq!(fio[2].corpo, CorpoMensagem::CifradaParaOutroDevice);

    let conversas = executar(s.conversas()).expect("conversas");
    assert_eq!(conversas.len(), 1);
    assert_eq!(conversas[0].nao_lidas, 0, "ler o fio zera as não lidas");
}

#[test]
fn conversa_inexistente_e_recusa_nomeada() {
    let mut s = sessao_semeada();
    executar(s.abrir()).expect("abrir");
    let r = executar(s.mensagens(&jid("ninguem@lumen.pink")));
    assert!(matches!(r, Err(ErroSessao::ConversaInexistente(_))));
}

#[test]
fn dispositivos_e_confianca_pela_porta() {
    let mut s = sessao_semeada();
    executar(s.abrir()).expect("abrir");

    let do_par = executar(s.dispositivos(&jid("lab@lumen.pink"))).expect("devices");
    assert_eq!(do_par.len(), 1);
    assert_eq!(do_par[0].confianca, EstadoConfianca::NaoVerificado);

    executar(s.marcar_confianca(
        &jid("lab@lumen.pink"),
        4326,
        EstadoConfianca::Verificado,
    ))
    .expect("verificar");
    let do_par = executar(s.dispositivos(&jid("lab@lumen.pink"))).expect("devices");
    assert_eq!(do_par[0].confianca, EstadoConfianca::Verificado);

    let r = executar(s.marcar_confianca(
        &jid("lab@lumen.pink"),
        9999,
        EstadoConfianca::Revogado,
    ));
    assert_eq!(r, Err(ErroSessao::DispositivoInexistente(9999)));

    let proprios = executar(s.dispositivos(&jid("hi@lumen.pink"))).expect("próprios");
    assert_eq!(proprios.len(), 1);
    assert!(proprios[0].proprio);
}

#[test]
fn fechar_volta_a_recusar() {
    let mut s = sessao_semeada();
    executar(s.abrir()).expect("abrir");
    executar(s.fechar());
    assert_eq!(s.estado_conexao(), EstadoConexao::Desconectado);
    let r = executar(s.enviar_texto(&jid("lab@lumen.pink"), "oi"));
    assert_eq!(r, Err(ErroSessao::SessaoFechada));
}
