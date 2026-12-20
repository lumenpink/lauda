# Spec — lauda#241: teste da fatia recente é uma bomba de tempo (defeito do teste)

## Sintoma

`cargo test -p lauda-server --test client_bm25_slice_sync_test` falha em
`test_get_recent_slice_purges_segment_embeddings_for_client_sync`
(`lauda-server/tests/client_bm25_slice_sync_test.rs:45`):

```
assertion `left == right` failed
  left: 0
 right: 1
```

A asserção da linha 45 é `assert_eq!(slice.len(), 1)` — não é a asserção da
purga. A fatia exportada volta **vazia**. Foi o único vermelho do run 143
(CI do PR #239); todo o resto do run estava verde. Reproduzido na main limpa
`09c8663` em 2026-12-20, idêntico.

## Diagnóstico (causa nomeada, com evidência)

**Defeito do teste, não do produto.** A fixture usa uma data fixa e o produto
filtra por uma janela relativa ao relógio:

1. A fixture cria a mensagem com `date: "2026-11-20T10:00:00Z"` (fixa) e pede
   `store.get_recent_slice("INBOX", 30)`.
2. `SqliteIndexStore::get_recent_slice_with_limit`
   (`lauda-server/src/adapters/sqlite_index.rs`) calcula
   `cutoff = Utc::now() - 30 dias` e pula todo documento cuja data parseada é
   anterior ao corte. Esse é o comportamento correto e documentado da função
   ("mensagens indexadas dos últimos N dias").
3. Aritmética do cruzamento:
   - Em 2026-12-19 16:03 UTC (CI verde), o corte era 2026-11-19 16:03 UTC;
     a data da fixture (2026-11-20 10:00 UTC) estava **dentro** da janela.
   - Em 2026-12-20 18:50 UTC (reprodução), o corte é 2026-11-20 18:50 UTC;
     a data da fixture ficou **fora** da janela → fatia vazia → `len() == 0`.
4. A asserção anterior do mesmo teste (documento indexado **com**
   `segment_embeddings`) passa: os embeddings são gerados localmente por
   `SimpleCpuEmbeddingProvider`, sem provedor externo. A hipótese "ambiente
   hermético sem embeddings" está descartada pela própria execução.
5. A purga em si é por construção: `get_recent_slice` monta os documentos
   exportados com `segment_embeddings: Vec::new()` — nada a purgar na saída,
   e a asserção final do teste (fatia exportada sem embeddings) nunca chegou
   a ser o problema.

Conclusão: a fixture ancorou a data a 30 dias de distância da janela móvel e
o teste explodiu no dia exato em que o relógio cruzou a fronteira — sem
nenhum commit de código no caminho (o merge `09c8663` é só bump de versão).

## Correção

Na fonte do defeito (a fixture), sem tocar no produto e sem afrouxar
asserção nenhuma:

- A data da mensagem passa a ser **relativa ao relógio**: `Utc::now()` menos
  1 dia, formatada em RFC 3339. O documento fica sempre dentro da janela de
  30 dias, em qualquer data de execução, e todas as asserções originais
  (`segment_embeddings` presentes na origem, `slice.len() == 1`, fatia
  exportada sem embeddings) permanecem idênticas.
- `chrono` já é dependência de `lauda-server` (0.4) e já está disponível aos
  testes de integração do pacote; nenhuma dependência nova.

## Decisões recusadas

- **`#[ignore]` ou afrouxar `slice.len()`**: esconderia o defeito em vez de
  corrigi-lo; a asserção é correta, quem estava errada era a premissa de data.
- **Mudar o produto pra aceitar datas futuras/fixas ou injetar relógio**:
  overengineering — o produto está certo; injeção de relógio só pra um teste
  de fixture não se justifica.
- **Data fixa "bem no passado recente" de novo** (ex.: trocar 2026-11-20 por
  outra data fixa mais nova): só adia a bomba.

## Aceite

- `cargo test -p lauda-server --test client_bm25_slice_sync_test` verde.
- Suíte do servidor sem regressão (o restante do arquivo e do pacote já
  estava verde; conferir na fase 6).
- CI do PR verde no head exato; main volta a verde; PR #239 destravado na
  sequência.
