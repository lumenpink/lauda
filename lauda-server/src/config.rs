//! Resolução de configuração sensível do servidor.
//!
//! O segredo JWT **não** tem valor padrão utilizável: sem `LAUDA_JWT_SECRET`
//! válido, o servidor recusa subir (falha fechada). Antes, a ausência da
//! variável caía num literal conhecido publicado no código, e um deploy sem
//! a variável assinava tokens com um segredo que qualquer pessoa podia ler
//! no repositório (ticket #186).

use std::fmt;

/// Variável de ambiente com o segredo de assinatura dos JWT.
pub const JWT_SECRET_ENV: &str = "LAUDA_JWT_SECRET";

/// Flag explícita e nomeada que libera, só para desenvolvimento local, um
/// segredo efêmero gerado a cada boot quando `LAUDA_JWT_SECRET` falta.
/// Nunca é o padrão: precisa ser definida com o valor `1`.
pub const ALLOW_INSECURE_DEV_JWT_SECRET_ENV: &str = "LAUDA_ALLOW_INSECURE_DEV_JWT_SECRET";

/// Comprimento mínimo aceito para o segredo JWT.
pub const MIN_JWT_SECRET_LEN: usize = 32;

/// Erro de resolução do segredo JWT. As mensagens são acionáveis e nunca
/// incluem o valor do segredo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JwtSecretError {
    /// Variável ausente ou vazia, sem a flag de desenvolvimento.
    Missing,
    /// Variável presente, mas curta demais.
    TooShort { len: usize },
}

impl fmt::Display for JwtSecretError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            JwtSecretError::Missing => write!(
                f,
                "{JWT_SECRET_ENV} não definida: o servidor recusa subir sem um segredo JWT \
                 próprio. Defina {JWT_SECRET_ENV} com ao menos {MIN_JWT_SECRET_LEN} caracteres \
                 (ex.: `openssl rand -hex 32`). Apenas para desenvolvimento local, \
                 {ALLOW_INSECURE_DEV_JWT_SECRET_ENV}=1 gera um segredo efêmero por boot \
                 (os tokens não sobrevivem a um restart)."
            ),
            JwtSecretError::TooShort { len } => write!(
                f,
                "{JWT_SECRET_ENV} curta demais ({len} caracteres; mínimo {MIN_JWT_SECRET_LEN}). \
                 Gere um segredo mais forte (ex.: `openssl rand -hex 32`)."
            ),
        }
    }
}

impl std::error::Error for JwtSecretError {}

fn ephemeral_dev_secret() -> String {
    // Dois UUIDv4 (aleatoriedade do SO via getrandom) = 64 caracteres hex.
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

/// Resolve o segredo JWT a partir do valor bruto da variável de ambiente.
///
/// - `Some` com ao menos [`MIN_JWT_SECRET_LEN`] caracteres: usa o valor.
/// - `Some` vazio: tratado como ausente.
/// - `Some` curto demais: erro, mesmo com a flag de desenvolvimento — um
///   segredo definido explicitamente nunca é substituído em silêncio.
/// - Ausente com `allow_insecure_dev`: gera um segredo efêmero (dev apenas).
/// - Ausente sem a flag: erro [`JwtSecretError::Missing`].
pub fn resolve_jwt_secret(
    raw: Option<&str>,
    allow_insecure_dev: bool,
) -> Result<String, JwtSecretError> {
    let trimmed = raw.map(str::trim).filter(|s| !s.is_empty());
    match trimmed {
        Some(value) if value.len() >= MIN_JWT_SECRET_LEN => Ok(value.to_string()),
        Some(value) => Err(JwtSecretError::TooShort { len: value.len() }),
        None if allow_insecure_dev => {
            tracing::warn!(
                "{JWT_SECRET_ENV} ausente e {ALLOW_INSECURE_DEV_JWT_SECRET_ENV}=1: usando \
                 segredo JWT efêmero de desenvolvimento; tokens não sobrevivem a um restart"
            );
            Ok(ephemeral_dev_secret())
        }
        None => Err(JwtSecretError::Missing),
    }
}

/// Lê `LAUDA_JWT_SECRET` e a flag de desenvolvimento do ambiente e resolve
/// o segredo JWT, falhando fechado.
pub fn jwt_secret_from_env() -> Result<String, JwtSecretError> {
    let raw = std::env::var(JWT_SECRET_ENV).ok();
    let allow_insecure_dev = std::env::var(ALLOW_INSECURE_DEV_JWT_SECRET_ENV).as_deref() == Ok("1");
    resolve_jwt_secret(raw.as_deref(), allow_insecure_dev)
}

/// Variável de ambiente com os usuários de autenticação por senha (login
/// HTTP e Basic do CardDAV/CalDAV), no formato
/// `usuario:senha;usuario2:senha2`.
///
/// Não existe valor padrão nem literal no código: sem a variável, a lista é
/// vazia e **nenhum** usuário por senha é aceito (falha fechada, ticket
/// #213). Antes, o `main` populava esse mapa com uma credencial literal
/// publicada no repositório, que autenticava em produção.
pub const BASIC_USERS_ENV: &str = "LAUDA_BASIC_USERS";

/// Analisa o valor bruto de [`BASIC_USERS_ENV`] em pares
/// `(usuário, senha)`.
///
/// Entradas são separadas por `;` e cada uma é `usuario:senha` — a senha é
/// tudo depois do primeiro `:`, então pode conter `:` (mas não `;`).
/// Entradas vazias, sem `:` ou com usuário/senha vazios são ignoradas: uma
/// entrada malformada nunca vira um usuário aceito.
pub fn parse_basic_users(raw: Option<&str>) -> Vec<(String, String)> {
    let Some(raw) = raw else {
        return Vec::new();
    };
    raw.split(';')
        .filter_map(|entry| {
            let (user, password) = entry.trim().split_once(':')?;
            let user = user.trim();
            if user.is_empty() || password.is_empty() {
                return None;
            }
            Some((user.to_string(), password.to_string()))
        })
        .collect()
}

/// Lê [`BASIC_USERS_ENV`] do ambiente e analisa os usuários de senha.
/// Ausente ou vazia ⇒ lista vazia ⇒ autenticação por senha fechada.
pub fn basic_users_from_env() -> Vec<(String, String)> {
    parse_basic_users(std::env::var(BASIC_USERS_ENV).ok().as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recusa_sem_variavel() {
        assert_eq!(
            resolve_jwt_secret(None, false),
            Err(JwtSecretError::Missing)
        );
    }

    #[test]
    fn recusa_variavel_vazia() {
        assert_eq!(
            resolve_jwt_secret(Some(""), false),
            Err(JwtSecretError::Missing)
        );
        assert_eq!(
            resolve_jwt_secret(Some("   "), false),
            Err(JwtSecretError::Missing)
        );
    }

    #[test]
    fn recusa_segredo_curto_mesmo_com_flag_dev() {
        assert_eq!(
            resolve_jwt_secret(Some("curto"), false),
            Err(JwtSecretError::TooShort { len: 5 })
        );
        assert_eq!(
            resolve_jwt_secret(Some("curto"), true),
            Err(JwtSecretError::TooShort { len: 5 })
        );
    }

    #[test]
    fn aceita_segredo_com_comprimento_minimo() {
        let secret = "a".repeat(MIN_JWT_SECRET_LEN);
        assert_eq!(resolve_jwt_secret(Some(&secret), false), Ok(secret.clone()));
        let longer = "b".repeat(64);
        assert_eq!(resolve_jwt_secret(Some(&longer), false), Ok(longer));
    }

    #[test]
    fn flag_dev_gera_segredo_efemero_distinto_por_boot() {
        let first = resolve_jwt_secret(None, true).expect("dev gera segredo");
        let second = resolve_jwt_secret(None, true).expect("dev gera segredo");
        assert!(first.len() >= MIN_JWT_SECRET_LEN);
        assert_ne!(first, second);
    }

    #[test]
    fn mensagem_de_erro_nao_contem_segredo() {
        let err = resolve_jwt_secret(Some("valor-marcado"), false)
            .expect_err("curto deve falhar")
            .to_string();
        assert!(!err.contains("valor-marcado"));
        assert!(err.contains(JWT_SECRET_ENV));
    }

    #[test]
    fn basic_users_ausente_ou_vazio_e_lista_vazia() {
        // Falha fechada (ticket #213): sem LAUDA_BASIC_USERS, nenhum
        // usuário por senha é aceito.
        assert!(parse_basic_users(None).is_empty());
        assert!(parse_basic_users(Some("")).is_empty());
        assert!(parse_basic_users(Some("   ")).is_empty());
    }

    #[test]
    fn basic_users_analisa_um_e_varios_pares() {
        assert_eq!(
            parse_basic_users(Some("lumen:segredo-ficticio")),
            vec![("lumen".to_string(), "segredo-ficticio".to_string())]
        );
        assert_eq!(
            parse_basic_users(Some("lumen:um; hi@lumen.pink:dois")),
            vec![
                ("lumen".to_string(), "um".to_string()),
                ("hi@lumen.pink".to_string(), "dois".to_string()),
            ]
        );
    }

    #[test]
    fn basic_users_senha_pode_conter_dois_pontos() {
        assert_eq!(
            parse_basic_users(Some("lumen:parte1:parte2")),
            vec![("lumen".to_string(), "parte1:parte2".to_string())]
        );
    }

    #[test]
    fn basic_users_ignora_entradas_malformadas() {
        assert_eq!(
            parse_basic_users(Some("sem-dois-pontos;:sem-senha;lumen:valida;:")),
            vec![("lumen".to_string(), "valida".to_string())]
        );
    }
}
