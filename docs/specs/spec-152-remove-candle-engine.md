# Especificação Técnica #152 — Remoção do Motor `CandleEmbeddingProvider` e Dependências `candle-*`

## 1. Contexto e Motivação
Com a entrega do `OllamaEmbeddingProvider` sob demanda (#151), da sanitização de URLs (#150) e da remoção de fallbacks silenciosos (#149), o motor local em CPU via Candle (`CandleEmbeddingProvider`, `candle-core`, `candle-nn`, `candle-transformers`, `tokenizers`) deixou de ser necessário em produção.

Manter o Candle no workspace implica:
- Compilação pesada e lenta no `lauda-index` e `lauda-server` (dezenas de crates de álgebra linear, `safetensors`, `tokenizers` e `fancy-regex`).
- Código morto (`PROVIDER_CACHE`, `from_path_strict`, `from_path_or_fallback`, `LAUDA_MODEL_PATH` de safetensors) que não será mais usado.

---

## 2. Árvore de Decisão e Alternativas Descartadas (Para a Natasha)

- **Alternativa Descartada 1: Manter o Candle atrás de uma feature opcional desabilitada por padrão (`candle = [...]` sem `default`).**
  - *Motivo do descarte:* Decisão explícita de projeto (#152) de padronizar inferência neural exclusivamente via Ollama sob demanda, evitando manter dois caminhos divergentes de tokenização/pooling (inclusive o Candle possuía bug de estouro silencioso acima de 512 tokens) e limpando `Cargo.lock` e testes legados. Se no futuro algum motor local embarcado voltar a ser necessário, é mais limpo introduzi-lo do zero sobre `EmbeddingProvider` do que carregar código morto.
- **Alternativa Descartada 2: Remover também `DynamicEmbeddingProvider::Fallback(SimpleCpuEmbeddingProvider)` nesta etapa.**
  - *Motivo do descarte:* `SimpleCpuEmbeddingProvider` continua sendo o provedor determinístico leve para testes herméticos offline (`in_memory.rs`, `vector_search_test.rs`, `hybrid_search_server_test.rs`, `sqlite_search_plan_test.rs`) e builds WASM (`lauda-client`). Apenas o carregamento de `CandleEmbeddingProvider` em disco (`from_path_*` / `PROVIDER_CACHE`) é removido.
- **Escolha Adotada:**
  1. Remover `lauda-index/src/candle_provider.rs` e sua exportação em `lauda-index/src/lib.rs`.
  2. Remover `candle-core`, `candle-nn`, `candle-transformers`, `tokenizers` e a feature `candle` de `lauda-index/Cargo.toml` (e `default-features = false` em `lauda-client/Cargo.toml` pode ser simplificado para dependência direta, ou mantido inofensivo).
  3. Em `lauda-index/src/index.rs`: remover `PROVIDER_CACHE`, `cached_provider_count`, `from_path_strict` e `from_path_or_fallback`; manter `DynamicEmbeddingProvider::{new_neural, new_fallback, is_fallback, is_neural, embedding_dim}`.
  4. Em `lauda-server/src/adapters/embedding_provider.rs`: tornar o Ollama o único provedor neural; se `LAUDA_EMBEDDING_BACKEND=candle` for passado, retornar erro explícito orientando a usar Ollama.
  5. Atualizar testes afetados: remover `lauda-index/tests/candle_e5_provider_test.rs` (específico do Candle) e ajustar `neural_e5_provider_test.rs`, `e5_semantic_search_test.rs`, `strict_embedding_provider_test.rs` e `no_silent_fallback_test.rs`.

---

## 3. Contratos Atualizados

- `lauda_index::DynamicEmbeddingProvider`:
  - `pub fn new_neural(provider: Arc<dyn EmbeddingProvider>) -> Self`
  - `pub fn new_fallback() -> Self`
- `lauda_server::adapters::embedding_provider::resolve_embedding_provider`:
  - Sempre resolve `OllamaEmbeddingProvider` (respeitando `LAUDA_OLLAMA_URL`, `LAUDA_OLLAMA_MODEL`, `LAUDA_OLLAMA_KEEP_ALIVE`, `LAUDA_OLLAMA_DIM`, `LAUDA_OLLAMA_PREFIX_MODE`).
  - Rejeita `LAUDA_EMBEDDING_BACKEND=candle` com mensagem clara.

---

## 4. Critérios de Aceite DD-TDD

1. `lauda-index` e `lauda-server` compilam e passam `cargo clippy --all-targets -- -D warnings` sem nenhuma dependência de `candle-*` ou `tokenizers`.
2. `lauda-server/tests/no_silent_fallback_test.rs` valida que `search_hybrid` com `LAUDA_OLLAMA_URL` apontando para porta inacessível (ou `LAUDA_EMBEDDING_BACKEND=candle`) retorna `Err` explícito.
3. Toda a suíte de `lauda-index` e os testes de busca/indexação de `lauda-server` passam.
