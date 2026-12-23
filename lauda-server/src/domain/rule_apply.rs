//! Serviço de aplicação retroativa de regras (lauda#222): prévia pura
//! e jobs de aplicação com progresso, cancelamento e relatório.
//!
//! O motor de avaliação é puro e mora em `lauda_types::rule_apply`;
//! aqui ficam a coleta paginada de envelopes pela porta existente, o
//! registro de jobs em memória (no `AppState`) e a execução mensagem a
//! mensagem pelas operações existentes do backend (`move_message`,
//! `delete_message`, `mark_message_read`) — as mesmas da interface,
//! já consistentes com o índice.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use lauda_types::rule_apply::{
    PlannedAction, RuleApplyFailure, RuleApplyJobView, RuleApplyPreview, RuleApplyReport,
    RuleApplyRuleReport, RuleApplyStatus, RuleEvalMessage, evaluate_rules,
};
use lauda_types::sieve::parse_sieve_script;

use super::ports::{BackendError, MailBackend};
use crate::adapters::maildir::is_virtual_all_mailbox;

/// Erro nomeado das operações de aplicação retroativa.
#[derive(Debug)]
pub enum RuleApplyError {
    /// Caixa virtual (`All`) não pode ser origem de aplicação.
    VirtualMailbox,
    /// Já existe um job em curso pra mesma usuária e caixa.
    AlreadyRunning,
    Backend(BackendError),
}

impl std::fmt::Display for RuleApplyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::VirtualMailbox => {
                write!(
                    f,
                    "caixa_virtual_nao_suportada: aplicar regras exige uma caixa concreta de origem"
                )
            }
            Self::AlreadyRunning => {
                write!(
                    f,
                    "aplicacao_ja_em_curso: já existe um job de aplicação rodando pra esta caixa"
                )
            }
            Self::Backend(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for RuleApplyError {}

const PAGE_SIZE: usize = 500;

/// Coleta todos os envelopes de uma caixa pela listagem paginada da
/// porta existente.
pub async fn collect_envelopes(
    backend: &dyn MailBackend,
    username: &str,
    mailbox: &str,
) -> Result<Vec<lauda_types::MessageEnvelope>, BackendError> {
    let mut all = Vec::new();
    let mut offset = 0usize;
    loop {
        let page = backend
            .list_messages(username, mailbox, Some(PAGE_SIZE), Some(offset))
            .await?;
        let n = page.len();
        all.extend(page);
        if n < PAGE_SIZE {
            break;
        }
        offset += n;
    }
    Ok(all)
}

/// Prévia da aplicação sobre uma caixa: contagens por regra, regras
/// não aplicáveis nomeadas e nenhuma movimentação.
pub async fn preview_rule_apply(
    backend: &dyn MailBackend,
    username: &str,
    mailbox: &str,
) -> Result<RuleApplyPreview, RuleApplyError> {
    if is_virtual_all_mailbox(mailbox) {
        return Err(RuleApplyError::VirtualMailbox);
    }
    let script = backend
        .get_sieve_script(username)
        .await
        .map_err(RuleApplyError::Backend)?;
    let rules = parse_sieve_script(&script);
    let envelopes = collect_envelopes(backend, username, mailbox)
        .await
        .map_err(RuleApplyError::Backend)?;
    let evals: Vec<RuleEvalMessage> = envelopes
        .iter()
        .map(RuleEvalMessage::from_envelope)
        .collect();
    Ok(evaluate_rules(&rules, mailbox, &evals).preview)
}

struct JobSlot {
    username: String,
    mailbox: String,
    cancel: AtomicBool,
    view: Mutex<RuleApplyJobView>,
}

/// Registro em memória dos jobs de aplicação. Job não sobrevive a
/// reinício do servidor (declarado na spec 222, decisão 4).
#[derive(Default)]
pub struct RuleApplyRegistry {
    slots: Mutex<HashMap<String, Arc<JobSlot>>>,
    counter: AtomicU64,
}

impl RuleApplyRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Inicia um job de aplicação e devolve o `job_id`.
    pub async fn start(
        &self,
        backend: Arc<dyn MailBackend>,
        username: &str,
        mailbox: &str,
    ) -> Result<String, RuleApplyError> {
        if is_virtual_all_mailbox(mailbox) {
            return Err(RuleApplyError::VirtualMailbox);
        }
        let job_id = format!("apply-{}", self.counter.fetch_add(1, Ordering::SeqCst) + 1);
        let slot = Arc::new(JobSlot {
            username: username.to_string(),
            mailbox: mailbox.to_string(),
            cancel: AtomicBool::new(false),
            view: Mutex::new(RuleApplyJobView {
                job_id: job_id.clone(),
                status: RuleApplyStatus::Running,
                report: RuleApplyReport {
                    mailbox: mailbox.to_string(),
                    ..Default::default()
                },
            }),
        });
        {
            let mut slots = self.slots.lock().unwrap();
            for existing in slots.values() {
                if existing.username == username
                    && existing.mailbox.eq_ignore_ascii_case(mailbox)
                    && existing.view.lock().unwrap().status == RuleApplyStatus::Running
                {
                    return Err(RuleApplyError::AlreadyRunning);
                }
            }
            slots.insert(job_id.clone(), slot.clone());
        }
        tokio::spawn(async move {
            run_job(backend, slot).await;
        });
        Ok(job_id)
    }

    /// Visão corrente de um job da usuária (estado + relatório parcial
    /// ou final). Job de outra usuária não aparece.
    pub fn get(&self, username: &str, job_id: &str) -> Option<RuleApplyJobView> {
        let slots = self.slots.lock().unwrap();
        let slot = slots.get(job_id)?;
        if slot.username != username {
            return None;
        }
        Some(slot.view.lock().unwrap().clone())
    }

    /// Sinaliza o cancelamento de um job em curso da usuária. Devolve
    /// `true` só se havia um job rodando pra sinalizar.
    pub fn cancel(&self, username: &str, job_id: &str) -> bool {
        let slots = self.slots.lock().unwrap();
        match slots.get(job_id) {
            Some(slot)
                if slot.username == username
                    && slot.view.lock().unwrap().status == RuleApplyStatus::Running =>
            {
                slot.cancel.store(true, Ordering::SeqCst);
                true
            }
            _ => false,
        }
    }
}

async fn run_job(backend: Arc<dyn MailBackend>, slot: Arc<JobSlot>) {
    let username = slot.username.clone();
    let mailbox = slot.mailbox.clone();
    match execute(&backend, &username, &mailbox, &slot).await {
        Ok(report) => {
            let mut view = slot.view.lock().unwrap();
            view.status = if report.interrompido {
                RuleApplyStatus::Cancelled
            } else {
                RuleApplyStatus::Finished
            };
            view.report = report;
        }
        Err(erro) => {
            let mut view = slot.view.lock().unwrap();
            view.status = RuleApplyStatus::Failed;
            view.report.erro = Some(erro);
        }
    }
}

fn bump_rule_report(
    report: &mut RuleApplyReport,
    rule_id: &str,
    field: fn(&mut RuleApplyRuleReport) -> &mut usize,
) {
    if let Some(entry) = report.regras.iter_mut().find(|r| r.rule_id == rule_id) {
        *field(entry) += 1;
    }
}

async fn execute(
    backend: &Arc<dyn MailBackend>,
    username: &str,
    mailbox: &str,
    slot: &JobSlot,
) -> Result<RuleApplyReport, String> {
    let script = backend
        .get_sieve_script(username)
        .await
        .map_err(|e| e.to_string())?;
    let rules = parse_sieve_script(&script);
    let envelopes = collect_envelopes(backend.as_ref(), username, mailbox)
        .await
        .map_err(|e| e.to_string())?;
    let evals: Vec<RuleEvalMessage> = envelopes
        .iter()
        .map(RuleEvalMessage::from_envelope)
        .collect();
    let evaluation = evaluate_rules(&rules, mailbox, &evals);

    let mut report = RuleApplyReport {
        mailbox: mailbox.to_string(),
        total_varridas: evaluation.preview.total_varridas,
        processadas: 0,
        sem_regra: evaluation.preview.sem_regra,
        interrompido: false,
        erro: None,
        regras: evaluation
            .preview
            .regras
            .iter()
            .map(|entry| RuleApplyRuleReport {
                rule_id: entry.rule_id.clone(),
                rule_name: entry.rule_name.clone(),
                ..Default::default()
            })
            .collect(),
        nao_aplicaveis: evaluation.preview.nao_aplicaveis.clone(),
        falhas: Vec::new(),
    };
    slot.view.lock().unwrap().report = report.clone();

    for (plan, msg) in evaluation.plans.iter().zip(evals.iter()) {
        if slot.cancel.load(Ordering::SeqCst) {
            report.interrompido = true;
            break;
        }

        if plan.mark_read {
            if !msg.is_read
                && let Err(e) = backend
                    .mark_message_read(username, mailbox, plan.uid, true)
                    .await
            {
                report.falhas.push(RuleApplyFailure {
                    uid: plan.uid,
                    erro: e.to_string(),
                });
            }
            if let Some(marker) = &plan.mark_read_by {
                bump_rule_report(&mut report, marker, |r| &mut r.marcadas_lidas);
            }
        }

        match &plan.action {
            PlannedAction::FileInto(dest) => {
                if plan.already_at_destination {
                    if let Some(decider) = &plan.decided_by {
                        bump_rule_report(&mut report, decider, |r| &mut r.ja_no_destino);
                    }
                } else {
                    match backend
                        .move_message(username, mailbox, dest, plan.uid)
                        .await
                    {
                        Ok(()) => {
                            if let Some(decider) = &plan.decided_by {
                                bump_rule_report(&mut report, decider, |r| &mut r.movidas);
                            }
                        }
                        Err(e) => report.falhas.push(RuleApplyFailure {
                            uid: plan.uid,
                            erro: e.to_string(),
                        }),
                    }
                }
            }
            PlannedAction::DiscardToTrash => {
                match backend.delete_message(username, mailbox, plan.uid).await {
                    Ok(()) => {
                        if let Some(decider) = &plan.decided_by {
                            bump_rule_report(&mut report, decider, |r| &mut r.descartadas);
                        }
                    }
                    Err(e) => report.falhas.push(RuleApplyFailure {
                        uid: plan.uid,
                        erro: e.to_string(),
                    }),
                }
            }
            PlannedAction::None => {}
        }

        report.processadas += 1;
        slot.view.lock().unwrap().report = report.clone();
    }

    Ok(report)
}
