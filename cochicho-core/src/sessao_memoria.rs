//! `SessaoMemoria`: o dublê em memória da porta de sessão
//! ([`PortaSessao`]), no molde do `StoreMemoria` do lauda#270.
//!
//! Serve aos testes do componente, à prévia visual e à aba do Lauda
//! enquanto os adaptadores de verdade (`SessaoDireta`,
//! `SessaoSereno`) não pousam. Não finge ser rede: nada aqui abre
//! socket nem cifra — a OMEMO é do device, a rede é do transporte.

use std::collections::BTreeMap;

use async_trait::async_trait;
use jid::BareJid;

use crate::sessao::{
    Conversa, CorpoMensagem, DispositivoInfo, ErroSessao, EstadoConfianca, EstadoConexao,
    MensagemConversa, PortaSessao,
};

/// Sessão em memória sobre a porta de sessão.
pub struct SessaoMemoria {
    conta: BareJid,
    aberta: bool,
    conversas: BTreeMap<BareJid, (Conversa, Vec<MensagemConversa>)>,
    dispositivos: Vec<DispositivoInfo>,
    enviadas: Vec<(BareJid, String)>,
    sequencia: u64,
    proximo_instante: i64,
}

impl SessaoMemoria {
    /// Uma sessão fechada e vazia pra conta indicada.
    pub fn nova(conta: BareJid) -> Self {
        SessaoMemoria {
            conta,
            aberta: false,
            conversas: BTreeMap::new(),
            dispositivos: Vec::new(),
            enviadas: Vec::new(),
            sequencia: 0,
            proximo_instante: 0,
        }
    }

    /// A conta dona da sessão.
    pub fn conta(&self) -> &BareJid {
        &self.conta
    }

    /// Semeia uma conversa com as mensagens dela (a última vira a
    /// prévia da lista).
    pub fn semear_conversa(&mut self, mut conversa: Conversa, mensagens: Vec<MensagemConversa>) {
        for m in &mensagens {
            self.observar_instante(m.instante_unix);
        }
        if conversa.ultima.is_none() {
            conversa.ultima = mensagens.last().cloned();
        }
        self.conversas.insert(conversa.id.clone(), (conversa, mensagens));
    }

    /// Semeia um device conhecido (próprio ou de contato).
    pub fn semear_dispositivo(&mut self, dispositivo: DispositivoInfo) {
        self.dispositivos.push(dispositivo);
    }

    /// Injeta uma mensagem recebida, como o backend faria: ela entra
    /// no fio, vira a prévia e conta como não lida até a leitura.
    pub fn injetar_recebida(&mut self, conversa: &BareJid, mensagem: MensagemConversa) {
        self.observar_instante(mensagem.instante_unix);
        if let Some((c, mensagens)) = self.conversas.get_mut(conversa) {
            c.ultima = Some(mensagem.clone());
            c.nao_lidas += 1;
            mensagens.push(mensagem);
        }
    }

    /// Os envios registrados, na ordem: (conversa, texto).
    pub fn enviadas(&self) -> Vec<(BareJid, String)> {
        self.enviadas.clone()
    }

    /// Leitura síncrona das conversas, pra montagem de instantânea
    /// por quem não pode esperar a porta (prévia, aba).
    pub fn conversas_sync(&self) -> Vec<Conversa> {
        self.conversas.values().map(|(c, _)| c.clone()).collect()
    }

    /// Leitura síncrona do fio de uma conversa.
    pub fn mensagens_sync(&self, conversa: &BareJid) -> Vec<MensagemConversa> {
        self.conversas
            .get(conversa)
            .map(|(_, ms)| ms.clone())
            .unwrap_or_default()
    }

    /// Leitura síncrona dos devices de uma conta.
    pub fn dispositivos_sync(&self, jid: &BareJid) -> Vec<DispositivoInfo> {
        self.dispositivos
            .iter()
            .filter(|d| &d.jid == jid)
            .cloned()
            .collect()
    }

    fn observar_instante(&mut self, instante: i64) {
        if instante >= self.proximo_instante {
            self.proximo_instante = instante + 1;
        }
    }

    fn exigir_aberta(&self) -> Result<(), ErroSessao> {
        if self.aberta {
            Ok(())
        } else {
            Err(ErroSessao::SessaoFechada)
        }
    }

    /// A sessão de demonstração da prévia e da aba: já aberta, com
    /// uma conversa 1:1 (incluindo uma mensagem cifrada pra outro
    /// device), uma sala, e devices dos dois lados com confianças
    /// distintas. Os JIDs são os de bancada da casa (lab@/hi@).
    pub fn demonstracao() -> Self {
        use std::str::FromStr;
        let jid = |s: &str| BareJid::from_str(s).expect("jid de demonstração válido");
        let mut s = SessaoMemoria::nova(jid("hi@lumen.pink"));
        s.semear_conversa(
            Conversa {
                id: jid("lab@lumen.pink"),
                titulo: "Laboratório".to_owned(),
                sala: false,
                ultima: None,
                nao_lidas: 2,
            },
            vec![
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
        );
        s.semear_conversa(
            Conversa {
                id: jid("geral@conference.lumen.pink"),
                titulo: "Sala geral".to_owned(),
                sala: true,
                ultima: Some(MensagemConversa {
                    id: "s1".to_owned(),
                    de: jid("lab@lumen.pink"),
                    propria: false,
                    corpo: CorpoMensagem::Texto("a sala também aparece".to_owned()),
                    instante_unix: 1_765_999_000,
                }),
                nao_lidas: 0,
            },
            vec![MensagemConversa {
                id: "s1".to_owned(),
                de: jid("lab@lumen.pink"),
                propria: false,
                corpo: CorpoMensagem::Texto("a sala também aparece".to_owned()),
                instante_unix: 1_765_999_000,
            }],
        );
        s.semear_dispositivo(DispositivoInfo {
            jid: jid("lab@lumen.pink"),
            device_id: 4326,
            fingerprint: "0123456789abcdef".repeat(4),
            confianca: EstadoConfianca::NaoVerificado,
            proprio: false,
        });
        s.semear_dispositivo(DispositivoInfo {
            jid: jid("hi@lumen.pink"),
            device_id: 23101,
            fingerprint: "fedcba9876543210".repeat(4),
            confianca: EstadoConfianca::Verificado,
            proprio: true,
        });
        s.aberta = true;
        s
    }
}

#[async_trait(?Send)]
impl PortaSessao for SessaoMemoria {
    async fn abrir(&mut self) -> Result<(), ErroSessao> {
        self.aberta = true;
        Ok(())
    }

    async fn fechar(&mut self) {
        self.aberta = false;
    }

    fn estado_conexao(&self) -> EstadoConexao {
        if self.aberta {
            EstadoConexao::Conectado
        } else {
            EstadoConexao::Desconectado
        }
    }

    async fn conversas(&mut self) -> Result<Vec<Conversa>, ErroSessao> {
        self.exigir_aberta()?;
        Ok(self.conversas_sync())
    }

    async fn mensagens(
        &mut self,
        conversa: &BareJid,
    ) -> Result<Vec<MensagemConversa>, ErroSessao> {
        self.exigir_aberta()?;
        let (c, mensagens) = self
            .conversas
            .get_mut(conversa)
            .ok_or_else(|| ErroSessao::ConversaInexistente(conversa.to_string()))?;
        c.nao_lidas = 0;
        Ok(mensagens.clone())
    }

    async fn enviar_texto(
        &mut self,
        conversa: &BareJid,
        texto: &str,
    ) -> Result<MensagemConversa, ErroSessao> {
        self.exigir_aberta()?;
        if !self.conversas.contains_key(conversa) {
            return Err(ErroSessao::ConversaInexistente(conversa.to_string()));
        }
        self.sequencia += 1;
        let instante = self.proximo_instante;
        self.proximo_instante += 1;
        let mensagem = MensagemConversa {
            id: format!("local-{}", self.sequencia),
            de: self.conta.clone(),
            propria: true,
            corpo: CorpoMensagem::Texto(texto.to_owned()),
            instante_unix: instante,
        };
        if let Some((c, mensagens)) = self.conversas.get_mut(conversa) {
            c.ultima = Some(mensagem.clone());
            mensagens.push(mensagem.clone());
        }
        self.enviadas.push((conversa.clone(), texto.to_owned()));
        Ok(mensagem)
    }

    async fn dispositivos(
        &mut self,
        jid: &BareJid,
    ) -> Result<Vec<DispositivoInfo>, ErroSessao> {
        self.exigir_aberta()?;
        Ok(self.dispositivos_sync(jid))
    }

    async fn marcar_confianca(
        &mut self,
        jid: &BareJid,
        device_id: u32,
        estado: EstadoConfianca,
    ) -> Result<(), ErroSessao> {
        self.exigir_aberta()?;
        let dispositivo = self
            .dispositivos
            .iter_mut()
            .find(|d| &d.jid == jid && d.device_id == device_id)
            .ok_or(ErroSessao::DispositivoInexistente(device_id))?;
        dispositivo.confianca = estado;
        Ok(())
    }
}
