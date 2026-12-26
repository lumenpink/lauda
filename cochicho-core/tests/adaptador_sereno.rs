//! Suíte do adaptador Sereno (lauda#271) contra a API falsa de
//! `api_sereno_falsa` — o contrato do sereno#14 em miniatura: emissão com
//! teto por casca, sessões, conversas, envio com desfecho por
//! evento, devices/confiança, erros nomeados sem perda do nome e o
//! fluxo SSE com cursor.
//!
//! O executor é o mínimo de `comum` (os dublês nunca pendem).

mod api_sereno_falsa;
mod comum;

use std::str::FromStr;

use api_sereno_falsa::{ApiSerenoFalsa, FP_ANA_1, FP_ANA_2, FP_SERENO, JID_ANA, JID_BETO};
use cochicho_core::adaptador_sereno::{
    AnalisadorSse, ClienteSereno, ConfigSereno, ErroHttp, ErroSereno, EventoSessao,
};
use cochicho_core::sereno::{
    Casca, CodigoErro, Confianca, Direcao, EnvelopeErro, Escopo, EstadoMensagem, EstadoPresenca,
    Mensagem, SessaoCriada, TipoEvento, instante_unix,
};
use comum::executar;
use jid::BareJid;
use serde_json::json;

const ORIGEM_LAUDA: &str = "https://lauda.exemplo";
const ORIGEM_EMBUTIDO: &str = "https://site.exemplo";
const OIDC_BOM: &str = "oidc-bom";

fn montar(casca: Casca, origem: &str) -> (ApiSerenoFalsa, ClienteSereno<ApiSerenoFalsa>) {
    let api = ApiSerenoFalsa::new();
    let cliente = ClienteSereno::new(
        api.clone(),
        ConfigSereno {
            url_base: "https://casa.exemplo/sereno".to_owned(),
            casca,
            origem: origem.to_owned(),
        },
    )
    .expect("configuração válida");
    (api, cliente)
}

fn montar_lauda() -> (ApiSerenoFalsa, ClienteSereno<ApiSerenoFalsa>) {
    montar(Casca::Lauda, ORIGEM_LAUDA)
}

fn emitir(cliente: &mut ClienteSereno<ApiSerenoFalsa>, escopos: &[Escopo]) -> SessaoCriada {
    executar(cliente.emitir_sessao(OIDC_BOM, escopos)).expect("emissão deve funcionar")
}

fn emitir_lauda(cliente: &mut ClienteSereno<ApiSerenoFalsa>) -> SessaoCriada {
    emitir(
        cliente,
        &[
            Escopo::Leitura,
            Escopo::Envio,
            Escopo::Confianca,
            Escopo::Sessoes,
        ],
    )
}

fn jid(texto: &str) -> BareJid {
    BareJid::from_str(texto).expect("jid válido")
}

// ---------- tipos de fio ----------

#[test]
fn enums_conhecidas_fazem_ida_e_volta() {
    let casos: Vec<(CodigoErro, &str)> = vec![
        (CodigoErro::CredencialRecusada, "credencial-recusada"),
        (CodigoErro::SessaoInvalida, "sessao-invalida"),
        (CodigoErro::ContaDivergente, "conta-divergente"),
        (CodigoErro::OrigemNaoPermitida, "origem-nao-permitida"),
        (CodigoErro::OrigemDivergente, "origem-divergente"),
        (
            CodigoErro::TokenEscopoInsuficiente,
            "token-escopo-insuficiente",
        ),
        (CodigoErro::SessaoInexistente, "sessao-inexistente"),
        (CodigoErro::ConversaInexistente, "conversa-inexistente"),
        (
            CodigoErro::DispositivoInexistente,
            "dispositivo-inexistente",
        ),
        (CodigoErro::MensagemVazia, "mensagem-vazia"),
        (CodigoErro::MensagemMuitoGrande, "mensagem-muito-grande"),
        (CodigoErro::ConfiancaInvalida, "confianca-invalida"),
        (CodigoErro::EmissaoNaoConfigurada, "emissao-nao-configurada"),
    ];
    for (codigo, texto) in casos {
        assert_eq!(codigo.texto(), texto);
        let serializado = serde_json::to_string(&codigo).expect("serializa");
        assert_eq!(serializado, format!("\"{texto}\""));
        let lido: CodigoErro = serde_json::from_str(&serializado).expect("desserializa");
        assert_eq!(lido, codigo);
    }
    // Os outros enums de fio seguem a mesma forma.
    assert_eq!(Casca::Embutido.texto(), "embutido");
    assert_eq!(Escopo::Confianca.texto(), "confianca");
    assert_eq!(Confianca::Revogada.texto(), "revogada");
    assert_eq!(Direcao::Saida.texto(), "saida");
    assert_eq!(EstadoMensagem::Pendente.texto(), "pendente");
    assert_eq!(EstadoPresenca::NaoPerturbe.texto(), "nao-perturbe");
    assert_eq!(TipoEvento::MensagemNova.texto(), "mensagem.nova");
    assert_eq!(
        TipoEvento::SincronizacaoNecessaria.texto(),
        "sincronizacao.necessaria"
    );
}

#[test]
fn enum_desconhecida_preserva_o_nome() {
    let codigo: CodigoErro =
        serde_json::from_str("\"conflito-do-futuro\"").expect("código desconhecido parseia");
    assert_eq!(
        codigo,
        CodigoErro::Desconhecido("conflito-do-futuro".to_owned())
    );
    assert_eq!(codigo.texto(), "conflito-do-futuro");
    assert_eq!(
        serde_json::to_string(&codigo).expect("serializa"),
        "\"conflito-do-futuro\""
    );
    let tipo: TipoEvento =
        serde_json::from_str("\"mensagem.apagada\"").expect("tipo desconhecido parseia");
    assert_eq!(
        tipo,
        TipoEvento::Desconhecido("mensagem.apagada".to_owned())
    );
}

#[test]
fn sessao_criada_parseia_e_tolera_campo_novo() {
    let texto = r#"{
        "sessao_id": "s1", "token": "segredo", "casca": "lauda",
        "origem": "https://lauda.exemplo", "escopos": ["leitura", "envio"],
        "criada_em": "2026-12-25T10:00:00Z", "expira_em": "2027-01-24T10:00:00Z",
        "campo_do_futuro": {"aninhado": true}
    }"#;
    let sessao: SessaoCriada = serde_json::from_str(texto).expect("campo novo é tolerado");
    assert_eq!(sessao.casca, Casca::Lauda);
    assert_eq!(sessao.escopos, vec![Escopo::Leitura, Escopo::Envio]);
    // Sem o token (obrigatório), a estrutura recusa: fail-fast na forma.
    let sem_token = r#"{
        "sessao_id": "s1", "casca": "lauda", "origem": "https://lauda.exemplo",
        "escopos": [], "criada_em": "2026-12-25T10:00:00Z",
        "expira_em": "2027-01-24T10:00:00Z"
    }"#;
    assert!(serde_json::from_str::<SessaoCriada>(sem_token).is_err());
}

#[test]
fn envelope_de_erro_com_e_sem_escopo_faltante() {
    let com = r#"{"erro": {"codigo": "token-escopo-insuficiente",
        "mensagem": "falta o escopo confianca", "escopo_faltante": "confianca"}}"#;
    let envelope: EnvelopeErro = serde_json::from_str(com).expect("envelope parseia");
    assert_eq!(envelope.erro.codigo, CodigoErro::TokenEscopoInsuficiente);
    assert_eq!(envelope.erro.escopo_faltante, Some(Escopo::Confianca));
    let sem = r#"{"erro": {"codigo": "sessao-invalida", "mensagem": "sessão inválida"}}"#;
    let envelope: EnvelopeErro = serde_json::from_str(sem).expect("envelope parseia");
    assert_eq!(envelope.erro.escopo_faltante, None);
}

#[test]
fn mensagem_ilegivel_preserva_o_estagio() {
    let texto = r#"{
        "id": "m1", "conversa_jid": "ana@lumen.pink", "direcao": "entrada",
        "texto": null, "ilegivel": {"estagio": "sem-slot-pro-nosso-device"},
        "enviada_em": "2026-12-25T10:01:00Z", "arquivo_id": "arc-1"
    }"#;
    let mensagem: Mensagem = serde_json::from_str(texto).expect("mensagem parseia");
    assert_eq!(mensagem.texto, None);
    assert_eq!(
        mensagem.ilegivel.expect("ilegível presente").estagio,
        "sem-slot-pro-nosso-device"
    );
    assert_eq!(mensagem.estado, None);
}

// ---------- instante ----------

#[test]
fn instante_unix_converte_datas_conhecidas() {
    assert_eq!(instante_unix("1970-01-01T00:00:00Z"), Some(0));
    assert_eq!(instante_unix("2000-01-01T00:00:00Z"), Some(946_684_800));
    assert_eq!(instante_unix("2024-02-29T12:00:00Z"), Some(1_709_208_000));
    assert_eq!(instante_unix("2026-12-25T10:03:00Z"), Some(1_798_192_980));
    // Fração de segundo não muda o segundo.
    assert_eq!(
        instante_unix("2026-12-25T10:03:00.987Z"),
        Some(1_798_192_980)
    );
    // Offset numérico converte pro mesmo instante UTC.
    assert_eq!(
        instante_unix("2026-12-25T07:03:00-03:00"),
        Some(1_798_192_980)
    );
    assert_eq!(
        instante_unix("2026-12-25T12:03:00+02:00"),
        Some(1_798_192_980)
    );
}

#[test]
fn instante_unix_recusa_fora_da_forma() {
    for texto in [
        "",
        "ontem",
        "2026-12-25 10:03:00Z",
        "2026-13-01T00:00:00Z",
        "2026-00-10T00:00:00Z",
        "2025-02-29T00:00:00Z", // 2025 não é bissexto
        "2026-04-31T00:00:00Z", // abril tem 30 dias
        "2026-12-25T24:00:00Z",
        "2026-12-25T10:60:00Z",
        "2026-12-25T10:03:60Z",
        "2026-12-25T10:03:00", // sem fuso
        "2026-12-25",
    ] {
        assert_eq!(instante_unix(texto), None, "devia recusar: {texto}");
    }
}

// ---------- configuração ----------

#[test]
fn configuracao_recusa_base_invalida() {
    let api = ApiSerenoFalsa::new();
    for url in ["", "casa.exemplo/sereno", "http://casa.exemplo/sereno"] {
        let resultado = ClienteSereno::new(
            api.clone(),
            ConfigSereno {
                url_base: url.to_owned(),
                casca: Casca::Lauda,
                origem: ORIGEM_LAUDA.to_owned(),
            },
        );
        assert!(
            matches!(resultado, Err(ErroSereno::Configuracao(_))),
            "devia recusar: {url}"
        );
    }
    // Host local de bancada pode ser http (a exceção nomeada).
    assert!(
        ClienteSereno::new(
            api.clone(),
            ConfigSereno {
                url_base: "http://localhost:8080".to_owned(),
                casca: Casca::Lauda,
                origem: ORIGEM_LAUDA.to_owned(),
            },
        )
        .is_ok()
    );
}

// ---------- emissão ----------

#[test]
fn emissao_monta_o_pedido_do_contrato() {
    let (api, mut cliente) = montar_lauda();
    let criada = emitir(&mut cliente, &[Escopo::Leitura, Escopo::Envio]);
    assert_eq!(criada.token, "token-1");
    assert_eq!(criada.casca, Casca::Lauda);
    assert_eq!(criada.escopos, vec![Escopo::Leitura, Escopo::Envio]);
    assert_eq!(
        cliente.sessao().map(|s| s.sessao_id.as_str()),
        Some("sessao-1")
    );
    let pedido = api.ultimo_pedido();
    assert_eq!(pedido.recurso(), "/v1/sessoes");
    assert_eq!(pedido.cabecalho("Origin"), Some(ORIGEM_LAUDA));
    assert_eq!(pedido.cabecalho("Authorization"), None);
    let corpo: serde_json::Value =
        serde_json::from_str(pedido.corpo.as_deref().expect("corpo")).expect("corpo JSON");
    assert_eq!(
        corpo,
        json!({"casca": "lauda", "token_oidc": OIDC_BOM, "escopos": ["leitura", "envio"]})
    );
}

#[test]
fn emissao_embutido_corta_escopo_pelo_teto() {
    let (_api, mut cliente) = montar(Casca::Embutido, ORIGEM_EMBUTIDO);
    let criada = emitir(
        &mut cliente,
        &[
            Escopo::Leitura,
            Escopo::Envio,
            Escopo::Confianca,
            Escopo::Sessoes,
        ],
    );
    assert_eq!(criada.escopos, vec![Escopo::Leitura, Escopo::Envio]);
}

#[test]
fn emissao_recusas_nomeadas() {
    let (_api, mut cliente) = montar_lauda();
    let erro = executar(cliente.emitir_sessao("oidc-invalido", &[Escopo::Leitura]))
        .expect_err("oidc inválido recusa");
    assert!(
        matches!(&erro, ErroSereno::Api(e) if e.status == 401 && e.codigo == CodigoErro::CredencialRecusada),
        "{erro}"
    );
    let erro = executar(cliente.emitir_sessao("oidc-outra-conta", &[Escopo::Leitura]))
        .expect_err("outra conta recusa");
    assert!(
        matches!(&erro, ErroSereno::Api(e) if e.status == 403 && e.codigo == CodigoErro::ContaDivergente),
        "{erro}"
    );
    let erro = executar(cliente.emitir_sessao("oidc-sem-emissor", &[Escopo::Leitura]))
        .expect_err("sem emissor recusa");
    assert!(
        matches!(&erro, ErroSereno::Api(e) if e.status == 503 && e.codigo == CodigoErro::EmissaoNaoConfigurada),
        "{erro}"
    );
}

#[test]
fn emissao_origem_fora_da_lista_da_casca() {
    let (_api, mut cliente) = montar(Casca::Lauda, "https://estranha.exemplo");
    let erro = executar(cliente.emitir_sessao(OIDC_BOM, &[Escopo::Leitura]))
        .expect_err("origem estranha recusa");
    assert!(
        matches!(&erro, ErroSereno::Api(e) if e.codigo == CodigoErro::OrigemNaoPermitida),
        "{erro}"
    );
}

#[test]
fn operacao_sem_sessao_nao_toca_na_porta() {
    let (api, mut cliente) = montar_lauda();
    let erro = executar(cliente.conversas()).expect_err("sem sessão recusa");
    assert_eq!(erro, ErroSereno::SessaoAusente);
    assert!(api.pedidos().is_empty(), "nenhum pedido devia ter saído");
}

// ---------- chamadas autenticadas ----------

#[test]
fn conversas_manda_bearer_e_origem_e_parseia() {
    let (api, mut cliente) = montar_lauda();
    emitir_lauda(&mut cliente);
    let conversas = executar(cliente.conversas()).expect("conversas");
    assert_eq!(conversas.len(), 2);
    let ana = &conversas[0];
    assert_eq!(ana.jid, JID_ANA);
    assert_eq!(ana.nao_lidas, 2);
    assert_eq!(ana.presenca.estado, EstadoPresenca::Disponivel);
    assert_eq!(
        ana.ultima_mensagem
            .as_ref()
            .expect("última mensagem")
            .texto
            .as_deref(),
        Some("oi, chegou?")
    );
    assert_eq!(conversas[1].jid, JID_BETO);
    assert!(conversas[1].ultima_mensagem.is_none());
    let pedido = api.ultimo_pedido();
    assert_eq!(pedido.recurso(), "/v1/conversas");
    assert_eq!(pedido.cabecalho("Authorization"), Some("Bearer token-1"));
    assert_eq!(pedido.cabecalho("Origin"), Some(ORIGEM_LAUDA));
}

#[test]
fn sessao_revogada_por_fora_mata_a_sessao_local() {
    let (api, mut cliente) = montar_lauda();
    emitir_lauda(&mut cliente);
    api.revogar_token("token-1");
    let erro = executar(cliente.conversas()).expect_err("token revogado recusa");
    assert!(
        matches!(&erro, ErroSereno::Api(e) if e.codigo == CodigoErro::SessaoInvalida),
        "{erro}"
    );
    // A sessão morta é esquecida: a próxima chamada nem sai.
    assert!(cliente.sessao().is_none());
    let erro = executar(cliente.conversas()).expect_err("sem sessão recusa");
    assert_eq!(erro, ErroSereno::SessaoAusente);
}

#[test]
fn mensagens_paginam_por_cursor_e_ilegivel_tem_estagio() {
    let (api, mut cliente) = montar_lauda();
    emitir_lauda(&mut cliente);
    let pagina = executar(cliente.mensagens(&jid(JID_ANA), None, Some(2))).expect("página 1");
    assert!(pagina.tem_mais);
    let ids: Vec<&str> = pagina.mensagens.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, vec!["m3", "m2"]);
    let pagina = executar(cliente.mensagens(&jid(JID_ANA), Some("m2"), None)).expect("página 2");
    assert!(!pagina.tem_mais);
    assert_eq!(pagina.mensagens.len(), 1);
    let ilegivel = &pagina.mensagens[0];
    assert_eq!(ilegivel.texto, None);
    assert_eq!(
        ilegivel.ilegivel.as_ref().expect("ilegível").estagio,
        "sem-slot-pro-nosso-device"
    );
    assert!(
        api.ultimo_pedido().recurso().contains("antes_de=m2"),
        "o cursor vai na consulta: {}",
        api.ultimo_pedido().recurso()
    );
}

#[test]
fn mensagens_de_conversa_inexistente() {
    let (_api, mut cliente) = montar_lauda();
    emitir_lauda(&mut cliente);
    let erro = executar(cliente.mensagens(&jid("ninguem@lumen.pink"), None, None))
        .expect_err("conversa desconhecida recusa");
    assert!(
        matches!(&erro, ErroSereno::Api(e) if e.status == 404 && e.codigo == CodigoErro::ConversaInexistente),
        "{erro}"
    );
}

#[test]
fn jid_no_caminho_vai_percent_encoded() {
    let (api, mut cliente) = montar_lauda();
    emitir_lauda(&mut cliente);
    // `+` é válido em localpart e fora do conjunto seguro do
    // caminho: tem de sair como %2B, com o @ legível.
    let erro = executar(cliente.mensagens(&jid("a+b@lumen.pink"), None, None))
        .expect_err("jid desconhecido recusa");
    assert!(
        matches!(&erro, ErroSereno::Api(e) if e.codigo == CodigoErro::ConversaInexistente),
        "{erro}"
    );
    assert_eq!(
        api.ultimo_pedido().recurso(),
        "/v1/conversas/a%2Bb@lumen.pink/mensagens"
    );
}

#[test]
fn enviar_devolve_pendente_e_o_desfecho_vem_por_evento() {
    let (_api, mut cliente) = montar_lauda();
    emitir_lauda(&mut cliente);
    executar(cliente.abrir_eventos()).expect("fluxo abre");
    let enviada = executar(cliente.enviar_mensagem(&jid(JID_ANA), "alô")).expect("envio aceito");
    assert_eq!(enviada.estado, Some(EstadoMensagem::Pendente));
    assert_eq!(enviada.direcao, Direcao::Saida);
    let evento = executar(cliente.proximo_evento()).expect("desfecho chega");
    match evento {
        EventoSessao::MensagemEstado {
            id,
            estado,
            cobertura,
            ..
        } => {
            assert_eq!(id, enviada.id);
            assert_eq!(estado, Some(EstadoMensagem::Entregue));
            let cobertura = cobertura.expect("cobertura presente");
            assert_eq!(cobertura.cobertos, vec![111, 222]);
            assert_eq!(cobertura.sem_sessao, vec![333]);
            assert!(cobertura.revogados.is_empty());
        }
        outra => panic!("evento inesperado: {outra:?}"),
    }
}

#[test]
fn enviar_recusa_vazio_e_muito_grande() {
    let (_api, mut cliente) = montar_lauda();
    emitir_lauda(&mut cliente);
    let erro = executar(cliente.enviar_mensagem(&jid(JID_ANA), "")).expect_err("vazio recusa");
    assert!(
        matches!(&erro, ErroSereno::Api(e) if e.status == 422 && e.codigo == CodigoErro::MensagemVazia),
        "{erro}"
    );
    let grande = "x".repeat(64 * 1024 + 1);
    let erro =
        executar(cliente.enviar_mensagem(&jid(JID_ANA), &grande)).expect_err("muito grande recusa");
    assert!(
        matches!(&erro, ErroSereno::Api(e) if e.codigo == CodigoErro::MensagemMuitoGrande),
        "{erro}"
    );
}

#[test]
fn marcar_confianca_sem_escopo_nomeia_o_faltante() {
    let (_api, mut cliente) = montar(Casca::Embutido, ORIGEM_EMBUTIDO);
    emitir(&mut cliente, &[Escopo::Leitura, Escopo::Envio]);
    let erro = executar(cliente.marcar_confianca(&jid(JID_ANA), 111, Confianca::Verificada))
        .expect_err("embutido não marca confiança");
    assert!(
        matches!(&erro, ErroSereno::Api(e) if e.codigo == CodigoErro::TokenEscopoInsuficiente
            && e.escopo_faltante == Some(Escopo::Confianca)),
        "{erro}"
    );
}

#[test]
fn marcar_confianca_atualiza_e_device_inexistente_recusa() {
    let (_api, mut cliente) = montar_lauda();
    emitir_lauda(&mut cliente);
    let device = executar(cliente.marcar_confianca(&jid(JID_ANA), 111, Confianca::Verificada))
        .expect("marcar funciona");
    assert_eq!(device.confianca, Confianca::Verificada);
    assert_eq!(device.fingerprint, FP_ANA_1);
    let erro = executar(cliente.marcar_confianca(&jid(JID_ANA), 999, Confianca::Verificada))
        .expect_err("device desconhecido recusa");
    assert!(
        matches!(&erro, ErroSereno::Api(e) if e.status == 404 && e.codigo == CodigoErro::DispositivoInexistente),
        "{erro}"
    );
}

#[test]
fn dispositivo_e_dispositivos_da_conta() {
    let (_api, mut cliente) = montar_lauda();
    emitir_lauda(&mut cliente);
    let dispositivo = executar(cliente.dispositivo()).expect("dispositivo");
    assert_eq!(dispositivo.device_id, 112233);
    assert_eq!(dispositivo.fingerprint, FP_SERENO);
    assert!(dispositivo.conectado);
    assert!(dispositivo.bundle_integro);
    let dispositivos = executar(cliente.dispositivos_da_conta()).expect("dispositivos");
    assert_eq!(dispositivos.len(), 2);
    assert!(dispositivos[0].sereno);
    assert!(!dispositivos[1].sereno);
}

#[test]
fn contato_dispositivos_e_salas() {
    let (_api, mut cliente) = montar_lauda();
    emitir_lauda(&mut cliente);
    let contato = executar(cliente.contato(&jid(JID_ANA))).expect("contato");
    assert_eq!(contato.presenca.estado, EstadoPresenca::Disponivel);
    let dispositivos = executar(cliente.dispositivos_do_contato(&jid(JID_ANA))).expect("devices");
    assert_eq!(dispositivos.len(), 2);
    assert_eq!(dispositivos[0].fingerprint, FP_ANA_1);
    assert_eq!(dispositivos[0].confianca, Confianca::Desconhecida);
    assert_eq!(dispositivos[1].fingerprint, FP_ANA_2);
    assert_eq!(dispositivos[1].confianca, Confianca::Verificada);
    let salas = executar(cliente.salas()).expect("salas");
    assert_eq!(salas.len(), 1);
    assert_eq!(salas[0].jid, "sala@conf.lumen.pink");
    assert!(salas[0].autojoin);
}

#[test]
fn marcar_lida_e_confirmar_mensagem() {
    let (api, mut cliente) = montar_lauda();
    emitir_lauda(&mut cliente);
    executar(cliente.marcar_lida(&jid(JID_ANA), "m3")).expect("marcar lida");
    assert_eq!(
        api.ultimo_pedido().recurso(),
        "/v1/conversas/ana@lumen.pink/leitura"
    );
    executar(cliente.confirmar_mensagem("m3")).expect("confirmar");
    assert_eq!(
        api.ultimo_pedido().recurso(),
        "/v1/mensagens/m3/confirmacao"
    );
}

#[test]
fn renovar_estende_a_expiracao_guardada() {
    let (_api, mut cliente) = montar_lauda();
    let criada = emitir_lauda(&mut cliente);
    assert_eq!(criada.expira_em, "2027-01-24T10:00:00Z");
    let renovada = executar(cliente.renovar_sessao()).expect("renovar");
    assert_eq!(renovada.expira_em, "2027-02-23T10:00:00Z");
    assert_eq!(
        cliente.sessao().map(|s| s.expira_em.as_str()),
        Some("2027-02-23T10:00:00Z")
    );
}

#[test]
fn revogar_a_propria_sessao_esquece_localmente() {
    let (_api, mut cliente) = montar_lauda();
    emitir_lauda(&mut cliente);
    executar(cliente.revogar_a_propria_sessao()).expect("revogar a própria");
    assert!(cliente.sessao().is_none());
    let erro = executar(cliente.conversas()).expect_err("sem sessão recusa");
    assert_eq!(erro, ErroSereno::SessaoAusente);
}

#[test]
fn listar_e_revogar_sessoes() {
    let (_api, mut cliente) = montar_lauda();
    emitir_lauda(&mut cliente);
    let sessoes = executar(cliente.listar_sessoes()).expect("listar");
    assert_eq!(sessoes.len(), 1);
    assert_eq!(sessoes[0].id, "sessao-1");
    assert_eq!(sessoes[0].casca, Casca::Lauda);
    assert_eq!(sessoes[0].revogada_em, None);
    let erro = executar(cliente.revogar_sessao("sessao-999")).expect_err("sessão fantasma");
    assert!(
        matches!(&erro, ErroSereno::Api(e) if e.status == 404 && e.codigo == CodigoErro::SessaoInexistente),
        "{erro}"
    );
}

#[test]
fn listar_sessoes_sem_escopo_recusa() {
    let (_api, mut cliente) = montar(Casca::Embutido, ORIGEM_EMBUTIDO);
    emitir(&mut cliente, &[Escopo::Leitura, Escopo::Envio]);
    let erro = executar(cliente.listar_sessoes()).expect_err("embutido não lista sessões");
    assert!(
        matches!(&erro, ErroSereno::Api(e) if e.codigo == CodigoErro::TokenEscopoInsuficiente
            && e.escopo_faltante == Some(Escopo::Sessoes)),
        "{erro}"
    );
}

#[test]
fn revogar_sessoes_da_casca_derruba_as_outras() {
    let (api, mut cliente_a) = montar_lauda();
    let mut cliente_b = ClienteSereno::new(
        api.clone(),
        ConfigSereno {
            url_base: "https://casa.exemplo/sereno".to_owned(),
            casca: Casca::Lauda,
            origem: ORIGEM_LAUDA.to_owned(),
        },
    )
    .expect("configuração válida");
    emitir_lauda(&mut cliente_a);
    emitir_lauda(&mut cliente_b);
    executar(cliente_a.revogar_sessoes_da_casca(Casca::Lauda)).expect("revogar a casca");
    let erro = executar(cliente_b.conversas()).expect_err("a outra sessão caiu");
    assert!(
        matches!(&erro, ErroSereno::Api(e) if e.codigo == CodigoErro::SessaoInvalida),
        "{erro}"
    );
    // E quem revogou a **própria** casca também esquece a sessão
    // local: o token dela morreu junto.
    assert!(
        cliente_a.sessao().is_none(),
        "revogar a própria casca esquece a sessão local"
    );
}

#[test]
fn revogar_outra_casca_preserva_a_sessao_local() {
    let (_api, mut cliente) = montar_lauda();
    emitir_lauda(&mut cliente);
    // Revogar a casca embutido não toca na sessão lauda deste cliente.
    executar(cliente.revogar_sessoes_da_casca(Casca::Embutido)).expect("revogar outra casca");
    assert!(cliente.sessao().is_some());
    executar(cliente.conversas()).expect("a sessão local segue viva");
}

#[test]
fn resposta_fora_do_contrato_e_protocolo() {
    let (api, mut cliente) = montar_lauda();
    emitir_lauda(&mut cliente);
    api.forcar_resposta(200, "isto não é json");
    let erro = executar(cliente.conversas()).expect_err("json inválido recusa");
    assert!(matches!(erro, ErroSereno::Protocolo(_)), "{erro}");
    api.forcar_resposta(500, "erro cru sem envelope");
    let erro = executar(cliente.conversas()).expect_err("500 sem envelope recusa");
    assert!(matches!(erro, ErroSereno::Protocolo(_)), "{erro}");
}

#[test]
fn erro_desconhecido_do_servidor_preserva_o_nome() {
    let (api, mut cliente) = montar_lauda();
    emitir_lauda(&mut cliente);
    api.forcar_resposta(
        409,
        r#"{"erro": {"codigo": "conflito-do-futuro", "mensagem": "ainda sem nome"}}"#,
    );
    let erro = executar(cliente.conversas()).expect_err("erro futuro volta");
    assert!(
        matches!(&erro, ErroSereno::Api(e) if e.status == 409
            && e.codigo == CodigoErro::Desconhecido("conflito-do-futuro".to_owned())),
        "{erro}"
    );
}

#[test]
fn origem_divergente_e_mapeada() {
    let (api, mut cliente) = montar_lauda();
    emitir_lauda(&mut cliente);
    api.forcar_resposta(
        403,
        r#"{"erro": {"codigo": "origem-divergente", "mensagem": "origem não é a da sessão"}}"#,
    );
    let erro = executar(cliente.conversas()).expect_err("origem divergente volta");
    assert!(
        matches!(&erro, ErroSereno::Api(e) if e.codigo == CodigoErro::OrigemDivergente),
        "{erro}"
    );
}

// ---------- eventos ----------

fn dados_mensagem_nova() -> serde_json::Value {
    json!({
        "id": "m9", "conversa_jid": JID_ANA, "direcao": "entrada",
        "texto": "cheguei pelo fluxo", "ilegivel": null, "estado": null,
        "enviada_em": "2026-12-25T10:09:00Z", "arquivo_id": "arc-9"
    })
}

#[test]
fn eventos_tipados_em_sequencia() {
    let (api, mut cliente) = montar_lauda();
    api.semear_evento("mensagem.nova", dados_mensagem_nova());
    api.semear_evento(
        "presenca.mudanca",
        json!({"jid": JID_ANA, "presenca": {"estado": "ausente", "texto": null}}),
    );
    api.semear_evento("dispositivos.mudanca", json!({"jid": JID_ANA}));
    api.semear_evento(
        "confianca.mudanca",
        json!({"jid": JID_ANA, "device_id": 111, "confianca": "verificada"}),
    );
    api.semear_evento(
        "sereno.conexao",
        json!({"conectado": true, "desde": "2026-12-25T09:00:00Z"}),
    );
    emitir_lauda(&mut cliente);
    executar(cliente.abrir_eventos()).expect("fluxo abre");

    let evento = executar(cliente.proximo_evento()).expect("evento 1");
    match evento {
        EventoSessao::MensagemNova(m) => {
            assert_eq!(m.id, "m9");
            assert_eq!(m.texto.as_deref(), Some("cheguei pelo fluxo"));
        }
        outra => panic!("evento inesperado: {outra:?}"),
    }
    let evento = executar(cliente.proximo_evento()).expect("evento 2");
    assert!(
        matches!(&evento, EventoSessao::PresencaMudanca { jid, presenca }
            if jid == JID_ANA && presenca.estado == EstadoPresenca::Ausente),
        "{evento:?}"
    );
    let evento = executar(cliente.proximo_evento()).expect("evento 3");
    assert!(
        matches!(&evento, EventoSessao::DispositivosMudanca { jid } if jid == JID_ANA),
        "{evento:?}"
    );
    let evento = executar(cliente.proximo_evento()).expect("evento 4");
    assert!(
        matches!(
            &evento,
            EventoSessao::ConfiancaMudanca {
                device_id: 111,
                confianca: Confianca::Verificada,
                ..
            }
        ),
        "{evento:?}"
    );
    let evento = executar(cliente.proximo_evento()).expect("evento 5");
    assert!(
        matches!(
            &evento,
            EventoSessao::SerenoConexao {
                conectado: true,
                ..
            }
        ),
        "{evento:?}"
    );
    // O fluxo acabou: a queda é nomeada, não um evento inventado.
    let erro = executar(cliente.proximo_evento()).expect_err("fluxo fechado");
    assert!(
        matches!(erro, ErroSereno::Transporte(ErroHttp::CanalFechado)),
        "{erro}"
    );
}

#[test]
fn evento_desconhecido_nao_derruba_o_fluxo() {
    let (api, mut cliente) = montar_lauda();
    api.semear_evento("reacao.nova", json!({"emoji": "❤"}));
    api.semear_evento("mensagem.nova", dados_mensagem_nova());
    emitir_lauda(&mut cliente);
    executar(cliente.abrir_eventos()).expect("fluxo abre");
    let evento = executar(cliente.proximo_evento()).expect("evento desconhecido");
    assert!(
        matches!(&evento, EventoSessao::Desconhecido { tipo, .. } if tipo == "reacao.nova"),
        "{evento:?}"
    );
    let evento = executar(cliente.proximo_evento()).expect("o fluxo segue");
    assert!(
        matches!(evento, EventoSessao::MensagemNova(_)),
        "{evento:?}"
    );
}

#[test]
fn evento_conhecido_com_dados_fora_da_forma_e_protocolo() {
    let (api, mut cliente) = montar_lauda();
    // mensagem.estado sem o id obrigatório da carga.
    api.semear_evento("mensagem.estado", json!({"estado": "entregue"}));
    emitir_lauda(&mut cliente);
    executar(cliente.abrir_eventos()).expect("fluxo abre");
    let erro = executar(cliente.proximo_evento()).expect_err("carga inválida recusa");
    assert!(matches!(erro, ErroSereno::Protocolo(_)), "{erro}");
}

#[test]
fn reconexao_retoma_do_ultimo_cursor() {
    let (api, mut cliente) = montar_lauda();
    api.semear_evento("mensagem.nova", dados_mensagem_nova());
    api.semear_evento("dispositivos.mudanca", json!({"jid": JID_ANA}));
    emitir_lauda(&mut cliente);
    executar(cliente.abrir_eventos()).expect("fluxo abre");
    executar(cliente.proximo_evento()).expect("evento 1");
    executar(cliente.proximo_evento()).expect("evento 2");
    executar(cliente.fechar_eventos());
    api.semear_evento(
        "presenca.mudanca",
        json!({"jid": JID_BETO, "presenca": {"estado": "disponivel", "texto": null}}),
    );
    executar(cliente.abrir_eventos()).expect("fluxo reabre");
    let pedido = api.ultimo_pedido();
    assert_eq!(pedido.cabecalho("Last-Event-ID"), Some("ev-2"));
    let evento = executar(cliente.proximo_evento()).expect("só o evento novo");
    assert!(
        matches!(&evento, EventoSessao::PresencaMudanca { jid, .. } if jid == JID_BETO),
        "{evento:?}"
    );
}

#[test]
fn cursor_fora_da_retencao_pede_sincronizacao() {
    let (api, mut cliente) = montar_lauda();
    api.semear_evento("mensagem.nova", dados_mensagem_nova());
    emitir_lauda(&mut cliente);
    executar(cliente.abrir_eventos()).expect("fluxo abre");
    executar(cliente.proximo_evento()).expect("evento 1");
    executar(cliente.fechar_eventos());
    api.purgar_historico();
    executar(cliente.abrir_eventos()).expect("fluxo reabre");
    let evento = executar(cliente.proximo_evento()).expect("sincronização é o primeiro");
    assert_eq!(evento, EventoSessao::SincronizacaoNecessaria);
}

#[test]
fn eventos_sem_sessao_e_sessao_ausente() {
    let (_api, mut cliente) = montar_lauda();
    let erro = executar(cliente.abrir_eventos()).expect_err("sem sessão não abre fluxo");
    assert_eq!(erro, ErroSereno::SessaoAusente);
}

#[test]
fn abrir_eventos_com_token_revogado_devolve_o_envelope() {
    let (api, mut cliente) = montar_lauda();
    emitir_lauda(&mut cliente);
    api.revogar_token("token-1");
    let erro = executar(cliente.abrir_eventos()).expect_err("fluxo recusado");
    assert!(
        matches!(&erro, ErroSereno::Api(e) if e.status == 401 && e.codigo == CodigoErro::SessaoInvalida),
        "{erro}"
    );
    assert!(cliente.sessao().is_none(), "a sessão morta é esquecida");
}

// ---------- parser SSE ----------

#[test]
fn parser_monta_frames_de_pedacos_e_ignora_comentarios() {
    let mut analisador = AnalisadorSse::new();
    let frame =
        ": comentário\r\nid: ev-1\r\nevent: mensagem.nova\r\ndata: {\"a\":\r\ndata: 1}\r\n\r\n";
    let mut eventos = Vec::new();
    for caractere in frame.chars() {
        eventos.extend(analisador.empurrar(&caractere.to_string()));
    }
    assert_eq!(eventos.len(), 1);
    assert_eq!(eventos[0].id.as_deref(), Some("ev-1"));
    assert_eq!(eventos[0].evento.as_deref(), Some("mensagem.nova"));
    assert_eq!(eventos[0].dados, "{\"a\":\n1}");
}

#[test]
fn parser_descarta_frame_sem_dados_e_incompleto() {
    let mut analisador = AnalisadorSse::new();
    // Frame só com id/evento, sem data: não despacha.
    assert!(analisador.empurrar("id: ev-9\nevent: ping\n\n").is_empty());
    // Frame cortado no meio não sai meio-entregue.
    assert!(analisador.empurrar("data: {\"par").is_empty());
    let eventos = analisador.empurrar("cial\"}\n\n");
    assert_eq!(eventos.len(), 1);
    assert_eq!(eventos[0].dados, "{\"parcial\"}");
}

// ---------------------------------------------------------------------------
// Endurecimento da ph7: os sobreviventes da primeira rodada de
// mutação (27 missed em 230) viram casos nomeados aqui.
// ---------------------------------------------------------------------------

#[test]
fn instante_unix_nas_fronteiras() {
    // Fronteiras válidas de hora/minuto/segundo (o `>=` no lugar do
    // `>` rejeitaria o próprio limite).
    assert_eq!(instante_unix("2026-12-25T23:59:59Z"), Some(1_798_243_199));
    // Mês de 30 dias no último dia (o braço 4|6|9|11 de dias_no_mes).
    assert_eq!(instante_unix("2026-04-30T00:00:00Z"), Some(1_777_507_200));
    // Regra de século do bissexto: 1900 não é, 2000 é.
    assert_eq!(instante_unix("1900-02-29T00:00:00Z"), None);
    assert_eq!(instante_unix("2000-02-29T00:00:00Z"), Some(951_782_400));
    // Ano zero: exercita o ramo de era negativa do days_from_civil.
    assert_eq!(instante_unix("0000-01-01T00:00:00Z"), Some(-62_167_219_200));
    // Dia zero não existe, em mês válido.
    assert_eq!(instante_unix("2026-12-00T10:03:00Z"), None);
    // Cada separador quebrado sozinho recusa.
    for texto in [
        "2026/12-25T10:03:00Z",
        "2026-12/25T10:03:00Z",
        "2026-12-25T10-03:00Z",
        "2026-12-25T10:03-00Z",
    ] {
        assert_eq!(instante_unix(texto), None, "{texto}");
    }
    // Lixo depois do Z recusa (a guarda de fim de texto).
    assert_eq!(instante_unix("2026-12-25T10:03:00ZZ"), None);
    assert_eq!(instante_unix("2026-12-25T10:03:00Z9"), None);
}

#[test]
fn instante_unix_fusos_nas_fronteiras() {
    // Deslocamento com minutos: pega a aritmética hh*3600 + mm*60
    // inteira (com mm = 0 os mutantes se escondiam).
    assert_eq!(
        instante_unix("2026-12-25T10:03:00+05:30"),
        Some(1_798_173_180)
    );
    assert_eq!(
        instante_unix("2026-12-25T06:33:00-03:30"),
        Some(1_798_192_980)
    );
    // Fronteiras válidas do deslocamento.
    assert_eq!(
        instante_unix("2026-12-25T10:03:00+23:59"),
        Some(1_798_106_640)
    );
    assert_eq!(
        instante_unix("2026-12-25T10:03:00+00:59"),
        Some(1_798_189_440)
    );
    // Fora da faixa e fora da forma.
    for texto in [
        "2026-12-25T10:03:00+24:00",
        "2026-12-25T10:03:00+02:60",
        "2026-12-25T10:03:00+02-00",
        "2026-12-25T10:03:00+0200",
        "2026-12-25T10:03:00+02:0",
    ] {
        assert_eq!(instante_unix(texto), None, "{texto}");
    }
    // Fração seguida de fuso: o cursor depois da fração é onde o
    // sinal mora (mutante lia o `:` três casas antes).
    assert_eq!(
        instante_unix("2026-12-25T10:03:00.5+02:00"),
        Some(1_798_185_780)
    );
}

#[test]
fn parser_ignora_id_com_nul() {
    // A regra do SSE: `id` com NUL é ignorado inteiro — o frame sai
    // sem cursor, não com o cursor envenenado.
    let mut analisador = AnalisadorSse::new();
    let frames = analisador.empurrar("id: ev\u{0}1\ndata: x\n\n");
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].id, None);
    assert_eq!(frames[0].dados, "x");
}

#[test]
fn fechar_eventos_encerra_o_fluxo() {
    let (api, mut cliente) = montar_lauda();
    // Dois eventos no histórico: o segundo é o que um fechar
    // desligado entregaria por engano.
    api.semear_evento("dispositivos.mudanca", json!({"jid": JID_ANA}));
    api.semear_evento("dispositivos.mudanca", json!({"jid": JID_BETO}));
    emitir_lauda(&mut cliente);
    executar(cliente.abrir_eventos()).expect("abrir o fluxo");
    let _primeiro = executar(cliente.proximo_evento()).expect("o primeiro evento");
    executar(cliente.fechar_eventos());
    // Fechado de verdade: o próximo evento é o canal fechado, não
    // o segundo evento da fila.
    let erro = executar(cliente.proximo_evento()).unwrap_err();
    assert!(
        matches!(erro, ErroSereno::Transporte(ErroHttp::CanalFechado)),
        "{erro:?}"
    );
}
