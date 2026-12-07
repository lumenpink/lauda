# Especificação Técnica #150 — Sanitização de URLs de Tracking Antes da Vetorização de Passagens

## 1. Contexto e Motivação
Durante o benchmark comparativo sobre 40 e-mails reais e 15 consultas em português, identificamos que e-mails de marketing, newsletters e notificações contêm URLs longas de tracking (`https://u28085559.ct.sendgrid.net/...`, `https://click.pan.com.vc/...`, `https://substack.com/redirect/...`) e caracteres invisíveis (`\u{200c}`, `\u{200b}`), que consomem centenas de tokens do contexto do modelo de embedding e diluem o significado semântico da mensagem.

Ao remover URLs e caracteres invisíveis apenas antes de gerar os embeddings (preservando o texto original no índice BM25 e na visualização do cliente), o `bge-m3` saltou de **66,7% para 86,7% em Recall@1** (e **73,3% para 100% em Recall@3**), além de evitar chamadas desnecessárias ao provedor para segmentos compostos apenas por links.

---

## 2. Árvore de Decisão e Alternativas Descartadas (Para a Natasha)

- **Alternativa Descartada 1: Remover URLs no parser do `maildir.rs` ou no `urupema` antes do BM25.**
  - *Motivo do descarte:* Usuários podem buscar literalmente por um domínio ou caminho de URL no BM25, e a exibição do e-mail precisa preservar os links originais. A sanitização deve atuar **exclusivamente** no texto enviado ao `EmbeddingProvider`.
- **Alternativa Descartada 2: Adicionar a crate `regex` como dependência obrigatória de `lauda-index`.**
  - *Motivo do descarte:* `lauda-index` é compilado também para `wasm32-unknown-unknown` (`lauda-client`). Adicionar `regex` aumentaria o tamanho do binário WASM e tempo de compilação sem necessidade para uma varredura linear simples.
- **Alternativa Descartada 3: Remover apenas URLs acima de N caracteres (ex.: > 80 chars).**
  - *Motivo do descarte:* Mesmo URLs curtas com parâmetros de query ou hashes adicionam ruído de tokenização sem valor semântico para busca em linguagem natural; além disso, links curtos frequentemente redirecionam para domínios genéricos (`click.*`, `bit.ly`). Remover qualquer token `http://` ou `https://` na entrada da vetorização é mais previsível e simples.
- **Escolha Adotada:**
  1. Função pura `pub fn sanitize_passage_for_embedding(text: &str) -> String` em `lauda-index/src/index.rs` usando apenas `std`.
  2. Remoção de tokens iniciados por `http://` ou `https://` (incluindo envoltórios `<https://...>`), remoção de caracteres invisíveis (`\u{200B}`, `\u{200C}`, `\u{200D}`, `\u{FEFF}`, `\u{00AD}`) e normalização de whitespace.
  3. Aplicação em `prepare_embedding_passages(msg: &Message)` compartilhado por `index_message_semantic` e `index_message_semantic_strict`, pulando segmentos que ficarem vazios após a sanitização.

---

## 3. Contratos de Domínio

### `lauda-index/src/index.rs`
```rust
/// Remove URLs (`http://`, `https://`) e caracteres invisíveis do texto de passagem
/// antes da geração de embeddings, preservando o conteúdo textual útil.
pub fn sanitize_passage_for_embedding(text: &str) -> String;
```

Comportamento esperado:
- `"Confira oferta <https://click.sendgrid.net/ls/click?upn=abc123> até sexta"` -> `"Confira oferta até sexta"`.
- `"https://only-link.example.com/abc\u{200c}\u{200b}"` -> `""` (segmento vazio é ignorado e não gera chamada ao `EmbeddingProvider`).
- Texto do índice BM25 (`index_message`) permanece intacto, contendo os tokens originais.

---

## 4. Critérios de Aceite DD-TDD

1. **Testes unitários e de contrato em `lauda-index`:**
   - URLs `http://` e `https://` (inclusive entre `<...>`, `(...)`, `[...]`) são removidas preservando as palavras ao redor.
   - Caracteres zero-width (`\u{200B}`, `\u{200C}`, `\u{200D}`, `\u{FEFF}`) são removidos sem colar palavras adjacentes.
   - Segmentos compostos apenas por URLs/caracteres invisíveis não disparam `try_embed_passage` em `index_message_semantic_strict` nem `embed_passage` em `index_message_semantic`.
   - O índice léxico (BM25) continua encontrando termos originais da mensagem.
2. **Mutação:**
   - Mensagem com múltiplos segmentos onde um é apenas link e outro tem texto real gera embedding apenas para o segmento textual.
