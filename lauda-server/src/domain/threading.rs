use sha2::{Digest, Sha256};

/// Normaliza um Message-ID removendo espaços e colchetes angulares externos (`<` e `>`).
pub fn normalize_message_id(raw: &str) -> String {
    raw.trim()
        .trim_start_matches('<')
        .trim_end_matches('>')
        .trim()
        .to_string()
}

/// Garante o formato canônico `<id@dominio>` para cabeçalhos RFC 5322.
pub fn format_angle_message_id(raw: &str) -> String {
    let norm = normalize_message_id(raw);
    if norm.is_empty() {
        String::new()
    } else {
        format!("<{}>", norm)
    }
}

/// Calcula `thread_id` como SHA-256 hexadecimal do `Message-ID` raiz normalizado.
pub fn compute_thread_id_from_root(root_message_id: &str) -> String {
    let norm = normalize_message_id(root_message_id);
    let mut hasher = Sha256::new();
    hasher.update(norm.as_bytes());
    let digest = hasher.finalize();
    digest.iter().map(|b| format!("{:02x}", b)).collect()
}

/// Normaliza assunto removendo prefixos de resposta/encaminhamento e colapsando espaços.
pub fn normalize_subject(raw: &str) -> String {
    let mut s = raw.trim().to_string();
    loop {
        let lower = s.to_ascii_lowercase();
        let stripped = ["re:", "fwd:", "fw:", "enc:", "res:"]
            .iter()
            .find_map(|prefix| lower.starts_with(prefix).then_some(prefix.len()));
        if let Some(len) = stripped {
            s = s[len..].trim_start().to_string();
        } else {
            break;
        }
    }
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

/// Prefixa `Re: ` no assunto quando ainda não houver prefixo de resposta.
pub fn format_reply_subject(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.to_ascii_lowercase().starts_with("re:") {
        trimmed.to_string()
    } else if trimmed.is_empty() {
        "Re:".to_string()
    } else {
        format!("Re: {}", trimmed)
    }
}

fn extract_header_ids(header: &mail_parser::HeaderValue) -> Vec<String> {
    match header {
        mail_parser::HeaderValue::Text(t) => t
            .split_whitespace()
            .map(format_angle_message_id)
            .filter(|id| !id.is_empty())
            .collect(),
        mail_parser::HeaderValue::TextList(list) => list
            .iter()
            .flat_map(|t| t.split_whitespace())
            .map(format_angle_message_id)
            .filter(|id| !id.is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

/// Extrai `(message_id, in_reply_to, references)` de uma mensagem RFC 5322.
pub fn extract_threading_headers(
    parsed: &mail_parser::Message,
) -> (Option<String>, Option<String>, Vec<String>) {
    let message_id = parsed
        .message_id()
        .map(format_angle_message_id)
        .filter(|s| !s.is_empty());

    let in_reply_to = extract_header_ids(parsed.in_reply_to()).into_iter().next();
    let references = extract_header_ids(parsed.references());

    (message_id, in_reply_to, references)
}

/// Resolve um `thread_id` determinístico a partir dos cabeçalhos ou fallback por assunto/remetente.
pub fn resolve_thread_id(
    message_id: Option<&str>,
    in_reply_to: Option<&str>,
    references: &[String],
    subject: &str,
    sender: &str,
) -> String {
    if let Some(root) = references.first() {
        return compute_thread_id_from_root(root);
    }
    if let Some(parent) = in_reply_to {
        return compute_thread_id_from_root(parent);
    }
    if let Some(self_id) = message_id {
        return compute_thread_id_from_root(self_id);
    }
    let fallback_seed = format!(
        "fallback:{}|{}",
        normalize_subject(subject),
        sender.trim().to_ascii_lowercase()
    );
    compute_thread_id_from_root(&fallback_seed)
}
