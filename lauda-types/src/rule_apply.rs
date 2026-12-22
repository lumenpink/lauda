//! Aplicação retroativa das regras de correio (lauda#222).
//!
//! As regras do Lauda são um script Sieve executado pelo Dovecot só na
//! entrega. Este módulo é o motor **puro** que avalia o mesmo conjunto
//! de regras parseadas (`crate::sieve`) sobre os metadados já indexados
//! das mensagens que já estão nas caixas, produzindo numa passada só a
//! **prévia** (contagens por regra, sem mover nada) e o **plano** por
//! mensagem que o servidor executa.
//!
//! Subconjunto declarado (spec 222): condições sobre `From`, `To` e
//! `Subject` com `:contains`, `:is` e `:matches`. Regra com condição
//! sobre campo não indexado (`List-Id` ou cabeçalho customizado) é
//! devolvida em `nao_aplicaveis` com o motivo nomeado — nunca é pulada
//! em silêncio nem avaliada parcialmente.

use serde::{Deserialize, Serialize};

use crate::MessageEnvelope;
use crate::sieve::{ConditionField, MatchType, SieveAction, SieveCondition, SieveRule};

/// Projeção do envelope indexado que o motor avalia.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleEvalMessage {
    pub uid: u32,
    pub sender: String,
    pub subject: String,
    pub to: Option<String>,
    pub is_read: bool,
}

impl RuleEvalMessage {
    pub fn from_envelope(env: &MessageEnvelope) -> Self {
        Self {
            uid: env.uid,
            sender: env.sender.clone(),
            subject: env.subject.clone(),
            to: env.to.clone(),
            is_read: env.is_read,
        }
    }
}

/// Disposição planejada pra uma mensagem.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlannedAction {
    /// Nenhuma movimentação (fica onde está).
    None,
    /// Mover pra caixa indicada (`fileinto`).
    FileInto(String),
    /// Descartar: na aplicação retroativa, mandar pra Trash (spec 222,
    /// decisão 3) — nunca exclusão permanente fora da Trash.
    DiscardToTrash,
}

/// Plano de uma mensagem: o que a aplicação fará com ela.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessagePlan {
    pub uid: u32,
    /// Regra que decidiu o destino (primeira disposição ou `stop`).
    pub decided_by: Option<String>,
    pub action: PlannedAction,
    /// Alguma regra que casou pediu `setflag \Seen`.
    pub mark_read: bool,
    /// Primeira regra que pediu a marcação (atribuição do relatório).
    pub mark_read_by: Option<String>,
    /// `fileinto` pra própria caixa de origem: conta à parte, não move.
    pub already_at_destination: bool,
}

/// Contagens previstas de uma regra aplicável.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RulePreviewEntry {
    pub rule_id: String,
    pub rule_name: String,
    /// Alvo do primeiro `fileinto` da regra, quando há.
    pub destino: Option<String>,
    pub movimentacoes: usize,
    pub descartes: usize,
    pub ja_no_destino: usize,
    pub marcacoes_leitura: usize,
}

/// Regra que a aplicação retroativa não consegue avaliar, com o motivo
/// nomeado. Listada na prévia e no relatório — nunca ignorada.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleNotApplicable {
    pub rule_id: String,
    pub rule_name: String,
    pub motivo: String,
}

/// Prévia da aplicação sobre uma caixa: contagens, sem mover nada.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleApplyPreview {
    pub mailbox: String,
    pub total_varridas: usize,
    /// Mensagens que nenhuma regra alcança (sem efeito algum).
    pub sem_regra: usize,
    pub regras: Vec<RulePreviewEntry>,
    pub nao_aplicaveis: Vec<RuleNotApplicable>,
}

/// Resultado completo de uma passada do motor: prévia + plano.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleEvaluation {
    pub preview: RuleApplyPreview,
    pub plans: Vec<MessagePlan>,
}

/// Pedido de prévia/aplicação sobre uma caixa.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleApplyRequest {
    pub mailbox: String,
}

/// Resposta do início de um job de aplicação.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleApplyStartResponse {
    pub job_id: String,
}

/// Estado de um job de aplicação.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleApplyStatus {
    Running,
    Finished,
    Cancelled,
    Failed,
}

/// Contagens executadas de uma regra no relatório de um job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct RuleApplyRuleReport {
    pub rule_id: String,
    pub rule_name: String,
    pub movidas: usize,
    pub marcadas_lidas: usize,
    pub descartadas: usize,
    pub ja_no_destino: usize,
}

/// Falha nomeada de uma mensagem durante a aplicação. Divergência
/// entre o plano e a execução aparece aqui, com uid e erro — nunca é
/// absorvida em silêncio.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleApplyFailure {
    pub uid: u32,
    pub erro: String,
}

/// Relatório (parcial ou final) de um job de aplicação.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct RuleApplyReport {
    pub mailbox: String,
    pub total_varridas: usize,
    pub processadas: usize,
    pub sem_regra: usize,
    pub interrompido: bool,
    /// Erro nomeado quando o job falha antes/durante a execução.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub erro: Option<String>,
    pub regras: Vec<RuleApplyRuleReport>,
    pub nao_aplicaveis: Vec<RuleNotApplicable>,
    pub falhas: Vec<RuleApplyFailure>,
}

/// Visão de um job: estado + relatório corrente.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleApplyJobView {
    pub job_id: String,
    pub status: RuleApplyStatus,
    pub report: RuleApplyReport,
}

/// Primeira ação de disposição (`fileinto` ou `discard`) de uma regra,
/// na ordem das ações.
fn first_disposition(rule: &SieveRule) -> Option<&SieveAction> {
    rule.actions
        .iter()
        .find(|a| matches!(a, SieveAction::FileInto(_) | SieveAction::Discard))
}

/// Motivo nomeado pelo qual uma regra não é aplicável retroativamente
/// sobre a caixa dada, ou `None` se ela é aplicável.
fn not_applicable_reason(rule: &SieveRule, source_mailbox: &str) -> Option<String> {
    for cond in &rule.conditions {
        match &cond.field {
            ConditionField::From | ConditionField::To | ConditionField::Subject => {}
            other => {
                return Some(format!("campo_nao_indexado:{}", other.header_name()));
            }
        }
    }
    if source_mailbox.eq_ignore_ascii_case("Trash")
        && matches!(first_disposition(rule), Some(SieveAction::Discard))
    {
        return Some("descarte_a_partir_da_lixeira_seria_permanente".to_string());
    }
    None
}

/// Valor do campo de uma condição sobre a mensagem. Campos fora do
/// subconjunto declarado devolvem `None` (a regra já foi filtrada por
/// `not_applicable_reason` antes de chegar aqui).
fn field_value<'a>(field: &ConditionField, msg: &'a RuleEvalMessage) -> Option<&'a str> {
    match field {
        ConditionField::From => Some(msg.sender.as_str()),
        ConditionField::To => msg.to.as_deref(),
        ConditionField::Subject => Some(msg.subject.as_str()),
        ConditionField::ListId | ConditionField::Custom(_) => None,
    }
}

/// Casamento glob do Sieve `:matches`: `*` casa qualquer sequência,
/// `?` casa um caractere; ancorado nas duas pontas, sem distinguir
/// caixa.
fn glob_matches(pattern: &str, value: &str) -> bool {
    let pat: Vec<char> = pattern.to_lowercase().chars().collect();
    let val: Vec<char> = value.to_lowercase().chars().collect();
    glob_match_at(&pat, &val)
}

fn glob_match_at(pat: &[char], val: &[char]) -> bool {
    if pat.is_empty() {
        return val.is_empty();
    }
    match pat[0] {
        '*' => {
            for skip in 0..=val.len() {
                if glob_match_at(&pat[1..], &val[skip..]) {
                    return true;
                }
            }
            false
        }
        '?' => !val.is_empty() && glob_match_at(&pat[1..], &val[1..]),
        c => !val.is_empty() && c == val[0] && glob_match_at(&pat[1..], &val[1..]),
    }
}

fn condition_matches(cond: &SieveCondition, msg: &RuleEvalMessage) -> bool {
    let Some(haystack) = field_value(&cond.field, msg) else {
        return false;
    };
    let hay = haystack.to_lowercase();
    let needle = cond.value.to_lowercase();
    match cond.match_type {
        MatchType::Contains => hay.contains(&needle),
        MatchType::Is => hay.trim() == needle.trim(),
        MatchType::Matches => glob_matches(&needle, &hay),
    }
}

fn rule_matches(rule: &SieveRule, msg: &RuleEvalMessage) -> bool {
    if rule.conditions.is_empty() {
        return true;
    }
    if rule.match_all {
        rule.conditions.iter().all(|c| condition_matches(c, msg))
    } else {
        rule.conditions.iter().any(|c| condition_matches(c, msg))
    }
}

/// Avalia as regras sobre as mensagens de uma caixa, produzindo a
/// prévia e o plano por mensagem. Função pura: não move nada.
pub fn evaluate_rules(
    rules: &[SieveRule],
    source_mailbox: &str,
    messages: &[RuleEvalMessage],
) -> RuleEvaluation {
    // Separa aplicáveis de não aplicáveis (regras desabilitadas não
    // entram em nenhuma das duas listas: nunca se aplicam).
    let mut applicable: Vec<&SieveRule> = Vec::new();
    let mut nao_aplicaveis: Vec<RuleNotApplicable> = Vec::new();
    for rule in rules {
        if !rule.enabled {
            continue;
        }
        match not_applicable_reason(rule, source_mailbox) {
            Some(motivo) => nao_aplicaveis.push(RuleNotApplicable {
                rule_id: rule.id.clone(),
                rule_name: rule.name.clone(),
                motivo,
            }),
            None => applicable.push(rule),
        }
    }

    let mut plans: Vec<MessagePlan> = Vec::with_capacity(messages.len());
    for msg in messages {
        let mut plan = MessagePlan {
            uid: msg.uid,
            decided_by: None,
            action: PlannedAction::None,
            mark_read: false,
            mark_read_by: None,
            already_at_destination: false,
        };
        'regras: for rule in &applicable {
            if !rule_matches(rule, msg) {
                continue;
            }
            let mut stop = false;
            for action in &rule.actions {
                match action {
                    SieveAction::MarkRead => {
                        if !plan.mark_read {
                            plan.mark_read = true;
                            plan.mark_read_by = Some(rule.id.clone());
                        }
                    }
                    SieveAction::Keep => {}
                    SieveAction::Stop => {
                        stop = true;
                    }
                    SieveAction::FileInto(dest) => {
                        plan.decided_by = Some(rule.id.clone());
                        plan.already_at_destination =
                            dest.eq_ignore_ascii_case(source_mailbox);
                        plan.action = PlannedAction::FileInto(dest.clone());
                        break 'regras;
                    }
                    SieveAction::Discard => {
                        plan.decided_by = Some(rule.id.clone());
                        plan.action = PlannedAction::DiscardToTrash;
                        break 'regras;
                    }
                }
            }
            if stop {
                if plan.decided_by.is_none() {
                    plan.decided_by = Some(rule.id.clone());
                }
                break 'regras;
            }
        }
        plans.push(plan);
    }

    // Agrega a prévia a partir dos planos.
    let mut entries: Vec<RulePreviewEntry> = applicable
        .iter()
        .map(|rule| RulePreviewEntry {
            rule_id: rule.id.clone(),
            rule_name: rule.name.clone(),
            destino: match first_disposition(rule) {
                Some(SieveAction::FileInto(dest)) => Some(dest.clone()),
                _ => None,
            },
            movimentacoes: 0,
            descartes: 0,
            ja_no_destino: 0,
            marcacoes_leitura: 0,
        })
        .collect();
    let mut sem_regra = 0usize;
    for plan in &plans {
        if plan.decided_by.is_none() && !plan.mark_read {
            sem_regra += 1;
        }
        if let Some(marker) = &plan.mark_read_by
            && let Some(entry) = entries.iter_mut().find(|e| &e.rule_id == marker)
        {
            entry.marcacoes_leitura += 1;
        }
        if let Some(decider) = &plan.decided_by
            && let Some(entry) = entries.iter_mut().find(|e| &e.rule_id == decider)
        {
            match &plan.action {
                PlannedAction::FileInto(_) => {
                    if plan.already_at_destination {
                        entry.ja_no_destino += 1;
                    } else {
                        entry.movimentacoes += 1;
                    }
                }
                PlannedAction::DiscardToTrash => entry.descartes += 1,
                PlannedAction::None => {}
            }
        }
    }

    RuleEvaluation {
        preview: RuleApplyPreview {
            mailbox: source_mailbox.to_string(),
            total_varridas: messages.len(),
            sem_regra,
            regras: entries,
            nao_aplicaveis,
        },
        plans,
    }
}
