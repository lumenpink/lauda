use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use lauda_types::{CreatedServiceTokenResponse, ServiceTokenInfo, ServiceTokenScope};
use rand::RngCore;
use rusqlite::{Connection, params};
use sha2::{Digest, Sha256};

/// Prefixo identificador de tokens de serviço do Lauda.
pub const SERVICE_TOKEN_PREFIX: &str = "lauda_svc_";
const DEFAULT_EXPIRY_DAYS: u64 = 365;

/// Identidade autenticada a partir de um token de serviço válido.
#[derive(Debug, Clone)]
pub struct VerifiedServiceToken {
    pub id: String,
    pub username: String,
    pub scope: ServiceTokenScope,
}

/// Desfecho detalhado da verificação de um token de serviço.
///
/// `verify_token` colapsa todos os desfechos negativos em `None` — o cliente
/// recebe sempre o mesmo 401, sem saber se o token não existe, foi revogado,
/// expirou ou se a consulta à base falhou (ticket #190: o 401 era silencioso
/// e indistinguível de "base errada/vazia"). Este enum existe para o servidor
/// distinguir os casos internamente e registrar em log os erros de base, sem
/// mudar a resposta externa.
#[derive(Debug)]
pub enum TokenVerifyOutcome {
    /// Token válido; carrega a identidade autenticada.
    Valid(VerifiedServiceToken),
    /// Nenhum token com esse hash na base (ou prefixo inválido).
    NotFound,
    /// Token encontrado, mas revogado.
    Revoked,
    /// Token encontrado, mas expirado.
    Expired,
    /// Erro ao consultar a base (só a mensagem do erro, sem dados do token).
    DatabaseError(String),
}

/// Registro de auditoria de uso de token de serviço (sem dados sensíveis do e-mail).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceTokenAuditEntry {
    pub token_id: String,
    pub route: String,
    pub method: String,
    pub timestamp: u64,
    pub status_code: u16,
}

/// Armazenamento persistente em SQLite para tokens de serviço e auditoria de acesso.
#[derive(Clone)]
pub struct SqliteServiceTokenStore {
    conn: Arc<Mutex<Connection>>,
}

impl SqliteServiceTokenStore {
    /// Abre ou cria o banco SQLite de tokens de serviço no caminho informado.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, rusqlite::Error> {
        let conn = Connection::open(path)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA busy_timeout = 5000;",
        )?;
        Self::init_schema(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    /// Cria um armazenamento em memória (útil para testes e fallback sem disco).
    pub fn in_memory() -> Result<Self, rusqlite::Error> {
        let conn = Connection::open_in_memory()?;
        Self::init_schema(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    fn init_schema(conn: &Connection) -> Result<(), rusqlite::Error> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS service_tokens (
                 id TEXT PRIMARY KEY,
                 username TEXT NOT NULL,
                 name TEXT NOT NULL,
                 scope TEXT NOT NULL,
                 token_hash TEXT NOT NULL UNIQUE,
                 created_at INTEGER NOT NULL,
                 expires_at INTEGER NOT NULL,
                 last_used_at INTEGER,
                 revoked INTEGER NOT NULL DEFAULT 0
             );

             CREATE INDEX IF NOT EXISTS idx_service_tokens_hash
                 ON service_tokens(token_hash);

             CREATE TABLE IF NOT EXISTS service_token_audit (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 token_id TEXT NOT NULL,
                 route TEXT NOT NULL,
                 method TEXT NOT NULL,
                 timestamp INTEGER NOT NULL,
                 status_code INTEGER NOT NULL
             );

             CREATE INDEX IF NOT EXISTS idx_service_token_audit_token
                 ON service_token_audit(token_id, timestamp DESC);",
        )
    }

    fn now_secs() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }

    /// Calcula o hash SHA-256 hexadecimal do token bruto para armazenamento seguro.
    pub fn hash_token(raw_token: &str) -> String {
        let mut hasher = Sha256::new();
        hasher.update(raw_token.as_bytes());
        let digest = hasher.finalize();
        digest.iter().map(|b| format!("{:02x}", b)).collect()
    }

    /// Emite um novo token de serviço, retornando o segredo uma única vez.
    pub fn create_token(
        &self,
        username: &str,
        name: &str,
        scope: ServiceTokenScope,
        expires_in_days: Option<u64>,
    ) -> Result<CreatedServiceTokenResponse, String> {
        let trimmed_name = name.trim();
        if trimmed_name.is_empty() {
            return Err("Nome do token de serviço é obrigatório".to_string());
        }

        let days = expires_in_days.unwrap_or(DEFAULT_EXPIRY_DAYS);
        if days == 0 {
            return Err("Expiração do token de serviço deve ser maior que zero".to_string());
        }

        let mut entropy = [0u8; 32];
        rand::rng().fill_bytes(&mut entropy);
        let raw_token = format!(
            "{}{}",
            SERVICE_TOKEN_PREFIX,
            URL_SAFE_NO_PAD.encode(entropy)
        );
        let token_hash = Self::hash_token(&raw_token);

        let id = uuid::Uuid::new_v4().to_string();
        let created_at = Self::now_secs();
        let expires_at = created_at.saturating_add(days.saturating_mul(86_400));

        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO service_tokens (id, username, name, scope, token_hash, created_at, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                id,
                username,
                trimmed_name,
                scope.as_str(),
                token_hash,
                created_at as i64,
                expires_at as i64
            ],
        )
        .map_err(|e| format!("Erro ao persistir token de serviço: {}", e))?;

        Ok(CreatedServiceTokenResponse {
            id,
            name: trimmed_name.to_string(),
            scope,
            token: raw_token,
            created_at,
            expires_at,
        })
    }

    /// Conta quantos tokens de serviço estão ativos (não revogados) na base.
    ///
    /// Usado no log de subida do servidor (ticket #190) para registrar o que a
    /// base aberta enxerga, sem expor nenhum dado de token.
    pub fn count_active_tokens(&self) -> Result<u64, rusqlite::Error> {
        let conn = self.conn.lock().unwrap();
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM service_tokens WHERE revoked = 0",
            [],
            |r| r.get(0),
        )?;
        Ok(count.max(0) as u64)
    }

    /// Valida um token de serviço pelo hash SHA-256, checando revogação e expiração.
    pub fn verify_token(&self, raw_token: &str) -> Option<VerifiedServiceToken> {
        match self.verify_token_detailed(raw_token) {
            TokenVerifyOutcome::Valid(verified) => Some(verified),
            TokenVerifyOutcome::DatabaseError(message) => {
                // Ticket #190: erro de base não pode ser silencioso — sem este
                // log, ele é indistinguível de "token inexistente" (401).
                // A resposta ao cliente segue sendo o mesmo 401 genérico.
                tracing::error!(
                    "lauda-server: erro ao verificar token de serviço contra a base: {}",
                    message
                );
                None
            }
            TokenVerifyOutcome::NotFound
            | TokenVerifyOutcome::Revoked
            | TokenVerifyOutcome::Expired => None,
        }
    }

    /// Como `verify_token`, mas distinguindo o desfecho (ver `TokenVerifyOutcome`).
    pub fn verify_token_detailed(&self, raw_token: &str) -> TokenVerifyOutcome {
        if !raw_token.starts_with(SERVICE_TOKEN_PREFIX) {
            return TokenVerifyOutcome::NotFound;
        }

        let token_hash = Self::hash_token(raw_token);
        let now = Self::now_secs();
        let conn = self.conn.lock().unwrap();

        let row = match conn.query_row(
            "SELECT id, username, scope, expires_at, revoked
             FROM service_tokens
             WHERE token_hash = ?1",
            params![token_hash],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            },
        ) {
            Ok(row) => row,
            Err(rusqlite::Error::QueryReturnedNoRows) => return TokenVerifyOutcome::NotFound,
            Err(e) => return TokenVerifyOutcome::DatabaseError(e.to_string()),
        };

        let (id, username, scope_str, expires_at, revoked) = row;
        if revoked != 0 {
            return TokenVerifyOutcome::Revoked;
        }
        if (now as i64) >= expires_at {
            return TokenVerifyOutcome::Expired;
        }

        let scope: ServiceTokenScope = match scope_str.parse() {
            Ok(scope) => scope,
            Err(_) => {
                return TokenVerifyOutcome::DatabaseError(
                    "escopo de token inválido armazenado na base".to_string(),
                );
            }
        };
        let _ = conn.execute(
            "UPDATE service_tokens SET last_used_at = ?1 WHERE id = ?2",
            params![now as i64, id],
        );

        TokenVerifyOutcome::Valid(VerifiedServiceToken {
            id,
            username,
            scope,
        })
    }

    /// Lista metadados dos tokens ativos do usuário (sem expor o segredo).
    pub fn list_tokens(&self, username: &str) -> Result<Vec<ServiceTokenInfo>, rusqlite::Error> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, name, scope, created_at, expires_at, last_used_at
             FROM service_tokens
             WHERE username = ?1 AND revoked = 0
             ORDER BY created_at DESC",
        )?;

        let rows = stmt.query_map(params![username], |r| {
            let scope_str: String = r.get(2)?;
            let scope = scope_str.parse().unwrap_or(ServiceTokenScope::Read);
            let created_at: i64 = r.get(3)?;
            let expires_at: i64 = r.get(4)?;
            let last_used_at: Option<i64> = r.get(5)?;
            Ok(ServiceTokenInfo {
                id: r.get(0)?,
                name: r.get(1)?,
                scope,
                created_at: created_at.max(0) as u64,
                expires_at: expires_at.max(0) as u64,
                last_used_at: last_used_at.map(|v| v.max(0) as u64),
            })
        })?;

        rows.collect()
    }

    /// Revoga imediatamente um token de serviço do usuário. Retorna `true` se existia ativo.
    pub fn revoke_token(&self, username: &str, token_id: &str) -> Result<bool, rusqlite::Error> {
        let conn = self.conn.lock().unwrap();
        let affected = conn.execute(
            "UPDATE service_tokens SET revoked = 1
             WHERE id = ?1 AND username = ?2 AND revoked = 0",
            params![token_id, username],
        )?;
        Ok(affected > 0)
    }

    /// Registra evento de auditoria de uso de token (apenas metadados de rota/método/status).
    pub fn record_audit(&self, token_id: &str, route: &str, method: &str, status_code: u16) {
        let now = Self::now_secs();
        let conn = self.conn.lock().unwrap();
        let _ = conn.execute(
            "INSERT INTO service_token_audit (token_id, route, method, timestamp, status_code)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![token_id, route, method, now as i64, status_code as i64],
        );
    }

    /// Lista entradas recentes de auditoria (mais novas primeiro).
    pub fn list_audit_entries(
        &self,
        limit: usize,
    ) -> Result<Vec<ServiceTokenAuditEntry>, rusqlite::Error> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT token_id, route, method, timestamp, status_code
             FROM service_token_audit
             ORDER BY id DESC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |r| {
            let ts: i64 = r.get(3)?;
            let code: i64 = r.get(4)?;
            Ok(ServiceTokenAuditEntry {
                token_id: r.get(0)?,
                route: r.get(1)?,
                method: r.get(2)?,
                timestamp: ts.max(0) as u64,
                status_code: code.clamp(0, u16::MAX as i64) as u16,
            })
        })?;
        rows.collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn count_active_tokens_reflects_creates_and_revokes() {
        let store = SqliteServiceTokenStore::in_memory().unwrap();
        assert_eq!(store.count_active_tokens().unwrap(), 0);

        let a = store
            .create_token("lumen", "a", ServiceTokenScope::Read, None)
            .unwrap();
        store
            .create_token("lumen", "b", ServiceTokenScope::Admin, None)
            .unwrap();
        assert_eq!(store.count_active_tokens().unwrap(), 2);

        assert!(store.revoke_token("lumen", &a.id).unwrap());
        assert_eq!(store.count_active_tokens().unwrap(), 1);
    }

    #[test]
    fn verify_token_detailed_distinguishes_outcomes() {
        let store = SqliteServiceTokenStore::in_memory().unwrap();
        let created = store
            .create_token("lumen", "ok", ServiceTokenScope::Read, None)
            .unwrap();

        // Válido.
        match store.verify_token_detailed(&created.token) {
            TokenVerifyOutcome::Valid(verified) => {
                assert_eq!(verified.id, created.id);
                assert_eq!(verified.username, "lumen");
            }
            other => panic!("esperado Valid, veio {:?}", other),
        }

        // Inexistente (prefixo certo, hash sem correspondência) e sem prefixo.
        assert!(matches!(
            store.verify_token_detailed("lauda_svc_inexistente"),
            TokenVerifyOutcome::NotFound
        ));
        assert!(matches!(
            store.verify_token_detailed("outro-formato"),
            TokenVerifyOutcome::NotFound
        ));

        // Revogado.
        assert!(store.revoke_token("lumen", &created.id).unwrap());
        assert!(matches!(
            store.verify_token_detailed(&created.token),
            TokenVerifyOutcome::Revoked
        ));
        assert!(store.verify_token(&created.token).is_none());
    }

    #[test]
    fn verify_token_detailed_reports_expired() {
        let store = SqliteServiceTokenStore::in_memory().unwrap();
        let raw = "lauda_svc_token-expirado-de-teste";
        let token_hash = SqliteServiceTokenStore::hash_token(raw);
        {
            let conn = store.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO service_tokens (id, username, name, scope, token_hash, created_at, expires_at)
                 VALUES ('id-expirado', 'lumen', 'expirado', 'read', ?1, 0, 1)",
                params![token_hash],
            )
            .unwrap();
        }
        assert!(matches!(
            store.verify_token_detailed(raw),
            TokenVerifyOutcome::Expired
        ));
        assert!(store.verify_token(raw).is_none());
    }

    #[test]
    fn verify_token_database_error_returns_none_without_panic() {
        let store = SqliteServiceTokenStore::in_memory().unwrap();
        let created = store
            .create_token("lumen", "ok", ServiceTokenScope::Read, None)
            .unwrap();

        // Simula a base quebrada na hora da consulta: a tabela some.
        {
            let conn = store.conn.lock().unwrap();
            conn.execute_batch("DROP TABLE service_tokens;").unwrap();
        }

        match store.verify_token_detailed(&created.token) {
            TokenVerifyOutcome::DatabaseError(message) => {
                assert!(!message.is_empty());
            }
            other => panic!("esperado DatabaseError, veio {:?}", other),
        }
        // O comportamento externo continua o mesmo 401 (None), sem panic.
        assert!(store.verify_token(&created.token).is_none());
        // A contagem também expõe o erro em vez de escondê-lo.
        assert!(store.count_active_tokens().is_err());
    }
}
