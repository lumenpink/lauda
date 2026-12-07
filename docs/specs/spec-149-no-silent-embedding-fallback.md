# Especificação Técnica #149 — Impedir Fallback Silencioso para `SimpleCpuEmbeddingProvider` em Falha Neural

## 1. Contexto e Motivação
Na investigação do pipeline de embeddings do `lauda-index` e `lauda-server`, identificamos três pontos em que o sistema grava ou consulta vetores sintéticos/nulos silenciosamente sem falhar:

1. **`start_maildir_watcher` (`lauda-server/src/adapters/maildir.rs:463`):** Ao receber um e-mail novo via `inotify`, o watcher instancia `lauda_index::SimpleCpuEmbeddingProvider` diretamente (hardcoded), gravando vetores sintéticos de trigramas no SQLite mesmo quando há um provedor neural configurado em produção.
2. **`DynamicEmbeddingProvider::from_path_or_fallback` (`lauda-index/src/index.rs:96`):** Quando `LAUDA_MODEL_PATH` aponta para um caminho inexistente ou falha no carregamento, o construtor devolve `Self::Fallback(SimpleCpuEmbeddingProvider)` silenciosamente. Com a futura introdução de provedores externos (Ollama), indisponibilidade temporária contaminaria o índice vetorial com embeddings incompatíveis.
3. **`EmbeddingProvider::embed` / `CandleEmbeddingProvider::embed` (`lauda-index/src/candle_provider.rs:208`):** Quando `infer()` retorna `Err(...)` (ex.: entrada com > 512 tokens), `embed()` engole o erro com `.unwrap_or_else(|_| vec![0.0f32; self.dim])`, persistindo vetores nulos no banco.

---

## 2. Árvore de Decisão e Alternativas Descartadas (Para a Natasha)

- **Alternativa Descartada 1: Remover `SimpleCpuEmbeddingProvider` do workspace agora.**
  - *Motivo do descarte:* Testes herméticos offline (`in_memory.rs`, testes unitários de `lauda-index` e builds WASM) dependem de `SimpleCpuEmbeddingProvider` para validar contratos estruturais sem rede nem pesos neurais. O problema não é a existência do provedor sintético em testes, mas seu uso silencioso no caminho de produção quando um provedor neural é esperado.
- **Alternativa Descartada 2: Quebrar toda a assinatura síncrona de `EmbeddingProvider` com `Result` em todas as chamadas de `lauda-index` de uma vez.**
  - *Motivo do descarte:* Aumentaria o raio de impacto em dezenas de testes unitários de `lauda-index` fora do escopo atômico deste ticket. É mais limpo introduzir métodos falíveis (`try_embed`, `try_embed_query`, `try_embed_passage`) com implementação padrão no trait `EmbeddingProvider` e `DynamicEmbeddingProvider::from_path_strict` (ou `try_from_path`) para os caminhos de produção.
- **Escolha Adotada:**
  1. Adicionar métodos falíveis no trait `EmbeddingProvider` (`try_embed`, `try_embed_query`, `try_embed_passage` retornando `Result<Vec<f32>, String>`), mantendo `embed`/`embed_query`/`embed_passage` para compatibilidade com testes síncronos existentes.
  2. Em `CandleEmbeddingProvider`, implementar `try_embed` delegando diretamente a `self.infer(text)` sem engolir erro.
  3. Em `DynamicEmbeddingProvider`, adicionar `from_path_strict<P: AsRef<Path>>(path: P) -> Result<Self, String>` (usando o mesmo `PROVIDER_CACHE`) que retorna `Err` quando os arquivos/motor neural não estão disponíveis ou falham ao carregar.
  4. Em `lauda-server/src/adapters/maildir.rs`:
     - Substituir o `SimpleCpuEmbeddingProvider` hardcoded do `start_maildir_watcher` pelo provedor configurado (`from_path_strict`).
     - Tanto no loop periódico quanto no watcher `inotify`, se `from_path_strict` ou `index_message_semantic_strict` falhar, registrar `tracing::error!` / `tracing::warn!` e **não chamar `store.save_document`**, mantendo o UID pendente para a próxima reconciliação.
  5. Em `lauda-server/src/adapters/sqlite_index.rs` (`search_hybrid`), usar `from_path_strict` e propagar o erro de provedor indisponível (ou retornar `Err` mapeado em `rusqlite::Error` / erro de busca explícito) em vez de ranquear silenciosamente com trigramas.

---

## 3. Contratos de Domínio

### 3.1. `lauda-index/src/index.rs`
```rust
pub trait EmbeddingProvider: Send + Sync {
    fn embed(&self, text: &str) -> Vec<f32>;

    fn try_embed(&self, text: &str) -> Result<Vec<f32>, String> {
        Ok(self.embed(text))
    }

    fn try_embed_query(&self, query: &str) -> Result<Vec<f32>, String> {
        self.try_embed(query)
    }

    fn try_embed_passage(&self, passage: &str) -> Result<Vec<f32>, String> {
        self.try_embed(passage)
    }
    // ...
}

impl DynamicEmbeddingProvider {
    /// Carrega o provedor neural estritamente; nunca faz fallback silencioso para SimpleCpu.
    pub fn from_path_strict<P: AsRef<Path>>(path: P) -> Result<Self, String>;
}
```

### 3.2. `MessageIndex::index_message_semantic_strict`
```rust
impl MessageIndex {
    /// Indexa semanticamente uma mensagem propagando erro se qualquer segmento falhar.
    pub fn index_message_semantic_strict(
        &mut self,
        mailbox: &str,
        msg: &MailMessage,
        provider: &dyn EmbeddingProvider,
    ) -> Result<(), String>;
}
```

---

## 4. Critérios de Aceite DD-TDD

1. **Testes em `lauda-index`:**
   - `DynamicEmbeddingProvider::from_path_strict("/caminho/inexistente")` retorna `Err(...)` (nunca `Fallback`).
   - Um mock de `EmbeddingProvider` que retorna `Err(...)` em `try_embed` faz `MessageIndex::index_message_semantic_strict` retornar `Err(...)` sem inserir `segment_embeddings` parciais ou nulos no documento.
2. **Testes em `lauda-server`:**
   - Quando `LAUDA_MODEL_PATH` aponta para um caminho inexistente/inválido, a reconciliação (`maildir.rs`) e `search_hybrid` (`sqlite_index.rs`) não gravam nem consultam vetores do `SimpleCpuEmbeddingProvider`.
   - `start_maildir_watcher` não instancia `SimpleCpuEmbeddingProvider` hardcoded.
3. **Mutação / Regressão:**
   - Testes existentes que usam explicitamente `SimpleCpuEmbeddingProvider` (ex.: `in_memory.rs`, testes unitários offline) continuam passando.
