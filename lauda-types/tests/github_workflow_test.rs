//! Contrato do espelho de checks no GitHub (ticket #217, onda 2 da CI
//! externa) — ver `docs/dev/ci-e-espelho-github.md`.
//!
//! Trava a equivalência entre o workflow canônico
//! (`.forgejo/workflows/ci.yml`) e o espelho
//! (`.github/workflows/ci.yml`): o espelho contém só os checks do job
//! `test`, nas imagens herméticas vindas do GHCR, com a guarda de
//! `server_url`, sem segredos e sem nenhum passo de publicação. Trava
//! também a troca da fonte de crates: nada de `crates.2lp.in` no
//! `.cargo/config.toml` (o registro soberano só responde pela tailnet).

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

fn canonico() -> String {
    ler(".forgejo/workflows/ci.yml")
}

fn espelho() -> String {
    ler(".github/workflows/ci.yml")
}

#[test]
fn espelho_usa_imagem_hermetica_do_ghcr() {
    let espelho = espelho();
    assert!(
        espelho.contains("ghcr.io/lumenpink/gost-ci-wasm:latest"),
        "espelho deve usar a imagem gost-ci-wasm do GHCR"
    );
    assert!(
        !espelho.contains("gambi.2lp.in/lumen/gost-ci"),
        "espelho não deve apontar pro registro local da Gambi"
    );
}

#[test]
fn canonico_usa_imagens_hermeticas_do_ghcr() {
    let canonico = canonico();
    for imagem in [
        "ghcr.io/lumenpink/gost-ci-wasm:latest",
        "ghcr.io/lumenpink/gost-ci-cross:latest",
        "ghcr.io/lumenpink/gost-ci-android:latest",
    ] {
        assert!(
            canonico.contains(imagem),
            "workflow canônico deve ler a imagem do GHCR: {imagem}"
        );
    }
    assert!(
        !canonico.contains("gambi.2lp.in/lumen/gost-ci"),
        "workflow canônico não deve apontar pro registro local da Gambi"
    );
}

#[test]
fn espelho_tem_guarda_de_server_url() {
    assert!(
        espelho().contains("if: github.server_url == 'https://github.com'"),
        "job do espelho precisa da guarda contra o fallback da Forgejo"
    );
}

#[test]
fn espelho_registra_safe_directory_pro_git_do_conteiner() {
    assert!(
        espelho().contains("git config --global --add safe.directory \"$GITHUB_WORKSPACE\""),
        "job em contêiner precisa registrar o safe.directory após o checkout"
    );
}

#[test]
fn espelho_registra_registro_gambi_nos_dois_cargo_homes() {
    let espelho = espelho();
    assert!(
        espelho.contains("\"$HOME/.cargo/config.toml\""),
        "registro gambi deve ser gravado em $HOME/.cargo (armadilha quati#26)"
    );
    assert!(
        espelho.contains("\"$CARGO_HOME/config.toml\""),
        "registro gambi deve ser gravado em $CARGO_HOME (armadilha quati#26)"
    );
    assert!(
        espelho.contains("sparse+https://gambi.2lp.in/api/packages/lumen/cargo/"),
        "registro gambi deve apontar pro índice da Gambi, sem token"
    );
}

#[test]
fn espelho_contem_so_os_checks_do_canonico() {
    let espelho = espelho();
    for comando in [
        "sync-version-manifests",
        "cargo fmt --check",
        "cargo clippy --workspace -- -D warnings",
        "cargo test --workspace",
        "audit_cd_workflow",
        "test-apk-metadata",
    ] {
        assert!(espelho.contains(comando), "espelho sem o check: {comando}");
    }
}

#[test]
fn espelho_nao_publica_nem_usa_segredos() {
    let espelho = espelho();
    for proibido in [
        "secrets.",
        "deploy-web",
        "deploy-banca",
        "deploy-apk",
        "deploy-server",
        "cccp package upload",
        "docker push",
        "docker login",
    ] {
        assert!(
            !espelho.contains(proibido),
            "espelho não deve conter publicação/segredo: {proibido}"
        );
    }
}

#[test]
fn espelho_nao_junta_no_proxy_e_no_proxy_maiusculo() {
    let espelho = espelho();
    assert!(
        espelho.contains("no_proxy:"),
        "espelho deve manter o no_proxy minúsculo"
    );
    assert!(
        !espelho.contains("NO_PROXY:"),
        "GitHub rejeita o workflow com no_proxy e NO_PROXY no mesmo mapa env"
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
