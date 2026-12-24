//! O `StoreMemoria`: implementação em memória do `OmemoStore`
//! da dziber, entregue pelo núcleo pros testes (spec de
//! implementação do lauda#270, decisão 2).
//!
//! Duas diferenças pro `MemoryStore` da própria dziber, que é
//! andaime de teste da crate: este store é **compartilhável**
//! (clonar é apontar pro mesmo estado — é o que o teste mecânico
//! de restart precisa pra destruir o device e reabrir do mesmo
//! lugar) e **persiste o device id junto do pickle da conta**,
//! restaurando-o na carga (o pickle sozinho não o carrega, e sem
//! ele o `load_or_generate` regenera a identidade).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use dziber_omemo::signal_ratchet::Session;
use dziber_omemo::{CachedBundle, OmemoAccount, OmemoStore, TrustStore};

type ErroCaixa = Box<dyn std::error::Error>;

#[derive(Default)]
struct Estado {
    pickle_key: Option<[u8; 32]>,
    // (pickle cifrado, chave do pickle, device id da conta)
    conta: Option<(Vec<u8>, [u8; 32], u32)>,
    sessoes: HashMap<String, HashMap<u32, Session>>,
    devicelists: HashMap<String, Vec<u32>>,
    bundles: HashMap<String, HashMap<u32, CachedBundle>>,
    confianca: TrustStore,
}

/// Store em memória, compartilhável por clonagem.
#[derive(Clone, Default)]
pub struct StoreMemoria {
    estado: Arc<Mutex<Estado>>,
}

impl StoreMemoria {
    /// Um store vazio.
    pub fn novo() -> Self {
        Self::default()
    }
}

impl OmemoStore for StoreMemoria {
    fn load_or_generate_pickle_key(&self) -> [u8; 32] {
        let mut estado = self.estado.lock().unwrap();
        if let Some(chave) = estado.pickle_key {
            return chave;
        }
        let mut chave = [0u8; 32];
        rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut chave);
        estado.pickle_key = Some(chave);
        chave
    }

    fn load_account(&self, key: &[u8; 32]) -> Result<Option<OmemoAccount>, ErroCaixa> {
        let estado = self.estado.lock().unwrap();
        Ok(match estado.conta.as_ref() {
            Some((pickle, chave_guardada, device_id)) if key == chave_guardada => {
                OmemoAccount::unpickle(pickle, key).map(|mut conta| {
                    // O pickle não carrega o device id (decisão 2):
                    // sem restaurá-lo aqui, a conta volta com id 0
                    // e o manager regenera a identidade inteira.
                    conta.device_id = *device_id;
                    conta
                })
            }
            _ => None,
        })
    }

    fn save_account(&self, account: &OmemoAccount, key: &[u8; 32]) -> Result<(), ErroCaixa> {
        self.estado.lock().unwrap().conta =
            Some((account.pickle(key), *key, account.device_id));
        Ok(())
    }

    fn load_legacy_sessions(
        &self,
        _key: &[u8; 32],
    ) -> Result<HashMap<String, HashMap<u32, Session>>, ErroCaixa> {
        Ok(self.estado.lock().unwrap().sessoes.clone())
    }

    fn save_legacy_sessions(
        &self,
        sessions: &HashMap<String, HashMap<u32, Session>>,
        _key: &[u8; 32],
    ) -> Result<(), ErroCaixa> {
        self.estado.lock().unwrap().sessoes = sessions.clone();
        Ok(())
    }

    fn load_device_lists(&self) -> Result<HashMap<String, Vec<u32>>, ErroCaixa> {
        Ok(self.estado.lock().unwrap().devicelists.clone())
    }

    fn save_device_lists(&self, lists: &HashMap<String, Vec<u32>>) -> Result<(), ErroCaixa> {
        self.estado.lock().unwrap().devicelists = lists.clone();
        Ok(())
    }

    fn load_bundle_cache(&self) -> Result<HashMap<String, HashMap<u32, CachedBundle>>, ErroCaixa> {
        Ok(self.estado.lock().unwrap().bundles.clone())
    }

    fn save_bundle_cache(
        &self,
        cache: &HashMap<String, HashMap<u32, CachedBundle>>,
    ) -> Result<(), ErroCaixa> {
        self.estado.lock().unwrap().bundles = cache.clone();
        Ok(())
    }

    fn load_trust_store(&self) -> Result<TrustStore, ErroCaixa> {
        Ok(self.estado.lock().unwrap().confianca.clone())
    }

    fn save_trust_store(&self, store: &TrustStore) -> Result<(), ErroCaixa> {
        self.estado.lock().unwrap().confianca = store.clone();
        Ok(())
    }
}
