use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use lauda_types::{CreatedServiceTokenResponse, ServiceTokenInfo, ServiceTokenScope};
use rand::RngCore;
use rusqlite::{Connection, OptionalExtension, params};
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

    /// Valida um token de serviço pelo hash SHA-256, checando revogação e expiração.
    pub fn verify_token(&self, raw_token: &str) -> Option<VerifiedServiceToken> {
        if !raw_token.starts_with(SERVICE_TOKEN_PREFIX) {
            return None;
        }

        let token_hash = Self::hash_token(raw_token);
        let now = Self::now_secs();
        let conn = self.conn.lock().unwrap();

        let row: Option<(String, String, String, i64, i64)> = conn
            .query_row(
                "SELECT id, username, scope, expires_at, revoked
                 FROM service_tokens
                 WHERE token_hash = ?1",
                params![token_hash],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()
            .ok()?;

        let (id, username, scope_str, expires_at, revoked) = row?;
        if revoked != 0 || (now as i64) >= expires_at {
            return None;
        }

        let scope: ServiceTokenScope = scope_str.parse().ok()?;
        let _ = conn.execute(
            "UPDATE service_tokens SET last_used_at = ?1 WHERE id = ?2",
            params![now as i64, id],
        );

        Some(VerifiedServiceToken {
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
