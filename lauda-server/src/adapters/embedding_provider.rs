use crate::adapters::ollama_embedding::{
    OllamaEmbeddingConfig, OllamaEmbeddingProvider, OllamaPrefixMode,
};
use lauda_index::DynamicEmbeddingProvider;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, RwLock};

static OLLAMA_CACHE: LazyLock<RwLock<HashMap<OllamaEmbeddingConfig, DynamicEmbeddingProvider>>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));

/// Resolve o provedor neural estrito configurado no ambiente.
/// Utiliza exclusivamente o `OllamaEmbeddingProvider` sob demanda (0 MB do modelo em RAM no `lauda-server`).
pub fn resolve_embedding_provider() -> Result<DynamicEmbeddingProvider, String> {
    let backend = std::env::var("LAUDA_EMBEDDING_BACKEND").ok();
    let ollama_url = std::env::var("LAUDA_OLLAMA_URL").ok();
    let ollama_model = std::env::var("LAUDA_OLLAMA_MODEL").ok();
    let keep_alive = std::env::var("LAUDA_OLLAMA_KEEP_ALIVE").ok();
    let prefix_mode = std::env::var("LAUDA_OLLAMA_PREFIX_MODE").ok();
    let dim = std::env::var("LAUDA_OLLAMA_DIM")
        .ok()
        .and_then(|v| v.parse::<usize>().ok());

    resolve_embedding_provider_from_env(
        backend.as_deref(),
        ollama_url.as_deref(),
        ollama_model.as_deref(),
        keep_alive.as_deref(),
        prefix_mode.as_deref(),
        dim,
        None,
    )
}

/// Versão parametrizada para testes herméticos sem mutar variáveis de ambiente globais.
pub fn resolve_embedding_provider_from_env(
    backend: Option<&str>,
    ollama_url: Option<&str>,
    ollama_model: Option<&str>,
    keep_alive: Option<&str>,
    prefix_mode: Option<&str>,
    dim: Option<usize>,
    _legacy_model_path: Option<&str>,
) -> Result<DynamicEmbeddingProvider, String> {
    match backend.map(|b| b.trim().to_ascii_lowercase()).as_deref() {
        None | Some("ollama") => {}
        Some("candle") => {
            return Err(
                "Motor Candle foi removido (#152); configure LAUDA_OLLAMA_URL para usar Ollama sob demanda"
                    .to_string(),
            );
        }
        Some(other) => {
            return Err(format!(
                "Backend de embedding desconhecido em LAUDA_EMBEDDING_BACKEND: '{other}'"
            ));
        }
    }

    let base_url = ollama_url
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("http://127.0.0.1:11434")
        .to_string();
    let model = ollama_model
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("bge-m3")
        .to_string();
    let keep_alive = keep_alive
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("2m")
        .to_string();
    let prefix_mode = match prefix_mode
        .map(|m| m.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("e5") => OllamaPrefixMode::E5,
        _ => OllamaPrefixMode::None,
    };

    let config = OllamaEmbeddingConfig {
        base_url,
        model,
        keep_alive,
        prefix_mode,
        dim,
        timeout_secs: 60,
    };

    if let Ok(guard) = OLLAMA_CACHE.read()
        && let Some(cached) = guard.get(&config)
    {
        return Ok(cached.clone());
    }

    let provider = OllamaEmbeddingProvider::new(config.clone())?;
    let instance = DynamicEmbeddingProvider::new_neural(Arc::new(provider));
    if let Ok(mut guard) = OLLAMA_CACHE.write() {
        guard.insert(config, instance.clone());
    }
    Ok(instance)
}
