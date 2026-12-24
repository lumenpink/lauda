//! O device OMEMO local (spec de implementação do lauda#270):
//! identidade, sessões e fan-out sobre o `OmemoManager` da
//! dziber, com write-through pro store antes de qualquer efeito
//! externo (decisão 3) e recusas nomeadas por estágio (decisão 6).

use std::fmt;

use dziber_omemo::{
    Bundle, OmemoManager, OmemoStore, TrustStatus, build_bundle_element_v0, build_message_stanza,
    parse_bundle, parse_device_list, parse_encrypted_message,
};
use jid::BareJid;
use minidom::Element;

use super::fronteira;

/// A chave de identidade de um device, como bytes e como o texto
/// que os clientes mostram pra conferência manual: hex minúsculo
/// em 8 grupos de 8 (o formato do Conversations). Igualdade de
/// fingerprint é igualdade de bytes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Fingerprint([u8; 32]);

impl Fingerprint {
    /// Constrói a partir dos 32 bytes da chave de identidade.
    pub fn dos_bytes(bytes: [u8; 32]) -> Self {
        Fingerprint(bytes)
    }

    /// Os 32 bytes da chave de identidade.
    pub fn bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// O texto de conferência: 64 dígitos hex em 8 grupos de 8,
    /// separados por espaço.
    pub fn texto(&self) -> String {
        let mut grupos = Vec::with_capacity(8);
        for par in self.0.chunks(4) {
            let grupo: String = par.iter().map(|b| format!("{b:02x}")).collect();
            grupos.push(grupo);
        }
        grupos.join(" ")
    }
}

impl fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.texto())
    }
}

/// O estado de confiança de um device de contato, espelho do
/// `TrustStatus` da dziber na superfície do núcleo (spec de
/// implementação, decisão 8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confianca {
    /// Visto, ainda não conferido nem recusado.
    Indeciso,
    /// Fingerprint conferido (ou aceito pelo TOFU da crate).
    Verificado,
    /// Recusado explicitamente.
    Recusado,
}

/// Um device endereçável: a conta e o id de device nela.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParDispositivo {
    /// A conta dona do device.
    pub jid: BareJid,
    /// O id de device OMEMO na conta.
    pub device_id: u32,
}

/// A cobertura de uma cifra (spec de implementação, decisão 5):
/// quem recebeu chave e quem ficou de fora, pra camada de sessão
/// decidir — o device nunca finge fan-out completo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cobertura {
    /// Devices do destinatário que receberam chave.
    pub contato: Vec<u32>,
    /// Nossos outros devices que receberam cópia (carbons).
    pub proprios: Vec<u32>,
    /// Devices conhecidos que ficaram de fora por falta de sessão.
    pub sem_sessao: Vec<ParDispositivo>,
}

/// Erro do device, nomeado por estágio (spec de implementação,
/// decisões 3 e 6). Nenhuma variante carrega segredo: detalhe é
/// nome de estágio, condition de protocolo ou contagem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ErroOmemo {
    /// Elemento fora do formato OMEMO v0 esperado (bundle,
    /// devicelist ou `<encrypted>` que não faz parse).
    FormatoInvalido(String),
    /// Cifrar pra uma conta sem nenhum device conhecido.
    SemDispositivos(BareJid),
    /// Devices conhecidos, mas nenhuma sessão com nenhum deles:
    /// a cifra não sai. Nomeia os faltantes.
    SemSessao(Vec<ParDispositivo>),
    /// A mensagem não traz `<key>` pro nosso device: foi cifrada
    /// pra outro device (estado próprio da spec de desenho §5.3,
    /// não falha genérica).
    SemChavePraEsteDevice,
    /// A mensagem traz chave comum (não-`kex`) e não há sessão
    /// local pro (remetente, device de origem).
    SessaoAusente,
    /// A dziber recusou a decifragem (MAC, prekey já consumida,
    /// ratchet fora de ordem): estágio genérico nomeado.
    DecifragemRecusada(String),
    /// A dziber recusou a cifra mesmo com sessão presente.
    CifragemRecusada(String),
    /// O bundle do contato não rendeu sessão (chaves inutilizáveis
    /// ou X3DH recusado).
    SessaoNaoCriada(String),
    /// O bundle próprio não pôde ser montado (sem prekeys).
    BundleProprioIndisponivel(String),
    /// O store recusou uma gravação: o efeito não é devolvido
    /// sem persistir (decisão 3).
    Persistencia(String),
}

impl fmt::Display for ErroOmemo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ErroOmemo::FormatoInvalido(d) => write!(f, "formato-invalido: {d}"),
            ErroOmemo::SemDispositivos(j) => write!(f, "sem-dispositivos: {j}"),
            ErroOmemo::SemSessao(faltantes) => {
                write!(f, "sem-sessao: {} device(s) sem sessão", faltantes.len())
            }
            ErroOmemo::SemChavePraEsteDevice => write!(f, "sem-chave-pra-este-device"),
            ErroOmemo::SessaoAusente => write!(f, "sessao-ausente"),
            ErroOmemo::DecifragemRecusada(d) => write!(f, "decifragem-recusada: {d}"),
            ErroOmemo::CifragemRecusada(d) => write!(f, "cifragem-recusada: {d}"),
            ErroOmemo::SessaoNaoCriada(d) => write!(f, "sessao-nao-criada: {d}"),
            ErroOmemo::BundleProprioIndisponivel(d) => {
                write!(f, "bundle-proprio-indisponivel: {d}")
            }
            ErroOmemo::Persistencia(d) => write!(f, "persistencia: {d}"),
        }
    }
}

impl std::error::Error for ErroOmemo {}

/// O device OMEMO local de uma conta, num store só (um device
/// por origem, spec de desenho §9).
pub struct DispositivoOmemo {
    mgr: OmemoManager,
    nosso_jid: BareJid,
}

impl DispositivoOmemo {
    /// Abre o device da conta: carrega a identidade do store se
    /// ela existe (o device id é o da conta), ou gera uma nova
    /// com o id dado — ou um id compatível aleatório, sem id.
    pub fn abrir(
        jid: BareJid,
        device_id: Option<u32>,
        store: Box<dyn OmemoStore>,
    ) -> Result<Self, ErroOmemo> {
        let mut mgr = OmemoManager::load_or_generate(device_id.unwrap_or(0), store);
        mgr.set_our_jid(&jid.to_string());
        Ok(DispositivoOmemo {
            mgr,
            nosso_jid: jid,
        })
    }

    /// O JID bare da conta deste device.
    pub fn nosso_jid(&self) -> &BareJid {
        &self.nosso_jid
    }

    /// O id de device OMEMO deste aparelho.
    pub fn device_id(&self) -> u32 {
        self.mgr.our_device_id()
    }

    /// O fingerprint da nossa própria chave de identidade.
    pub fn fingerprint_proprio(&self) -> Fingerprint {
        Fingerprint::dos_bytes(self.mgr.account.inner.curve25519_key().to_bytes())
    }

    /// O bundle próprio como elemento `<bundle>` (minidom 0.19),
    /// pronto pra publicar via `pep::publicar_bundle`.
    pub fn bundle_proprio(&self) -> Result<Element, ErroOmemo> {
        let bundle = self.mgr.self_bundle().ok_or_else(|| {
            ErroOmemo::BundleProprioIndisponivel("conta sem prekeys pra montar o bundle".to_owned())
        })?;
        fronteira::para_nucleo(&build_bundle_element_v0(&bundle))
    }

    /// Registra a devicelist de uma conta a partir do payload
    /// `<list>` recebido (PEP ou presença): atualiza o cache
    /// auditável, persiste, e devolve os ids conhecidos.
    pub fn registrar_devicelist(
        &mut self,
        jid: &BareJid,
        payload: &Element,
    ) -> Result<Vec<u32>, ErroOmemo> {
        let el = fronteira::para_dziber(payload)?;
        let lista = parse_device_list(&el).ok_or_else(|| {
            ErroOmemo::FormatoInvalido("payload não é uma <list> do OMEMO v0".to_owned())
        })?;
        let ids: Vec<u32> = lista.devices.iter().map(|d| d.id).collect();
        self.mgr.update_device_list(&jid.to_string(), ids.clone());
        self.salvar()?;
        Ok(ids)
    }

    /// Registra o bundle de um device de contato a partir do
    /// payload `<bundle>` e abre a sessão X3DH com ele, se ainda
    /// não há uma. Persiste antes de devolver.
    pub fn registrar_bundle(
        &mut self,
        jid: &BareJid,
        device_id: u32,
        payload: &Element,
    ) -> Result<(), ErroOmemo> {
        let el = fronteira::para_dziber(payload)?;
        let mut bundle: Bundle = parse_bundle(&el).ok_or_else(|| {
            ErroOmemo::FormatoInvalido("payload não é um <bundle> do OMEMO v0".to_owned())
        })?;
        // O parse zera o device id: quem nomeia o device é o nó
        // PEP de onde o bundle veio.
        bundle.device_id = device_id;
        if !self
            .mgr
            .create_session_from_bundle(&jid.to_string(), device_id, &bundle)
        {
            return Err(ErroOmemo::SessaoNaoCriada(format!(
                "{jid} device {device_id}"
            )));
        }
        self.salvar()
    }

    /// Os devices conhecidos de uma conta (devicelist registrada
    /// e sessões), em ordem crescente.
    pub fn dispositivos_conhecidos(&self, jid: &BareJid) -> Vec<u32> {
        let chave = jid.to_string();
        let mut ids: Vec<u32> = self
            .mgr
            .device_lists
            .get(&chave)
            .cloned()
            .unwrap_or_default();
        if let Some(sessoes) = self.mgr.legacy_sessions.get(&chave) {
            ids.extend(sessoes.keys().copied());
        }
        ids.retain(|d| *d != 0);
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    /// Dos devices conhecidos de uma conta, os que ainda não têm
    /// sessão — os bundles que a camada de sessão busca no PEP
    /// antes de cifrar (decisão 5).
    pub fn dispositivos_sem_sessao(&self, jid: &BareJid) -> Vec<u32> {
        self.dispositivos_conhecidos(jid)
            .into_iter()
            .filter(|id| !self.tem_sessao(jid, *id))
            .collect()
    }

    /// Cifra `texto` pra conta dada com fan-out multi-device e
    /// devolve a stanza `<message>` pronta pro transporte e a
    /// cobertura da cifra. O estado novo do ratchet está
    /// persistido antes da stanza ser devolvida (decisão 3).
    pub fn cifrar(
        &mut self,
        para: &BareJid,
        texto: &str,
        id: &str,
    ) -> Result<(Element, Cobertura), ErroOmemo> {
        let conhecidos = self.dispositivos_conhecidos(para);
        if conhecidos.is_empty() {
            return Err(ErroOmemo::SemDispositivos(para.clone()));
        }
        if !conhecidos.iter().any(|d| self.tem_sessao(para, *d)) {
            let faltantes = conhecidos
                .iter()
                .map(|d| ParDispositivo {
                    jid: para.clone(),
                    device_id: *d,
                })
                .collect();
            return Err(ErroOmemo::SemSessao(faltantes));
        }
        let enc = self
            .mgr
            .encrypt_message(&para.to_string(), texto)
            .ok_or_else(|| {
                ErroOmemo::CifragemRecusada("a dziber não produziu mensagem".to_owned())
            })?;

        // A cobertura se lê do header produzido: quem tem <key>
        // recebeu; conhecido sem <key> ficou de fora.
        let mut contato: Vec<u32> = Vec::new();
        let mut proprios: Vec<u32> = Vec::new();
        for grupo in &enc.header.keys {
            for chave in &grupo.keys {
                if grupo.jid == para.to_string() {
                    contato.push(chave.rid);
                } else if grupo.jid == self.nosso_jid.to_string() {
                    proprios.push(chave.rid);
                }
            }
        }
        contato.sort_unstable();
        contato.dedup();
        proprios.sort_unstable();
        proprios.dedup();
        let mut sem_sessao: Vec<ParDispositivo> = Vec::new();
        for d in &conhecidos {
            if !contato.contains(d) {
                sem_sessao.push(ParDispositivo {
                    jid: para.clone(),
                    device_id: *d,
                });
            }
        }
        let nosso_id = self.device_id();
        for d in self.dispositivos_conhecidos(&self.nosso_jid.clone()) {
            if d != nosso_id && !proprios.contains(&d) {
                sem_sessao.push(ParDispositivo {
                    jid: self.nosso_jid.clone(),
                    device_id: d,
                });
            }
        }

        let stanza =
            fronteira::para_nucleo(&build_message_stanza(&para.to_string(), &enc, id, None))?;
        // Write-through (decisão 3): o ratchet avançou na cifra;
        // a stanza só é devolvida com o estado persistido.
        self.salvar()?;
        Ok((
            stanza,
            Cobertura {
                contato,
                proprios,
                sem_sessao,
            },
        ))
    }

    /// Decifra uma stanza `<message>` recebida da conta dada. O
    /// estado novo (prekey consumida, sessão nascida, ratchet) está
    /// persistido antes do texto ser devolvido (decisão 3).
    /// Recusas são nomeadas por estágio (decisão 6).
    pub fn decifrar(&mut self, de: &BareJid, mensagem: &Element) -> Result<String, ErroOmemo> {
        let el = fronteira::para_dziber(mensagem)?;
        let enc = parse_encrypted_message(&el).ok_or_else(|| {
            ErroOmemo::FormatoInvalido("stanza sem <encrypted> do OMEMO v0".to_owned())
        })?;

        // Classificação antes de delegar (decisão 6): o que a
        // stanza e o estado local já contam não vira `None` mudo.
        let nosso_id = self.device_id();
        let nossa_chave = enc
            .header
            .keys
            .iter()
            .flat_map(|g| g.keys.iter())
            .find(|k| k.rid == nosso_id)
            .ok_or(ErroOmemo::SemChavePraEsteDevice)?;
        if !nossa_chave.kex && !self.tem_sessao(de, enc.header.sid) {
            return Err(ErroOmemo::SessaoAusente);
        }

        let texto = self
            .mgr
            .decrypt_message(&de.to_string(), &enc)
            .ok_or_else(|| {
                ErroOmemo::DecifragemRecusada(format!(
                    "a dziber recusou a mensagem do device {}",
                    enc.header.sid
                ))
            })?;
        // Write-through (decisão 3): prekey consumida e sessão
        // nascida na decifragem já estão no store quando o texto
        // é dado como processado.
        self.salvar()?;
        Ok(texto)
    }

    /// O fingerprint conhecido de um device de contato — o do
    /// bundle registrado. `None` sem bundle registrado: a API não
    /// inventa fingerprint.
    pub fn fingerprint(&self, jid: &BareJid, device_id: u32) -> Option<Fingerprint> {
        self.mgr
            .bundle_cache
            .get(&jid.to_string())
            .and_then(|por_device| por_device.get(&device_id))
            .map(|cache| Fingerprint::dos_bytes(cache.identity_key))
    }

    /// O estado de confiança guardado pra um device de contato.
    pub fn confianca(&self, jid: &BareJid, device_id: u32) -> Option<Confianca> {
        self.mgr
            .trust_store
            .all_entries()
            .into_iter()
            .find(|(j, d, _)| j == &jid.to_string() && *d == device_id)
            .map(|(_, _, status)| match status {
                TrustStatus::Trusted => Confianca::Verificado,
                TrustStatus::Untrusted => Confianca::Recusado,
                TrustStatus::Undecided => Confianca::Indeciso,
            })
    }

    /// Marca a confiança de um device de contato e persiste.
    pub fn definir_confianca(
        &mut self,
        jid: &BareJid,
        device_id: u32,
        confianca: Confianca,
    ) -> Result<(), ErroOmemo> {
        let status = match confianca {
            Confianca::Verificado => TrustStatus::Trusted,
            Confianca::Recusado => TrustStatus::Untrusted,
            Confianca::Indeciso => TrustStatus::Undecided,
        };
        self.mgr
            .trust_store
            .set(&jid.to_string(), device_id, status);
        self.salvar()
    }

    fn tem_sessao(&self, jid: &BareJid, device_id: u32) -> bool {
        self.mgr
            .legacy_sessions
            .get(&jid.to_string())
            .and_then(|por_device| por_device.get(&device_id))
            .is_some()
    }

    fn salvar(&self) -> Result<(), ErroOmemo> {
        self.mgr
            .save()
            .map_err(|e| ErroOmemo::Persistencia(e.to_string()))
    }
}
