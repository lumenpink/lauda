//! Suíte da descoberta host-meta (XEP-0156) contra o dublê de
//! busca (spec de implementação do lauda#279): as duas variantes
//! do documento (XRD e JRD), a seleção por `rel` e os erros
//! nomeados por estágio. As fixtures espelham o formato real do
//! Prosody da Lumen, anonimizado (decisão 7 da spec): mesmos
//! elementos, mesma ordem — o `xbosh` antes do `websocket`.

mod comum;

use std::collections::HashMap;
use std::str::FromStr;

use cochicho_core::descoberta::{
    EndpointDescoberto, ErroBusca, ErroDescoberta, FormatoDocumento, PortaBusca, RespostaBusca,
    descobrir_endpoint,
};
use comum::executar;
use jid::BareJid;

const URL_XRD: &str = "https://exemplo.org/.well-known/host-meta";
const URL_JRD: &str = "https://exemplo.org/.well-known/host-meta.json";
const WS_ESPERADO: &str = "wss://xmpp.exemplo.org:5281/xmpp-websocket";
const BOSH_ESPERADO: &str = "https://xmpp.exemplo.org:5281/http-bind";

/// O XRD no formato real dela: xbosh primeiro, websocket depois.
const XRD_COMPLETO: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<XRD xmlns="http://docs.oasis-open.org/ns/xri/xrd-1.0">
  <Link rel="urn:xmpp:alt-connections:xbosh" href="https://xmpp.exemplo.org:5281/http-bind" />
  <Link rel="urn:xmpp:alt-connections:websocket" href="wss://xmpp.exemplo.org:5281/xmpp-websocket" />
</XRD>
"#;

/// O JRD no formato real dela: os mesmos links, na mesma ordem.
const JRD_COMPLETO: &str = r#"{"links":[{"rel":"urn:xmpp:alt-connections:xbosh","href":"https://xmpp.exemplo.org:5281/http-bind"},{"rel":"urn:xmpp:alt-connections:websocket","href":"wss://xmpp.exemplo.org:5281/xmpp-websocket"}]}"#;

fn conta() -> BareJid {
    BareJid::from_str("lab@exemplo.org").expect("jid válido")
}

fn ok(corpo: &str) -> Result<RespostaBusca, ErroBusca> {
    Ok(RespostaBusca {
        status: 200,
        corpo: corpo.to_owned(),
    })
}

fn status(codigo: u16) -> Result<RespostaBusca, ErroBusca> {
    Ok(RespostaBusca {
        status: codigo,
        corpo: String::new(),
    })
}

/// Dublê da porta de busca: tabela URL → resposta, registrando os
/// pedidos (a ordem e a ausência de pedidos são parte do contrato).
struct BuscaFalsa {
    rotas: HashMap<String, Result<RespostaBusca, ErroBusca>>,
    pedidos: Vec<String>,
}

impl BuscaFalsa {
    fn nova() -> Self {
        BuscaFalsa {
            rotas: HashMap::new(),
            pedidos: Vec::new(),
        }
    }

    fn com_rota(mut self, url: &str, resposta: Result<RespostaBusca, ErroBusca>) -> Self {
        self.rotas.insert(url.to_owned(), resposta);
        self
    }
}

impl PortaBusca for BuscaFalsa {
    async fn buscar(&mut self, url: &str) -> Result<RespostaBusca, ErroBusca> {
        self.pedidos.push(url.to_owned());
        match self.rotas.get(url) {
            Some(resposta) => resposta.clone(),
            None => status(404),
        }
    }
}

/// O padrão de chamada da casca (spec, decisão 6): com endpoint
/// explícito, a descoberta nem roda; sem ele, o descoberto vale.
async fn padrao_da_casca(
    busca: &mut BuscaFalsa,
    explicito: Option<&str>,
    conta: &BareJid,
) -> Result<String, ErroDescoberta> {
    if let Some(url) = explicito {
        return Ok(url.to_owned());
    }
    descobrir_endpoint(busca, conta)
        .await
        .map(|descoberto| descoberto.websocket)
}

#[test]
fn descobre_websocket_do_xrd_com_o_bosh_antes_no_documento() {
    let mut busca = BuscaFalsa::nova().com_rota(URL_XRD, ok(XRD_COMPLETO));
    let descoberto: EndpointDescoberto =
        executar(descobrir_endpoint(&mut busca, &conta())).expect("descoberta deve completar");
    assert_eq!(descoberto.websocket, WS_ESPERADO);
    assert_eq!(descoberto.bosh.as_deref(), Some(BOSH_ESPERADO));
    // O XRD serviu: o JRD nem é buscado.
    assert_eq!(busca.pedidos, vec![URL_XRD.to_owned()]);
}

#[test]
fn descobre_do_jrd_quando_o_xrd_esta_ausente() {
    let mut busca = BuscaFalsa::nova().com_rota(URL_JRD, ok(JRD_COMPLETO));
    let descoberto =
        executar(descobrir_endpoint(&mut busca, &conta())).expect("descoberta deve completar");
    assert_eq!(descoberto.websocket, WS_ESPERADO);
    assert_eq!(descoberto.bosh.as_deref(), Some(BOSH_ESPERADO));
    assert_eq!(
        busca.pedidos,
        vec![URL_XRD.to_owned(), URL_JRD.to_owned()]
    );
}

#[test]
fn status_de_erro_do_xrd_conta_como_ausencia_e_o_jrd_vale() {
    let mut busca = BuscaFalsa::nova()
        .com_rota(URL_XRD, status(500))
        .com_rota(URL_JRD, ok(JRD_COMPLETO));
    let descoberto =
        executar(descobrir_endpoint(&mut busca, &conta())).expect("descoberta deve completar");
    assert_eq!(descoberto.websocket, WS_ESPERADO);
    assert_eq!(
        busca.pedidos,
        vec![URL_XRD.to_owned(), URL_JRD.to_owned()]
    );
}

#[test]
fn documento_so_com_bosh_e_sem_link_compativel_nomeando_o_bosh() {
    let xrd = r#"<?xml version="1.0" encoding="UTF-8"?>
<XRD xmlns="http://docs.oasis-open.org/ns/xri/xrd-1.0">
  <Link rel="urn:xmpp:alt-connections:xbosh" href="https://xmpp.exemplo.org:5281/http-bind" />
</XRD>
"#;
    let mut busca = BuscaFalsa::nova().com_rota(URL_XRD, ok(xrd));
    let erro = executar(descobrir_endpoint(&mut busca, &conta()))
        .expect_err("sem websocket não há descoberta");
    assert_eq!(
        erro,
        ErroDescoberta::SemLinkCompativel {
            bosh: Some(BOSH_ESPERADO.to_owned()),
        }
    );
}

#[test]
fn documento_sem_link_nenhum_e_sem_link_compativel_sem_bosh() {
    let xrd = r#"<?xml version="1.0" encoding="UTF-8"?>
<XRD xmlns="http://docs.oasis-open.org/ns/xri/xrd-1.0">
  <Link rel="author" href="https://exemplo.org/sobre" />
</XRD>
"#;
    let mut busca = BuscaFalsa::nova().com_rota(URL_XRD, ok(xrd));
    let erro = executar(descobrir_endpoint(&mut busca, &conta()))
        .expect_err("sem link xmpp não há descoberta");
    assert_eq!(erro, ErroDescoberta::SemLinkCompativel { bosh: None });
}

#[test]
fn jrd_sem_membro_links_e_documento_valido_sem_link() {
    let mut busca = BuscaFalsa::nova().com_rota(URL_JRD, ok("{}"));
    let erro = executar(descobrir_endpoint(&mut busca, &conta()))
        .expect_err("jrd sem links não descobre");
    assert_eq!(erro, ErroDescoberta::SemLinkCompativel { bosh: None });
}

#[test]
fn xrd_malformado_e_documento_invalido_sem_cair_pro_jrd() {
    let mut busca = BuscaFalsa::nova()
        .com_rota(URL_XRD, ok("isto não é xml"))
        .com_rota(URL_JRD, ok(JRD_COMPLETO));
    let erro = executar(descobrir_endpoint(&mut busca, &conta()))
        .expect_err("documento malformado não descobre");
    assert!(matches!(
        erro,
        ErroDescoberta::DocumentoInvalido {
            formato: FormatoDocumento::Xrd,
            ..
        }
    ));
    // Fail-fast (decisão 3): o JRD válido ao lado não é consultado.
    assert_eq!(busca.pedidos, vec![URL_XRD.to_owned()]);
}

#[test]
fn xrd_com_raiz_fora_do_namespace_e_documento_invalido() {
    let xrd = r#"<XRD xmlns="urn:outra-coisa">
  <Link rel="urn:xmpp:alt-connections:websocket" href="wss://xmpp.exemplo.org:5281/xmpp-websocket" />
</XRD>
"#;
    let mut busca = BuscaFalsa::nova().com_rota(URL_XRD, ok(xrd));
    let erro = executar(descobrir_endpoint(&mut busca, &conta()))
        .expect_err("raiz fora da forma XRD não descobre");
    assert!(matches!(
        erro,
        ErroDescoberta::DocumentoInvalido {
            formato: FormatoDocumento::Xrd,
            ..
        }
    ));
}

#[test]
fn jrd_malformado_e_documento_invalido() {
    let mut busca = BuscaFalsa::nova().com_rota(URL_JRD, ok("{\"links\": ["));
    let erro = executar(descobrir_endpoint(&mut busca, &conta()))
        .expect_err("json quebrado não descobre");
    assert!(matches!(
        erro,
        ErroDescoberta::DocumentoInvalido {
            formato: FormatoDocumento::Jrd,
            ..
        }
    ));
}

#[test]
fn ausencia_nas_duas_variantes_e_sem_documento() {
    let mut busca = BuscaFalsa::nova();
    let erro = executar(descobrir_endpoint(&mut busca, &conta()))
        .expect_err("sem documento não há descoberta");
    assert_eq!(
        erro,
        ErroDescoberta::SemDocumento {
            dominio: "exemplo.org".to_owned(),
        }
    );
    assert_eq!(
        busca.pedidos,
        vec![URL_XRD.to_owned(), URL_JRD.to_owned()]
    );
}

#[test]
fn erro_de_transporte_aborta_no_estagio_busca() {
    let mut busca = BuscaFalsa::nova().com_rota(
        URL_XRD,
        Err(ErroBusca::Tls("certificado vencido".to_owned())),
    );
    let erro = executar(descobrir_endpoint(&mut busca, &conta()))
        .expect_err("falha de transporte não descobre");
    assert_eq!(
        erro,
        ErroDescoberta::Busca(ErroBusca::Tls("certificado vencido".to_owned()))
    );
    // Não é ausência: a segunda variante nem é tentada.
    assert_eq!(busca.pedidos, vec![URL_XRD.to_owned()]);
}

#[test]
fn link_websocket_sem_href_e_ignorado_e_o_segundo_vale() {
    let xrd = r#"<?xml version="1.0" encoding="UTF-8"?>
<XRD xmlns="http://docs.oasis-open.org/ns/xri/xrd-1.0">
  <Link rel="urn:xmpp:alt-connections:websocket" />
  <Link rel="urn:xmpp:alt-connections:websocket" href="wss://xmpp.exemplo.org:5281/xmpp-websocket" />
</XRD>
"#;
    let mut busca = BuscaFalsa::nova().com_rota(URL_XRD, ok(xrd));
    let descoberto =
        executar(descobrir_endpoint(&mut busca, &conta())).expect("descoberta deve completar");
    assert_eq!(descoberto.websocket, WS_ESPERADO);
}

#[test]
fn multiplos_links_websocket_o_primeiro_vale() {
    let xrd = r#"<?xml version="1.0" encoding="UTF-8"?>
<XRD xmlns="http://docs.oasis-open.org/ns/xri/xrd-1.0">
  <Link rel="urn:xmpp:alt-connections:websocket" href="wss://primeiro.exemplo.org/xmpp-websocket" />
  <Link rel="urn:xmpp:alt-connections:websocket" href="wss://segundo.exemplo.org/xmpp-websocket" />
</XRD>
"#;
    let mut busca = BuscaFalsa::nova().com_rota(URL_XRD, ok(xrd));
    let descoberto =
        executar(descobrir_endpoint(&mut busca, &conta())).expect("descoberta deve completar");
    assert_eq!(
        descoberto.websocket,
        "wss://primeiro.exemplo.org/xmpp-websocket"
    );
    assert_eq!(descoberto.bosh, None);
}

#[test]
fn com_explicito_configurado_a_descoberta_nem_roda() {
    let mut busca = BuscaFalsa::nova().com_rota(URL_XRD, ok(XRD_COMPLETO));
    let url = executar(padrao_da_casca(
        &mut busca,
        Some("wss://casa.exemplo.org/xmpp-websocket"),
        &conta(),
    ))
    .expect("explícito resolve sem descoberta");
    assert_eq!(url, "wss://casa.exemplo.org/xmpp-websocket");
    assert!(busca.pedidos.is_empty());
}

#[test]
fn sem_explicito_o_padrao_da_casca_usa_o_descoberto() {
    let mut busca = BuscaFalsa::nova().com_rota(URL_XRD, ok(XRD_COMPLETO));
    let url = executar(padrao_da_casca(&mut busca, None, &conta()))
        .expect("descoberto resolve no padrão da casca");
    assert_eq!(url, WS_ESPERADO);
}

#[test]
fn link_em_namespace_alheio_e_ignorado_mesmo_com_o_rel_certo() {
    // Um `Link` fora do namespace XRD não é declaração host-meta,
    // ainda que o nome do elemento e o `rel` coincidam.
    let xrd = r#"<?xml version="1.0" encoding="UTF-8"?>
<XRD xmlns="http://docs.oasis-open.org/ns/xri/xrd-1.0">
  <Link xmlns="urn:namespace-alheia" rel="urn:xmpp:alt-connections:websocket" href="wss://alheio.exemplo.org/xmpp-websocket" />
  <Link rel="urn:xmpp:alt-connections:websocket" href="wss://xmpp.exemplo.org:5281/xmpp-websocket" />
</XRD>
"#;
    let mut busca = BuscaFalsa::nova().com_rota(URL_XRD, ok(xrd));
    let descoberto =
        executar(descobrir_endpoint(&mut busca, &conta())).expect("descoberta deve completar");
    assert_eq!(descoberto.websocket, WS_ESPERADO);
}

#[test]
fn a_fonte_do_erro_de_busca_e_o_erro_da_porta() {
    use std::error::Error;
    let erro = ErroDescoberta::Busca(ErroBusca::Dns("nxdomain".to_owned()));
    let fonte = erro.source().expect("o erro de busca tem fonte");
    assert_eq!(fonte.to_string(), "dns: nxdomain");
    let sem_fonte = ErroDescoberta::SemDocumento {
        dominio: "exemplo.org".to_owned(),
    };
    assert!(sem_fonte.source().is_none());
}

#[test]
fn erros_nomeiam_o_estagio_no_display() {
    assert!(
        ErroDescoberta::SemDocumento {
            dominio: "exemplo.org".to_owned(),
        }
        .to_string()
        .starts_with("sem-documento:")
    );
    assert!(
        ErroDescoberta::DocumentoInvalido {
            formato: FormatoDocumento::Jrd,
            detalhe: "json quebrado".to_owned(),
        }
        .to_string()
        .starts_with("documento-invalido:")
    );
    assert!(
        ErroDescoberta::SemLinkCompativel { bosh: None }
            .to_string()
            .starts_with("sem-link-compativel:")
    );
    assert!(
        ErroDescoberta::Busca(ErroBusca::Dns("nxdomain".to_owned()))
            .to_string()
            .starts_with("busca:")
    );
}
