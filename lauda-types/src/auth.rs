use serde::{Deserialize, Serialize};

/// Requisição de login delegada ao Dovecot via IMAP pelo lauda-server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginRequest {
    pub username: String,
    pub password: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_type: Option<String>,
}

impl LoginRequest {
    pub fn new(username: impl Into<String>, password: impl Into<String>) -> Self {
        Self {
            username: username.into(),
            password: password.into(),
            client_type: None,
        }
    }

    pub fn with_client_type(mut self, client_type: impl Into<String>) -> Self {
        self.client_type = Some(client_type.into());
        self
    }
}

/// Resposta de sucesso contendo token JWT emitido pelo lauda-server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenResponse {
    pub token: String,
    pub expires_at: u64,
    pub username: String,
}

/// Escopos cumulativos permitidos para tokens de serviço.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ServiceTokenScope {
    Read,
    Organize,
    Send,
    /// Abrange todos os escopos, incluindo Sieve e sincronizacao de contatos.
    /// Gestao de tokens continua restrita ao JWT da conta principal.
    Admin,
}

impl ServiceTokenScope {
    /// Verifica se este escopo satisfaz o escopo mínimo exigido pela rota.
    pub fn allows(self, required: ServiceTokenScope) -> bool {
        self >= required
    }

    pub fn as_str(self) -> &'static str {
        match self {
            ServiceTokenScope::Read => "read",
            ServiceTokenScope::Organize => "organize",
            ServiceTokenScope::Send => "send",
            ServiceTokenScope::Admin => "admin",
        }
    }
}

impl std::fmt::Display for ServiceTokenScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::str::FromStr for ServiceTokenScope {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "read" => Ok(ServiceTokenScope::Read),
            "organize" => Ok(ServiceTokenScope::Organize),
            "send" => Ok(ServiceTokenScope::Send),
            "admin" => Ok(ServiceTokenScope::Admin),
            other => Err(format!("Escopo inválido: '{}'", other)),
        }
    }
}

/// Requisição para criação de token de serviço pela conta principal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateServiceTokenRequest {
    pub name: String,
    pub scope: ServiceTokenScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_in_days: Option<u64>,
}

/// Resposta única na criação do token de serviço (único momento em que `token` é exibido).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreatedServiceTokenResponse {
    pub id: String,
    pub name: String,
    pub scope: ServiceTokenScope,
    pub token: String,
    pub created_at: u64,
    pub expires_at: u64,
}

/// Metadados públicos de um token de serviço para listagem e auditoria (sem o segredo).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceTokenInfo {
    pub id: String,
    pub name: String,
    pub scope: ServiceTokenScope,
    pub created_at: u64,
    pub expires_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used_at: Option<u64>,
}
