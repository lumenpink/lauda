//! A API do Sereno falsa: o contrato do sereno#14 em miniatura,
//! implementando `PortaHttp` em memória (spec de implementação do
//! lauda#271, decisão 6).
//!
//! Não é um gravador de respostas: o dublê **executa** as regras do
//! contrato — emissão com teto por casca, origem observada, escopo
//! por operação com `escopo_faltante`, erros nomeados, paginação
//! por cursor e o fluxo SSE com `Last-Event-ID` e retenção. Se o
//! dublê divergir do contrato, o réu é o dublê: a fonte é o
//! `api.md` + o OpenAPI do Sereno.
//!
//! Reativo como o servidor XMPP falso do #269: nenhum futuro pende
//! de verdade, então o executor mínimo de `comum` dirige tudo.

#![allow(dead_code)]

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use cochicho_core::adaptador_sereno::{
    CanalTextos, ErroHttp, MetodoHttp, PedidoHttp, PortaHttp, RespostaFluxo, RespostaHttp,
};
use cochicho_core::sereno::{
    Casca, CodigoErro, Confianca, Contato, Conversa, CorpoErro, Direcao, Dispositivo,
    DispositivoContato, DispositivoProprio, EmissaoPedido, EnvelopeErro, Escopo, EstadoMensagem,
    EstadoPresenca, Ilegivel, Mensagem, PaginaMensagens, PerfilDispositivo, Presenca, Sala,
    SessaoCriada, SessaoRenovada, SessaoResumo,
};
use serde_json::{Value, json};

/// Fingerprint do device do Sereno no dublê.
pub const FP_SERENO: &str =
    "aaaa0000 bbbb1111 cccc2222 dddd3333 eeee4444 ffff5555 00006666 11117777";
/// Fingerprint do outro device da conta.
pub const FP_OUTRO_DEVICE: &str =
    "99998888 77776666 55554444 33332222 11110000 ffffeeee ddddcccc bbbbaaaa";
/// Fingerprint do device 111 da Ana (forma válida, 8×8).
pub const FP_ANA_1: &str = "01234567 89abcdef 01234567 89abcdef 01234567 89abcdef 01234567 89abcdef";
/// Fingerprint do device 222 da Ana.
pub const FP_ANA_2: &str = "fedcba98 76543210 fedcba98 76543210 fedcba98 76543210 fedcba98 76543210";

/// JID da conversa semeada com mensagens.
pub const JID_ANA: &str = "ana@lumen.pink";
/// JID da conversa semeada vazia.
pub const JID_BETO: &str = "beto@lumen.pink";

/// Um pedido que o cliente fez, registrado pra asserção de fio.
#[derive(Debug, Clone)]
pub struct PedidoRegistrado {
    /// O método.
    pub metodo: MetodoHttp,
    /// A URL completa.
    pub caminho: String,
    /// Os cabeçalhos, em ordem.
    pub cabecalhos: Vec<(String, String)>,
    /// O corpo, quando há.
    pub corpo: Option<String>,
}

impl PedidoRegistrado {
    /// Um cabeçalho pelo nome (sem distinguir caixa).
    pub fn cabecalho(&self, nome: &str) -> Option<&str> {
        self.cabecalhos
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(nome))
            .map(|(_, v)| v.as_str())
    }

    /// O caminho sem a base (`/v1/...` em diante).
    pub fn recurso(&self) -> &str {
        match self.caminho.find("/v1/") {
            Some(i) => &self.caminho[i..],
            None => &self.caminho,
        }
    }
}

/// Um evento do script do dublê, antes de virar frame SSE.
#[derive(Debug, Clone)]
pub struct EventoFalso {
    /// O id do frame (cursor).
    pub id: String,
    /// O tipo (`mensagem.nova`, …).
    pub tipo: String,
    /// A carga (`dados` do objeto Evento).
    pub dados: Value,
}

#[derive(Debug)]
struct SessaoFalsa {
    id: String,
    token: String,
    casca: String,
    origem: String,
    escopos: Vec<String>,
    revogada: bool,
}

#[derive(Debug)]
struct EstadoFalso {
    pedidos: Vec<PedidoRegistrado>,
    sessoes: Vec<SessaoFalsa>,
    sequencia_sessao: u32,
    sequencia_evento: u32,
    historico: Vec<EventoFalso>,
    forcar: VecDeque<(u16, String)>,
    falhar_fluxo: Option<(u16, String)>,
    tamanho_pedaco: usize,
}

/// A API falsa, compartilhável com os fluxos que ela abre.
#[derive(Debug, Clone)]
pub struct ApiSerenoFalsa {
    estado: Rc<RefCell<EstadoFalso>>,
}

impl Default for ApiSerenoFalsa {
    fn default() -> Self {
        ApiSerenoFalsa::new()
    }
}

impl ApiSerenoFalsa {
    /// Um dublê novo, sem sessões, com as conversas e devices
    /// semeados das constantes deste módulo.
    pub fn new() -> Self {
        ApiSerenoFalsa {
            estado: Rc::new(RefCell::new(EstadoFalso {
                pedidos: Vec::new(),
                sessoes: Vec::new(),
                sequencia_sessao: 0,
                sequencia_evento: 0,
                historico: Vec::new(),
                forcar: VecDeque::new(),
                falhar_fluxo: None,
                tamanho_pedaco: 13,
            })),
        }
    }

    /// Os pedidos registrados, na ordem.
    pub fn pedidos(&self) -> Vec<PedidoRegistrado> {
        self.estado.borrow().pedidos.clone()
    }

    /// O último pedido registrado.
    pub fn ultimo_pedido(&self) -> PedidoRegistrado {
        self.estado
            .borrow()
            .pedidos
            .last()
            .expect("ao menos um pedido")
            .clone()
    }

    /// Força a próxima resposta comum (status + corpo crus): pros
    /// testes de protocolo (resposta fora do contrato).
    pub fn forcar_resposta(&self, status: u16, corpo: &str) {
        self.estado
            .borrow_mut()
            .forcar
            .push_back((status, corpo.to_owned()));
    }

    /// Força a abertura do próximo fluxo a nascer com este status e
    /// este corpo (o envelope de erro drenável).
    pub fn falhar_proximo_fluxo(&self, status: u16, corpo: &str) {
        self.estado.borrow_mut().falhar_fluxo = Some((status, corpo.to_owned()));
    }

    /// O tamanho (em caracteres) de cada pedaço do fluxo SSE: o
    /// padrão (13) parte frames em pontos arbitrários de propósito.
    pub fn tamanho_pedaco(&self, n: usize) {
        self.estado.borrow_mut().tamanho_pedaco = n.max(1);
    }

    /// Semeia um evento no histórico do fluxo.
    pub fn semear_evento(&self, tipo: &str, dados: Value) {
        let mut estado = self.estado.borrow_mut();
        estado.sequencia_evento += 1;
        let id = format!("ev-{}", estado.sequencia_evento);
        estado.historico.push(EventoFalso {
            id,
            tipo: tipo.to_owned(),
            dados,
        });
    }

    /// Esvazia o histórico de eventos (a retenção do contrato
    /// passou): um cursor antigo vira `sincronizacao.necessaria` na
    /// próxima abertura do fluxo.
    pub fn purgar_historico(&self) {
        self.estado.borrow_mut().historico.clear();
    }

    /// Revoga por fora a sessão do token dado (simula revogação por
    /// outra casca): a próxima chamada dela é `sessao-invalida`.
    pub fn revogar_token(&self, token: &str) {
        let mut estado = self.estado.borrow_mut();
        for sessao in &mut estado.sessoes {
            if sessao.token == token {
                sessao.revogada = true;
            }
        }
    }
}

/// Origens registradas por casca no dublê (a camada CORS do
/// contrato, api.md §2.6).
fn origens_da_casca(casca: &str) -> &'static [&'static str] {
    match casca {
        "lauda" => &["https://lauda.exemplo"],
        "autonomo" => &["https://cochicho.exemplo"],
        "embutido" => &["https://site.exemplo", "https://outro.exemplo"],
        _ => &[],
    }
}

/// Teto de escopos por casca (api.md §2.4).
fn teto_da_casca(casca: &str) -> &'static [&'static str] {
    match casca {
        "lauda" | "autonomo" => &["leitura", "envio", "confianca", "sessoes"],
        "embutido" => &["leitura", "envio"],
        _ => &[],
    }
}

fn erro_json(status: u16, codigo: CodigoErro, escopo_faltante: Option<Escopo>) -> RespostaHttp {
    let envelope = EnvelopeErro {
        erro: CorpoErro {
            codigo,
            mensagem: "recusa do dublê".to_owned(),
            escopo_faltante,
        },
    };
    RespostaHttp {
        status,
        corpo: serde_json::to_string(&envelope).expect("envelope serializa"),
    }
}

fn ok_json<T: serde::Serialize>(status: u16, valor: &T) -> RespostaHttp {
    RespostaHttp {
        status,
        corpo: serde_json::to_string(valor).expect("resposta serializa"),
    }
}

fn sem_corpo(status: u16) -> RespostaHttp {
    RespostaHttp {
        status,
        corpo: String::new(),
    }
}

/// Percent-decode de um segmento de caminho (o inverso do que o
/// cliente faz).
fn decodificar_segmento(texto: &str) -> String {
    let bytes = texto.as_bytes();
    let mut saida = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
            if let Ok(b) = u8::from_str_radix(hex, 16) {
                saida.push(b);
                i += 3;
                continue;
            }
        }
        saida.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&saida).into_owned()
}

/// As mensagens semeadas da Ana, da mais recente pra mais antiga
/// (a ordem que a API devolve).
fn mensagens_da_ana() -> Vec<Mensagem> {
    vec![
        Mensagem {
            id: "m3".to_owned(),
            conversa_jid: JID_ANA.to_owned(),
            direcao: Direcao::Entrada,
            texto: Some("oi, chegou?".to_owned()),
            ilegivel: None,
            estado: None,
            enviada_em: "2026-12-25T10:03:00Z".to_owned(),
            arquivo_id: Some("arc-3".to_owned()),
        },
        Mensagem {
            id: "m2".to_owned(),
            conversa_jid: JID_ANA.to_owned(),
            direcao: Direcao::Saida,
            texto: Some("chegou sim".to_owned()),
            ilegivel: None,
            estado: Some(EstadoMensagem::Confirmada),
            enviada_em: "2026-12-25T10:02:00Z".to_owned(),
            arquivo_id: Some("arc-2".to_owned()),
        },
        Mensagem {
            id: "m1".to_owned(),
            conversa_jid: JID_ANA.to_owned(),
            direcao: Direcao::Entrada,
            texto: None,
            ilegivel: Some(Ilegivel {
                estagio: "sem-slot-pro-nosso-device".to_owned(),
            }),
            estado: None,
            enviada_em: "2026-12-25T10:01:00Z".to_owned(),
            arquivo_id: Some("arc-1".to_owned()),
        },
    ]
}

impl ApiSerenoFalsa {
    /// Autentica o pedido contra as sessões do dublê, na ordem do
    /// contrato: token → origem vinculada → escopo.
    fn autenticar(
        estado: &EstadoFalso,
        pedido: &PedidoHttp,
        escopo: Option<Escopo>,
    ) -> Result<usize, RespostaHttp> {
        let token = pedido
            .cabecalhos
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case("authorization"))
            .and_then(|(_, v)| v.strip_prefix("Bearer "))
            .unwrap_or("");
        let Some(indice) = estado.sessoes.iter().position(|s| s.token == token) else {
            return Err(erro_json(401, CodigoErro::SessaoInvalida, None));
        };
        let sessao = &estado.sessoes[indice];
        if sessao.revogada {
            return Err(erro_json(401, CodigoErro::SessaoInvalida, None));
        }
        let origem = pedido
            .cabecalhos
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case("origin"))
            .map(|(_, v)| v.as_str())
            .unwrap_or("");
        if origem != sessao.origem {
            return Err(erro_json(403, CodigoErro::OrigemDivergente, None));
        }
        if let Some(escopo) = escopo {
            if !sessao.escopos.iter().any(|e| e == escopo.texto()) {
                return Err(erro_json(
                    403,
                    CodigoErro::TokenEscopoInsuficiente,
                    Some(escopo),
                ));
            }
        }
        Ok(indice)
    }

    fn emitir(&self, pedido: &PedidoHttp) -> RespostaHttp {
        let mut estado = self.estado.borrow_mut();
        let corpo = pedido.corpo.clone().unwrap_or_default();
        let Ok(emissao) = serde_json::from_str::<EmissaoPedido>(&corpo) else {
            return erro_json(401, CodigoErro::CredencialRecusada, None);
        };
        // A ordem de validação do api.md §3, uma falha por vez.
        if emissao.token_oidc == "oidc-sem-emissor" {
            return erro_json(503, CodigoErro::EmissaoNaoConfigurada, None);
        }
        if emissao.token_oidc.is_empty() || emissao.token_oidc == "oidc-invalido" {
            return erro_json(401, CodigoErro::CredencialRecusada, None);
        }
        if emissao.token_oidc == "oidc-outra-conta" {
            return erro_json(403, CodigoErro::ContaDivergente, None);
        }
        let casca = emissao.casca.texto().to_owned();
        let origem = pedido
            .cabecalhos
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case("origin"))
            .map(|(_, v)| v.clone())
            .unwrap_or_default();
        if !origens_da_casca(&casca).contains(&origem.as_str()) {
            return erro_json(403, CodigoErro::OrigemNaoPermitida, None);
        }
        let teto = teto_da_casca(&casca);
        let pedidos = emissao.escopos.unwrap_or_default();
        let efetivos: Vec<Escopo> = pedidos
            .into_iter()
            .filter(|e| teto.contains(&e.texto()))
            .collect();
        estado.sequencia_sessao += 1;
        let n = estado.sequencia_sessao;
        let criada = SessaoCriada {
            sessao_id: format!("sessao-{n}"),
            token: format!("token-{n}"),
            casca: emissao.casca,
            origem: origem.clone(),
            escopos: efetivos.clone(),
            criada_em: "2026-12-25T10:00:00Z".to_owned(),
            expira_em: "2027-01-24T10:00:00Z".to_owned(),
        };
        estado.sessoes.push(SessaoFalsa {
            id: criada.sessao_id.clone(),
            token: criada.token.clone(),
            casca,
            origem,
            escopos: efetivos.iter().map(|e| e.texto().to_owned()).collect(),
            revogada: false,
        });
        ok_json(201, &criada)
    }

    fn rotear(&self, pedido: &PedidoHttp) -> RespostaHttp {
        let recurso = match pedido.caminho.find("/v1/") {
            Some(i) => pedido.caminho[i..].to_owned(),
            None => return erro_json(404, CodigoErro::ConversaInexistente, None),
        };
        let (caminho, consulta) = match recurso.split_once('?') {
            Some((c, q)) => (c.to_owned(), q.to_owned()),
            None => (recurso, String::new()),
        };
        let partes: Vec<&str> = caminho.split('/').filter(|p| !p.is_empty()).collect();
        // partes[0] é "v1" sempre, pelo recorte acima.
        match (pedido.metodo, partes.as_slice()) {
            (MetodoHttp::Post, ["v1", "sessoes"]) => self.emitir(pedido),
            (MetodoHttp::Post, ["v1", "sessoes", "atual", "renovar"]) => {
                let estado = self.estado.borrow();
                match Self::autenticar(&estado, pedido, None) {
                    Ok(i) => ok_json(
                        200,
                        &SessaoRenovada {
                            sessao_id: estado.sessoes[i].id.clone(),
                            expira_em: "2027-02-23T10:00:00Z".to_owned(),
                        },
                    ),
                    Err(e) => e,
                }
            }
            (MetodoHttp::Get, ["v1", "sessoes"]) => {
                let estado = self.estado.borrow();
                match Self::autenticar(&estado, pedido, Some(Escopo::Sessoes)) {
                    Ok(_) => {
                        let lista: Vec<SessaoResumo> = estado
                            .sessoes
                            .iter()
                            .map(|s| SessaoResumo {
                                id: s.id.clone(),
                                casca: Casca::from(s.casca.clone()),
                                origem: s.origem.clone(),
                                escopos: s
                                    .escopos
                                    .iter()
                                    .map(|e| Escopo::from(e.clone()))
                                    .collect(),
                                criada_em: "2026-12-25T10:00:00Z".to_owned(),
                                ultimo_uso_em: None,
                                expira_em: "2027-01-24T10:00:00Z".to_owned(),
                                revogada_em: s
                                    .revogada
                                    .then(|| "2026-12-25T11:00:00Z".to_owned()),
                            })
                            .collect();
                        ok_json(200, &lista)
                    }
                    Err(e) => e,
                }
            }
            (MetodoHttp::Delete, ["v1", "sessoes"]) => {
                // Revogação por casca: ?casca=<casca>
                let casca_alvo = consulta
                    .split('&')
                    .find_map(|par| par.strip_prefix("casca="))
                    .unwrap_or("")
                    .to_owned();
                let mut estado = self.estado.borrow_mut();
                match Self::autenticar(&estado, pedido, Some(Escopo::Sessoes)) {
                    Ok(_) => {
                        for s in &mut estado.sessoes {
                            if s.casca == casca_alvo {
                                s.revogada = true;
                            }
                        }
                        sem_corpo(204)
                    }
                    Err(e) => e,
                }
            }
            (MetodoHttp::Delete, ["v1", "sessoes", alvo]) => {
                let alvo = alvo.to_owned();
                let mut estado = self.estado.borrow_mut();
                let autenticado = Self::autenticar(&estado, pedido, None);
                match autenticado {
                    Ok(i) => {
                        let propria = estado.sessoes[i].id == alvo;
                        if !propria
                            && !estado.sessoes[i]
                                .escopos
                                .iter()
                                .any(|e| e == Escopo::Sessoes.texto())
                        {
                            return erro_json(
                                403,
                                CodigoErro::TokenEscopoInsuficiente,
                                Some(Escopo::Sessoes),
                            );
                        }
                        match estado.sessoes.iter_mut().find(|s| s.id == alvo) {
                            Some(s) => {
                                s.revogada = true;
                                sem_corpo(204)
                            }
                            None => erro_json(404, CodigoErro::SessaoInexistente, None),
                        }
                    }
                    Err(e) => e,
                }
            }
            (MetodoHttp::Get, ["v1", "dispositivo"]) => {
                let estado = self.estado.borrow();
                match Self::autenticar(&estado, pedido, Some(Escopo::Leitura)) {
                    Ok(_) => ok_json(
                        200,
                        &Dispositivo {
                            device_id: 112233,
                            perfil: PerfilDispositivo::Legado,
                            fingerprint: FP_SERENO.to_owned(),
                            conectado: true,
                            conectado_desde: Some("2026-12-25T09:00:00Z".to_owned()),
                            bundle_integro: true,
                        },
                    ),
                    Err(e) => e,
                }
            }
            (MetodoHttp::Get, ["v1", "dispositivos"]) => {
                let estado = self.estado.borrow();
                match Self::autenticar(&estado, pedido, Some(Escopo::Leitura)) {
                    Ok(_) => ok_json(
                        200,
                        &vec![
                            DispositivoProprio {
                                device_id: 112233,
                                sereno: true,
                                fingerprint: FP_SERENO.to_owned(),
                                ativo: true,
                            },
                            DispositivoProprio {
                                device_id: 445566,
                                sereno: false,
                                fingerprint: FP_OUTRO_DEVICE.to_owned(),
                                ativo: true,
                            },
                        ],
                    ),
                    Err(e) => e,
                }
            }
            (MetodoHttp::Get, ["v1", "conversas"]) => {
                let estado = self.estado.borrow();
                match Self::autenticar(&estado, pedido, Some(Escopo::Leitura)) {
                    Ok(_) => {
                        let mut mensagens = mensagens_da_ana();
                        let ultima = mensagens.drain(..1).next().map(Box::new);
                        ok_json(
                            200,
                            &vec![
                                Conversa {
                                    jid: JID_ANA.to_owned(),
                                    ultima_mensagem: ultima,
                                    nao_lidas: 2,
                                    presenca: Presenca {
                                        estado: EstadoPresenca::Disponivel,
                                        texto: Some("por aqui".to_owned()),
                                    },
                                },
                                Conversa {
                                    jid: JID_BETO.to_owned(),
                                    ultima_mensagem: None,
                                    nao_lidas: 0,
                                    presenca: Presenca {
                                        estado: EstadoPresenca::Indisponivel,
                                        texto: None,
                                    },
                                },
                            ],
                        )
                    }
                    Err(e) => e,
                }
            }
            (MetodoHttp::Get, ["v1", "conversas", jid, "mensagens"]) => {
                let jid = decodificar_segmento(jid);
                let estado = self.estado.borrow();
                match Self::autenticar(&estado, pedido, Some(Escopo::Leitura)) {
                    Ok(_) => {
                        if jid != JID_ANA && jid != JID_BETO {
                            return erro_json(404, CodigoErro::ConversaInexistente, None);
                        }
                        let todas = if jid == JID_ANA {
                            mensagens_da_ana()
                        } else {
                            Vec::new()
                        };
                        let mut antes_de: Option<String> = None;
                        let mut limite: usize = 50;
                        for par in consulta.split('&') {
                            if let Some(v) = par.strip_prefix("antes_de=") {
                                antes_de = Some(decodificar_segmento(v));
                            }
                            if let Some(v) = par.strip_prefix("limite=") {
                                limite = v.parse().unwrap_or(50);
                            }
                        }
                        let inicio = match &antes_de {
                            Some(cursor) => {
                                todas.iter().position(|m| &m.id == cursor).map(|p| p + 1)
                            }
                            None => Some(0),
                        };
                        match inicio {
                            Some(i) => {
                                let resto = &todas[i..];
                                let pagina: Vec<Mensagem> =
                                    resto.iter().take(limite).cloned().collect();
                                ok_json(
                                    200,
                                    &PaginaMensagens {
                                        tem_mais: resto.len() > pagina.len(),
                                        mensagens: pagina,
                                    },
                                )
                            }
                            None => erro_json(404, CodigoErro::ConversaInexistente, None),
                        }
                    }
                    Err(e) => e,
                }
            }
            (MetodoHttp::Post, ["v1", "conversas", jid, "mensagens"]) => {
                let jid = decodificar_segmento(jid);
                let estado_borrow = self.estado.borrow();
                match Self::autenticar(&estado_borrow, pedido, Some(Escopo::Envio)) {
                    Ok(_) => {
                        drop(estado_borrow);
                        if jid != JID_ANA && jid != JID_BETO {
                            return erro_json(404, CodigoErro::ConversaInexistente, None);
                        }
                        let corpo = pedido.corpo.clone().unwrap_or_default();
                        let texto = serde_json::from_str::<Value>(&corpo)
                            .ok()
                            .and_then(|v| v["texto"].as_str().map(str::to_owned))
                            .unwrap_or_default();
                        if texto.is_empty() {
                            return erro_json(422, CodigoErro::MensagemVazia, None);
                        }
                        if texto.len() > 64 * 1024 {
                            return erro_json(422, CodigoErro::MensagemMuitoGrande, None);
                        }
                        let mut estado = self.estado.borrow_mut();
                        estado.sequencia_evento += 1;
                        let n = estado.sequencia_evento;
                        let mensagem = Mensagem {
                            id: format!("env-{n}"),
                            conversa_jid: jid.clone(),
                            direcao: Direcao::Saida,
                            texto: Some(texto),
                            ilegivel: None,
                            estado: Some(EstadoMensagem::Pendente),
                            enviada_em: "2026-12-25T10:05:00Z".to_owned(),
                            arquivo_id: None,
                        };
                        // O desfecho do envio chega pelo fluxo, como
                        // no contrato (§4.5).
                        estado.historico.push(EventoFalso {
                            id: format!("ev-{n}"),
                            tipo: "mensagem.estado".to_owned(),
                            dados: json!({
                                "id": mensagem.id,
                                "estado": "entregue",
                                "cobertura": {
                                    "cobertos": [111, 222],
                                    "sem_sessao": [333],
                                    "revogados": []
                                }
                            }),
                        });
                        ok_json(202, &mensagem)
                    }
                    Err(e) => e,
                }
            }
            (MetodoHttp::Post, ["v1", "conversas", jid, "leitura"]) => {
                let jid = decodificar_segmento(jid);
                let estado = self.estado.borrow();
                match Self::autenticar(&estado, pedido, Some(Escopo::Leitura)) {
                    Ok(_) => {
                        if jid != JID_ANA && jid != JID_BETO {
                            erro_json(404, CodigoErro::ConversaInexistente, None)
                        } else {
                            sem_corpo(204)
                        }
                    }
                    Err(e) => e,
                }
            }
            (MetodoHttp::Post, ["v1", "mensagens", _id, "confirmacao"]) => {
                let estado = self.estado.borrow();
                match Self::autenticar(&estado, pedido, Some(Escopo::Leitura)) {
                    Ok(_) => sem_corpo(204),
                    Err(e) => e,
                }
            }
            (MetodoHttp::Get, ["v1", "contatos", jid]) => {
                let jid = decodificar_segmento(jid);
                let estado = self.estado.borrow();
                match Self::autenticar(&estado, pedido, Some(Escopo::Leitura)) {
                    Ok(_) => ok_json(
                        200,
                        &Contato {
                            jid,
                            presenca: Presenca {
                                estado: EstadoPresenca::Disponivel,
                                texto: Some("por aqui".to_owned()),
                            },
                        },
                    ),
                    Err(e) => e,
                }
            }
            (MetodoHttp::Get, ["v1", "contatos", jid, "dispositivos"]) => {
                let jid = decodificar_segmento(jid);
                let estado = self.estado.borrow();
                match Self::autenticar(&estado, pedido, Some(Escopo::Leitura)) {
                    Ok(_) => {
                        let lista = if jid == JID_ANA {
                            vec![
                                DispositivoContato {
                                    device_id: 111,
                                    fingerprint: FP_ANA_1.to_owned(),
                                    confianca: Confianca::Desconhecida,
                                    ativo: true,
                                },
                                DispositivoContato {
                                    device_id: 222,
                                    fingerprint: FP_ANA_2.to_owned(),
                                    confianca: Confianca::Verificada,
                                    ativo: true,
                                },
                            ]
                        } else {
                            Vec::new()
                        };
                        ok_json(200, &lista)
                    }
                    Err(e) => e,
                }
            }
            (MetodoHttp::Post, ["v1", "contatos", jid, "dispositivos", device, "confianca"]) => {
                let jid = decodificar_segmento(jid);
                let device_id: u32 = device.parse().unwrap_or(0);
                let estado = self.estado.borrow();
                match Self::autenticar(&estado, pedido, Some(Escopo::Confianca)) {
                    Ok(_) => {
                        if jid != JID_ANA || (device_id != 111 && device_id != 222) {
                            return erro_json(404, CodigoErro::DispositivoInexistente, None);
                        }
                        let corpo = pedido.corpo.clone().unwrap_or_default();
                        let novo = serde_json::from_str::<Value>(&corpo)
                            .ok()
                            .and_then(|v| {
                                v["estado"].as_str().map(|s| Confianca::from(s.to_owned()))
                            })
                            .unwrap_or(Confianca::Desconhecida);
                        if let Confianca::Desconhecido(_) = novo {
                            return erro_json(422, CodigoErro::ConfiancaInvalida, None);
                        }
                        ok_json(
                            200,
                            &DispositivoContato {
                                device_id,
                                fingerprint: if device_id == 111 {
                                    FP_ANA_1.to_owned()
                                } else {
                                    FP_ANA_2.to_owned()
                                },
                                confianca: novo,
                                ativo: true,
                            },
                        )
                    }
                    Err(e) => e,
                }
            }
            (MetodoHttp::Get, ["v1", "salas"]) => {
                let estado = self.estado.borrow();
                match Self::autenticar(&estado, pedido, Some(Escopo::Leitura)) {
                    Ok(_) => ok_json(
                        200,
                        &vec![Sala {
                            jid: "sala@conf.lumen.pink".to_owned(),
                            nome: Some("Sala Grande".to_owned()),
                            autojoin: true,
                        }],
                    ),
                    Err(e) => e,
                }
            }
            _ => erro_json(404, CodigoErro::ConversaInexistente, None),
        }
    }
}

/// O fluxo SSE do dublê: serve os frames do histórico a partir de
/// um índice, em pedaços pequenos, e enxerga eventos que chegam
/// depois da abertura (o desfecho de um envio, por exemplo).
#[derive(Debug)]
pub struct FluxoFalso {
    estado: Rc<RefCell<EstadoFalso>>,
    /// Frame sintético de abertura (a `sincronizacao.necessaria` do
    /// cursor fora da retenção), quando há.
    prefixo: Option<String>,
    /// Índice do próximo evento do histórico a serializar.
    indice: usize,
    /// Texto serializado ainda não entregue por inteiro.
    buffer: String,
    /// Corpo fixo (abertura com erro): drena e fecha.
    fixo: Option<VecDeque<String>>,
}

impl FluxoFalso {
    fn pedacos(texto: &str, tamanho: usize) -> VecDeque<String> {
        let caracteres: Vec<char> = texto.chars().collect();
        caracteres
            .chunks(tamanho.max(1))
            .map(|c| c.iter().collect())
            .collect()
    }

    fn frame(evento: &EventoFalso) -> String {
        let objeto = json!({
            "id": evento.id,
            "tipo": evento.tipo,
            "dados": evento.dados,
        });
        format!(
            "id: {}\nevent: {}\ndata: {}\n\n",
            evento.id,
            evento.tipo,
            serde_json::to_string(&objeto).expect("evento serializa")
        )
    }
}

impl CanalTextos for FluxoFalso {
    async fn receber(&mut self) -> Option<String> {
        if let Some(fixo) = &mut self.fixo {
            return fixo.pop_front();
        }
        if self.buffer.is_empty() {
            if let Some(prefixo) = self.prefixo.take() {
                self.buffer = prefixo;
            } else {
                let estado = self.estado.borrow();
                if self.indice >= estado.historico.len() {
                    return None;
                }
                // Um comentário antes de cada frame: o parser tem
                // de ignorá-lo (e os testes provam que ignora).
                self.buffer = format!(": sereno\n{}", Self::frame(&estado.historico[self.indice]));
                self.indice += 1;
            }
        }
        let tamanho = self.estado.borrow().tamanho_pedaco.max(1);
        let corte = self
            .buffer
            .char_indices()
            .nth(tamanho)
            .map(|(i, _)| i)
            .unwrap_or(self.buffer.len());
        let pedaco = self.buffer[..corte].to_owned();
        self.buffer.drain(..corte);
        Some(pedaco)
    }

    async fn fechar(&mut self) {
        self.fixo = Some(VecDeque::new());
        self.buffer.clear();
        self.indice = usize::MAX;
    }
}

impl PortaHttp for ApiSerenoFalsa {
    type Fluxo = FluxoFalso;

    async fn executar(&mut self, pedido: PedidoHttp) -> Result<RespostaHttp, ErroHttp> {
        self.estado.borrow_mut().pedidos.push(PedidoRegistrado {
            metodo: pedido.metodo,
            caminho: pedido.caminho.clone(),
            cabecalhos: pedido.cabecalhos.clone(),
            corpo: pedido.corpo.clone(),
        });
        if let Some((status, corpo)) = self.estado.borrow_mut().forcar.pop_front() {
            return Ok(RespostaHttp { status, corpo });
        }
        Ok(self.rotear(&pedido))
    }

    async fn abrir_fluxo(
        &mut self,
        pedido: PedidoHttp,
    ) -> Result<RespostaFluxo<Self::Fluxo>, ErroHttp> {
        self.estado.borrow_mut().pedidos.push(PedidoRegistrado {
            metodo: pedido.metodo,
            caminho: pedido.caminho.clone(),
            cabecalhos: pedido.cabecalhos.clone(),
            corpo: pedido.corpo.clone(),
        });
        if let Some((status, corpo)) = self.estado.borrow_mut().falhar_fluxo.take() {
            let tamanho = self.estado.borrow().tamanho_pedaco;
            return Ok(RespostaFluxo {
                status,
                fluxo: FluxoFalso {
                    estado: self.estado.clone(),
                    prefixo: None,
                    indice: usize::MAX,
                    buffer: String::new(),
                    fixo: Some(FluxoFalso::pedacos(&corpo, tamanho)),
                },
            });
        }
        // Autenticação do fluxo: token válido ou o envelope no
        // corpo drenável, como o contrato manda (§4.7 + §6).
        let estado = self.estado.borrow();
        if let Err(erro) = Self::autenticar(&estado, &pedido, Some(Escopo::Leitura)) {
            let tamanho = estado.tamanho_pedaco;
            return Ok(RespostaFluxo {
                status: erro.status,
                fluxo: FluxoFalso {
                    estado: self.estado.clone(),
                    prefixo: None,
                    indice: usize::MAX,
                    buffer: String::new(),
                    fixo: Some(FluxoFalso::pedacos(&erro.corpo, tamanho)),
                },
            });
        }
        let cursor = pedido
            .cabecalhos
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case("last-event-id"))
            .map(|(_, v)| v.clone());
        let (prefixo, indice) = match cursor {
            None => (None, 0),
            Some(id) => match estado.historico.iter().position(|e| e.id == id) {
                Some(pos) => (None, pos + 1),
                None => {
                    let sincronizacao = EventoFalso {
                        id: "ev-sincronizacao".to_owned(),
                        tipo: "sincronizacao.necessaria".to_owned(),
                        dados: json!({}),
                    };
                    (Some(FluxoFalso::frame(&sincronizacao)), 0)
                }
            },
        };
        Ok(RespostaFluxo {
            status: 200,
            fluxo: FluxoFalso {
                estado: self.estado.clone(),
                prefixo,
                indice,
                buffer: String::new(),
                fixo: None,
            },
        })
    }
}
