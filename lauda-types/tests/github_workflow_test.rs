//! Contrato da CI no GitHub (ticket #240) — ver
//! `docs/dev/ci-e-espelho-github.md`.
//!
//! Desde a migração completa, o workflow único e canônico é o
//! `.github/workflows/ci.yml`: os sete jobs (checks, o portão de
//! compilação Android do #256, bump e os quatro de publicação/deploy)
//! rodam no GitHub Actions, e não existe
//! `.forgejo/workflows/` — nenhum workflow roda no runner local.
//! Este teste trava esse desenho: arquivo único com todos os jobs,
//! guarda de `server_url` em todos, imagens herméticas do GHCR, e a
//! troca da fonte de crates do #217 (nada de `crates.2lp.in` no
//! `.cargo/config.toml`, que só respondia pela tailnet).

use std::fs;
use std::path::PathBuf;

fn raiz() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("lauda-types vive na raiz do workspace")
        .to_path_buf()
}

fn ler(rel: &str) -> String {
    let caminho = raiz().join(rel);
    fs::read_to_string(&caminho).unwrap_or_else(|_| panic!("{} deve existir", caminho.display()))
}

fn workflow() -> String {
    ler(".github/workflows/ci.yml")
}

#[test]
fn forgejo_workflows_foi_removido() {
    assert!(
        !raiz().join(".forgejo/workflows").exists(),
        ".forgejo/workflows não deve existir: nenhum workflow roda no runner local (#240)"
    );
}

#[test]
fn workflow_unico_tem_os_sete_jobs() {
    let workflow = workflow();
    for job in [
        "  test:",
        "  android-compile:",
        "  version-bump:",
        "  deploy-web:",
        "  deploy-banca:",
        "  deploy-apk:",
        "  deploy-server:",
    ] {
        assert!(
            workflow.contains(job),
            "workflow único deve declarar o job: {job}"
        );
    }
}

#[test]
fn workflow_usa_imagens_hermeticas_do_ghcr() {
    let workflow = workflow();
    for imagem in [
        "ghcr.io/lumenpink/gost-ci-wasm:latest",
        "ghcr.io/lumenpink/gost-ci-cross:latest",
        "ghcr.io/lumenpink/gost-ci-android:latest",
    ] {
        assert!(
            workflow.contains(imagem),
            "workflow deve ler a imagem hermética do GHCR: {imagem}"
        );
    }
    assert!(
        !workflow.contains("gambi.2lp.in/lumen/gost-ci"),
        "workflow não deve apontar pro registro local da Gambi"
    );
}

#[test]
fn todos_os_jobs_tem_guarda_de_server_url() {
    let workflow = workflow();
    let guardas = workflow
        .matches("if: github.server_url == 'https://github.com'")
        .count();
    assert!(
        guardas >= 7,
        "cada um dos sete jobs precisa da guarda de server_url (encontradas: {guardas})"
    );
}

#[test]
fn gatilhos_cobrem_push_de_branch_pull_request_e_dispatch() {
    let workflow = workflow();
    for gatilho in ["workflow_dispatch:", "pull_request:", "push:"] {
        assert!(
            workflow.contains(gatilho),
            "workflow sem o gatilho: {gatilho}"
        );
    }
    assert!(
        workflow.contains("branches: [\"**\"]"),
        "push deve cobrir todas as branches: é ele que dá check à branch de PR espelhada"
    );
    assert!(
        workflow.contains("tags: [\"v*\"]"),
        "push deve cobrir as tags de release"
    );
}

#[test]
fn job_test_contem_os_checks() {
    let workflow = workflow();
    for comando in [
        "sync-version-manifests",
        "cargo fmt --check",
        "cargo clippy --workspace -- -D warnings",
        "cargo test --workspace",
        "audit_cd_workflow",
        "test-apk-metadata",
    ] {
        assert!(
            workflow.contains(comando),
            "workflow sem o check: {comando}"
        );
    }
}

#[test]
fn jobs_de_conteiner_registram_safe_directory() {
    let workflow = workflow();
    let registros = workflow
        .matches("git config --global --add safe.directory \"$GITHUB_WORKSPACE\"")
        .count();
    assert!(
        registros >= 5,
        "os cinco jobs de contêiner precisam registrar o safe.directory (encontrados: {registros})"
    );
}

#[test]
fn registro_gambi_nos_dois_cargo_homes() {
    let workflow = workflow();
    assert!(
        workflow.contains("\"$HOME/.cargo/config.toml\""),
        "registro gambi deve ser gravado em $HOME/.cargo (armadilha quati#26)"
    );
    assert!(
        workflow.contains("\"$CARGO_HOME/config.toml\""),
        "registro gambi deve ser gravado em $CARGO_HOME (armadilha quati#26)"
    );
    assert!(
        workflow.contains("sparse+https://gambi.2lp.in/api/packages/lumen/cargo/"),
        "registro gambi deve apontar pro índice da Gambi, sem token"
    );
}

#[test]
fn workflow_nao_junta_no_proxy_e_no_proxy_maiusculo() {
    let workflow = workflow();
    assert!(
        workflow.contains("no_proxy:"),
        "workflow deve manter o no_proxy minúsculo"
    );
    assert!(
        !workflow.contains("NO_PROXY"),
        "GitHub rejeita o workflow com no_proxy e NO_PROXY no mesmo mapa env"
    );
}

#[test]
fn version_bump_aponta_pra_forja_e_nao_pro_github() {
    let workflow = workflow();
    assert!(
        workflow.contains("https://gambi.2lp.in/api/v1"),
        "version-bump deve falar com a API da forja pelo endereço constante"
    );
    assert!(
        workflow.contains("/repos/lumen/lauda"),
        "version-bump deve mirar o repo da forja (lumen/lauda), não o espelho"
    );
    assert!(
        workflow.contains("remote add forge"),
        "version-bump deve empurrar a branch de bump pra forja por remote próprio"
    );
}

/// Extrai a seção de um job (indentação de 2 espaços em `jobs:`; a
/// seção vai até o próximo job no mesmo nível).
fn secao_do_job(workflow: &str, job: &str) -> String {
    let marcador = format!("  {job}:");
    let mut dentro = false;
    let mut secao = String::new();
    for linha in workflow.lines() {
        if linha.starts_with(&marcador) {
            dentro = true;
        } else if dentro
            && linha.starts_with("  ")
            && !linha.starts_with("   ")
            && linha.trim_end().ends_with(':')
        {
            break;
        }
        if dentro {
            secao.push_str(linha);
            secao.push('\n');
        }
    }
    secao
}

#[test]
fn job_android_compile_eh_o_portao_de_compilacao_do_kotlin() {
    // Lacuna do #256: até aqui nenhum passo do portão de PR compilava
    // o Kotlin Android, e um .kt com referência não resolvida (código
    // do #238) mergeou verde e só quebrou no deploy-apk da main. O
    // job android-compile roda o mesmo empacotamento do deploy-apk
    // em qualquer branch, antes do merge.
    let workflow = workflow();
    let job = secao_do_job(&workflow, "android-compile");
    assert!(
        !job.is_empty(),
        "job android-compile ausente em .github/workflows/ci.yml (#256)"
    );
    assert!(
        job.contains("ghcr.io/lumenpink/gost-ci-android:latest"),
        "android-compile deve rodar na imagem hermética com o toolchain Android"
    );
    assert!(
        job.contains("if: github.server_url == 'https://github.com'"),
        "android-compile precisa da guarda de server_url"
    );
    assert!(
        !job.contains("refs/heads/main"),
        "android-compile é portão de PR: não pode ser travado na main"
    );
    assert!(
        job.contains("package-all.sh --apk"),
        "android-compile deve compilar pelo caminho real (package-all.sh --apk, o mesmo do deploy-apk)"
    );
    assert!(
        job.contains("git config --global --add safe.directory \"$GITHUB_WORKSPACE\""),
        "android-compile precisa registrar o safe.directory (job de contêiner)"
    );
}

#[test]
fn deploy_apk_nao_exige_keystore_real() {
    // Correção do #253: a assinatura final do APK é do Kombinat na
    // entrega (Pratilera); a keystore real não vai pro GitHub e o
    // build entrega o APK com a assinatura descartável do pipeline
    // (CN=Android Debug), que a delivery re-assina com a chave da
    // fábrica (kombinat#75).
    let workflow = workflow();
    assert!(
        !workflow.contains("LAUDA_KEYSTORE_B64"),
        "deploy-apk não deve ler o secret LAUDA_KEYSTORE_B64: a keystore real não vai pro GitHub (#253)"
    );
    assert!(
        !workflow.contains("LAUDA_KEYSTORE_PROPS_B64"),
        "deploy-apk não deve ler o secret LAUDA_KEYSTORE_PROPS_B64: a keystore real não vai pro GitHub (#253)"
    );
    assert!(
        !workflow.contains("in_twolp_release.keystore"),
        "deploy-apk não deve materializar a keystore canônica no runner do GitHub (#253)"
    );
    assert!(
        workflow.contains("  deploy-apk:"),
        "o job deploy-apk continua existindo no workflow único"
    );
    assert!(
        workflow.contains("package-all.sh --apk"),
        "deploy-apk deve seguir empacotando o APK via package-all.sh --apk"
    );
}

#[test]
fn fonte_de_crates_sem_registro_soberano() {
    let config = ler(".cargo/config.toml");
    assert!(
        !config.contains("crates.2lp.in"),
        "crates.2lp.in só responde pela tailnet e não pode ser fonte de crates"
    );
    assert!(
        !config.contains("replace-with"),
        "source replacement do crates.io foi aposentado no ticket #217"
    );
    assert!(
        config.contains("[registries.gambi]"),
        "registro gambi deve permanecer definido no .cargo/config.toml"
    );
}
