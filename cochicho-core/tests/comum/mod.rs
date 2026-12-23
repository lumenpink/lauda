//! Apoio dos testes do transporte: um executor mínimo de `std` e um
//! servidor XMPP falso que fala RFC 7395 e faz SCRAM de verdade.
//!
//! Os dublês são reativos por construção: o servidor responde
//! sincronamente ao que o cliente envia, então nenhum futuro de
//! teste fica pendente de verdade — e o executor pode ser um laço de
//! `poll` com `Waker::noop`, sem tokio no núcleo (spec de
//! implementação do lauda#269, decisões 1 e 9).

#![allow(dead_code)]

use std::cell::RefCell;
use std::collections::VecDeque;
use std::future::Future;
use std::io::Cursor;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as Base64;
use cochicho_core::{CanalMensagens, ErroTransporte, FabricaCanal};
use hmac::{Hmac, Mac};
use minidom::Element;
use sha1::Sha1;
use sha2::{Digest, Sha256};

/// `block_on` mínimo: dirige o futuro até concluir. Se ele pendurar
/// de verdade, o teste está errado (os dublês nunca pendem) — pânico
/// alto e nomeado em vez de teste travado.
pub fn executar<F: Future>(futuro: F) -> F::Output {
    let mut futuro = Box::pin(futuro);
    let waker = Waker::noop();
    let mut cx = Context::from_waker(waker);
    for _ in 0..100_000 {
        if let Poll::Ready(valor) = futuro.as_mut().poll(&mut cx) {
            return valor;
        }
    }
    panic!("futuro de teste não concluiu: os dublês nunca devem pendurar");
}

const NS_SASL: &str = "urn:ietf:params:xml:ns:xmpp-sasl";
const NS_FRAMING: &str = "urn:ietf:params:xml:ns:xmpp-framing";

/// Configuração do servidor falso: cada campo é um botão de roteiro.
pub struct ConfigServidorFalso {
    /// A senha certa da conta `lab@lumen.pink`.
    pub senha: String,
    /// Mecanismos anunciados nas features pré-auth.
    pub mecanismos: Vec<String>,
    /// Recurso que o servidor aloca quando o cliente não pede um.
    pub recurso_servidor: String,
    /// Se `true`, as features anunciam `<session/>` sem `<optional/>`.
    pub sessao_obrigatoria: bool,
    /// Se `true`, o `v=` do `<success>` sai adulterado.
    pub adultera_assinatura: bool,
    /// Se `false`, `<resume/>` é respondido com `<failed/>`.
    pub aceita_retomada: bool,
    /// O `id` de sessão SM emitido no `<enabled/>`.
    pub previd: String,
    /// Se `true`, `<open/>` e features vêm numa mensagem só.
    pub junta_open_e_features: bool,
    /// Se `true`, antes do resultado do bind o servidor entrega um
    /// IQ de resultado com `id` alheio e JID-isca: cliente correto
    /// ignora e espera o resultado de verdade.
    pub isca_iq: bool,
}

impl Default for ConfigServidorFalso {
    fn default() -> Self {
        ConfigServidorFalso {
            senha: "senha-da-lab".to_owned(),
            mecanismos: vec!["SCRAM-SHA-256".to_owned()],
            recurso_servidor: "recurso-do-servidor".to_owned(),
            sessao_obrigatoria: false,
            adultera_assinatura: false,
            aceita_retomada: true,
            previd: "sessao-sm-1".to_owned(),
            junta_open_e_features: false,
            isca_iq: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Estado {
    AguardandoOpen,
    AguardandoAuth,
    AguardandoRespostaScram,
    AguardandoBindOuRetomada,
    AguardandoSessao,
    Conectado,
}

#[derive(Debug, Clone, Copy)]
enum Algoritmo {
    Sha256,
    Sha1,
}

fn hmac(alg: Algoritmo, chave: &[u8], msg: &[u8]) -> Vec<u8> {
    match alg {
        Algoritmo::Sha256 => {
            let mut mac = Hmac::<Sha256>::new_from_slice(chave).expect("hmac aceita a chave");
            mac.update(msg);
            mac.finalize().into_bytes().to_vec()
        }
        Algoritmo::Sha1 => {
            let mut mac = Hmac::<Sha1>::new_from_slice(chave).expect("hmac aceita a chave");
            mac.update(msg);
            mac.finalize().into_bytes().to_vec()
        }
    }
}

fn resumo(alg: Algoritmo, dados: &[u8]) -> Vec<u8> {
    match alg {
        Algoritmo::Sha256 => Sha256::digest(dados).to_vec(),
        Algoritmo::Sha1 => Sha1::digest(dados).to_vec(),
    }
}

fn derivar_senha(alg: Algoritmo, senha: &str, sal: &[u8], iteracoes: u32) -> Vec<u8> {
    let tamanho = match alg {
        Algoritmo::Sha256 => 32,
        Algoritmo::Sha1 => 20,
    };
    let mut saida = vec![0u8; tamanho];
    match alg {
        Algoritmo::Sha256 => {
            pbkdf2::pbkdf2_hmac::<Sha256>(senha.as_bytes(), sal, iteracoes, &mut saida);
        }
        Algoritmo::Sha1 => {
            pbkdf2::pbkdf2_hmac::<Sha1>(senha.as_bytes(), sal, iteracoes, &mut saida);
        }
    }
    saida
}

/// O servidor falso. Vive fora das conexões (um `Rc` compartilhado
/// entre as fábricas e o teste): o estado de handshake zera a cada
/// conexão nova, mas a sessão SM (previd, contador) persiste entre
/// elas — como num servidor de verdade.
pub struct ServidorFalso {
    cfg: ConfigServidorFalso,
    estado: Estado,
    autenticado: bool,
    alg: Option<Algoritmo>,
    client_first_bare: String,
    server_first: String,
    senha_derivada: Vec<u8>,
    sm_ativo: bool,
    previd_ativo: Option<String>,
    recebidas: u32,
    espontaneas: VecDeque<String>,
    derrubada: bool,
    /// Tudo que o cliente enviou, cru, pra asserções do teste.
    pub registro: Vec<String>,
    /// Quantas vezes a fábrica abriu canal.
    pub aberturas: usize,
    /// O endpoint do último `abrir`.
    pub ultimo_endpoint: Option<String>,
}

impl ServidorFalso {
    /// Cria o servidor com a configuração dada.
    pub fn novo(cfg: ConfigServidorFalso) -> ServidorFalso {
        ServidorFalso {
            cfg,
            estado: Estado::AguardandoOpen,
            autenticado: false,
            alg: None,
            client_first_bare: String::new(),
            server_first: String::new(),
            senha_derivada: Vec::new(),
            sm_ativo: false,
            previd_ativo: None,
            recebidas: 0,
            espontaneas: VecDeque::new(),
            derrubada: false,
            registro: Vec::new(),
            aberturas: 0,
            ultimo_endpoint: None,
        }
    }

    /// Chamado pela fábrica a cada canal novo: zera o handshake,
    /// preserva a sessão SM.
    pub fn nova_conexao(&mut self, endpoint: &str) {
        self.aberturas += 1;
        self.ultimo_endpoint = Some(endpoint.to_owned());
        self.estado = Estado::AguardandoOpen;
        self.autenticado = false;
        self.alg = None;
        self.sm_ativo = false;
        self.derrubada = false;
    }

    /// Enfileira uma stanza espontânea (o servidor "manda" algo).
    pub fn injetar(&mut self, xml: &str) {
        self.espontaneas.push_back(xml.to_owned());
    }

    /// Derruba o canal: o próximo `receber` do cliente vê o fim.
    pub fn derrubar(&mut self) {
        self.derrubada = true;
    }

    fn tomar_espontanea(&mut self) -> Option<String> {
        self.espontaneas.pop_front()
    }

    fn features_pre_auth(&self) -> String {
        let mecanismos: String = self
            .cfg
            .mecanismos
            .iter()
            .map(|m| format!("<mechanism>{m}</mechanism>"))
            .collect();
        format!(
            "<stream:features xmlns:stream='http://etherx.jabber.org/streams'>\
             <mechanisms xmlns='{NS_SASL}'>{mecanismos}</mechanisms></stream:features>"
        )
    }

    fn features_pos_auth(&self) -> String {
        let optional = if self.cfg.sessao_obrigatoria {
            ""
        } else {
            "<optional/>"
        };
        format!(
            "<stream:features xmlns:stream='http://etherx.jabber.org/streams'>\
             <bind xmlns='urn:ietf:params:xml:ns:xmpp-bind'/>\
             <session xmlns='urn:ietf:params:xml:ns:xmpp-session'>{optional}</session>\
             <sm xmlns='urn:xmpp:sm:3'/></stream:features>"
        )
    }

    fn open_resposta(&self) -> String {
        format!("<open xmlns='{NS_FRAMING}' from='lumen.pink' id='fluxo-1' version='1.0'/>")
    }

    fn processar_open(&mut self) -> Vec<String> {
        let features = if self.autenticado {
            self.estado = Estado::AguardandoBindOuRetomada;
            self.features_pos_auth()
        } else {
            self.estado = Estado::AguardandoAuth;
            self.features_pre_auth()
        };
        if self.cfg.junta_open_e_features {
            vec![format!("{}{}", self.open_resposta(), features)]
        } else {
            vec![self.open_resposta(), features]
        }
    }

    fn processar_auth(&mut self, el: &Element) -> Vec<String> {
        let mecanismo = el.attr("mechanism").unwrap_or_default();
        self.alg = match mecanismo {
            "SCRAM-SHA-256" => Some(Algoritmo::Sha256),
            "SCRAM-SHA-1" => Some(Algoritmo::Sha1),
            _ => {
                return vec![format!(
                    "<failure xmlns='{NS_SASL}'><invalid-mechanism/></failure>"
                )];
            }
        };
        let alg = self.alg.expect("algoritmo definido");
        let bruto = Base64.decode(el.text()).unwrap_or_default();
        let client_first = String::from_utf8_lossy(&bruto).into_owned();
        // Fidelidade ao Prosody (util/sasl/scram.lua): se o servidor
        // suporta channel binding (anuncia algum mecanismo -PLUS) e o
        // gs2 do client-first vem com a flag "y" ("suporto channel
        // binding, mas acho que o servidor não"), a autenticação
        // DEVE falhar com malformed-request — RFC 5802 §6, proteção
        // contra downgrade. O dublê frouxo aceitava o "y" e a suíte
        // passava onde o Prosody real recusa (prova viva do #314).
        let suporta_cb = self.cfg.mecanismos.iter().any(|m| m.ends_with("-PLUS"));
        if suporta_cb && client_first.starts_with("y,,") {
            self.estado = Estado::AguardandoAuth;
            return vec![format!(
                "<failure xmlns='{NS_SASL}'><malformed-request/></failure>"
            )];
        }
        // O cabeçalho gs2 ("n,,") vai até a segunda vírgula; o resto é
        // o client-first-bare, que entra na AuthMessage.
        let segunda_virgula = client_first
            .match_indices(',')
            .nth(1)
            .map(|(i, _)| i + 1)
            .unwrap_or(0);
        self.client_first_bare = client_first[segunda_virgula..].to_owned();
        let nonce_cliente = self
            .client_first_bare
            .split(',')
            .find_map(|parte| parte.strip_prefix("r="))
            .unwrap_or_default()
            .to_owned();
        let sal: &[u8] = b"sal-fixo-do-servidor";
        let iteracoes = 4096;
        self.senha_derivada = derivar_senha(alg, &self.cfg.senha, sal, iteracoes);
        self.server_first = format!(
            "r={nonce_cliente}nonce-do-servidor,s={},i={iteracoes}",
            Base64.encode(sal)
        );
        self.estado = Estado::AguardandoRespostaScram;
        vec![format!(
            "<challenge xmlns='{NS_SASL}'>{}</challenge>",
            Base64.encode(self.server_first.as_bytes())
        )]
    }

    fn processar_resposta_scram(&mut self, el: &Element) -> Vec<String> {
        let alg = self.alg.expect("scram em andamento");
        let bruto = Base64.decode(el.text()).unwrap_or_default();
        let client_final = String::from_utf8_lossy(&bruto).into_owned();
        let (sem_prova, prova_b64) = match client_final.rsplit_once(",p=") {
            Some((antes, prova)) => (antes.to_owned(), prova.to_owned()),
            None => (client_final.clone(), String::new()),
        };
        let auth_message = format!(
            "{},{},{}",
            self.client_first_bare, self.server_first, sem_prova
        );
        let client_key = hmac(alg, &self.senha_derivada, b"Client Key");
        let stored_key = resumo(alg, &client_key);
        let assinatura = hmac(alg, &stored_key, auth_message.as_bytes());
        let prova_esperada: Vec<u8> = client_key
            .iter()
            .zip(assinatura.iter())
            .map(|(a, b)| a ^ b)
            .collect();
        let prova_recebida = Base64.decode(prova_b64).unwrap_or_default();
        if prova_recebida != prova_esperada {
            self.estado = Estado::AguardandoAuth;
            return vec![format!(
                "<failure xmlns='{NS_SASL}'><not-authorized/></failure>"
            )];
        }
        let server_key = hmac(alg, &self.senha_derivada, b"Server Key");
        let mut server_sig = hmac(alg, &server_key, auth_message.as_bytes());
        if self.cfg.adultera_assinatura {
            server_sig[0] ^= 0xff;
        }
        self.autenticado = true;
        self.estado = Estado::AguardandoOpen;
        // Formato do servidor real (Prosody, prova viva do #314): o
        // corpo do <success> é o base64 do frame SCRAM ("v=..."),
        // como todo elemento SASL no XMPP (RFC 6120 §6) — não o
        // frame cru como texto. O dublê mandava o frame cru e a
        // suíte passava com o cliente sem decodificar: era o bug.
        let frame = format!("v={}", Base64.encode(server_sig));
        vec![format!(
            "<success xmlns='{NS_SASL}'>{}</success>",
            Base64.encode(frame.as_bytes())
        )]
    }

    fn processar_iq(&mut self, el: &Element) -> Vec<String> {
        let id = el.attr("id").unwrap_or_default().to_owned();
        if self.estado == Estado::AguardandoBindOuRetomada
            && let Some(bind) = el.get_child("bind", "urn:ietf:params:xml:ns:xmpp-bind")
        {
            let recurso = bind
                .get_child("resource", "urn:ietf:params:xml:ns:xmpp-bind")
                .map(|r| r.text())
                .filter(|r| !r.is_empty())
                .unwrap_or_else(|| self.cfg.recurso_servidor.clone());
            self.estado = if self.cfg.sessao_obrigatoria {
                Estado::AguardandoSessao
            } else {
                Estado::Conectado
            };
            let mut respostas = Vec::new();
            if self.cfg.isca_iq {
                respostas.push(
                    "<iq xmlns='jabber:client' type='result' id='isca-0'>\
                     <bind xmlns='urn:ietf:params:xml:ns:xmpp-bind'>\
                     <jid>lab@lumen.pink/isca</jid></bind></iq>"
                        .to_owned(),
                );
            }
            respostas.push(format!(
                "<iq xmlns='jabber:client' type='result' id='{id}'>\
                 <bind xmlns='urn:ietf:params:xml:ns:xmpp-bind'>\
                 <jid>lab@lumen.pink/{recurso}</jid></bind></iq>"
            ));
            return respostas;
        }
        if self.estado == Estado::AguardandoSessao
            && el.has_child("session", "urn:ietf:params:xml:ns:xmpp-session")
        {
            self.estado = Estado::Conectado;
            return vec![format!(
                "<iq xmlns='jabber:client' type='result' id='{id}'/>"
            )];
        }
        if self.estado == Estado::Conectado && self.sm_ativo {
            self.recebidas += 1;
        }
        Vec::new()
    }

    fn processar_retomada(&mut self, el: &Element) -> Vec<String> {
        let previd = el.attr("previd").unwrap_or_default();
        if self.cfg.aceita_retomada && self.previd_ativo.as_deref() == Some(previd) {
            self.sm_ativo = true;
            self.estado = Estado::Conectado;
            vec![format!(
                "<resumed xmlns='urn:xmpp:sm:3' previd='{previd}' h='{}'/>",
                self.recebidas
            )]
        } else {
            vec!["<failed xmlns='urn:xmpp:sm:3'/>".to_owned()]
        }
    }

    fn processar_enable(&mut self, el: &Element) -> Vec<String> {
        self.sm_ativo = true;
        let retomavel = el.attr("resume") == Some("true");
        if retomavel {
            self.previd_ativo = Some(self.cfg.previd.clone());
            vec![format!(
                "<enabled xmlns='urn:xmpp:sm:3' id='{}' resume='true'/>",
                self.cfg.previd
            )]
        } else {
            vec!["<enabled xmlns='urn:xmpp:sm:3'/>".to_owned()]
        }
    }

    /// Processa uma mensagem do cliente e devolve as respostas do
    /// servidor, na ordem.
    pub fn processar(&mut self, texto: &str) -> Vec<String> {
        self.registro.push(texto.to_owned());
        let mut cursor = Cursor::new(texto.as_bytes());
        let Ok(el) = Element::from_reader(&mut cursor) else {
            return Vec::new();
        };
        match el.name() {
            "open" => self.processar_open(),
            "auth" => self.processar_auth(&el),
            "response" => self.processar_resposta_scram(&el),
            "resume" => self.processar_retomada(&el),
            "enable" => self.processar_enable(&el),
            "r" => vec![format!("<a xmlns='urn:xmpp:sm:3' h='{}'/>", self.recebidas)],
            "iq" => self.processar_iq(&el),
            "message" | "presence" => {
                if self.estado == Estado::Conectado && self.sm_ativo {
                    self.recebidas += 1;
                }
                Vec::new()
            }
            _ => Vec::new(),
        }
    }
}

/// O canal em memória: `enviar` entrega ao servidor (que responde na
/// hora); `receber` drena as respostas e depois as espontâneas.
pub struct CanalMemoria {
    servidor: Rc<RefCell<ServidorFalso>>,
    fila: VecDeque<String>,
}

impl CanalMensagens for CanalMemoria {
    async fn enviar(&mut self, texto: String) -> Result<(), ErroTransporte> {
        let respostas = {
            let mut srv = self.servidor.borrow_mut();
            if srv.derrubada {
                return Err(ErroTransporte::CanalFechado);
            }
            srv.processar(&texto)
        };
        self.fila.extend(respostas);
        Ok(())
    }

    async fn receber(&mut self) -> Option<String> {
        if let Some(msg) = self.fila.pop_front() {
            return Some(msg);
        }
        self.servidor.borrow_mut().tomar_espontanea()
    }

    async fn fechar(&mut self) {}
}

/// A fábrica dos testes: todo `abrir` é uma conexão nova no mesmo
/// servidor falso.
pub struct FabricaMemoria {
    servidor: Rc<RefCell<ServidorFalso>>,
}

impl FabricaCanal for FabricaMemoria {
    type Canal = CanalMemoria;

    async fn abrir(&mut self, endpoint: &str) -> Result<CanalMemoria, ErroTransporte> {
        self.servidor.borrow_mut().nova_conexao(endpoint);
        Ok(CanalMemoria {
            servidor: Rc::clone(&self.servidor),
            fila: VecDeque::new(),
        })
    }
}

/// Monta o cenário: a fábrica que vai pro transporte e a alça do
/// servidor pro teste roteirizar (injetar, derrubar, ler o registro).
pub fn cenario(cfg: ConfigServidorFalso) -> (FabricaMemoria, Rc<RefCell<ServidorFalso>>) {
    let servidor = Rc::new(RefCell::new(ServidorFalso::novo(cfg)));
    let fabrica = FabricaMemoria {
        servidor: Rc::clone(&servidor),
    };
    (fabrica, servidor)
}
