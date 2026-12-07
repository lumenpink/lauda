# Especificação Técnica #151 — Provedor de Embeddings Sob Demanda via Ollama (`bge-m3`)

## 1. Contexto e Motivação
O `lauda-server` carrega atualmente `multilingual-e5-small` via Candle em CPU, mantendo ~550–650 MB de RAM ocupados permanentemente para um perfil de uso de ~100 e-mails/dia e <1 busca/dia.

Benchmark executado em `obizero` (GTX 1050 4 GiB, Ollama `0.5.4`) com `bge-m3` (1024 dimensões) sobre 40 e-mails reais e 15 consultas em português demonstrou:
- **Qualidade (texto sanitizado pelo #150):** `R@1 86,7% vs 46,7%`, `R@3 100% vs 80%`, `MRR 0,9222 vs 0,6450`.
- **Recursos:** carga fria de ~3,0 s (`100% GPU`, ~867 MiB VRAM), descarregamento automático após expirar `keep_alive`, e **0 MB** de RAM fixa do modelo no processo `lauda-server`.

---

## 2. Árvore de Decisão e Alternativas Descartadas (Para a Natasha)

- **Alternativa Descartada 1: Implementar o cliente HTTP do Ollama dentro de `lauda-index`.**
  - *Motivo do descarte:* `lauda-index` é compilado também para `wasm32-unknown-unknown` (`lauda-client`). Introduzir `reqwest` ou I/O de rede no crate de indexação poluiria o grafo de dependências WASM e exigiria feature flags adicionais sem ganho, já que `lauda-server` já possui `reqwest` e `tokio` e implementa `lauda_index::EmbeddingProvider`.
- **Alternativa Descartada 2: Usar `reqwest::blocking::Client` ou `tokio::task::block_in_place` diretamente em `try_embed`.**
  - *Motivo do descarte:* `reqwest::blocking` entra em pânico quando criado/dropado em threads do Tokio; `block_in_place` entra em pânico em runtimes `current_thread` (comuns em `#[tokio::test]`). Uma thread worker dedicada com runtime `current_thread` próprio e `reqwest::Client` persistente reutiliza conexões HTTP e funciona com segurança em qualquer contexto (síncrono, `current_thread` ou `multi_thread`).
- **Alternativa Descartada 3: Manter prefixos `query: ` / `passage: ` fixos para todos os modelos.**
  - *Motivo do descarte:* Modelos da família E5 exigem `query: ` e `passage: `, enquanto `bge-m3` não utiliza prefixos assimétricos. A aplicação de prefixo deve ser configurável (padrão desativado para `bge-m3`).
- **Escolha Adotada:**
  1. Novo adaptador `lauda-server/src/adapters/ollama_embedding.rs` implementando `lauda_index::EmbeddingProvider`.
  2. Seleção de provedor centralizada em `lauda_server::adapters::embedding_provider::resolve_embedding_provider() -> Result<lauda_index::DynamicEmbeddingProvider, String>`, usada por `maildir.rs` e `sqlite_index.rs`.
  3. Variáveis de ambiente:
     - `LAUDA_EMBEDDING_BACKEND`: `"ollama"` ou `"candle"` (se omitido, usa `"ollama"` quando `LAUDA_OLLAMA_URL` estiver definido, caso contrário `"candle"` até o #152 remover o Candle).
     - `LAUDA_OLLAMA_URL`: URL base do Ollama (ex.: `http://127.0.0.1:11434` ou `http://ollama:11434`).
     - `LAUDA_OLLAMA_MODEL`: nome do modelo no Ollama (padrão: `bge-m3`).
     - `LAUDA_OLLAMA_KEEP_ALIVE`: janela de permanência na GPU (padrão: `2m`).
     - `LAUDA_OLLAMA_DIM`: dimensão vetorial opcional (se omitida, descoberta automaticamente por probe inicial em `/api/embed` e cacheada no singleton).
     - `LAUDA_OLLAMA_PREFIX_MODE`: `"none"` (padrão para `bge-m3`) ou `"e5"` (`query: ` / `passage: `).
  4. Normalização Euclidiana $L_2$ no vetor retornado (garantindo compatibilidade com `cosine_similarity` por produto escalar no `FlatVectorIndex`).

---

## 3. Contratos de Domínio

### 3.1. Chamada HTTP ao Ollama (`POST /api/embed`)
Payload enviado:
```json
{
  "model": "bge-m3",
  "input": "<texto>",
  "keep_alive": "2m"
}
```
Resposta esperada:
```json
{
  "embeddings": [[0.0123, -0.0456, ...]]
}
```
- Status não-2xx, timeout, JSON inválido, lista `embeddings` vazia, vetor vazio ou `NaN`/infinito retornam `Err(String)` via `try_embed` (nunca vetor zero silencioso, respeitando #149).
- Normalização $L_2$: se a norma for `> 0`, divide cada componente pela norma; se for `0`, retorna `Err(...)`.

### 3.2. Integração no `lauda-server`
- `maildir.rs` (startup `purge_mismatched_dimensions`, `reconcile_and_index_mailbox`, fallback sem SQLite) e `sqlite_index.rs` (`search_hybrid`) passam a chamar `resolve_embedding_provider()`.
- Ao trocar de `multilingual-e5-small` (384d) para `bge-m3` (1024d), o `startup` detecta `1024` via `embedding_dim()` e dispara `purge_mismatched_dimensions(1024)`, agendando a reindexação automática em lotes sem intervenção manual.

---

## 4. Critérios de Aceite DD-TDD

1. **Testes unitários e de contrato com servidor HTTP mock local (sem depender do container Ollama):**
   - `OllamaEmbeddingProvider::try_embed` envia `POST /api/embed` com `model`, `input` e `keep_alive`, e normaliza o vetor retornado para norma $L_2 \approx 1.0$.
   - `LAUDA_OLLAMA_PREFIX_MODE=none` não adiciona `query: ` nem `passage: `; `e5` adiciona ambos.
   - Erro HTTP 500, timeout ou `embeddings: []` retornam `Err(...)` em `try_embed` (compatível com #149).
   - `resolve_embedding_provider()` seleciona Ollama quando `LAUDA_EMBEDDING_BACKEND=ollama` e falha explicitamente se `LAUDA_OLLAMA_URL` estiver inacessível.
2. **Teste de integração com `SqliteIndexStore`:**
   - Documentos antigos de 384d são expurgados por `purge_mismatched_dimensions(provider.embedding_dim())` quando o provedor retorna 1024d, e `search_hybrid` funciona com o provedor Ollama mockado.
