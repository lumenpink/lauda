use crate::tokenizer::normalize;

/// Representa uma cláusula parsed de busca estilo Gmail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueryClause {
    /// Termo livre para busca textual no assunto, remetente e corpo
    Term(String),
    /// Filtro de remetente: from:nome_ou_email
    From(String),
    /// Filtro de destinatário: to:nome_ou_email
    To(String),
    /// Filtro de destinatário em cópia: cc:nome_ou_email
    Cc(String),
    /// Filtro de assunto: subject:termo
    Subject(String),
    /// Filtro de data mínima: since:AAAA-MM-DD ou after:AAAA-MM-DD
    /// (valor normalizado para "AAAA-MM-DD"; casa documentos do dia em diante)
    Since(String),
    /// Filtro de data máxima: before:AAAA-MM-DD ou until:AAAA-MM-DD
    /// (valor normalizado para "AAAA-MM-DD"; casa documentos antes do dia)
    Before(String),
    /// Filtro de anexo: has:attachment
    HasAttachment,
    /// Filtro de leitura: is:read | is:unread
    IsRead(bool),
    /// Filtro de favorito: is:flagged
    IsFlagged(bool),
    /// Filtro de caixa: in:sent, in:trash, in:all (caixa virtual agregada)
    InMailbox(String),
    /// Negação: -termo ou NOT termo
    Not(Box<QueryClause>),
    /// União: cláusula1 OR cláusula2
    Or(Box<QueryClause>, Box<QueryClause>),
}

/// Consulta composta parsed. Todas as cláusulas no vetor de topo têm relação AND implícita.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Query {
    pub clauses: Vec<QueryClause>,
}

pub const STOP_WORDS: &[&str] = &[
    "de", "do", "da", "dos", "das", "em", "no", "na", "nos", "nas", "um", "uma", "uns", "umas",
    "o", "a", "os", "as", "e", "ou", "por", "para", "com", "sobre",
];

pub fn is_stop_word(w: &str) -> bool {
    let lower = w.to_lowercase();
    STOP_WORDS.contains(&lower.as_str())
}

/// Parser de consultas em formato texto inspirado na barra de busca do Gmail e linguagem natural.
pub fn parse_query(input: &str) -> Query {
    let mut clauses = Vec::new();
    let parts = split_query_tokens(input);

    let mut i = 0;
    while i < parts.len() {
        let token = &parts[i];

        if token.eq_ignore_ascii_case("OR") {
            // Se houver termo anterior e próximo, agrupa em Or
            if let Some(prev) = clauses.pop() {
                if i + 1 < parts.len() {
                    let next_token = &parts[i + 1];
                    let next_clause = parse_single_clause(next_token);
                    clauses.push(QueryClause::Or(Box::new(prev), Box::new(next_clause)));
                    i += 2;
                    continue;
                } else {
                    clauses.push(prev);
                }
            }
            i += 1;
            continue;
        }

        // Reconhecimento de linguagem natural: "de <autor>" no início da query
        // ou logo após substantivo de mensagem ("emails de lisiane").
        // "de" genérico no meio da frase ("recuperação de senha", "resultado
        // de exame") NÃO é remetente: cai no ramo de stop word abaixo (#192).
        if token.eq_ignore_ascii_case("de") && i + 1 < parts.len() {
            let next_tok = &parts[i + 1];
            let next_norm = normalize(next_tok);
            // Verifica se é remetente (não uma stop word ou termo comum de assunto)
            if !is_stop_word(next_tok)
                && !next_tok.contains(':')
                && (i == 0 || is_sender_context(&parts, i))
            {
                clauses.push(QueryClause::From(next_norm));
                i += 2;
                continue;
            }
        }

        // Reconhecimento de "com anexo"
        if token.eq_ignore_ascii_case("com")
            && i + 1 < parts.len()
            && parts[i + 1].eq_ignore_ascii_case("anexo")
        {
            clauses.push(QueryClause::HasAttachment);
            i += 2;
            continue;
        }

        // Reconhecimento de "nao lido" / "não lido"
        if (token.eq_ignore_ascii_case("nao") || token.eq_ignore_ascii_case("não"))
            && i + 1 < parts.len()
            && parts[i + 1].eq_ignore_ascii_case("lido")
        {
            clauses.push(QueryClause::IsRead(false));
            i += 2;
            continue;
        }

        // Stop words avulsas sem prefixo técnico são ignoradas para não quebrar a busca
        if is_stop_word(token) && !token.contains(':') && !token.starts_with('"') {
            i += 1;
            continue;
        }

        clauses.push(parse_single_clause(token));
        i += 1;
    }

    Query { clauses }
}

/// Verdadeiro quando o "de" na posição `idx` vem logo depois de um
/// substantivo de mensagem, contexto em que "de <nome>" denota remetente
/// (ex.: "emails de lisiane", "mensagens de contato@exemplo.com").
/// Fora desse contexto e do início da consulta, "de" é a preposição comum
/// de locuções como "recuperação de senha" ou "resultado de exame" e não
/// pode virar filtro de remetente (#192).
fn is_sender_context(parts: &[String], idx: usize) -> bool {
    if idx == 0 {
        return false;
    }
    let prev = normalize(&parts[idx - 1]);
    matches!(
        prev.as_str(),
        "email"
            | "emails"
            | "e-mail"
            | "mensagem"
            | "mensagens"
            | "correio"
            | "correspondencia"
            | "remetente"
    )
}

fn parse_single_clause(token: &str) -> QueryClause {
    if let Some(stripped) = token.strip_prefix('-') {
        return QueryClause::Not(Box::new(parse_single_clause(stripped)));
    }

    if let Some((prefix, value)) = token.split_once(':') {
        let p_clean = prefix.to_ascii_lowercase();
        let val_clean = normalize(value.trim_matches('"'));
        match p_clean.as_str() {
            "from" => QueryClause::From(val_clean),
            "to" => QueryClause::To(val_clean),
            "cc" => QueryClause::Cc(val_clean),
            "subject" => QueryClause::Subject(val_clean),
            // Aliases padrão de data (Gmail): since:/after: e before:/until:.
            // Valor que não é data válida volta a ser termo livre, mesma
            // convenção de `has:`/`is:` com valor desconhecido.
            "since" | "after" => match normalize_filter_date(value.trim_matches('"')) {
                Some(date) => QueryClause::Since(date),
                None => QueryClause::Term(val_clean),
            },
            "before" | "until" => match normalize_filter_date(value.trim_matches('"')) {
                Some(date) => QueryClause::Before(date),
                None => QueryClause::Term(val_clean),
            },
            // in:<caixa> — o valor é o nome da caixa como digitado (minúsculo
            // normalizado); a canonicalização para o nome real da caixa é do
            // backend, que conhece as caixas existentes.
            "in" => QueryClause::InMailbox(val_clean),
            "has" => {
                if val_clean == "attachment" {
                    QueryClause::HasAttachment
                } else {
                    QueryClause::Term(val_clean)
                }
            }
            "is" => match val_clean.as_str() {
                "read" => QueryClause::IsRead(true),
                "unread" => QueryClause::IsRead(false),
                "flagged" | "starred" => QueryClause::IsFlagged(true),
                _ => QueryClause::Term(val_clean),
            },
            _ => QueryClause::Term(normalize(token)),
        }
    } else {
        QueryClause::Term(normalize(token.trim_matches('"')))
    }
}

/// Valida e normaliza a data de um filtro `since:`/`before:` (e aliases
/// `after:`/`until:`) para o formato canônico "AAAA-MM-DD". Aceita
/// "AAAA-MM-DD" e "AAAA/MM/DD" (estilo Gmail). Retorna `None` para
/// qualquer outra coisa — mês/dia fora do intervalo, ano não numérico,
/// texto livre — e o chamador volta a tratar o token como termo.
/// Sem dependência de calendário: a validação de dias por mês (incl.
/// bissexto) é aritmética simples e determinística.
pub fn normalize_filter_date(value: &str) -> Option<String> {
    let parts: Vec<&str> = value
        .trim()
        .split(['-', '/'])
        .filter(|p| !p.is_empty())
        .collect();
    if parts.len() != 3 || parts[0].len() != 4 {
        return None;
    }
    let year: i64 = parts[0].parse().ok()?;
    let month: u32 = parts[1].parse().ok()?;
    let day: u32 = parts[2].parse().ok()?;
    if !(1..=12).contains(&month) {
        return None;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let days_in_month = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    if day == 0 || day > days_in_month {
        return None;
    }
    Some(format!("{year:04}-{month:02}-{day:02}"))
}

/// Divide a query respeitando aspas para termos compostos (ex: subject:"reuniao importante")
fn split_query_tokens(input: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;

    for c in input.chars() {
        if c == '"' {
            in_quotes = !in_quotes;
            current.push(c);
        } else if c.is_whitespace() && !in_quotes {
            if !current.trim().is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
        } else {
            current.push(c);
        }
    }
    if !current.trim().is_empty() {
        tokens.push(current);
    }
    tokens
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_gmail_style_parser() {
        let q = parse_query(r#"from:alice subject:"relatorio mensal" is:unread -spam"#);
        assert_eq!(
            q.clauses,
            vec![
                QueryClause::From("alice".to_string()),
                QueryClause::Subject("relatorio mensal".to_string()),
                QueryClause::IsRead(false),
                QueryClause::Not(Box::new(QueryClause::Term("spam".to_string()))),
            ]
        );
    }

    #[test]
    fn test_or_operator() {
        let q = parse_query("fatura OR boleto");
        assert_eq!(
            q.clauses,
            vec![QueryClause::Or(
                Box::new(QueryClause::Term("fatura".to_string())),
                Box::new(QueryClause::Term("boleto".to_string()))
            )]
        );
    }

    #[test]
    fn test_recipient_and_date_filters() {
        let q = parse_query(
            "to:ana@exemplo.com cc:bruno@exemplo.com since:2026-01-01 before:2026/02/01 relatorio",
        );
        assert_eq!(
            q.clauses,
            vec![
                QueryClause::To("ana@exemplo.com".to_string()),
                QueryClause::Cc("bruno@exemplo.com".to_string()),
                QueryClause::Since("2026-01-01".to_string()),
                QueryClause::Before("2026-02-01".to_string()),
                QueryClause::Term("relatorio".to_string()),
            ]
        );
    }

    #[test]
    fn test_date_aliases() {
        let q = parse_query("after:2026-01-01 until:2026-12-31");
        assert_eq!(
            q.clauses,
            vec![
                QueryClause::Since("2026-01-01".to_string()),
                QueryClause::Before("2026-12-31".to_string()),
            ]
        );
    }

    #[test]
    fn test_invalid_date_falls_back_to_term() {
        for input in ["since:amanha", "since:2026-13-01", "before:2026-02-30"] {
            let q = parse_query(input);
            assert!(
                !q.clauses
                    .iter()
                    .any(|c| matches!(c, QueryClause::Since(_) | QueryClause::Before(_))),
                "'{input}' não pode virar filtro de data; cláusulas: {:?}",
                q.clauses
            );
        }
        // 29/02 em ano bissexto é data válida.
        let q = parse_query("since:2028-02-29");
        assert_eq!(
            q.clauses,
            vec![QueryClause::Since("2028-02-29".to_string())]
        );
    }

    #[test]
    fn test_negated_filter_parses_as_not() {
        let q = parse_query("-from:spam@exemplo.com fatura");
        assert_eq!(
            q.clauses,
            vec![
                QueryClause::Not(Box::new(QueryClause::From("spam@exemplo.com".to_string()))),
                QueryClause::Term("fatura".to_string()),
            ]
        );
    }
}
