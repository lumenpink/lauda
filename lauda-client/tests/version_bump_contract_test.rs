//! Contrato do bump de versão na esteira (Ticket #233).
//!
//! Trava em teste o conserto da fonte única de versão:
//! 1. O workflow único (`.github/workflows/ci.yml`, desde a migração
//!    do ticket #240) tem o job `version-bump` com o contrato
//!    completo (gatilho, imagem com cccp, histórico, [skip ci]) e a
//!    entrega pela rota do PR curto (gost#85): a protection da main
//!    recusa push direto, então o commit de bump nasce na branch
//!    `chore/version-bump-<NNN>` e vira PR. Desde o #258 o laço se
//!    fecha no próprio job: ele lê o veredito do run no GitHub pro
//!    head exato e mergeia pela API da forja (o auto-merge nativo,
//!    `merge_when_checks_succeed`, não lê os checks do GitHub —
//!    disparou 3h atrasado pro #255 e devolveu 405 pro #259). As
//!    coordenadas da forja vêm de variáveis do repo
//!    (`vars.FORGE_URL`/`vars.FORGE_REPO`); sem elas o job pula
//!    como verde (desacoplamento, #251).
//! 2. `scripts/version-code.sh` deriva o versionCode Android da versão
//!    calculada pelo cccp pela derivação canônica da fábrica
//!    (gost#101): `-dev.<N>` -> N; `X.Y.Z` limpo -> X*10000+Y*100+Z.
//!    Até o #296 o script usava a fórmula de data do #233
//!    (AAMMDD*1000 + NNN mod 1000), que o gate do Kombinat
//!    (kombinat#75) recusa na entrega — a fórmula foi aposentada e
//!    este contrato trava a canônica.
//!
//! Desde o #290 (guarda de versão fantasma, gossnab#135) o encadeamento
//! mudou: o `version-bump` NÃO depende mais só do job de testes — ele
//! espera a entrega (`needs: [deploy-banca]`), pra versão nunca mais
//! andar sem artefato publicado. O portão de testes continua valendo
//! por transitividade: o `deploy-banca` precisa de
//! `[test, deploy-web, deploy-apk, deploy-server]`. Os dois elos são
//! travados neste contrato.

use std::path::PathBuf;
use std::process::Command;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("lauda-client tem diretório pai (raiz do repo)")
        .to_path_buf()
}

fn workflow_text() -> String {
    let path = repo_root().join(".github/workflows/ci.yml");
    std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("workflow ilegível em {}: {e}", path.display()))
}

/// Extrai a seção de um job (jobs têm indentação de 2 espaços; a
/// seção vai até o próximo job no mesmo nível).
fn job_section(workflow: &str, job_name: &str) -> String {
    let header = format!("  {job_name}:");
    let mut in_job = false;
    let mut section = String::new();
    for line in workflow.lines() {
        if line.starts_with(&header) {
            in_job = true;
        } else if in_job
            && line.starts_with("  ")
            && !line.starts_with("   ")
            && line.trim_end().ends_with(':')
            && !line.starts_with(&header)
        {
            break;
        }
        if in_job {
            section.push_str(line);
            section.push('\n');
        }
    }
    section
}

fn version_bump_section(workflow: &str) -> String {
    job_section(workflow, "version-bump")
}

#[test]
fn workflow_tem_job_version_bump_com_contrato_completo() {
    let workflow = workflow_text();
    let job = version_bump_section(&workflow);
    assert!(
        !job.is_empty(),
        "job version-bump ausente em .github/workflows/ci.yml"
    );
    for needle in [
        // Desde o #290 o bump espera a entrega, não só os testes:
        // versão sem artefato publicado é versão fantasma.
        "needs: [deploy-banca]",
        "github.ref == 'refs/heads/main'",
        "gost-ci-wasm",
        "fetch-depth: 0",
        "cccp gen-version",
        "gen-version -f dev -w",
        "sync-version-manifests.sh",
        "[skip ci]",
        "head_commit",
        "Lauda Version Bot",
        // Rota do PR curto com auto-merge (gost#85, adendo 2026-12-19):
        "chore/version-bump-",
        "/pulls",
        "head_commit_id",
        "delete_branch_after_merge",
        "GAMBI_2LP_IN_TOKEN",
        "remote add forge",
        // Desde o #258 o laço se fecha no próprio job (poll do
        // veredito no GitHub + merge pela API) e as coordenadas
        // da forja vêm de variáveis do repo (#251):
        "vars.FORGE_URL",
        "vars.FORGE_REPO",
        "github.token",
        "github.repository",
        "actions/runs",
        "head_sha",
    ] {
        assert!(
            job.contains(needle),
            "job version-bump sem o trecho obrigatório: {needle}"
        );
    }
    for proibido in [
        // O auto-merge nativo da forja não lê os checks do GitHub
        // (#258) e os endereços da forja não são constantes (#251):
        "merge_when_checks_succeed",
        "https://gambi.2lp.in/api/v1",
        "/repos/lumen/lauda",
    ] {
        assert!(
            !job.contains(proibido),
            "job version-bump não pode conter o trecho proibido: {proibido}"
        );
    }
    for forbidden in ["cargo install", "apt-get install", "rustup"] {
        assert!(
            !job.contains(forbidden),
            "job version-bump instala ferramenta em runtime ({forbidden}); CI deve ser hermética"
        );
    }
    assert!(
        !job.contains("git push origin main"),
        "job version-bump NÃO pode empurrar direto na main: a protection \
         recusa (run 3757) e a rota aprovada é o PR curto (gost#85)"
    );
    assert!(
        workflow.contains("workflow_dispatch"),
        "workflow sem gatilho workflow_dispatch: sem ele não há como \
         rodar a CD sobre a main já bumpada na mesma rodada (o merge do \
         bump carrega [skip ci] e não dispara run)"
    );
}

fn version_code(version: &str) -> i64 {
    let script = repo_root().join("scripts/version-code.sh");
    assert!(
        script.exists(),
        "scripts/version-code.sh ausente (derivação do versionCode é dele)"
    );
    let output = Command::new("bash")
        .arg(&script)
        .arg(version)
        .output()
        .expect("falha ao executar scripts/version-code.sh");
    assert!(
        output.status.success(),
        "version-code.sh falhou para {version}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .expect("saída do version-code.sh não é UTF-8")
        .trim()
        .parse::<i64>()
        .expect("version-code.sh não imprimiu um inteiro")
}

#[test]
fn version_code_deriva_da_versao_calculada() {
    // Derivação canônica (#296, gost#101): -dev.<N> -> N, sem data,
    // sem mod — é o contador que o gate do Kombinat confere na entrega.
    assert_eq!(version_code("0.6.0-dev.307+20261218.6422224"), 307);
    assert_eq!(version_code("0.6.0-dev.262"), 262);
    assert_eq!(version_code("0.7.0-dev.1234+20270101.abcdef0"), 1234);
    // Release limpa X.Y.Z -> X*10000 + Y*100 + Z (mesma fórmula do
    // lacraia, que passa no gate).
    assert_eq!(version_code("0.6.0"), 600);
    assert_eq!(version_code("0.7.2"), 702);
    assert_eq!(version_code("1.0.0"), 10000);
}

#[test]
fn version_code_eh_monotonico_e_vence_os_publicados() {
    let novo = version_code("0.6.0-dev.402+20261223.d2e9c7f");
    assert!(
        novo > 316,
        "deve vencer o 316 publicado no índice da Pratilera: {novo}"
    );
    assert!(novo < 2_100_000_000, "teto do Android: {novo}");

    let seguinte = version_code("0.6.0-dev.403+20261224.aaaaaaa");
    assert!(seguinte > novo, "dev seguinte deve ser maior");
}

#[test]
fn version_code_rejeita_versao_invalida() {
    let script = repo_root().join("scripts/version-code.sh");
    assert!(script.exists(), "scripts/version-code.sh ausente");
    for invalida in ["lixo", "0.6.0-dev", "1.2", "0.6.0-dev.x"] {
        let output = Command::new("bash")
            .arg(&script)
            .arg(invalida)
            .output()
            .expect("falha ao executar scripts/version-code.sh");
        assert!(
            !output.status.success(),
            "versão inválida deve falhar (fail-fast): {invalida}"
        );
    }
}

#[test]
fn workflow_deploy_banca_exige_testes_e_todas_as_entregas() {
    // O elo transitivo do #290: se o deploy-banca afrouxar o `needs`,
    // o version-bump volta a poder andar sem teste verde ou sem
    // alguma das entregas — e a versão fantasma volta junto.
    let workflow = workflow_text();
    let job = job_section(&workflow, "deploy-banca");
    assert!(
        !job.is_empty(),
        "job deploy-banca ausente em .github/workflows/ci.yml"
    );
    assert!(
        job.contains("needs: [test, deploy-web, deploy-apk, deploy-server]"),
        "job deploy-banca sem o needs completo: [test, deploy-web, deploy-apk, deploy-server]"
    );
}
