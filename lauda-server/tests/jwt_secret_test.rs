//! Ticket #186: sem `LAUDA_JWT_SECRET`, o binário do servidor deve recusar
//! subir (falha fechada), com mensagem acionável e sem segredo no erro.

use std::process::Command;

#[test]
fn servidor_recusa_subir_sem_jwt_secret() {
    let output = Command::new(env!("CARGO_BIN_EXE_lauda-server"))
        .env_remove("LAUDA_JWT_SECRET")
        .env_remove("LAUDA_ALLOW_INSECURE_DEV_JWT_SECRET")
        // Sem maildir, cai no backend de demonstração; a recusa pelo segredo
        // acontece antes de qualquer bind.
        .env_remove("LAUDA_MAILDIR_PATH")
        .output()
        .expect("executa o binário lauda-server");

    assert!(
        !output.status.success(),
        "sem LAUDA_JWT_SECRET o servidor deveria falhar, status: {:?}",
        output.status
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("LAUDA_JWT_SECRET"),
        "a mensagem deve ser acionável e citar a variável; stderr: {stderr}"
    );
    assert!(
        !stderr.contains("lauda_default_development_secret"),
        "nenhum segredo literal pode aparecer; stderr: {stderr}"
    );
}

#[test]
fn resolucao_recusa_sem_variavel() {
    assert_eq!(
        lauda_server::config::resolve_jwt_secret(None, false),
        Err(lauda_server::config::JwtSecretError::Missing)
    );
}
