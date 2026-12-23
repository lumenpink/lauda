//! O transporte direto: XMPP sobre WebSocket (RFC 7395) com SASL
//! SCRAM e bind, sobre a costura de canal. A negociação de stream, as
//! features e o framing vivem aqui; o SM é do motor — este módulo só
//! executa o handshake de retomada no `conectar` e entrega as nonzas
//! tipadas (spec de implementação do lauda#269, decisão 3).

use std::collections::VecDeque;
use std::io::Cursor;
use std::str::FromStr;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as Base64;
use jid::FullJid;
use minidom::Element;
use rxml::xml_ncname;
use sasl::client::Mechanism;
use sasl::client::mechanisms::Scram;
use sasl::common::scram::{ScramProvider, Sha1, Sha256};
use sasl::common::{ChannelBinding, Credentials};

use crate::canal::{CanalMensagens, FabricaCanal};
use crate::porta::{ConfigConexao, ErroTransporte, EventoFio, NonzaSm, TransporteXmpp};

const NS_FRAMING: &str = "urn:ietf:params:xml:ns:xmpp-framing";
const NS_STREAMS: &str = "http://etherx.jabber.org/streams";
const NS_SASL: &str = "urn:ietf:params:xml:ns:xmpp-sasl";
const NS_BIND: &str = "urn:ietf:params:xml:ns:xmpp-bind";
const NS_SESSION: &str = "urn:ietf:params:xml:ns:xmpp-session";
const NS_SM: &str = "urn:xmpp:sm:3";
const NS_CLIENT: &str = "jabber:client";

/// Transporte WebSocket genérico sobre a fábrica de canais da
/// plataforma.
pub struct TransporteWebSocket<F: FabricaCanal> {
    fabrica: F,
    canal: Option<F::Canal>,
    /// Elementos já parseados da mensagem corrente, ainda não lidos.
    fila: VecDeque<Element>,
    /// Eventos prontos: stanzas e nonzas que apareceram no meio da
    /// negociação e pertencem ao motor, na ordem do fio.
    pendentes: VecDeque<EventoFio>,
    /// Depois da queda, o erro que a causou: o `proximo` o devolve
    /// como `Caiu` e o `enviar` o repete, até um novo `conectar`.
    queda: Option<ErroTransporte>,
    contador_iq: u32,
}

impl<F: FabricaCanal> TransporteWebSocket<F> {
    /// Cria o transporte sobre a fábrica dada. Nenhum canal é aberto
    /// até o primeiro `conectar`.
    pub fn new(fabrica: F) -> Self {
        TransporteWebSocket {
            fabrica,
            canal: None,
            fila: VecDeque::new(),
            pendentes: VecDeque::new(),
            queda: None,
            contador_iq: 0,
        }
    }

    /// Serializa um elemento pra forma de fio (sem declaração XML).
    fn serializar(el: &Element) -> Result<String, ErroTransporte> {
        let mut bytes = Vec::new();
        el.write_to(&mut bytes)
            .map_err(|e| ErroTransporte::Protocolo(format!("serializar <{}>: {e}", el.name())))?;
        String::from_utf8(bytes)
            .map_err(|e| ErroTransporte::Protocolo(format!("elemento fora de UTF-8: {e}")))
    }

    async fn enviar_elemento(&mut self, el: &Element) -> Result<(), ErroTransporte> {
        let texto = Self::serializar(el)?;
        let canal = self.canal.as_mut().ok_or(ErroTransporte::CanalFechado)?;
        canal.enviar(texto).await
    }

    /// Lê o próximo elemento do fio, parseando a mensagem corrente
    /// inteira antes (uma mensagem WebSocket pode trazer mais de um
    /// elemento; elemento cortado no meio é erro de protocolo).
    async fn ler_elemento(&mut self) -> Result<Element, ErroTransporte> {
        loop {
            if let Some(el) = self.fila.pop_front() {
                return Ok(el);
            }
            let canal = self.canal.as_mut().ok_or(ErroTransporte::CanalFechado)?;
            let texto = canal.receber().await.ok_or(ErroTransporte::CanalFechado)?;
            self.fila.extend(analisar_mensagem(&texto)?);
        }
    }

    /// Espera um elemento que interessa à negociação em andamento.
    /// Stanzas e nonzas que chegarem no meio são do motor: vão pra
    /// fila de pendentes e saem pelo `proximo`, na ordem do fio.
    async fn esperar(
        &mut self,
        interessa: impl Fn(&Element) -> bool,
    ) -> Result<Element, ErroTransporte> {
        loop {
            let el = self.ler_elemento().await?;
            if interessa(&el) {
                return Ok(el);
            }
            match classificar(el) {
                EventoFio::Caiu(erro) => return Err(erro),
                evento => self.pendentes.push_back(evento),
            }
        }
    }

    async fn abrir_stream(&mut self, cfg: &ConfigConexao) -> Result<Element, ErroTransporte> {
        let open = Element::builder("open", NS_FRAMING)
            .attr(xml_ncname!("from").to_owned(), cfg.jid.to_string())
            .attr(xml_ncname!("to").to_owned(), cfg.jid.domain().as_str())
            .attr(xml_ncname!("version").to_owned(), "1.0")
            .build();
        self.enviar_elemento(&open).await?;
        self.esperar(|el| el.name() == "open").await
    }

    async fn esperar_features(&mut self) -> Result<Element, ErroTransporte> {
        self.esperar(|el| el.name() == "features").await
    }

    /// SASL SCRAM com o provedor dado (SHA-256 ou SHA-1), dirigido
    /// pela crate `sasl`. A assinatura do servidor no `<success/>` é
    /// verificada sempre — assinatura errada é recusa, não sucesso.
    async fn autenticar_scram<S: ScramProvider>(
        &mut self,
        cfg: &ConfigConexao,
    ) -> Result<(), ErroTransporte> {
        let usuario = cfg
            .jid
            .node()
            .map(|n| n.as_str().to_owned())
            .ok_or_else(|| {
                ErroTransporte::SaslRecusado("jid sem usuário pra autenticar".to_owned())
            })?;
        // Channel binding declarado como None de propósito: a
        // costura de canal não expõe o vínculo TLS, então este
        // cliente NÃO suporta channel binding e o gs2 do
        // client-first tem que dizer "n". O default da crate
        // (`Unsupported`) gera o gs2 "y" ("suporto, mas acho que o
        // servidor não") — e servidor que anuncia -PLUS é obrigado
        // a recusar o "y" com malformed-request (RFC 5802 §6,
        // proteção contra downgrade; é a recusa que a prova viva
        // do #314 tomou do Prosody real).
        let credenciais = Credentials::default()
            .with_username(usuario)
            .with_password(cfg.senha.clone())
            .with_channel_binding(ChannelBinding::None);
        let mut mecanismo = Scram::<S>::from_credentials(credenciais)
            .map_err(|e| ErroTransporte::SaslRecusado(e.to_string()))?;
        let auth = Element::builder("auth", NS_SASL)
            .attr(xml_ncname!("mechanism").to_owned(), mecanismo.name())
            .append(Base64.encode(mecanismo.initial()))
            .build();
        self.enviar_elemento(&auth).await?;
        loop {
            let el = self
                .esperar(|e| matches!(e.name(), "challenge" | "success" | "failure"))
                .await?;
            match el.name() {
                "challenge" => {
                    let desafio = Base64.decode(el.text()).map_err(|e| {
                        ErroTransporte::SaslRecusado(format!("challenge fora de base64: {e}"))
                    })?;
                    let resposta = mecanismo
                        .response(&desafio)
                        .map_err(|e| ErroTransporte::SaslRecusado(e.to_string()))?;
                    let el_resposta = Element::builder("response", NS_SASL)
                        .append(Base64.encode(resposta))
                        .build();
                    self.enviar_elemento(&el_resposta).await?;
                }
                "success" => {
                    // O corpo do <success/> é o base64 do frame
                    // SCRAM ("v=<base64>"), como todo elemento SASL
                    // no XMPP (RFC 6120 §6) — igual ao <challenge/>
                    // acima. Quem parseia o frame e confere a
                    // assinatura é a crate, no success() dela. (A
                    // prova viva do #314 pegou este ramo sem a
                    // decodificação: o Prosody autenticava e o
                    // cliente recusava com "no signature in success
                    // response", porque a crate recebia o base64
                    // do frame em vez do frame.)
                    let frame = Base64.decode(el.text()).map_err(|e| {
                        ErroTransporte::SaslRecusado(format!("success fora de base64: {e}"))
                    })?;
                    mecanismo.success(&frame).map_err(|e| {
                        ErroTransporte::SaslRecusado(format!(
                            "assinatura do servidor inválida: {e}"
                        ))
                    })?;
                    return Ok(());
                }
                _ => {
                    let condition = el
                        .children()
                        .next()
                        .map(|c| c.name().to_owned())
                        .unwrap_or_else(|| "desconhecida".to_owned());
                    return Err(ErroTransporte::SaslRecusado(condition));
                }
            }
        }
    }

    /// Escolhe o mecanismo nas features e autentica. Só SCRAM:
    /// `PLAIN` não é aceito e `-PLUS` exige o channel binding que a
    /// costura de canal não expõe (spec de implementação, decisão 5).
    async fn autenticar(
        &mut self,
        cfg: &ConfigConexao,
        features: &Element,
    ) -> Result<(), ErroTransporte> {
        let mecanismos: Vec<String> = features
            .get_child("mechanisms", NS_SASL)
            .map(|m| {
                m.children()
                    .filter(|c| c.name() == "mechanism")
                    .map(|c| c.text())
                    .collect()
            })
            .unwrap_or_default();
        if mecanismos.iter().any(|m| m == "SCRAM-SHA-256") {
            self.autenticar_scram::<Sha256>(cfg).await
        } else if mecanismos.iter().any(|m| m == "SCRAM-SHA-1") {
            self.autenticar_scram::<Sha1>(cfg).await
        } else {
            Err(ErroTransporte::SaslRecusado(format!(
                "servidor sem SCRAM utilizável (PLUS exige channel binding \
                 que a costura de canal não expõe); oferecidos: {}",
                mecanismos.join(", ")
            )))
        }
    }

    /// Envia um IQ `set` e espera a resposta com o mesmo `id`.
    async fn iq_set(
        &mut self,
        filho: Element,
        estagio: fn(String) -> ErroTransporte,
    ) -> Result<Element, ErroTransporte> {
        self.contador_iq += 1;
        let id = format!("cochicho-{}", self.contador_iq);
        let iq = Element::builder("iq", NS_CLIENT)
            .attr(xml_ncname!("type").to_owned(), "set")
            .attr(xml_ncname!("id").to_owned(), id.clone())
            .append(filho)
            .build();
        self.enviar_elemento(&iq).await?;
        let resposta = self
            .esperar(|el| el.name() == "iq" && el.attr("id") == Some(id.as_str()))
            .await?;
        if resposta.attr("type") == Some("error") {
            let condition = resposta
                .get_child("error", NS_CLIENT)
                .and_then(|erro| erro.children().next())
                .map(|c| c.name().to_owned())
                .unwrap_or_else(|| "desconhecida".to_owned());
            return Err(estagio(condition));
        }
        Ok(resposta)
    }

    async fn fazer_bind(&mut self, cfg: &ConfigConexao) -> Result<FullJid, ErroTransporte> {
        let mut bind = Element::builder("bind", NS_BIND);
        if let Some(recurso) = &cfg.recurso {
            let el_recurso = Element::builder("resource", NS_BIND)
                .append(recurso.clone())
                .build();
            bind = bind.append(el_recurso);
        }
        let resposta = self
            .iq_set(bind.build(), ErroTransporte::BindRecusado)
            .await?;
        let texto_jid = resposta
            .get_child("bind", NS_BIND)
            .and_then(|b| b.get_child("jid", NS_BIND))
            .map(|j| j.text())
            .ok_or_else(|| ErroTransporte::BindRecusado("resposta de bind sem <jid>".to_owned()))?;
        FullJid::from_str(&texto_jid)
            .map_err(|e| ErroTransporte::BindRecusado(format!("jid do bind inválido: {e}")))
    }

    /// O handshake inteiro, com o canal já aberto: stream, SASL,
    /// restart, retomada (se houver token) ou bind, e a sessão
    /// obrigatória quando as features exigem.
    async fn negociar(&mut self, cfg: &ConfigConexao) -> Result<FullJid, ErroTransporte> {
        self.abrir_stream(cfg).await?;
        let features = self.esperar_features().await?;
        self.autenticar(cfg, &features).await?;

        // Restart de stream pós-SASL (RFC 6120 §4.3.3, via framing).
        self.abrir_stream(cfg).await?;
        let features = self.esperar_features().await?;

        if let Some(retomada) = &cfg.retomada {
            let resume = Element::builder("resume", NS_SM)
                .attr(xml_ncname!("h").to_owned(), retomada.h.to_string())
                .attr(xml_ncname!("previd").to_owned(), retomada.previd.clone())
                .build();
            self.enviar_elemento(&resume).await?;
            let resposta = self
                .esperar(|el| matches!(el.name(), "resumed" | "failed"))
                .await?;
            if resposta.name() == "resumed" {
                let h = resposta
                    .attr("h")
                    .and_then(|h| h.parse::<u32>().ok())
                    .ok_or_else(|| {
                        ErroTransporte::Protocolo("<resumed> sem h válido".to_owned())
                    })?;
                // O motor fica sabendo o h do servidor pelo primeiro
                // evento do proximo, sem rodada extra.
                self.pendentes
                    .push_back(EventoFio::NonzaSm(NonzaSm::Retomado { h }));
                return Ok(retomada.jid_completo.clone());
            }
            // <failed/>: a sessão SM morreu. O motor é avisado pelo
            // primeiro evento e decide o reenvio; aqui cai pro bind.
            self.pendentes
                .push_back(EventoFio::NonzaSm(NonzaSm::Falhou));
        }

        if features.get_child("bind", NS_BIND).is_none() {
            return Err(ErroTransporte::BindRecusado(
                "servidor não anunciou bind nas features".to_owned(),
            ));
        }
        let jid = self.fazer_bind(cfg).await?;

        // <session/> sem <optional/> é estabelecimento obrigatório.
        let sessao_obrigatoria = features
            .get_child("session", NS_SESSION)
            .is_some_and(|s| s.get_child("optional", NS_SESSION).is_none());
        if sessao_obrigatoria {
            let sessao = Element::builder("session", NS_SESSION).build();
            self.iq_set(sessao, ErroTransporte::BindRecusado).await?;
        }
        Ok(jid)
    }
}

impl<F: FabricaCanal> TransporteXmpp for TransporteWebSocket<F> {
    async fn conectar(&mut self, cfg: &ConfigConexao) -> Result<FullJid, ErroTransporte> {
        if !cfg.endpoint.starts_with("wss://") {
            return Err(ErroTransporte::Configuracao(format!(
                "endpoint sem wss://: {}",
                cfg.endpoint
            )));
        }
        // Reconexão é um conectar novo no mesmo objeto: o estado do
        // fio anterior não vaza pra negociação nova.
        self.canal = None;
        self.fila.clear();
        self.pendentes.clear();
        self.queda = None;
        let canal = self.fabrica.abrir(&cfg.endpoint).await?;
        self.canal = Some(canal);
        match self.negociar(cfg).await {
            Ok(jid) => Ok(jid),
            Err(erro) => {
                self.canal = None;
                Err(erro)
            }
        }
    }

    async fn enviar(&mut self, stanza: Element) -> Result<(), ErroTransporte> {
        if let Some(erro) = &self.queda {
            return Err(erro.clone());
        }
        self.enviar_elemento(&stanza).await
    }

    async fn proximo(&mut self) -> EventoFio {
        if let Some(evento) = self.pendentes.pop_front() {
            return evento;
        }
        if let Some(erro) = &self.queda {
            return EventoFio::Caiu(erro.clone());
        }
        match self.ler_elemento().await {
            Ok(el) => {
                let evento = classificar(el);
                if let EventoFio::Caiu(erro) = &evento {
                    self.queda = Some(erro.clone());
                }
                evento
            }
            Err(erro) => {
                self.queda = Some(erro.clone());
                EventoFio::Caiu(erro)
            }
        }
    }

    async fn fechar(&mut self) {
        if let Some(mut canal) = self.canal.take() {
            let close = Element::builder("close", NS_FRAMING).build();
            if let Ok(texto) = Self::serializar(&close) {
                let _ = canal.enviar(texto).await;
            }
            canal.fechar().await;
        }
        if self.queda.is_none() {
            self.queda = Some(ErroTransporte::CanalFechado);
        }
    }
}

/// Classifica um elemento do fio já conectado: stanza, nonza de SM
/// ou o fim do stream. Elemento fora do esperado é recusa nomeada,
/// nunca silêncio (princípio 7 da spec de desenho).
fn classificar(el: Element) -> EventoFio {
    match el.name() {
        "message" | "presence" | "iq" => EventoFio::Stanza(el),
        "close" => EventoFio::Caiu(ErroTransporte::StreamEncerrado(
            "servidor encerrou o stream".to_owned(),
        )),
        "error" if el.ns() == NS_STREAMS => {
            let condition = el
                .children()
                .next()
                .map(|c| c.name().to_owned())
                .unwrap_or_else(|| "desconhecida".to_owned());
            EventoFio::Caiu(ErroTransporte::StreamEncerrado(condition))
        }
        _ if el.ns() == NS_SM => classificar_nonza(&el),
        outro => EventoFio::Caiu(ErroTransporte::Protocolo(format!(
            "elemento inesperado no fio: <{outro}>"
        ))),
    }
}

fn classificar_nonza(el: &Element) -> EventoFio {
    let h_valido = |e: &Element| e.attr("h").and_then(|h| h.parse::<u32>().ok());
    match el.name() {
        "r" => EventoFio::NonzaSm(NonzaSm::PedidoAck),
        "a" => match h_valido(el) {
            Some(h) => EventoFio::NonzaSm(NonzaSm::Ack { h }),
            None => EventoFio::Caiu(ErroTransporte::Protocolo(
                "nonza <a> sem h válido".to_owned(),
            )),
        },
        "enabled" => EventoFio::NonzaSm(NonzaSm::Ativado {
            id: el.attr("id").map(str::to_owned),
            retomavel: el.attr("resume") == Some("true"),
        }),
        "resumed" => match h_valido(el) {
            Some(h) => EventoFio::NonzaSm(NonzaSm::Retomado { h }),
            None => EventoFio::Caiu(ErroTransporte::Protocolo(
                "nonza <resumed> sem h válido".to_owned(),
            )),
        },
        "failed" => EventoFio::NonzaSm(NonzaSm::Falhou),
        outro => EventoFio::Caiu(ErroTransporte::Protocolo(format!(
            "nonza de SM desconhecida: <{outro}>"
        ))),
    }
}

/// Parseia uma mensagem do canal em zero ou mais elementos
/// completos. A RFC 7395 amarra um elemento por mensagem, mas o laço
/// tolera vizinhos na mesma mensagem (servidor que junta `<open/>` e
/// features); elemento cortado no meio é erro de protocolo.
fn analisar_mensagem(texto: &str) -> Result<Vec<Element>, ErroTransporte> {
    let mut elementos = Vec::new();
    let mut resto = texto;
    loop {
        resto = resto.trim_start();
        if resto.is_empty() {
            return Ok(elementos);
        }
        let mut cursor = Cursor::new(resto.as_bytes());
        let el = Element::from_reader(&mut cursor)
            .map_err(|e| ErroTransporte::Protocolo(format!("xml inválido no fio: {e}")))?;
        let consumido = cursor.position() as usize;
        elementos.push(el);
        resto = &resto[consumido..];
    }
}
