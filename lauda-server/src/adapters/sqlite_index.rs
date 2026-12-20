use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex, RwLock};

use chrono::{DateTime, NaiveDate, Utc};
use lauda_index::{FlatVectorIndex, IndexedDoc, MessageIndex};
use lauda_types::{MailboxSyncStatus, MessageEnvelope};
use rusqlite::{Connection, params};
use urupema::domain::SegmentKind;

/// Resultado da comparação e reconciliação entre UIDs do SQLite e dovecot-uidlist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReconcileResult {
    pub to_index: Vec<u32>,
    pub to_remove: Vec<u32>,
}

/// Codifica vetores de segmentos em um BLOB binário compacto auto-descritivo (V2).
/// Layout V2: [b'V', b'2', dim: u16 le] seguido de N * (1 byte kind + dim * 4 floats little-endian).
pub fn encode_segment_embeddings(embeddings: &[(SegmentKind, Vec<f32>)]) -> Vec<u8> {
    if embeddings.is_empty() {
        return Vec::new();
    }
    let dim = embeddings[0].1.len();
    if dim == 0 || dim > u16::MAX as usize {
        return Vec::new();
    }

    let entry_size = 1 + dim * 4;
    let mut blob = Vec::with_capacity(4 + embeddings.len() * entry_size);
    // Prefixo mágico V2: "V2" + dim em u16 little-endian
    blob.push(b'V');
    blob.push(b'2');
    blob.extend_from_slice(&(dim as u16).to_le_bytes());

    for (kind, vec) in embeddings {
        let k: u8 = match kind {
            SegmentKind::Header => 0,
            SegmentKind::Body => 1,
            SegmentKind::Signature => 2,
            SegmentKind::QuotedThread => 3,
        };
        blob.push(k);
        if vec.len() == dim {
            for &val in vec {
                blob.extend_from_slice(&val.to_le_bytes());
            }
        } else {
            // Em caso de segmento com dimensão anômala, preenche com zeros para manter tamanho contíguo consistente
            for &val in vec.iter().take(dim) {
                blob.extend_from_slice(&val.to_le_bytes());
            }
            for _ in vec.len()..dim {
                blob.extend_from_slice(&0.0f32.to_le_bytes());
            }
        }
    }
    blob
}

/// Decodifica BLOB binário de volta para a lista de segmentos e vetores.
/// Suporta o formato V2 auto-descritivo (dimensão explícita) e o formato legado V1 (384 dimensões fixas).
pub fn decode_segment_embeddings(blob: &[u8]) -> Vec<(SegmentKind, Vec<f32>)> {
    if blob.is_empty() {
        return Vec::new();
    }

    // Identifica se é formato V2 com cabeçalho mágico
    let (dim, payload) = if blob.len() >= 4 && blob[0] == b'V' && blob[1] == b'2' {
        let dim = u16::from_le_bytes([blob[2], blob[3]]) as usize;
        (dim, &blob[4..])
    } else {
        // Formato legado V1 (384 dimensões fixas sem cabeçalho)
        (384, blob)
    };

    if dim == 0 {
        return Vec::new();
    }

    let entry_size = 1 + dim * 4;
    let mut embeddings = Vec::new();
    for chunk in payload.chunks_exact(entry_size) {
        let kind = match chunk[0] {
            0 => SegmentKind::Header,
            1 => SegmentKind::Body,
            2 => SegmentKind::Signature,
            3 => SegmentKind::QuotedThread,
            _ => continue,
        };
        let mut vec = Vec::with_capacity(dim);
        for i in 0..dim {
            let start = 1 + i * 4;
            let bytes: [u8; 4] = chunk[start..start + 4].try_into().unwrap_or([0; 4]);
            vec.push(f32::from_le_bytes(bytes));
        }
        embeddings.push((kind, vec));
    }
    embeddings
}

/// Extrai o vetor representativo dos segmentos utilizando Max-Pooling ponderado
/// (Header e Body possuem peso pleno; Signature e QuotedThread são atenuados).
pub fn extract_representative_vector(embeddings: &[(SegmentKind, Vec<f32>)]) -> Option<Vec<f32>> {
    if embeddings.is_empty() {
        return None;
    }
    let dim = embeddings[0].1.len();
    let mut pooled = vec![0.0f32; dim];

    for (kind, vec) in embeddings {
        if vec.len() != dim {
            continue;
        }
        let weight = match kind {
            SegmentKind::Header => 1.0f32,
            SegmentKind::Body => 1.0f32,
            SegmentKind::Signature => 0.2f32,
            SegmentKind::QuotedThread => 0.1f32,
        };
        for i in 0..dim {
            let val = vec[i] * weight;
            if val > pooled[i] {
                pooled[i] = val;
            }
        }
    }

    // Normalização Euclidiana (L2)
    let norm: f32 = pooled.iter().map(|v| v * v).sum::<f32>().sqrt();
    if norm > 0.0 {
        for v in &mut pooled {
            *v /= norm;
        }
    }

    Some(pooled)
}

/// Termos de texto livre de uma query parseada: cláusulas `Term` e os ramos
/// de cláusulas `Or`. Filtros estruturais ficam fora (viram conjunto de
/// UIDs na recuperação, #192) e termo negado também: termo negado não pode
/// impulsionar no ranking o documento que deveria excluir.
fn free_text_terms(clauses: &[lauda_index::QueryClause]) -> Vec<String> {
    fn collect(clause: &lauda_index::QueryClause, out: &mut Vec<String>) {
        match clause {
            lauda_index::QueryClause::Term(t) => out.push(t.clone()),
            lauda_index::QueryClause::Or(left, right) => {
                collect(left, out);
                collect(right, out);
            }
            _ => {}
        }
    }

    let mut terms = Vec::new();
    for clause in clauses {
        collect(clause, &mut terms);
    }
    terms
}

/// Metadados normalizados de um documento para avaliação dos filtros
/// estruturais na recuperação (#192). A normalização acontece uma vez por
/// documento, não por cláusula.
struct FilterDocMeta {
    uid: u32,
    sender_norm: String,
    subject_norm: String,
    recipients_to_norm: String,
    recipients_cc_norm: String,
    date: String,
    is_read: bool,
    is_flagged: bool,
    has_attachments: bool,
}

/// A cláusula é filtro estrutural avaliável na recuperação? `Not(...)` só
/// conta quando o interior é estrutural: negar termo livre continua fora
/// do conjunto de filtros (comportamento pré-existente, #192).
fn is_structural_clause(clause: &lauda_index::QueryClause) -> bool {
    use lauda_index::QueryClause;
    match clause {
        QueryClause::From(_)
        | QueryClause::To(_)
        | QueryClause::Cc(_)
        | QueryClause::Subject(_)
        | QueryClause::Since(_)
        | QueryClause::Before(_)
        | QueryClause::HasAttachment
        | QueryClause::IsRead(_)
        | QueryClause::IsFlagged(_) => true,
        QueryClause::Not(inner) => is_structural_clause(inner),
        _ => false,
    }
}

/// Avalia uma cláusula contra os metadados do documento. `None` = cláusula
/// não estrutural (não restringe o conjunto de filtros).
fn structural_clause_matches(
    clause: &lauda_index::QueryClause,
    meta: &FilterDocMeta,
) -> Option<bool> {
    use lauda_index::QueryClause;
    match clause {
        QueryClause::From(v) => Some(meta.sender_norm.contains(&lauda_index::normalize(v))),
        QueryClause::To(v) => Some(meta.recipients_to_norm.contains(&lauda_index::normalize(v))),
        QueryClause::Cc(v) => Some(meta.recipients_cc_norm.contains(&lauda_index::normalize(v))),
        QueryClause::Subject(v) => Some(meta.subject_norm.contains(&lauda_index::normalize(v))),
        QueryClause::HasAttachment => Some(meta.has_attachments),
        QueryClause::IsRead(read) => Some(meta.is_read == *read),
        QueryClause::IsFlagged(flagged) => Some(meta.is_flagged == *flagged),
        // Data sem parse no documento não casa filtro de data (falha fechada
        // para o filtro, igual ao remetente que não contém o valor).
        QueryClause::Since(date) => {
            Some(match (doc_date_ts(&meta.date), filter_day_start_ts(date)) {
                (Some(ts), Some(start)) => ts >= start,
                _ => false,
            })
        }
        QueryClause::Before(date) => {
            Some(match (doc_date_ts(&meta.date), filter_day_start_ts(date)) {
                (Some(ts), Some(start)) => ts < start,
                _ => false,
            })
        }
        QueryClause::Not(inner) => structural_clause_matches(inner, meta).map(|m| !m),
        _ => None,
    }
}

/// Instante (epoch, UTC) do início do dia de uma data de filtro já
/// normalizada pelo parser ("AAAA-MM-DD"). `since:` inclui o dia
/// (`ts >= início`), `before:` exclui (`ts < início`): o intervalo
/// `since:X before:Y` é [X, Y), sem sobreposição nem buraco.
fn filter_day_start_ts(date: &str) -> Option<i64> {
    let naive = NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?;
    Some(naive.and_hms_opt(0, 0, 0)?.and_utc().timestamp())
}

/// Instante (epoch, UTC) da data de um documento indexado. O formato
/// gravado na indexação é RFC 3339; RFC 2822 entra como reserva, os mesmos
/// dois formatos que `get_recent_slice` já aceita.
fn doc_date_ts(date: &str) -> Option<i64> {
    if let Ok(d) = DateTime::parse_from_rfc3339(date) {
        return Some(d.timestamp());
    }
    DateTime::parse_from_rfc2822(date)
        .ok()
        .map(|d| d.timestamp())
}

const DEFAULT_MAX_RAM_VECTORS_PER_BOX: usize = 0;

/// Adaptador de persistência SQLite para o índice híbrido (BM25 + Vetores Urupema com reranking sob demanda no SQLite).
#[derive(Clone)]
pub struct SqliteIndexStore {
    write_conn: Arc<Mutex<Connection>>,
    read_conn: Arc<Mutex<Connection>>,
    vector_indexes: Arc<RwLock<HashMap<String, FlatVectorIndex>>>,
    max_ram_vectors_per_box: usize,
}

impl SqliteIndexStore {
    /// Abre ou cria o banco SQLite de índice no caminho especificado.
    /// Utiliza conexões dedicadas e isoladas para escrita e leitura sob modo WAL,
    /// garantindo que o indexador contínuo em background nunca bloqueie as buscas HTTP.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, rusqlite::Error> {
        let max_vectors = std::env::var("LAUDA_MAX_RAM_VECTORS_PER_BOX")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(DEFAULT_MAX_RAM_VECTORS_PER_BOX);
        Self::open_with_max_vectors(path, max_vectors)
    }

    /// Abre o banco limitando quantos vetores mais recentes por caixa ficam em RAM no `FlatVectorIndex`.
    pub fn open_with_max_vectors(
        path: impl AsRef<Path>,
        max_ram_vectors_per_box: usize,
    ) -> Result<Self, rusqlite::Error> {
        let path_ref = path.as_ref();
        let write_conn = Connection::open(path_ref)?;
        write_conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;
             PRAGMA mmap_size = 268435456;
             PRAGMA cache_size = -4000;",
        )?;

        let write_conn = Arc::new(Mutex::new(write_conn));
        let vector_indexes = Arc::new(RwLock::new(HashMap::new()));

        Self::init_schema_on_conn(&write_conn)?;

        let read_conn =
            Connection::open_with_flags(path_ref, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        read_conn.execute_batch(
            "PRAGMA busy_timeout = 5000;
             PRAGMA query_only = ON;
             PRAGMA mmap_size = 0;
             PRAGMA cache_size = -4000;",
        )?;
        Self::preload_vector_indexes(&read_conn, &vector_indexes, max_ram_vectors_per_box);

        Ok(Self {
            write_conn,
            read_conn: Arc::new(Mutex::new(read_conn)),
            vector_indexes,
            max_ram_vectors_per_box,
        })
    }

    /// Retorna a quantidade de vetores carregados em RAM para uma caixa.
    pub fn vector_index_len(&self, mailbox: &str) -> usize {
        self.vector_indexes
            .read()
            .unwrap()
            .get(mailbox)
            .map(|idx| idx.len())
            .unwrap_or(0)
    }

    /// Retorna o total de documentos indexados no SQLite para uma caixa.
    pub fn indexed_count(&self, mailbox: &str) -> usize {
        let conn = self.read_conn.lock().unwrap();
        conn.query_row(
            "SELECT count(*) FROM indexed_documents WHERE mailbox = ?1",
            params![mailbox],
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or(0)
        .max(0) as usize
    }

    /// Agrega remetentes dos documentos indexados, excluindo as caixas em
    /// `excluded_mailboxes` (ex.: Sent/Drafts, cujos contatos vêm dos
    /// destinatários varridos em disco). Retorna
    /// `(sender, message_count, has_autocrypt)` ordenado por contagem desc;
    /// `has_autocrypt` é o OR entre as mensagens do remetente
    /// (`MAX(has_autocrypt)`). GROUP BY no SQLite evita varrer o Maildir
    /// inteiro (INBOX com dezenas de milhares de arquivos) só para listar
    /// contatos — ver ticket #179.
    pub fn aggregate_senders(
        &self,
        excluded_mailboxes: &[&str],
    ) -> Result<Vec<(String, usize, bool)>, rusqlite::Error> {
        let conn = self.read_conn.lock().unwrap();
        let placeholders = excluded_mailboxes
            .iter()
            .enumerate()
            .map(|(i, _)| format!("?{}", i + 1))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = if excluded_mailboxes.is_empty() {
            "SELECT sender, count(*), max(has_autocrypt) FROM indexed_documents \
             GROUP BY sender ORDER BY count(*) DESC"
                .to_string()
        } else {
            format!(
                "SELECT sender, count(*), max(has_autocrypt) FROM indexed_documents \
                 WHERE mailbox NOT IN ({placeholders}) \
                 GROUP BY sender ORDER BY count(*) DESC"
            )
        };
        let mut stmt = conn.prepare(&sql)?;
        let params: Vec<&dyn rusqlite::ToSql> = excluded_mailboxes
            .iter()
            .map(|m| m as &dyn rusqlite::ToSql)
            .collect();
        let rows = stmt.query_map(params.as_slice(), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })?;
        let mut senders = Vec::new();
        for row in rows {
            let (sender, count, has_autocrypt) = row?;
            senders.push((sender, count.max(0) as usize, has_autocrypt != 0));
        }
        Ok(senders)
    }

    /// Marca `has_autocrypt=1` num documento já indexado (backfill #179).
    /// Só liga, nunca desliga: seguro rodar concorrente com a indexação.
    pub fn mark_has_autocrypt(&self, mailbox: &str, uid: u32) -> Result<(), rusqlite::Error> {
        let conn = self.write_conn.lock().unwrap();
        conn.execute(
            "UPDATE indexed_documents SET has_autocrypt = 1 WHERE mailbox = ?1 AND uid = ?2",
            params![mailbox, uid],
        )?;
        Ok(())
    }

    /// Grava os destinatários (To/Cc) de um documento já indexado
    /// (backfill #192). UPDATE pontual, sem tocar nas demais colunas:
    /// seguro rodar concorrente com a indexação, que grava o mesmo valor
    /// a partir do mesmo arquivo.
    pub fn update_recipients(
        &self,
        mailbox: &str,
        uid: u32,
        recipients_to: &str,
        recipients_cc: &str,
    ) -> Result<(), rusqlite::Error> {
        let conn = self.write_conn.lock().unwrap();
        conn.execute(
            "UPDATE indexed_documents SET recipients_to = ?1, recipients_cc = ?2 \
             WHERE mailbox = ?3 AND uid = ?4",
            params![recipients_to, recipients_cc, mailbox, uid],
        )?;
        Ok(())
    }

    /// Flag persistida em `index_meta` (ex.: backfill único já concluído).
    pub fn meta_flag(&self, key: &str) -> bool {
        let conn = self.read_conn.lock().unwrap();
        conn.query_row(
            "SELECT value FROM index_meta WHERE key = ?1",
            params![key],
            |r| r.get::<_, String>(0),
        )
        .map(|v| v == "1")
        .unwrap_or(false)
    }

    pub fn set_meta_flag(&self, key: &str) -> Result<(), rusqlite::Error> {
        let conn = self.write_conn.lock().unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO index_meta (key, value) VALUES (?1, '1')",
            params![key],
        )?;
        Ok(())
    }

    /// Inicializa as tabelas no modo WAL para alto desempenho e concorrência na conexão de escrita.
    fn init_schema_on_conn(conn: &Arc<Mutex<Connection>>) -> Result<(), rusqlite::Error> {
        let conn = conn.lock().unwrap();
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS indexed_documents (
                 mailbox TEXT NOT NULL,
                 uid INTEGER NOT NULL,
                 mtime INTEGER NOT NULL DEFAULT 0,
                 subject TEXT NOT NULL,
                 sender TEXT NOT NULL,
                 date TEXT NOT NULL,
                 is_read INTEGER NOT NULL DEFAULT 0,
                 is_flagged INTEGER NOT NULL DEFAULT 0,
                 has_attachments INTEGER NOT NULL DEFAULT 0,
                 doc_len INTEGER NOT NULL DEFAULT 0,
                 terms_json TEXT NOT NULL DEFAULT '{}',
                 embeddings_blob BLOB,
                 PRIMARY KEY (mailbox, uid)
             );

             CREATE INDEX IF NOT EXISTS idx_indexed_docs_box ON indexed_documents(mailbox);
             CREATE INDEX IF NOT EXISTS idx_indexed_docs_box_uid ON indexed_documents(mailbox, uid);

             CREATE TABLE IF NOT EXISTS inverted_index (
                 term TEXT NOT NULL,
                 mailbox TEXT NOT NULL,
                 uid INTEGER NOT NULL,
                 tf INTEGER NOT NULL,
                 PRIMARY KEY (term, mailbox, uid)
             );

             CREATE INDEX IF NOT EXISTS idx_inverted_term_box ON inverted_index(term, mailbox);
             CREATE INDEX IF NOT EXISTS idx_inverted_bm25_covering ON inverted_index(term, mailbox, tf, uid);
             CREATE INDEX IF NOT EXISTS idx_inverted_box_uid ON inverted_index(mailbox, uid);",
        )?;

        for alter_sql in [
            "ALTER TABLE indexed_documents ADD COLUMN message_id TEXT",
            "ALTER TABLE indexed_documents ADD COLUMN in_reply_to TEXT",
            "ALTER TABLE indexed_documents ADD COLUMN references_json TEXT",
            "ALTER TABLE indexed_documents ADD COLUMN thread_id TEXT",
            // Header Autocrypt type=p do remetente (#179): contatos agregados
            // do índice preservam has_autocrypt sem varrer o Maildir.
            "ALTER TABLE indexed_documents ADD COLUMN has_autocrypt INTEGER NOT NULL DEFAULT 0",
            // Destinatários To/Cc dos headers (#192): sem coluna própria, o
            // filtro `to:` não tinha onde consultar — o parser já produzia a
            // cláusula, mas ela era ignorada na recuperação. Documento antigo
            // nasce com '' e o backfill único preenche a partir dos arquivos.
            "ALTER TABLE indexed_documents ADD COLUMN recipients_to TEXT NOT NULL DEFAULT ''",
            "ALTER TABLE indexed_documents ADD COLUMN recipients_cc TEXT NOT NULL DEFAULT ''",
        ] {
            let _ = conn.execute(alter_sql, []);
        }
        conn.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_indexed_docs_thread ON indexed_documents(thread_id);
             CREATE INDEX IF NOT EXISTS idx_indexed_docs_msgid ON indexed_documents(message_id);
             CREATE TABLE IF NOT EXISTS index_meta (
                 key TEXT PRIMARY KEY,
                 value TEXT NOT NULL
             );",
        )?;
        Ok(())
    }

    /// Carrega previamente até `max_per_box` vetores mais recentes por caixa para o `FlatVectorIndex` em RAM.
    fn preload_vector_indexes(
        conn: &Connection,
        vector_indexes: &Arc<RwLock<HashMap<String, FlatVectorIndex>>>,
        max_per_box: usize,
    ) {
        if max_per_box == 0 {
            return;
        }
        let mailboxes: Vec<String> = {
            let mut stmt = match conn.prepare("SELECT DISTINCT mailbox FROM indexed_documents") {
                Ok(s) => s,
                Err(_) => return,
            };
            let rows = match stmt.query_map([], |r| r.get::<_, String>(0)) {
                Ok(r) => r,
                Err(_) => return,
            };
            rows.flatten().collect()
        };

        let mut lock = vector_indexes.write().unwrap();
        for mailbox in mailboxes {
            let mut stmt = match conn.prepare(
                "SELECT uid, embeddings_blob
                 FROM indexed_documents
                 WHERE mailbox = ?1 AND embeddings_blob IS NOT NULL
                 ORDER BY uid DESC
                 LIMIT ?2",
            ) {
                Ok(s) => s,
                Err(_) => continue,
            };

            let rows = match stmt.query_map(params![mailbox, max_per_box as i64], |row| {
                let uid: u32 = row.get(0)?;
                let blob: Vec<u8> = row.get(1)?;
                Ok((uid, blob))
            }) {
                Ok(r) => r,
                Err(_) => continue,
            };

            for (uid, blob) in rows.flatten() {
                if blob.is_empty() {
                    continue;
                }
                let segments = decode_segment_embeddings(&blob);
                if let Some(rep_vec) = extract_representative_vector(&segments) {
                    let dim = rep_vec.len();
                    if dim > 0 {
                        let idx = lock
                            .entry(mailbox.clone())
                            .or_insert_with(|| FlatVectorIndex::new(dim));
                        if idx.dim() == dim {
                            idx.insert(uid, &rep_vec);
                        }
                    }
                }
            }
        }
    }

    /// Inicializa as tabelas no modo WAL para alto desempenho e concorrência.
    pub fn init_schema(&self) -> Result<(), rusqlite::Error> {
        Self::init_schema_on_conn(&self.write_conn)
    }

    /// Remove documentos indexados cuja dimensão vetorial divirja de `expected_dim`,
    /// lendo apenas os 4 bytes de cabeçalho mágico no SQLite (sem carregar blobs inteiros)
    /// e usando `idx_inverted_box_uid` para evitar full table scan em `inverted_index`.
    pub fn purge_mismatched_dimensions(
        &self,
        expected_dim: usize,
    ) -> Result<usize, rusqlite::Error> {
        let mut to_purge: Vec<(String, u32)> = Vec::new();
        {
            let conn = self.write_conn.lock().unwrap();
            let mut stmt = conn.prepare(
                "SELECT mailbox, uid, SUBSTR(embeddings_blob, 1, 4)
                 FROM indexed_documents
                 WHERE embeddings_blob IS NOT NULL AND LENGTH(embeddings_blob) > 0",
            )?;
            let rows = stmt.query_map([], |row| {
                let mailbox: String = row.get(0)?;
                let uid: u32 = row.get(1)?;
                let header: Vec<u8> = row.get(2)?;
                Ok((mailbox, uid, header))
            })?;

            for r in rows.flatten() {
                let (mailbox, uid, header) = r;
                if header.is_empty() {
                    continue;
                }
                let dim = if header.len() >= 4 && header[0] == b'V' && header[1] == b'2' {
                    u16::from_le_bytes([header[2], header[3]]) as usize
                } else {
                    // Formato legado V1 (384 dimensões fixas sem cabeçalho)
                    384
                };
                if dim != expected_dim {
                    to_purge.push((mailbox, uid));
                }
            }
        }

        if to_purge.is_empty() {
            return Ok(0);
        }

        let purged_count = to_purge.len();
        {
            let mut conn = self.write_conn.lock().unwrap();
            let tx = conn.transaction()?;
            for (mailbox, uid) in &to_purge {
                tx.execute(
                    "DELETE FROM indexed_documents WHERE mailbox = ?1 AND uid = ?2",
                    rusqlite::params![mailbox, uid],
                )?;
                tx.execute(
                    "DELETE FROM inverted_index WHERE mailbox = ?1 AND uid = ?2",
                    rusqlite::params![mailbox, uid],
                )?;
            }
            tx.commit()?;
        }

        if let Ok(mut lock) = self.vector_indexes.write() {
            lock.retain(|_, idx| idx.dim() == expected_dim);
        }

        Ok(purged_count)
    }

    /// Salva ou atualiza um documento indexado no SQLite.
    pub fn save_document(
        &self,
        mailbox: &str,
        doc: &IndexedDoc,
        mtime: i64,
    ) -> Result<(), rusqlite::Error> {
        self.save_document_full(mailbox, doc, mtime, false)
    }

    /// Como `save_document`, gravando também se o remetente mandou header
    /// `Autocrypt` com `type=p` (#179). Variante separada para não mudar a
    /// assinatura usada pelos testes e chamadores que não têm o dado.
    pub fn save_document_full(
        &self,
        mailbox: &str,
        doc: &IndexedDoc,
        mtime: i64,
        has_autocrypt: bool,
    ) -> Result<(), rusqlite::Error> {
        let mut conn = self.write_conn.lock().unwrap();
        let terms_json =
            serde_json::to_string(&doc.term_frequencies).unwrap_or_else(|_| "{}".to_string());
        let embeddings_blob = encode_segment_embeddings(&doc.segment_embeddings);

        let tx = conn.transaction()?;

        tx.execute(
            "INSERT OR REPLACE INTO indexed_documents (
                mailbox, uid, mtime, subject, sender, date,
                is_read, is_flagged, has_attachments, doc_len,
                terms_json, embeddings_blob, has_autocrypt,
                recipients_to, recipients_cc
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            params![
                mailbox,
                doc.uid,
                mtime,
                doc.subject,
                doc.sender,
                doc.date,
                if doc.is_read { 1 } else { 0 },
                if doc.is_flagged { 1 } else { 0 },
                if doc.has_attachments { 1 } else { 0 },
                doc.doc_len as i64,
                terms_json,
                embeddings_blob,
                if has_autocrypt { 1 } else { 0 },
                doc.recipients_to,
                doc.recipients_cc,
            ],
        )?;

        // Atualiza a tabela de índice invertido
        tx.execute(
            "DELETE FROM inverted_index WHERE mailbox = ?1 AND uid = ?2",
            params![mailbox, doc.uid],
        )?;

        {
            let mut stmt = tx.prepare(
                "INSERT OR REPLACE INTO inverted_index (term, mailbox, uid, tf) VALUES (?1, ?2, ?3, ?4)",
            )?;
            for (term, &tf) in &doc.term_frequencies {
                stmt.execute(params![term, mailbox, doc.uid, tf])?;
            }
        }

        tx.commit()?;

        // Atualiza o índice vetorial em RAM apenas se houver teto > 0 configurado
        if self.max_ram_vectors_per_box > 0
            && let Some(rep_vec) = extract_representative_vector(&doc.segment_embeddings)
        {
            let dim = rep_vec.len();
            if dim > 0 {
                let mut indexes = self.vector_indexes.write().unwrap();
                let idx = indexes
                    .entry(mailbox.to_string())
                    .or_insert_with(|| FlatVectorIndex::new(dim));
                if idx.dim() != dim {
                    *idx = FlatVectorIndex::new(dim);
                }
                if idx.len() < self.max_ram_vectors_per_box {
                    idx.insert(doc.uid, &rep_vec);
                }
            }
        }

        Ok(())
    }

    /// Remove um documento indexado do SQLite e do índice vetorial em RAM.
    pub fn remove_document(&self, mailbox: &str, uid: u32) -> Result<(), rusqlite::Error> {
        let mut conn = self.write_conn.lock().unwrap();
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM indexed_documents WHERE mailbox = ?1 AND uid = ?2",
            params![mailbox, uid],
        )?;
        tx.execute(
            "DELETE FROM inverted_index WHERE mailbox = ?1 AND uid = ?2",
            params![mailbox, uid],
        )?;
        tx.commit()?;

        let mut indexes = self.vector_indexes.write().unwrap();
        if let Some(idx) = indexes.get_mut(mailbox) {
            idx.remove(uid);
        }

        Ok(())
    }

    /// Limpa todos os documentos indexados e termos invertidos da caixa postal informada,
    /// permitindo uma reindexação completa do zero.
    pub fn clear_mailbox_index(&self, mailbox: &str) -> Result<(), rusqlite::Error> {
        let mut conn = self.write_conn.lock().unwrap();
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM indexed_documents WHERE mailbox = ?1",
            params![mailbox],
        )?;
        tx.execute(
            "DELETE FROM inverted_index WHERE mailbox = ?1",
            params![mailbox],
        )?;
        tx.commit()?;

        let mut indexes = self.vector_indexes.write().unwrap();
        if let Some(idx) = indexes.get_mut(mailbox) {
            idx.clear();
        }

        Ok(())
    }
    /// Migra as linhas do índice da caixa `old` para `new` (renomeação de
    /// pasta, ticket #221): a caixa exata e todas as subpastas
    /// (`old/...`), nas duas tabelas e no índice vetorial em memória. Os
    /// UIDs não mudam — o `dovecot-uidlist` viaja com o diretório —, então
    /// a identidade composta (caixa, uid) muda só no componente caixa e
    /// nenhuma linha fica órfã sob o nome antigo.
    pub fn rename_mailbox(&self, old: &str, new: &str) -> Result<(), rusqlite::Error> {
        {
            let mut conn = self.write_conn.lock().unwrap();
            let tx = conn.transaction()?;
            for table in ["indexed_documents", "inverted_index"] {
                tx.execute(
                    &format!("UPDATE {table} SET mailbox = ?1 WHERE mailbox = ?2"),
                    params![new, old],
                )?;
                tx.execute(
                    &format!(
                        "UPDATE {table} SET mailbox = ?1 || SUBSTR(mailbox, LENGTH(?2) + 1) \
                         WHERE SUBSTR(mailbox, 1, LENGTH(?2) + 1) = ?2 || '/'"
                    ),
                    params![new, old],
                )?;
            }
            tx.commit()?;
        }

        let mut indexes = self.vector_indexes.write().unwrap();
        if let Some(idx) = indexes.remove(old) {
            indexes.insert(new.to_string(), idx);
        }
        let prefix = format!("{}/", old);
        let keys: Vec<String> = indexes
            .keys()
            .filter(|k| k.starts_with(&prefix))
            .cloned()
            .collect();
        for key in keys {
            if let Some(idx) = indexes.remove(&key) {
                indexes.insert(format!("{}{}", new, &key[old.len()..]), idx);
            }
        }

        Ok(())
    }

    /// Retorna todos os UIDs atualmente presentes no banco para a caixa postal informada.
    pub fn get_indexed_uids(&self, mailbox: &str) -> Result<HashSet<u32>, rusqlite::Error> {
        let conn = self.read_conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT uid FROM indexed_documents WHERE mailbox = ?1")?;
        let rows = stmt.query_map(params![mailbox], |row| row.get::<_, u32>(0))?;
        let mut uids = HashSet::new();
        for r in rows {
            uids.insert(r?);
        }
        Ok(uids)
    }

    /// Reconcilia o índice com a lista ativa de UIDs (obtida do dovecot-uidlist ou Maildir).
    pub fn reconcile_mailbox(
        &self,
        mailbox: &str,
        active_uids: &HashSet<u32>,
    ) -> Result<ReconcileResult, rusqlite::Error> {
        let current_indexed = self.get_indexed_uids(mailbox)?;

        let mut to_index = Vec::new();
        for &uid in active_uids {
            if !current_indexed.contains(&uid) {
                to_index.push(uid);
            }
        }
        to_index.sort_by(|a, b| b.cmp(a));

        let mut to_remove = Vec::new();
        for &uid in &current_indexed {
            if !active_uids.contains(&uid) {
                to_remove.push(uid);
            }
        }
        to_remove.sort();

        Ok(ReconcileResult {
            to_index,
            to_remove,
        })
    }

    /// Retorna uma referência bloqueada à conexão interna do SQLite (usado em testes e manutenções).
    pub fn raw_connection(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.write_conn.lock().unwrap()
    }

    /// Carrega o índice em memória estruturado a partir do banco SQLite para busca veloz.
    pub fn load_mailbox_index(&self, mailbox: &str) -> Result<MessageIndex, rusqlite::Error> {
        let conn = self.read_conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT uid, subject, sender, date, is_read, is_flagged, has_attachments,
                    doc_len, terms_json, embeddings_blob, recipients_to, recipients_cc
             FROM indexed_documents WHERE mailbox = ?1",
        )?;

        let mut index = MessageIndex::new();

        let rows = stmt.query_map(params![mailbox], |row| {
            let uid: u32 = row.get(0)?;
            let subject: String = row.get(1)?;
            let sender: String = row.get(2)?;
            let date: String = row.get(3)?;
            let is_read: bool = row.get::<_, i64>(4)? != 0;
            let is_flagged: bool = row.get::<_, i64>(5)? != 0;
            let has_attachments: bool = row.get::<_, i64>(6)? != 0;
            let doc_len: usize = row.get::<_, i64>(7)? as usize;
            let terms_json: String = row.get(8)?;
            let embeddings_blob: Vec<u8> = row.get(9)?;
            let recipients_to: String = row.get(10)?;
            let recipients_cc: String = row.get(11)?;
            Ok((
                uid,
                subject,
                sender,
                date,
                is_read,
                is_flagged,
                has_attachments,
                doc_len,
                terms_json,
                embeddings_blob,
                recipients_to,
                recipients_cc,
            ))
        })?;

        for r in rows {
            let (
                uid,
                subject,
                sender,
                date,
                is_read,
                is_flagged,
                has_attachments,
                doc_len,
                terms_json,
                embeddings_blob,
                recipients_to,
                recipients_cc,
            ) = r?;

            let term_frequencies: HashMap<String, u32> =
                serde_json::from_str(&terms_json).unwrap_or_default();
            let segment_embeddings = decode_segment_embeddings(&embeddings_blob);

            let subject_terms = lauda_index::tokenize(&lauda_index::normalize(&subject))
                .into_iter()
                .collect();
            let sender_terms = lauda_index::tokenize(&lauda_index::normalize(&sender))
                .into_iter()
                .collect();

            let doc = IndexedDoc {
                uid,
                mailbox: mailbox.to_string(),
                sender,
                subject,
                date,
                is_read,
                is_flagged,
                has_attachments,
                recipients_to,
                recipients_cc,
                subject_terms,
                sender_terms,
                term_frequencies,
                doc_len,
                segment_embeddings,
            };

            index.insert_doc(doc);
        }

        Ok(index)
    }

    /// Obtém o status de sincronização da caixa postal comparando com o total físico de mensagens.
    pub fn get_sync_status(
        &self,
        mailbox: &str,
        total_count: u64,
    ) -> Result<MailboxSyncStatus, rusqlite::Error> {
        let conn = self.read_conn.lock().unwrap();
        let indexed_count: i64 = conn.query_row(
            "SELECT count(*) FROM indexed_documents WHERE mailbox = ?1",
            params![mailbox],
            |row| row.get(0),
        )?;
        let indexed_count = indexed_count as u64;
        Ok(MailboxSyncStatus::new(indexed_count, total_count))
    }

    /// Realiza busca BM25 direta no banco SQLite via índice invertido relacional em sub-milissegundos.
    pub fn search_bm25(
        &self,
        mailbox: &str,
        query: &str,
        limit: usize,
    ) -> Result<Vec<MessageEnvelope>, rusqlite::Error> {
        let tokens = lauda_index::tokenize(query);
        if tokens.is_empty() {
            return Ok(Vec::new());
        }

        let conn = self.read_conn.lock().unwrap();
        let placeholders = tokens
            .iter()
            .enumerate()
            .map(|(i, _)| format!("?{}", i + 2))
            .collect::<Vec<_>>()
            .join(", ");

        let sql = format!(
            "SELECT d.uid, d.subject, d.sender, d.date, d.is_read, d.is_flagged, d.has_attachments,
                    d.thread_id, d.message_id, d.in_reply_to,
                    SUM(i.tf) AS score
             FROM inverted_index i
             JOIN indexed_documents d ON d.mailbox = i.mailbox AND d.uid = i.uid
             WHERE i.mailbox = ?1 AND i.term IN ({})
             GROUP BY d.uid
             ORDER BY score DESC, d.uid DESC
             LIMIT ?{}",
            placeholders,
            tokens.len() + 2
        );

        let mut params: Vec<rusqlite::types::Value> = Vec::with_capacity(tokens.len() + 2);
        params.push(mailbox.to_string().into());
        for t in tokens {
            params.push(t.into());
        }
        params.push((limit as i64).into());

        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(params.iter()), |row| {
            let uid: u32 = row.get(0)?;
            let subject: String = row.get(1)?;
            let sender: String = row.get(2)?;
            let date: String = row.get(3)?;
            let is_read: bool = row.get::<_, i64>(4)? != 0;
            let is_flagged: bool = row.get::<_, i64>(5)? != 0;
            let has_attachments: bool = row.get::<_, i64>(6)? != 0;
            let thread_id: Option<String> = row.get(7)?;
            let message_id: Option<String> = row.get(8)?;
            let in_reply_to: Option<String> = row.get(9)?;
            Ok(MessageEnvelope {
                uid,
                subject,
                sender,
                date,
                to: None,
                cc: None,
                has_attachments,
                is_read,
                is_flagged,
                crypto_meta: None,
                thread_id,
                message_id,
                in_reply_to,
                mailbox: None,
            })
        })?;

        let mut envelopes = Vec::new();
        for r in rows {
            envelopes.push(r?);
        }
        Ok(envelopes)
    }

    /// Reranking vetorial sob demanda direto do SQLite (0 MB em RAM), lendo `embeddings_blob`
    /// apenas dos candidatos BM25 (ou dos 200 UIDs mais recentes quando não há termos léxicos).
    ///
    /// Retorna pares `(uid, similaridade)` acima do piso
    /// `lauda_index::MIN_SEMANTIC_SIMILARITY`: sem piso, o top-K incondicional
    /// devolve vizinhos de consultas sem relação com o corpus (gibberish)
    /// como se fossem relevantes (#192).
    fn rerank_vectors_from_sqlite(
        &self,
        mailbox: &str,
        candidate_uids: &[u32],
        query_vec: &[f32],
        top_k: usize,
    ) -> Vec<(u32, f32)> {
        let conn = self.read_conn.lock().unwrap();
        let mut scored: Vec<(u32, f32)> = Vec::new();

        if candidate_uids.is_empty() {
            let Ok(mut stmt) = conn.prepare(
                "SELECT uid, embeddings_blob
                 FROM indexed_documents
                 WHERE mailbox = ?1 AND embeddings_blob IS NOT NULL
                 ORDER BY uid DESC
                 LIMIT 200",
            ) else {
                return Vec::new();
            };
            if let Ok(rows) = stmt.query_map(params![mailbox], |row| {
                Ok((row.get::<_, u32>(0)?, row.get::<_, Vec<u8>>(1)?))
            }) {
                for (uid, blob) in rows.flatten() {
                    let segments = decode_segment_embeddings(&blob);
                    if let Some(rep_vec) = extract_representative_vector(&segments)
                        && rep_vec.len() == query_vec.len()
                    {
                        let sim: f32 = rep_vec.iter().zip(query_vec).map(|(a, b)| a * b).sum();
                        scored.push((uid, sim));
                    }
                }
            }
        } else {
            let placeholders = candidate_uids
                .iter()
                .enumerate()
                .map(|(i, _)| format!("?{}", i + 2))
                .collect::<Vec<_>>()
                .join(", ");
            let sql = format!(
                "SELECT uid, embeddings_blob
                 FROM indexed_documents
                 WHERE mailbox = ?1 AND uid IN ({}) AND embeddings_blob IS NOT NULL",
                placeholders
            );
            let mut doc_params: Vec<rusqlite::types::Value> =
                Vec::with_capacity(candidate_uids.len() + 1);
            doc_params.push(mailbox.to_string().into());
            for &u in candidate_uids {
                doc_params.push((u as i64).into());
            }
            if let Ok(mut stmt) = conn.prepare(&sql)
                && let Ok(rows) = stmt
                    .query_map(rusqlite::params_from_iter(doc_params.iter()), |row| {
                        Ok((row.get::<_, u32>(0)?, row.get::<_, Vec<u8>>(1)?))
                    })
            {
                for (uid, blob) in rows.flatten() {
                    let segments = decode_segment_embeddings(&blob);
                    if let Some(rep_vec) = extract_representative_vector(&segments)
                        && rep_vec.len() == query_vec.len()
                    {
                        let sim: f32 = rep_vec.iter().zip(query_vec).map(|(a, b)| a * b).sum();
                        scored.push((uid, sim));
                    }
                }
            }
        }

        scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        scored
            .into_iter()
            .filter(|(_, sim)| *sim >= lauda_index::MIN_SEMANTIC_SIMILARITY)
            .take(top_k)
            .collect()
    }

    /// Conjunto de UIDs da caixa que satisfazem todas as cláusulas de filtro
    /// estrutural da query (`from:`, `to:`, `cc:`, `subject:`, `since:`,
    /// `before:`, `has:attachment`, `is:read`, `is:unread`, `is:flagged` e
    /// negações dessas), avaliadas sobre os metadados indexados com a mesma
    /// semântica `normalize` + `contains` do pós-filtro.
    /// Retorna `None` quando a query não tem nenhum filtro estrutural.
    fn structured_filter_uids(
        &self,
        mailbox: &str,
        parsed: &lauda_index::Query,
    ) -> Result<Option<HashSet<u32>>, rusqlite::Error> {
        if !parsed.clauses.iter().any(is_structural_clause) {
            return Ok(None);
        }

        let conn = self.read_conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT uid, sender, subject, is_read, is_flagged, has_attachments,
                    recipients_to, recipients_cc, date
             FROM indexed_documents WHERE mailbox = ?1",
        )?;
        let rows = stmt.query_map(params![mailbox], |row| {
            Ok(FilterDocMeta {
                uid: row.get(0)?,
                sender_norm: lauda_index::normalize(&row.get::<_, String>(1)?),
                subject_norm: lauda_index::normalize(&row.get::<_, String>(2)?),
                is_read: row.get::<_, i64>(3)? != 0,
                is_flagged: row.get::<_, i64>(4)? != 0,
                has_attachments: row.get::<_, i64>(5)? != 0,
                recipients_to_norm: lauda_index::normalize(&row.get::<_, String>(6)?),
                recipients_cc_norm: lauda_index::normalize(&row.get::<_, String>(7)?),
                date: row.get(8)?,
            })
        })?;

        let mut matched = HashSet::new();
        for r in rows {
            let meta = r?;
            let ok = parsed
                .clauses
                .iter()
                .all(|c| structural_clause_matches(c, &meta).unwrap_or(true));
            if ok {
                matched.insert(meta.uid);
            }
        }
        Ok(Some(matched))
    }

    /// Canal léxico (BM25 relacional): top 50 UIDs por `SUM(tf)`, já
    /// restrito ao conjunto de filtros quando presente (#192). O conjunto é
    /// aplicado em lotes para respeitar o limite de variáveis do SQLite; o
    /// top-50 global está contido na união dos top-50 de cada lote, porque a
    /// chave de ordenação (`SUM(tf)`, uid) é por documento.
    fn lexical_candidates(
        &self,
        mailbox: &str,
        tokens: &[String],
        filter_uids: Option<&HashSet<u32>>,
    ) -> Result<Vec<u32>, rusqlite::Error> {
        const CHUNK: usize = 4000;
        let chunks: Vec<Vec<u32>> = match filter_uids {
            Some(set) => {
                if set.is_empty() {
                    return Ok(Vec::new());
                }
                let all: Vec<u32> = set.iter().copied().collect();
                all.chunks(CHUNK).map(|c| c.to_vec()).collect()
            }
            None => vec![Vec::new()],
        };

        let conn = self.read_conn.lock().unwrap();
        let mut scored: Vec<(u32, i64)> = Vec::new();

        for chunk in &chunks {
            let token_placeholders = tokens
                .iter()
                .enumerate()
                .map(|(i, _)| format!("?{}", i + 2))
                .collect::<Vec<_>>()
                .join(", ");
            let (filter_sql, filter_params): (String, Vec<rusqlite::types::Value>) =
                if chunk.is_empty() {
                    (String::new(), Vec::new())
                } else {
                    let ph = chunk
                        .iter()
                        .enumerate()
                        .map(|(i, _)| format!("?{}", tokens.len() + 2 + i))
                        .collect::<Vec<_>>()
                        .join(", ");
                    (
                        format!(" AND i.uid IN ({})", ph),
                        chunk.iter().map(|u| (*u as i64).into()).collect(),
                    )
                };

            // Otimização canônica (Tickets #113 e #118): busca indexada direta em inverted_index
            // utilizando covering index explícito para eliminar table lookups e scans desnecessários.
            let sql_bm25 = format!(
                "SELECT i.uid, SUM(i.tf) AS score
                 FROM inverted_index i INDEXED BY idx_inverted_bm25_covering
                 WHERE i.mailbox = ?1 AND i.term IN ({}){}
                 GROUP BY i.uid
                 ORDER BY score DESC, i.uid DESC
                 LIMIT 50",
                token_placeholders, filter_sql
            );

            let mut query_params: Vec<rusqlite::types::Value> =
                Vec::with_capacity(tokens.len() + 1 + chunk.len());
            query_params.push(mailbox.to_string().into());
            for t in tokens {
                query_params.push(t.clone().into());
            }
            query_params.extend(filter_params);

            let mut stmt = conn.prepare(&sql_bm25)?;
            let rows = stmt.query_map(rusqlite::params_from_iter(query_params.iter()), |row| {
                Ok((row.get::<_, u32>(0)?, row.get::<_, i64>(1)?))
            })?;
            for r in rows {
                scored.push(r?);
            }
        }

        scored.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.0.cmp(&a.0)));
        scored.truncate(50);
        Ok(scored.into_iter().map(|(uid, _)| uid).collect())
    }

    /// Carrega os envelopes dos UIDs dados a partir dos metadados indexados.
    fn load_envelopes_by_uids(
        &self,
        mailbox: &str,
        uids: &[u32],
    ) -> Result<HashMap<u32, MessageEnvelope>, rusqlite::Error> {
        let mut envelopes_by_uid: HashMap<u32, MessageEnvelope> = HashMap::new();
        if uids.is_empty() {
            return Ok(envelopes_by_uid);
        }

        let uid_placeholders = uids
            .iter()
            .enumerate()
            .map(|(i, _)| format!("?{}", i + 2))
            .collect::<Vec<_>>()
            .join(", ");

        let sql_docs = format!(
            "SELECT uid, subject, sender, date, is_read, is_flagged, has_attachments,
                    thread_id, message_id, in_reply_to, recipients_to, recipients_cc
             FROM indexed_documents
             WHERE mailbox = ?1 AND uid IN ({})",
            uid_placeholders
        );

        let mut doc_params: Vec<rusqlite::types::Value> = Vec::with_capacity(uids.len() + 1);
        doc_params.push(mailbox.to_string().into());
        for u in uids {
            doc_params.push((*u as i64).into());
        }

        let conn = self.read_conn.lock().unwrap();
        let mut stmt = conn.prepare(&sql_docs)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(doc_params.iter()), |row| {
            let uid: u32 = row.get(0)?;
            let subject: String = row.get(1)?;
            let sender: String = row.get(2)?;
            let date: String = row.get(3)?;
            let is_read: bool = row.get::<_, i64>(4)? != 0;
            let is_flagged: bool = row.get::<_, i64>(5)? != 0;
            let has_attachments: bool = row.get::<_, i64>(6)? != 0;
            let thread_id: Option<String> = row.get(7)?;
            let message_id: Option<String> = row.get(8)?;
            let in_reply_to: Option<String> = row.get(9)?;
            let recipients_to: String = row.get(10)?;
            let recipients_cc: String = row.get(11)?;
            let some_if_nonempty = |s: String| if s.is_empty() { None } else { Some(s) };
            Ok((
                uid,
                MessageEnvelope {
                    uid,
                    subject,
                    sender,
                    date,
                    to: some_if_nonempty(recipients_to),
                    cc: some_if_nonempty(recipients_cc),
                    has_attachments,
                    is_read,
                    is_flagged,
                    crypto_meta: None,
                    thread_id,
                    message_id,
                    in_reply_to,
                    mailbox: None,
                },
            ))
        })?;

        for r in rows.flatten() {
            envelopes_by_uid.insert(r.0, r.1);
        }
        Ok(envelopes_by_uid)
    }

    /// Executa busca híbrida unificada combinando BM25 textual relacional e proximidade
    /// semântica via FlatVectorIndex em RAM através de fusão harmônica RRF (Reciprocal Rank Fusion).
    pub fn search_hybrid(
        &self,
        mailbox: &str,
        query: &str,
        limit: usize,
    ) -> Result<Vec<MessageEnvelope>, rusqlite::Error> {
        let provider = crate::adapters::embedding_provider::resolve_embedding_provider()
            .map_err(rusqlite::Error::InvalidParameterName)?;
        self.search_hybrid_with_provider(mailbox, query, limit, &provider)
    }

    /// Executa busca híbrida com provedor customizado/injetado de embeddings.
    pub fn search_hybrid_with_provider(
        &self,
        mailbox: &str,
        query: &str,
        limit: usize,
        provider: &impl lauda_index::EmbeddingProvider,
    ) -> Result<Vec<MessageEnvelope>, rusqlite::Error> {
        let parsed = lauda_index::parse_query(query);

        // 0. Filtros estruturais viram conjunto de UIDs já na recuperação
        // (#192): antes eles eram aplicados só depois da fusão RRF, sobre o
        // top-50 fundido, e um remetente fora do top-50 retornava 0.
        let filter_uids = self.structured_filter_uids(mailbox, &parsed)?;

        // Texto livre = apenas cláusulas Term/Or da query parseada. Os
        // valores dos filtros (`from:...`, `subject:...`) NÃO entram nos
        // tokens do BM25 nem no texto embutido, para não poluir os rankings.
        let free_terms = free_text_terms(&parsed.clauses);
        let raw_tokens: Vec<String> = free_terms
            .iter()
            .flat_map(|t| lauda_index::tokenize(t))
            .collect();
        // Filtra stop words comuns para evitar ruído falso de preposições no índice invertido
        let meaningful_tokens: Vec<String> = raw_tokens
            .iter()
            .filter(|t| !lauda_index::is_stop_word(t))
            .cloned()
            .collect();
        let tokens = if meaningful_tokens.is_empty() {
            raw_tokens
        } else {
            meaningful_tokens
        };
        let semantic_text = free_terms.join(" ");

        // Consulta só com filtros (sem texto livre): retorna os documentos
        // do filtro por recência, sem passar pelos canais de ranking.
        if tokens.is_empty()
            && let Some(uids) = &filter_uids
        {
            let mut ordered: Vec<u32> = uids.iter().copied().collect();
            ordered.sort_unstable_by(|a, b| b.cmp(a));
            ordered.truncate(limit);
            let mut by_uid = self.load_envelopes_by_uids(mailbox, &ordered)?;
            return Ok(ordered
                .iter()
                .filter_map(|uid| by_uid.remove(uid))
                .collect());
        }

        // 1. Canal Léxico: Top 50 UIDs via índice invertido relacional (BM25),
        // já restrito ao conjunto dos filtros quando eles existem.
        let lexical_uids = if tokens.is_empty() {
            Vec::new()
        } else {
            self.lexical_candidates(mailbox, &tokens, filter_uids.as_ref())?
        };

        // 2. Canal Semântico: usa FlatVectorIndex em RAM se habilitado; caso contrário faz rerank sob demanda direto do SQLite.
        // Só roda com texto livre, e o embedding usa o texto livre (sem os
        // filtros). Resultados abaixo de MIN_SEMANTIC_SIMILARITY são ruído e
        // ficam fora dos dois caminhos (#192).
        let mut semantic_uids: Vec<u32> = Vec::new();
        if !semantic_text.is_empty() && !filter_uids.as_ref().is_some_and(|s| s.is_empty()) {
            let query_vec = provider
                .try_embed_query(&semantic_text)
                .map_err(rusqlite::Error::InvalidParameterName)?;

            let ram_semantic: Option<Vec<u32>> = {
                let indexes = self.vector_indexes.read().unwrap();
                indexes
                    .get(mailbox)
                    .filter(|idx| !idx.is_empty())
                    .map(|idx| {
                        // Com filtro, varre o conjunto filtrado inteiro:
                        // o top-50 global sufocaria remetentes específicos.
                        let k = filter_uids
                            .as_ref()
                            .map(|s| s.len())
                            .unwrap_or(50)
                            .max(50)
                            .min(idx.len());
                        idx.search_knn(&query_vec, k)
                            .into_iter()
                            .filter(|(_, score)| *score >= lauda_index::MIN_SEMANTIC_SIMILARITY)
                            .filter(|(uid, _)| {
                                filter_uids
                                    .as_ref()
                                    .map(|s| s.contains(uid))
                                    .unwrap_or(true)
                            })
                            .map(|(uid, _)| uid)
                            .collect()
                    })
            };
            semantic_uids = match ram_semantic {
                Some(uids) => uids,
                None => {
                    let candidates: Vec<u32> = match &filter_uids {
                        Some(set) => set.iter().copied().collect(),
                        None => lexical_uids.clone(),
                    };
                    self.rerank_vectors_from_sqlite(mailbox, &candidates, &query_vec, 50)
                        .into_iter()
                        .map(|(uid, _)| uid)
                        .collect()
                }
            };
        }

        // 3. Fusão RRF harmônica dos dois canais independentes
        let fused = lauda_index::reciprocal_rank_fusion(&lexical_uids, &semantic_uids, 60.0);

        if fused.is_empty() {
            if tokens.is_empty() && parsed.clauses.is_empty() {
                // Query em branco: retorna mensagens mais recentes
                let conn = self.read_conn.lock().unwrap();
                let mut stmt = conn.prepare(
                    "SELECT uid, subject, sender, date, is_read, is_flagged, has_attachments
                     FROM indexed_documents WHERE mailbox = ?1 ORDER BY uid DESC LIMIT ?2",
                )?;
                let rows = stmt.query_map(params![mailbox, limit as i64], |row| {
                    let uid: u32 = row.get(0)?;
                    let subject: String = row.get(1)?;
                    let sender: String = row.get(2)?;
                    let date: String = row.get(3)?;
                    let is_read: bool = row.get::<_, i64>(4)? != 0;
                    let is_flagged: bool = row.get::<_, i64>(5)? != 0;
                    let has_attachments: bool = row.get::<_, i64>(6)? != 0;
                    Ok(MessageEnvelope {
                        uid,
                        subject,
                        sender,
                        date,
                        cc: None,
                        has_attachments,
                        is_read,
                        is_flagged,
                        crypto_meta: None,
                        ..Default::default()
                    })
                })?;
                return Ok(rows.flatten().collect());
            }
            return Ok(Vec::new());
        }

        // Seleciona os UIDs finalistas para carregar metadados pontuais
        let candidate_uids: Vec<u32> = fused
            .iter()
            .map(|(uid, _)| *uid)
            .take(std::cmp::max(limit, 50))
            .collect();

        // 4. Carrega metadados pontuais apenas dos finalistas sem scan de tabela
        let mut envelopes_by_uid = self.load_envelopes_by_uids(mailbox, &candidate_uids)?;

        // 5. Aplica filtros estruturais de Query e preserva a ordem exata do RRF
        let mut final_results = Vec::new();
        for (uid, _) in fused {
            if let Some(env) = envelopes_by_uid.remove(&uid) {
                let mut matches_filters = true;
                for clause in &parsed.clauses {
                    match clause {
                        lauda_index::QueryClause::From(author) => {
                            let author_norm = lauda_index::normalize(author);
                            let sender_norm = lauda_index::normalize(&env.sender);
                            if !sender_norm.contains(&author_norm) {
                                matches_filters = false;
                                break;
                            }
                        }
                        lauda_index::QueryClause::To(recipient) => {
                            let recipient_norm = lauda_index::normalize(recipient);
                            let to_norm =
                                lauda_index::normalize(env.to.as_deref().unwrap_or_default());
                            if !to_norm.contains(&recipient_norm) {
                                matches_filters = false;
                                break;
                            }
                        }
                        lauda_index::QueryClause::Cc(recipient) => {
                            let recipient_norm = lauda_index::normalize(recipient);
                            let cc_norm =
                                lauda_index::normalize(env.cc.as_deref().unwrap_or_default());
                            if !cc_norm.contains(&recipient_norm) {
                                matches_filters = false;
                                break;
                            }
                        }
                        lauda_index::QueryClause::Since(date) => {
                            let in_range = match (doc_date_ts(&env.date), filter_day_start_ts(date))
                            {
                                (Some(ts), Some(start)) => ts >= start,
                                _ => false,
                            };
                            if !in_range {
                                matches_filters = false;
                                break;
                            }
                        }
                        lauda_index::QueryClause::Before(date) => {
                            let in_range = match (doc_date_ts(&env.date), filter_day_start_ts(date))
                            {
                                (Some(ts), Some(start)) => ts < start,
                                _ => false,
                            };
                            if !in_range {
                                matches_filters = false;
                                break;
                            }
                        }
                        lauda_index::QueryClause::HasAttachment if !env.has_attachments => {
                            matches_filters = false;
                            break;
                        }
                        lauda_index::QueryClause::IsRead(read) if env.is_read != *read => {
                            matches_filters = false;
                            break;
                        }
                        lauda_index::QueryClause::IsFlagged(flagged)
                            if env.is_flagged != *flagged =>
                        {
                            matches_filters = false;
                            break;
                        }
                        _ => {}
                    }
                }
                if matches_filters {
                    final_results.push(env);
                    if final_results.len() >= limit {
                        break;
                    }
                }
            }
        }

        Ok(final_results)
    }

    /// Retorna a fatia de mensagens indexadas dos últimos N dias para sincronização offline dos clientes,
    /// limitada a `LAUDA_INDEX_SLICE_LIMIT` (padrão 2000) para proteger RAM e latência.
    pub fn get_recent_slice(
        &self,
        mailbox: &str,
        limit_days: u32,
    ) -> Result<Vec<IndexedDoc>, rusqlite::Error> {
        let max_rows = std::env::var("LAUDA_INDEX_SLICE_LIMIT")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .filter(|&v| v > 0)
            .unwrap_or(2000);
        self.get_recent_slice_with_limit(mailbox, limit_days, max_rows)
    }

    /// Versão parametrizada com limite máximo explícito de documentos retornados.
    pub fn get_recent_slice_with_limit(
        &self,
        mailbox: &str,
        limit_days: u32,
        max_rows: usize,
    ) -> Result<Vec<IndexedDoc>, rusqlite::Error> {
        let cutoff_date = if limit_days > 0 {
            Utc::now() - chrono::Duration::days(limit_days as i64)
        } else {
            DateTime::<Utc>::MIN_UTC
        };

        let conn = self.read_conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT uid, subject, sender, date, is_read, is_flagged, has_attachments,
                    doc_len, terms_json, recipients_to, recipients_cc
             FROM indexed_documents WHERE mailbox = ?1 ORDER BY uid DESC LIMIT ?2",
        )?;

        let mut list = Vec::new();
        let rows = stmt.query_map(params![mailbox, max_rows as i64], |row| {
            let uid: u32 = row.get(0)?;
            let subject: String = row.get(1)?;
            let sender: String = row.get(2)?;
            let date: String = row.get(3)?;
            let is_read: bool = row.get::<_, i64>(4)? != 0;
            let is_flagged: bool = row.get::<_, i64>(5)? != 0;
            let has_attachments: bool = row.get::<_, i64>(6)? != 0;
            let doc_len: usize = row.get::<_, i64>(7)? as usize;
            let terms_json: String = row.get(8)?;
            let recipients_to: String = row.get(9)?;
            let recipients_cc: String = row.get(10)?;
            Ok((
                uid,
                subject,
                sender,
                date,
                is_read,
                is_flagged,
                has_attachments,
                doc_len,
                terms_json,
                recipients_to,
                recipients_cc,
            ))
        })?;

        for r in rows {
            let (
                uid,
                subject,
                sender,
                date,
                is_read,
                is_flagged,
                has_attachments,
                doc_len,
                terms_json,
                recipients_to,
                recipients_cc,
            ) = r?;

            if let Ok(parsed_date) = DateTime::parse_from_rfc3339(&date)
                && parsed_date.with_timezone(&Utc) < cutoff_date
            {
                continue;
            } else if let Ok(parsed_date) = DateTime::parse_from_rfc2822(&date)
                && parsed_date.with_timezone(&Utc) < cutoff_date
            {
                continue;
            }

            let term_frequencies: HashMap<String, u32> =
                serde_json::from_str(&terms_json).unwrap_or_default();
            let segment_embeddings = Vec::new();

            let subject_terms = lauda_index::tokenize(&lauda_index::normalize(&subject))
                .into_iter()
                .collect();
            let sender_terms = lauda_index::tokenize(&lauda_index::normalize(&sender))
                .into_iter()
                .collect();

            let doc = IndexedDoc {
                uid,
                mailbox: mailbox.to_string(),
                sender,
                subject,
                date,
                is_read,
                is_flagged,
                has_attachments,
                recipients_to,
                recipients_cc,
                subject_terms,
                sender_terms,
                term_frequencies,
                doc_len,
                segment_embeddings,
            };

            list.push(doc);
        }

        Ok(list)
    }

    /// Persiste metadados de encadeamento (`message_id`, `in_reply_to`, `references`, `thread_id`).
    pub fn save_thread_metadata(
        &self,
        mailbox: &str,
        uid: u32,
        message_id: Option<&str>,
        in_reply_to: Option<&str>,
        references: &[String],
        thread_id: &str,
    ) -> Result<(), rusqlite::Error> {
        let refs_json = serde_json::to_string(references).unwrap_or_else(|_| "[]".to_string());
        let conn = self.write_conn.lock().unwrap();
        conn.execute(
            "UPDATE indexed_documents
             SET message_id = ?1, in_reply_to = ?2, references_json = ?3, thread_id = ?4
             WHERE mailbox = ?5 AND uid = ?6",
            params![message_id, in_reply_to, refs_json, thread_id, mailbox, uid],
        )?;
        Ok(())
    }

    /// Calcula `thread_id` em lote para documentos existentes ainda sem `thread_id` (backfill).
    pub fn backfill_threads(&self) -> Result<usize, rusqlite::Error> {
        use crate::domain::threading::{
            compute_thread_id_from_root, normalize_message_id, normalize_subject,
        };

        let has_pending: bool = {
            let conn = self.read_conn.lock().unwrap();
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM indexed_documents WHERE thread_id IS NULL OR thread_id = '' LIMIT 1)",
                [],
                |r| r.get::<_, i64>(0),
            )
            .map(|v| v != 0)
            .unwrap_or(false)
        };
        if !has_pending {
            return Ok(0);
        }

        struct RowMeta {
            mailbox: String,
            uid: u32,
            subject: String,
            sender: String,
            date: String,
            message_id: Option<String>,
            in_reply_to: Option<String>,
            references: Vec<String>,
            thread_id: Option<String>,
        }

        let rows: Vec<RowMeta> = {
            let conn = self.read_conn.lock().unwrap();
            let mut stmt = conn.prepare(
                "SELECT mailbox, uid, subject, sender, date, message_id, in_reply_to, references_json, thread_id
                 FROM indexed_documents
                 ORDER BY date ASC, uid ASC",
            )?;
            let mapped = stmt.query_map([], |r| {
                let refs_raw: Option<String> = r.get(7)?;
                let references: Vec<String> = refs_raw
                    .as_deref()
                    .and_then(|s| serde_json::from_str(s).ok())
                    .unwrap_or_default();
                Ok(RowMeta {
                    mailbox: r.get(0)?,
                    uid: r.get(1)?,
                    subject: r.get(2)?,
                    sender: r.get(3)?,
                    date: r.get(4)?,
                    message_id: r.get(5)?,
                    in_reply_to: r.get(6)?,
                    references,
                    thread_id: r.get(8)?,
                })
            })?;
            mapped.flatten().collect()
        };

        if rows.is_empty() {
            return Ok(0);
        }

        // Mapa norm(message_id) -> norm(parent) para resolver cadeias multi-hop até a raiz
        let mut parent_map: HashMap<String, String> = HashMap::new();
        for row in &rows {
            if let Some(ref mid) = row.message_id {
                let norm_mid = normalize_message_id(mid);
                if let Some(first_ref) = row.references.first() {
                    let norm_root = normalize_message_id(first_ref);
                    if !norm_root.is_empty() && norm_root != norm_mid {
                        parent_map.insert(norm_mid, norm_root);
                    }
                } else if let Some(ref parent) = row.in_reply_to {
                    let norm_parent = normalize_message_id(parent);
                    if !norm_parent.is_empty() && norm_parent != norm_mid {
                        parent_map.insert(norm_mid, norm_parent);
                    }
                }
            }
        }

        let resolve_root = |start: &str| -> String {
            let mut curr = normalize_message_id(start);
            let mut seen = HashSet::new();
            while let Some(next) = parent_map.get(&curr) {
                if !seen.insert(curr.clone()) {
                    break;
                }
                curr = next.clone();
            }
            curr
        };

        // Fallback de 30 dias para mensagens sem cabeçalhos de encadeamento
        let mut fallback_buckets: HashMap<(String, String), Vec<(i64, String)>> = HashMap::new();
        let mut updates: Vec<(String, u32, String)> = Vec::new();

        for row in &rows {
            let computed = if let Some(first_ref) = row.references.first() {
                compute_thread_id_from_root(&resolve_root(first_ref))
            } else if let Some(ref parent) = row.in_reply_to {
                compute_thread_id_from_root(&resolve_root(parent))
            } else if let Some(ref mid) = row.message_id {
                compute_thread_id_from_root(&resolve_root(mid))
            } else {
                let ts = DateTime::parse_from_rfc3339(&row.date)
                    .map(|d| d.timestamp())
                    .unwrap_or(0);
                let key = (
                    normalize_subject(&row.subject),
                    row.sender.trim().to_ascii_lowercase(),
                );
                let bucket = fallback_buckets.entry(key.clone()).or_default();
                if let Some((_, existing_tid)) = bucket
                    .iter()
                    .rev()
                    .find(|(prev_ts, _)| (ts - *prev_ts).abs() <= 30 * 86_400)
                {
                    existing_tid.clone()
                } else {
                    let seed = format!("fallback:{}|{}|{}", key.0, key.1, ts);
                    let tid = compute_thread_id_from_root(&seed);
                    bucket.push((ts, tid.clone()));
                    tid
                }
            };

            if row.thread_id.as_deref() != Some(computed.as_str()) {
                updates.push((row.mailbox.clone(), row.uid, computed));
            }
        }

        if updates.is_empty() {
            return Ok(0);
        }

        let count = updates.len();
        let mut conn = self.write_conn.lock().unwrap();
        let tx = conn.transaction()?;
        {
            let mut stmt = tx.prepare(
                "UPDATE indexed_documents SET thread_id = ?1 WHERE mailbox = ?2 AND uid = ?3",
            )?;
            for (mailbox, uid, tid) in updates {
                stmt.execute(params![tid, mailbox, uid])?;
            }
        }
        tx.commit()?;
        Ok(count)
    }

    /// Lista e pagina threads agrupadas diretamente no SQLite a partir da janela recente de UIDs
    /// (`idx_indexed_docs_box_uid`), evitando full table scan em caixas com dezenas de milhares de e-mails.
    pub fn list_threads(
        &self,
        mailbox: &str,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<lauda_types::ThreadSummary>, rusqlite::Error> {
        self.list_threads_inner(Some(mailbox), limit, offset)
    }

    /// Listagem de threads agregando **todas** as caixas indexadas
    /// (caixa virtual "All", ticket #198): a mesma thread_id com mensagens
    /// em caixas diferentes vira uma thread só, com count somado. O
    /// fallback de thread sem `thread_id` inclui a caixa na chave
    /// (`uid-<caixa>-<uid>`), porque uid sozinha colide entre caixas.
    pub fn list_threads_all(
        &self,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<lauda_types::ThreadSummary>, rusqlite::Error> {
        self.list_threads_inner(None, limit, offset)
    }

    fn list_threads_inner(
        &self,
        mailbox: Option<&str>,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<lauda_types::ThreadSummary>, rusqlite::Error> {
        let window = offset.saturating_add(limit).saturating_mul(15).max(500);
        let conn = self.read_conn.lock().unwrap();
        let (sql, params): (&str, Vec<rusqlite::types::Value>) = match mailbox {
            Some(m) => (
                "SELECT uid, subject, sender, date, is_read,
                        COALESCE(NULLIF(thread_id, ''), 'uid-' || CAST(uid AS TEXT)) AS tid
                 FROM indexed_documents
                 WHERE mailbox = ?1
                 ORDER BY uid DESC
                 LIMIT ?2",
                vec![m.to_string().into(), (window as i64).into()],
            ),
            None => (
                "SELECT uid, subject, sender, date, is_read,
                        COALESCE(NULLIF(thread_id, ''), 'uid-' || mailbox || '-' || CAST(uid AS TEXT)) AS tid
                 FROM indexed_documents
                 ORDER BY date DESC, uid DESC
                 LIMIT ?1",
                vec![(window as i64).into()],
            ),
        };
        let mut stmt = conn.prepare(sql)?;

        let rows = stmt.query_map(rusqlite::params_from_iter(params.iter()), |r| {
            Ok((
                r.get::<_, u32>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, i64>(4)? != 0,
                r.get::<_, String>(5)?,
            ))
        })?;

        let mut by_tid: HashMap<String, lauda_types::ThreadSummary> = HashMap::new();
        for row in rows.flatten() {
            let (uid, subject, sender, date, is_read, tid) = row;
            let entry = by_tid
                .entry(tid.clone())
                .or_insert_with(|| lauda_types::ThreadSummary {
                    thread_id: tid,
                    subject: subject.clone(),
                    participants: Vec::new(),
                    count: 0,
                    unread_count: 0,
                    last_date: date.clone(),
                    last_uid: uid,
                });
            entry.count += 1;
            if !is_read {
                entry.unread_count += 1;
            }
            if !entry.participants.contains(&sender) {
                entry.participants.push(sender);
            }
            if date > entry.last_date || (date == entry.last_date && uid > entry.last_uid) {
                entry.last_date = date;
                entry.last_uid = uid;
            }
        }

        let mut threads: Vec<lauda_types::ThreadSummary> = by_tid.into_values().collect();
        threads.sort_by(|a, b| {
            b.last_date
                .cmp(&a.last_date)
                .then_with(|| b.last_uid.cmp(&a.last_uid))
        });
        Ok(threads.into_iter().skip(offset).take(limit).collect())
    }

    /// Retorna `(mailbox, uid)` de todas as mensagens pertencentes a uma `thread_id`, em ordem cronológica.
    pub fn get_thread_locations(
        &self,
        thread_id: &str,
    ) -> Result<Vec<(String, u32)>, rusqlite::Error> {
        let conn = self.read_conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT mailbox, uid
             FROM indexed_documents
             WHERE thread_id = ?1 AND mailbox != 'Drafts'
             ORDER BY date ASC, uid ASC",
        )?;
        let rows = stmt.query_map(params![thread_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect()
    }

    /// Busca `(message_id, references, thread_id)` pelo `Message-ID` normalizado ou bruto.
    pub fn find_threading_by_message_id(
        &self,
        raw_message_id: &str,
    ) -> Result<Option<(String, Vec<String>, String)>, rusqlite::Error> {
        use crate::domain::threading::{format_angle_message_id, normalize_message_id};

        let angle = format_angle_message_id(raw_message_id);
        let plain = normalize_message_id(raw_message_id);

        let conn = self.read_conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT message_id, references_json, thread_id
             FROM indexed_documents
             WHERE message_id = ?1 OR message_id = ?2
             LIMIT 1",
        )?;
        let mut rows = stmt.query(params![angle, plain])?;
        if let Some(row) = rows.next()? {
            let mid: Option<String> = row.get(0)?;
            let refs_raw: Option<String> = row.get(1)?;
            let tid: Option<String> = row.get(2)?;
            let refs: Vec<String> = refs_raw
                .as_deref()
                .and_then(|s| serde_json::from_str(s).ok())
                .unwrap_or_default();
            if let (Some(m), Some(t)) = (mid, tid) {
                return Ok(Some((m, refs, t)));
            }
        }
        Ok(None)
    }

    pub fn update_read_flag(
        &self,
        mailbox: &str,
        uid: u32,
        is_read: bool,
    ) -> Result<usize, rusqlite::Error> {
        let conn = self.write_conn.lock().unwrap();
        conn.execute(
            "UPDATE indexed_documents SET is_read = ?1 WHERE mailbox = ?2 AND uid = ?3",
            params![if is_read { 1 } else { 0 }, mailbox, uid],
        )
    }

    #[cfg(test)]
    pub fn test_has_read_flag(&self, mailbox: &str, uid: u32) -> Option<bool> {
        let conn = self.read_conn.lock().unwrap();
        conn.query_row(
            "SELECT is_read FROM indexed_documents WHERE mailbox = ?1 AND uid = ?2",
            params![mailbox, uid],
            |r| Ok(r.get::<_, i64>(0)? != 0),
        )
        .ok()
    }
}

#[cfg(test)]
mod read_flag_tests {
    use super::*;

    #[test]
    fn update_read_flag_updates_indexed_document() {
        let tmp = tempfile::NamedTempFile::new().unwrap();
        let store = SqliteIndexStore::open(tmp.path()).unwrap();
        let doc = IndexedDoc {
            uid: 501,
            mailbox: "INBOX".to_string(),
            subject: "Teste".to_string(),
            sender: "a@b.com".to_string(),
            date: "2026-12-11T10:00:00Z".to_string(),
            is_read: false,
            is_flagged: false,
            has_attachments: false,
            doc_len: 1,
            term_frequencies: Default::default(),
            subject_terms: Default::default(),
            sender_terms: Default::default(),
            recipients_to: String::new(),
            recipients_cc: String::new(),
            segment_embeddings: Default::default(),
        };
        store.save_document("INBOX", &doc, 1000).unwrap();
        assert_eq!(store.test_has_read_flag("INBOX", 501), Some(false));

        let updated = store.update_read_flag("INBOX", 501, true).unwrap();
        assert_eq!(updated, 1);
        assert_eq!(store.test_has_read_flag("INBOX", 501), Some(true));
    }
}
