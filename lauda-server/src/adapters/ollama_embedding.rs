use lauda_index::EmbeddingProvider;
use serde::{Deserialize, Serialize};
use std::sync::mpsc;
use std::time::Duration;

/// Modo de prefixação assimétrica aplicado antes de enviar textos ao Ollama.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OllamaPrefixMode {
    /// Sem prefixos (padrão para `bge-m3`).
    None,
    /// Prefixos assimétricos `query: ` e `passage: ` (família E5).
    E5,
}

/// Configuração do provedor de embeddings sob demanda via Ollama.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct OllamaEmbeddingConfig {
    pub base_url: String,
    pub model: String,
    pub keep_alive: String,
    pub prefix_mode: OllamaPrefixMode,
    pub dim: Option<usize>,
    pub timeout_secs: u64,
}

#[derive(Serialize)]
struct OllamaEmbedRequest<'a> {
    model: &'a str,
    input: &'a str,
    keep_alive: &'a str,
}

#[derive(Deserialize)]
struct OllamaEmbedResponse {
    embeddings: Vec<Vec<f32>>,
}

struct WorkerRequest {
    text: String,
    reply: mpsc::SyncSender<Result<Vec<f32>, String>>,
}

/// Provedor de embeddings que delega inferência para `POST /api/embed` do Ollama
/// com `keep_alive` configurável e normalização Euclidiana L2.
pub struct OllamaEmbeddingProvider {
    config: OllamaEmbeddingConfig,
    dim: usize,
    tx: mpsc::Sender<WorkerRequest>,
}

impl OllamaEmbeddingProvider {
    /// Inicializa o provedor com thread worker dedicada (segura em qualquer runtime Tokio ou síncrono).
    /// Se `config.dim` for `None`, executa um probe leve em `/api/embed` para descobrir a dimensão.
    pub fn new(config: OllamaEmbeddingConfig) -> Result<Self, String> {
        let endpoint = format!("{}/api/embed", config.base_url.trim_end_matches('/'));
        let model = config.model.clone();
        let keep_alive = config.keep_alive.clone();
        let timeout = Duration::from_secs(config.timeout_secs.max(1));

        let (tx, rx) = mpsc::channel::<WorkerRequest>();

        std::thread::Builder::new()
            .name("lauda-ollama-embed".to_string())
            .spawn(move || {
                let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    return;
                };
                let Ok(client) = reqwest::Client::builder().timeout(timeout).build() else {
                    return;
                };

                while let Ok(req) = rx.recv() {
                    let res = rt.block_on(send_embed_request(
                        &client,
                        &endpoint,
                        &model,
                        &keep_alive,
                        &req.text,
                    ));
                    let _ = req.reply.send(res);
                }
            })
            .map_err(|e| format!("Falha ao iniciar worker HTTP do Ollama: {e}"))?;

        let dim = match config.dim {
            Some(d) if d > 0 => d,
            Some(_) => {
                return Err("Dimensão vetorial do Ollama deve ser maior que zero".to_string());
            }
            None => {
                let probe = send_via_worker(&tx, "lauda")?;
                probe.len()
            }
        };

        Ok(Self { config, dim, tx })
    }

    fn format_query(&self, query: &str) -> String {
        match self.config.prefix_mode {
            OllamaPrefixMode::None => query.to_string(),
            OllamaPrefixMode::E5 => format!("query: {}", query.trim()),
        }
    }

    fn format_passage(&self, passage: &str) -> String {
        match self.config.prefix_mode {
            OllamaPrefixMode::None => passage.to_string(),
            OllamaPrefixMode::E5 => format!("passage: {}", passage.trim()),
        }
    }
}

fn send_via_worker(tx: &mpsc::Sender<WorkerRequest>, text: &str) -> Result<Vec<f32>, String> {
    let (reply_tx, reply_rx) = mpsc::sync_channel(1);
    tx.send(WorkerRequest {
        text: text.to_string(),
        reply: reply_tx,
    })
    .map_err(|_| "Worker HTTP do Ollama encerrado".to_string())?;

    reply_rx
        .recv()
        .map_err(|_| "Worker HTTP do Ollama não respondeu".to_string())?
}

async fn send_embed_request(
    client: &reqwest::Client,
    endpoint: &str,
    model: &str,
    keep_alive: &str,
    text: &str,
) -> Result<Vec<f32>, String> {
    let payload = OllamaEmbedRequest {
        model,
        input: text,
        keep_alive,
    };
    let body = serde_json::to_vec(&payload)
        .map_err(|e| format!("Falha ao serializar payload do Ollama: {e}"))?;

    let resp = client
        .post(endpoint)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(body)
        .send()
        .await
        .map_err(|e| format!("Falha na requisição ao Ollama ({endpoint}): {e}"))?;

    if !resp.status().is_success() {
        let status = resp.status();
        let err_body = resp.text().await.unwrap_or_default();
        return Err(format!("Ollama retornou HTTP {status}: {err_body}"));
    }

    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("Falha ao ler resposta do Ollama: {e}"))?;
    let parsed: OllamaEmbedResponse = serde_json::from_slice(&bytes)
        .map_err(|e| format!("JSON inválido retornado pelo Ollama: {e}"))?;

    let vec = parsed
        .embeddings
        .into_iter()
        .next()
        .ok_or_else(|| "Ollama retornou lista 'embeddings' vazia".to_string())?;

    normalize_l2(vec)
}

fn normalize_l2(mut vec: Vec<f32>) -> Result<Vec<f32>, String> {
    if vec.is_empty() {
        return Err("Ollama retornou vetor de embedding vazio".to_string());
    }
    if vec.iter().any(|x| !x.is_finite()) {
        return Err("Ollama retornou vetor com valores NaN/infinitos".to_string());
    }
    let norm = vec.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm <= f32::EPSILON {
        return Err("Ollama retornou vetor de norma zero".to_string());
    }
    for x in &mut vec {
        *x /= norm;
    }
    Ok(vec)
}

impl EmbeddingProvider for OllamaEmbeddingProvider {
    fn embed(&self, text: &str) -> Vec<f32> {
        self.try_embed(text)
            .unwrap_or_else(|_| vec![0.0f32; self.dim])
    }

    fn embed_query(&self, query: &str) -> Vec<f32> {
        let formatted = self.format_query(query);
        self.embed(&formatted)
    }

    fn embed_passage(&self, passage: &str) -> Vec<f32> {
        let formatted = self.format_passage(passage);
        self.embed(&formatted)
    }

    fn try_embed(&self, text: &str) -> Result<Vec<f32>, String> {
        send_via_worker(&self.tx, text)
    }

    fn try_embed_query(&self, query: &str) -> Result<Vec<f32>, String> {
        let formatted = self.format_query(query);
        self.try_embed(&formatted)
    }

    fn try_embed_passage(&self, passage: &str) -> Result<Vec<f32>, String> {
        let formatted = self.format_passage(passage);
        self.try_embed(&formatted)
    }

    fn embedding_dim(&self) -> usize {
        self.dim
    }
}
