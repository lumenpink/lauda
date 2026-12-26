//! O contrato de injeção (spec do lauda#273, decisão 4; spec
//! de desenho, §11): uma forma só, validada, com erro nomeado
//! por estágio — e a credencial pronta é só-em-memória.

use cochicho_cascas::injecao::{ErroInjecao, FormaCredencial, validar_injecao};

#[test]
fn sessao_injetada_com_segredo() {
    let credencial = validar_injecao(r#"{"jid":"hi@lumen.pink","segredo":"s3gr3do"}"#)
        .expect("injeção válida");
    assert_eq!(credencial.forma, FormaCredencial::SessaoInjetada);
    assert_eq!(
        credencial.jid.as_ref().map(ToString::to_string),
        Some("hi@lumen.pink".to_owned())
    );
    assert_eq!(credencial.segredo.as_deref(), Some("s3gr3do"));
    assert_eq!(credencial.token, None);
}

#[test]
fn sessao_injetada_com_token_de_sessao() {
    let credencial = validar_injecao(r#"{"jid":"hi@lumen.pink","token_sessao":"tk-1"}"#)
        .expect("injeção válida");
    assert_eq!(credencial.forma, FormaCredencial::SessaoInjetada);
    assert_eq!(credencial.token.as_deref(), Some("tk-1"));
    assert_eq!(credencial.segredo, None);
}

#[test]
fn token_oidc_dispensa_jid() {
    let credencial =
        validar_injecao(r#"{"token_oidc":"eyJhbGciOi"}"#).expect("injeção válida");
    assert_eq!(credencial.forma, FormaCredencial::TokenOidc);
    assert_eq!(credencial.jid, None);
    assert_eq!(credencial.token.as_deref(), Some("eyJhbGciOi"));
}

#[test]
fn token_oidc_com_jid_declarado() {
    let credencial = validar_injecao(r#"{"jid":"hi@lumen.pink","token_oidc":"eyJhbGciOi"}"#)
        .expect("injeção válida");
    assert_eq!(credencial.forma, FormaCredencial::TokenOidc);
    assert_eq!(
        credencial.jid.as_ref().map(ToString::to_string),
        Some("hi@lumen.pink".to_owned())
    );
}

#[test]
fn sem_injecao_e_login_proprio() {
    let credencial = validar_injecao("{}").expect("corpo vazio é login próprio");
    assert_eq!(credencial.forma, FormaCredencial::LoginProprio);
    assert_eq!(credencial.jid, None);
    assert_eq!(credencial.segredo, None);
    assert_eq!(credencial.token, None);
}

#[test]
fn segredo_sem_jid_e_erro_nomeado() {
    let erro = validar_injecao(r#"{"segredo":"s3gr3do"}"#).unwrap_err();
    assert_eq!(erro, ErroInjecao::SemJid);
    assert_eq!(erro.to_string(), "injecao-sem-jid");

    let erro = validar_injecao(r#"{"token_sessao":"tk-1"}"#).unwrap_err();
    assert_eq!(erro, ErroInjecao::SemJid);
}

#[test]
fn duas_formas_juntas_sao_ambiguidade() {
    let erro = validar_injecao(
        r#"{"jid":"hi@lumen.pink","segredo":"s3gr3do","token_oidc":"eyJhbGciOi"}"#,
    )
    .unwrap_err();
    assert_eq!(erro, ErroInjecao::Ambigua);
    assert_eq!(erro.to_string(), "injecao-ambigua");

    // Segredo e token de sessão juntos também são duas
    // credenciais: a injeção é uma forma só.
    let erro = validar_injecao(
        r#"{"jid":"hi@lumen.pink","segredo":"s3gr3do","token_sessao":"tk-1"}"#,
    )
    .unwrap_err();
    assert_eq!(erro, ErroInjecao::Ambigua);
}

#[test]
fn jid_invalido_e_erro_nomeado() {
    let erro = validar_injecao(r#"{"jid":"não é um jid","segredo":"x"}"#).unwrap_err();
    assert_eq!(erro, ErroInjecao::JidInvalido);
    assert_eq!(erro.to_string(), "injecao-jid-invalido");
}

#[test]
fn jid_sem_credencial_e_erro_nomeado() {
    let erro = validar_injecao(r#"{"jid":"hi@lumen.pink"}"#).unwrap_err();
    assert_eq!(erro, ErroInjecao::SemCredencial);
    assert_eq!(erro.to_string(), "injecao-sem-credencial");

    // Texto vazio conta como ausente: segredo vazio não é
    // credencial.
    let erro = validar_injecao(r#"{"jid":"hi@lumen.pink","segredo":""}"#).unwrap_err();
    assert_eq!(erro, ErroInjecao::SemCredencial);
}

#[test]
fn json_invalido_e_erro_nomeado() {
    let erro = validar_injecao("{jid:").unwrap_err();
    assert_eq!(erro, ErroInjecao::JsonInvalido);
    assert_eq!(erro.to_string(), "injecao-json-invalido");
}
