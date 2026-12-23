//! Testes do motor puro de aplicação retroativa de regras (lauda#222).
//!
//! O motor avalia as regras parseadas do script Sieve ativo sobre os
//! metadados indexados (remetente/assunto/To) e produz, numa passada só,
//! a prévia com contagens e o plano por mensagem.

use lauda_types::MessageEnvelope;
use lauda_types::rule_apply::{PlannedAction, RuleEvalMessage, evaluate_rules};
use lauda_types::sieve::{ConditionField, MatchType, SieveAction, SieveCondition, SieveRule};

fn rule(id: &str, conditions: Vec<SieveCondition>, actions: Vec<SieveAction>) -> SieveRule {
    SieveRule {
        id: id.to_string(),
        name: format!("Regra {id}"),
        enabled: true,
        match_all: true,
        conditions,
        actions,
    }
}

fn cond(field: ConditionField, mt: MatchType, value: &str) -> SieveCondition {
    SieveCondition {
        field,
        match_type: mt,
        value: value.to_string(),
    }
}

fn msg(uid: u32, sender: &str, subject: &str, to: Option<&str>) -> RuleEvalMessage {
    RuleEvalMessage {
        uid,
        sender: sender.to_string(),
        subject: subject.to_string(),
        to: to.map(str::to_string),
        is_read: false,
    }
}

#[test]
fn contains_from_fileinto_conta_movimentacoes() {
    let rules = vec![rule(
        "r1",
        vec![cond(
            ConditionField::From,
            MatchType::Contains,
            "chefe@example.com",
        )],
        vec![SieveAction::FileInto("Projetos".to_string())],
    )];
    let msgs = vec![
        msg(1, "Chefe <chefe@example.com>", "Relatório", None),
        msg(2, "outra@example.com", "Oi", None),
        msg(3, "chefe@example.com", "Reunião", None),
    ];

    let ev = evaluate_rules(&rules, "INBOX", &msgs);

    assert_eq!(ev.preview.total_varridas, 3);
    assert_eq!(ev.preview.sem_regra, 1);
    assert_eq!(ev.preview.regras.len(), 1);
    let entry = &ev.preview.regras[0];
    assert_eq!(entry.destino.as_deref(), Some("Projetos"));
    assert_eq!(entry.movimentacoes, 2);
    assert_eq!(entry.descartes, 0);
    assert!(ev.preview.nao_aplicaveis.is_empty());

    let plan1 = ev.plans.iter().find(|p| p.uid == 1).unwrap();
    assert_eq!(
        plan1.action,
        PlannedAction::FileInto("Projetos".to_string())
    );
    assert_eq!(plan1.decided_by.as_deref(), Some("r1"));
    let plan2 = ev.plans.iter().find(|p| p.uid == 2).unwrap();
    assert_eq!(plan2.action, PlannedAction::None);
    assert_eq!(plan2.decided_by, None);
}

#[test]
fn is_e_matches_com_glob() {
    let rules = vec![
        rule(
            "exata",
            vec![cond(ConditionField::Subject, MatchType::Is, "[dev] build")],
            vec![SieveAction::FileInto("CI".to_string())],
        ),
        rule(
            "glob",
            vec![cond(
                ConditionField::Subject,
                MatchType::Matches,
                "Fatura *",
            )],
            vec![SieveAction::FileInto("Financeiro".to_string())],
        ),
    ];
    let msgs = vec![
        msg(1, "a@x.in", "[DEV] build", None), // :is sem distinguir caixa
        msg(2, "a@x.in", "Fatura 1234 vencida", None),
        msg(3, "a@x.in", "Fatura", None), // glob exige o restante
    ];

    let ev = evaluate_rules(&rules, "INBOX", &msgs);
    let por_destino: Vec<(String, usize)> = ev
        .preview
        .regras
        .iter()
        .map(|r| (r.rule_id.clone(), r.movimentacoes))
        .collect();
    assert_eq!(
        por_destino,
        vec![("exata".to_string(), 1), ("glob".to_string(), 1)]
    );
    assert_eq!(ev.preview.sem_regra, 1);
}

#[test]
fn matches_glob_ancorado_nas_duas_pontas() {
    // Mutantes sobreviventes da ph7 em glob_match_at (braço do caractere
    // literal): padrão maior que o valor com prefixo igual, e caractere
    // divergente no meio com o restante casando — os dois têm que falhar.
    let rules = vec![rule(
        "glob",
        vec![cond(
            ConditionField::Subject,
            MatchType::Matches,
            "fatura",
        )],
        vec![SieveAction::FileInto("Financeiro".to_string())],
    )];
    let msgs = vec![
        msg(1, "a@x.in", "fatura", None),  // exato: casa
        msg(2, "a@x.in", "fatur", None),   // padrão maior que o valor: não casa
        msg(3, "a@x.in", "fature", None),  // último caractere diverge: não casa
        msg(4, "a@x.in", "faturas", None), // valor maior que o padrão: não casa
    ];

    let ev = evaluate_rules(&rules, "INBOX", &msgs);
    assert_eq!(ev.preview.regras[0].movimentacoes, 1);
    assert_eq!(ev.preview.sem_regra, 3);
}

#[test]
fn matches_glob_interrogacao_casa_um_caractere() {
    // Mutantes sobreviventes da ph7 em glob_match_at (braço do '?'):
    // o '?' casa exatamente um caractere — nem zero, nem o resto todo.
    let rules = vec![
        rule(
            "um_char",
            vec![cond(
                ConditionField::Subject,
                MatchType::Matches,
                "relatóri?",
            )],
            vec![SieveAction::FileInto("Docs".to_string())],
        ),
        rule(
            "sobra_depois",
            vec![cond(
                ConditionField::Subject,
                MatchType::Matches,
                "relatóri?x",
            )],
            vec![SieveAction::FileInto("Outros".to_string())],
        ),
    ];
    let msgs = vec![
        msg(1, "a@x.in", "relatório", None), // '?' casa o 'o': vai pra Docs
        msg(2, "a@x.in", "relatóri", None),  // '?' sem caractere: nenhuma
    ];

    let ev = evaluate_rules(&rules, "INBOX", &msgs);
    assert_eq!(ev.preview.regras[0].movimentacoes, 1);
    assert_eq!(ev.preview.regras[1].movimentacoes, 0);
    assert_eq!(ev.preview.sem_regra, 1);
}

#[test]
fn anyof_e_allof_respeitam_match_all() {
    let conds = vec![
        cond(ConditionField::From, MatchType::Contains, "example.com"),
        cond(ConditionField::Subject, MatchType::Contains, "urgente"),
    ];
    let mut anyof = rule(
        "any",
        conds.clone(),
        vec![SieveAction::FileInto("A".into())],
    );
    anyof.match_all = false;
    let allof = rule("all", conds, vec![SieveAction::FileInto("B".into())]);

    let msgs = vec![msg(1, "x@example.com", "normal", None)];

    let ev_any = evaluate_rules(&[anyof], "INBOX", &msgs);
    assert_eq!(
        ev_any.preview.regras[0].movimentacoes, 1,
        "anyof casa com um"
    );

    let ev_all = evaluate_rules(&[allof], "INBOX", &msgs);
    assert_eq!(
        ev_all.preview.regras[0].movimentacoes, 0,
        "allof exige os dois"
    );
    assert_eq!(ev_all.preview.sem_regra, 1);
}

#[test]
fn primeira_disposicao_vence_e_stop_encerra() {
    let rules = vec![
        rule(
            "primeira",
            vec![cond(ConditionField::From, MatchType::Contains, "a@x.in")],
            vec![SieveAction::FileInto("Um".into())],
        ),
        rule(
            "segunda",
            vec![cond(ConditionField::From, MatchType::Contains, "a@x.in")],
            vec![SieveAction::FileInto("Dois".into())],
        ),
    ];
    let msgs = vec![msg(1, "a@x.in", "oi", None)];
    let ev = evaluate_rules(&rules, "INBOX", &msgs);
    assert_eq!(ev.preview.regras[0].movimentacoes, 1);
    assert_eq!(
        ev.preview.regras[1].movimentacoes, 0,
        "a segunda regra não decide mensagem já decidida"
    );

    // Stop sem disposição: decide (encerra) mas não move.
    let rules_stop = vec![
        rule(
            "para",
            vec![cond(ConditionField::From, MatchType::Contains, "a@x.in")],
            vec![SieveAction::Stop],
        ),
        rule(
            "depois",
            vec![cond(ConditionField::From, MatchType::Contains, "a@x.in")],
            vec![SieveAction::FileInto("Dois".into())],
        ),
    ];
    let ev2 = evaluate_rules(&rules_stop, "INBOX", &msgs);
    assert_eq!(ev2.plans[0].decided_by.as_deref(), Some("para"));
    assert_eq!(ev2.plans[0].action, PlannedAction::None);
    assert_eq!(ev2.preview.regras[1].movimentacoes, 0);
}

#[test]
fn mark_read_acumula_antes_da_disposicao() {
    let rules = vec![
        rule(
            "marca",
            vec![cond(ConditionField::From, MatchType::Contains, "news@x.in")],
            vec![SieveAction::MarkRead],
        ),
        rule(
            "move",
            vec![cond(ConditionField::From, MatchType::Contains, "news@x.in")],
            vec![SieveAction::FileInto("Listas".into())],
        ),
    ];
    let msgs = vec![msg(1, "news@x.in", "edição 1", None)];
    let ev = evaluate_rules(&rules, "INBOX", &msgs);

    let plan = &ev.plans[0];
    assert!(plan.mark_read, "marcação da primeira regra acumula");
    assert_eq!(plan.mark_read_by.as_deref(), Some("marca"));
    assert_eq!(plan.decided_by.as_deref(), Some("move"));
    assert_eq!(ev.preview.regras[0].marcacoes_leitura, 1);
    assert_eq!(ev.preview.regras[1].movimentacoes, 1);
}

#[test]
fn regra_desabilitada_nunca_aplica() {
    let mut r = rule(
        "off",
        vec![cond(ConditionField::From, MatchType::Contains, "a@x.in")],
        vec![SieveAction::FileInto("Um".into())],
    );
    r.enabled = false;
    let msgs = vec![msg(1, "a@x.in", "oi", None)];
    let ev = evaluate_rules(&[r], "INBOX", &msgs);
    assert_eq!(ev.preview.sem_regra, 1);
    assert!(
        ev.preview.regras.iter().all(|e| e.movimentacoes == 0),
        "regra desabilitada não movimenta"
    );
}

#[test]
fn campo_nao_indexado_vai_pra_lista_de_nao_aplicaveis() {
    let rules = vec![
        rule(
            "lista",
            vec![cond(ConditionField::ListId, MatchType::Contains, "dev")],
            vec![SieveAction::FileInto("Listas/Dev".into())],
        ),
        rule(
            "custom",
            vec![cond(
                ConditionField::Custom("x-spam-score".into()),
                MatchType::Contains,
                "5",
            )],
            vec![SieveAction::Discard],
        ),
    ];
    let msgs = vec![msg(1, "a@x.in", "oi", None)];
    let ev = evaluate_rules(&rules, "INBOX", &msgs);

    assert_eq!(ev.preview.nao_aplicaveis.len(), 2);
    let motivos: Vec<&str> = ev
        .preview
        .nao_aplicaveis
        .iter()
        .map(|n| n.motivo.as_str())
        .collect();
    assert_eq!(motivos[0], "campo_nao_indexado:list-id");
    assert_eq!(motivos[1], "campo_nao_indexado:x-spam-score");
    assert!(
        ev.preview.regras.is_empty(),
        "regra não aplicável não entra nas contagens de aplicação"
    );
    assert_eq!(ev.preview.sem_regra, 1);
}

#[test]
fn descarte_conta_separado_e_vira_trash() {
    let rules = vec![rule(
        "lixo",
        vec![cond(ConditionField::From, MatchType::Contains, "spam@x.in")],
        vec![SieveAction::Discard],
    )];
    let msgs = vec![
        msg(1, "spam@x.in", "ganhe", None),
        msg(2, "boa@x.in", "oi", None),
    ];
    let ev = evaluate_rules(&rules, "INBOX", &msgs);
    let entry = &ev.preview.regras[0];
    assert_eq!(entry.descartes, 1);
    assert_eq!(entry.movimentacoes, 0);
    assert_eq!(entry.destino, None);
    assert_eq!(ev.plans[0].action, PlannedAction::DiscardToTrash);
}

#[test]
fn descarte_a_partir_da_lixeira_eh_nao_aplicavel() {
    let rules = vec![rule(
        "lixo",
        vec![cond(ConditionField::From, MatchType::Contains, "spam@x.in")],
        vec![SieveAction::Discard],
    )];
    let msgs = vec![msg(1, "spam@x.in", "ganhe", None)];
    let ev = evaluate_rules(&rules, "Trash", &msgs);
    assert_eq!(ev.preview.nao_aplicaveis.len(), 1);
    assert_eq!(
        ev.preview.nao_aplicaveis[0].motivo,
        "descarte_a_partir_da_lixeira_seria_permanente"
    );
    assert_eq!(ev.plans[0].action, PlannedAction::None);
}

#[test]
fn fileinto_pra_propria_caixa_conta_ja_no_destino() {
    let rules = vec![rule(
        "fica",
        vec![cond(ConditionField::From, MatchType::Contains, "a@x.in")],
        vec![SieveAction::FileInto("INBOX".into())],
    )];
    let msgs = vec![msg(1, "a@x.in", "oi", None)];
    let ev = evaluate_rules(&rules, "INBOX", &msgs);
    let entry = &ev.preview.regras[0];
    assert_eq!(entry.ja_no_destino, 1);
    assert_eq!(entry.movimentacoes, 0);
    assert!(ev.plans[0].already_at_destination);
}

#[test]
fn catch_all_sem_condicoes_casa_tudo() {
    let rules = vec![rule(
        "tudo",
        vec![],
        vec![SieveAction::FileInto("Geral".into())],
    )];
    let msgs = vec![
        msg(1, "a@x.in", "oi", None),
        msg(2, "b@x.in", "tchau", None),
    ];
    let ev = evaluate_rules(&rules, "INBOX", &msgs);
    assert_eq!(ev.preview.regras[0].movimentacoes, 2);
    assert_eq!(ev.preview.sem_regra, 0);
}

#[test]
fn eval_message_a_partir_do_envelope() {
    let env = MessageEnvelope {
        uid: 7,
        subject: "Assunto".into(),
        sender: "Rem <rem@x.in>".into(),
        to: Some("Dest <dest@x.in>".into()),
        is_read: true,
        ..Default::default()
    };
    let m = RuleEvalMessage::from_envelope(&env);
    assert_eq!(m.uid, 7);
    assert_eq!(m.sender, "Rem <rem@x.in>");
    assert_eq!(m.to.as_deref(), Some("Dest <dest@x.in>"));
    assert!(m.is_read);

    // Condição sobre To usa o envelope
    let rules = vec![rule(
        "pra-mim",
        vec![cond(ConditionField::To, MatchType::Contains, "dest@x.in")],
        vec![SieveAction::FileInto("PraMim".into())],
    )];
    let ev = evaluate_rules(&rules, "INBOX", &[m]);
    assert_eq!(ev.preview.regras[0].movimentacoes, 1);
}
