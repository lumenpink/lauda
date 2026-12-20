use serde::{Deserialize, Serialize};

/// Informações sumárias sobre uma caixa de correio IMAP (ex: INBOX, Sent, Archive).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailboxInfo {
    pub name: String,
    pub total_messages: u32,
    pub unread_messages: u32,
}

/// Caixas geridas pelo sistema/Dovecot: não podem ser criadas, renomeadas
/// nem excluídas pela API (spec do ticket #221, decisão 3). A comparação é
/// do nome de topo inteiro, case-insensitive — `Cartas/Sent` é pasta comum.
pub const SPECIAL_MAILBOXES: [&str; 8] = [
    "INBOX", "Sent", "Drafts", "Trash", "Junk", "Spam", "Archive", "All",
];

/// `true` se `name` é uma das caixas especiais do sistema.
pub fn is_special_mailbox(name: &str) -> bool {
    let trimmed = name.trim();
    SPECIAL_MAILBOXES
        .iter()
        .any(|s| s.eq_ignore_ascii_case(trimmed))
}

/// Valida um nome de pasta para criação ou destino de renomeação e devolve
/// o nome normalizado (após `trim`). Validação na borda (spec #221,
/// decisão 4): segmentos separados por `/`, sem `.` dentro do segmento
/// (manteria ambígua a bijeção nome↔diretório Maildir++), sem `"` nem `\`
/// (quebrariam a string do script Sieve), sem caracteres de controle, sem
/// espaços nas pontas de segmento e sem nomes reservados do sistema.
pub fn validate_mailbox_name(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("Nome da pasta não pode ser vazio".to_string());
    }
    if trimmed.chars().count() > 128 {
        return Err("Nome da pasta excede 128 caracteres".to_string());
    }
    if is_special_mailbox(trimmed) {
        return Err(format!(
            "'{}' é um nome reservado do sistema e não pode ser usado",
            trimmed
        ));
    }
    for segment in trimmed.split('/') {
        if segment.is_empty() {
            return Err(format!(
                "Nome de pasta inválido: '{}' tem um segmento vazio",
                trimmed
            ));
        }
        if segment != segment.trim() {
            return Err(format!(
                "Nome de pasta inválido: o segmento '{}' tem espaços nas pontas",
                segment
            ));
        }
        if segment == "." || segment == ".." {
            return Err(format!(
                "Nome de pasta inválido: o segmento '{}' não é permitido",
                segment
            ));
        }
        if segment.contains('.') {
            return Err(format!(
                "Nome de pasta inválido: o segmento '{}' contém '.'; use '/' para subpastas",
                segment
            ));
        }
        if segment
            .chars()
            .any(|c| c.is_control() || c == '"' || c == '\\')
        {
            return Err(format!(
                "Nome de pasta inválido: o segmento '{}' contém caracteres proibidos",
                segment
            ));
        }
    }
    Ok(trimmed.to_string())
}

/// Corpo de `POST /mailboxes` (ticket #221).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateMailboxRequest {
    pub name: String,
}

/// Corpo de `POST /mailboxes/rename` (ticket #221). Os nomes vão no corpo
/// porque contêm `/`, o separador de hierarquia.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenameMailboxRequest {
    pub from: String,
    pub to: String,
}

/// Corpo de `POST /mailboxes/delete` (ticket #221).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeleteMailboxRequest {
    pub name: String,
}

/// Resultado de uma mutação de pasta (renomear/excluir). Na renomeação,
/// `sieve_rules_updated` lista as regras cujos `fileinto` foram
/// reescritos; na exclusão bem-sucedida `sieve_rules_affected` é sempre
/// vazio (havendo regras afetadas, a exclusão é recusada com 409 e os
/// nomes das regras vão na mensagem do erro).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MailboxMutationOutcome {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_name: Option<String>,
    #[serde(default)]
    pub sieve_rules_updated: Vec<String>,
    #[serde(default)]
    pub sieve_rules_affected: Vec<String>,
}
