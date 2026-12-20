use lauda_types::sieve::{fileinto_references, rename_fileinto_references};

const SCRIPT: &str = r#"require ["fileinto", "imap4flags"];

# rule:[Listas da Lumen]
if header :contains "list-id" "dev" {
    fileinto "Listas/Dev";
    stop;
}

# rule:[Projetos antigos]
if header :contains "from" "chefe@example.com" {
    fileinto "Projetos";
}

# disabled-rule:[Pasta morta]

if true {
    fileinto "Manual";
}
"#;

#[test]
fn test_references_exact_and_prefix() {
    assert_eq!(
        fileinto_references(SCRIPT, "Listas/Dev"),
        vec!["Listas da Lumen".to_string()]
    );
    // Prefixo: a pasta-mãe enxerga as referências das subpastas.
    assert_eq!(
        fileinto_references(SCRIPT, "Listas"),
        vec!["Listas da Lumen".to_string()]
    );
    assert_eq!(
        fileinto_references(SCRIPT, "Projetos"),
        vec!["Projetos antigos".to_string()]
    );
    // Semelhança textual sem fronteira de hierarquia NÃO casa.
    assert!(fileinto_references(SCRIPT, "Lis").is_empty());
    assert!(fileinto_references(SCRIPT, "Pro").is_empty());
    assert!(fileinto_references(SCRIPT, "Inexistente").is_empty());
}

#[test]
fn test_references_outside_rule_blocks_are_manual() {
    assert_eq!(
        fileinto_references(SCRIPT, "Manual"),
        vec!["(script manual)".to_string()]
    );
}

#[test]
fn test_rename_rewrites_exact_reference_and_preserves_rest() {
    let (new_script, updated) = rename_fileinto_references(SCRIPT, "Projetos", "Trabalho");
    assert_eq!(updated, vec!["Projetos antigos".to_string()]);
    assert!(new_script.contains("fileinto \"Trabalho\";"));
    assert!(!new_script.contains("fileinto \"Projetos\";"));
    // O resto do script fica byte a byte: comentários, regra desabilitada,
    // condições e o bloco manual não mudam.
    assert!(new_script.contains("# disabled-rule:[Pasta morta]"));
    assert!(new_script.contains("fileinto \"Listas/Dev\";"));
    assert!(new_script.contains("fileinto \"Manual\";"));
    assert!(new_script.contains("header :contains \"list-id\" \"dev\""));
}

#[test]
fn test_rename_rewrites_prefix_references() {
    let (new_script, updated) = rename_fileinto_references(SCRIPT, "Listas", "Coleções");
    assert_eq!(updated, vec!["Listas da Lumen".to_string()]);
    assert!(new_script.contains("fileinto \"Coleções/Dev\";"));
    assert!(!new_script.contains("\"Listas/Dev\""));
}

#[test]
fn test_rename_without_references_is_identity() {
    let (new_script, updated) = rename_fileinto_references(SCRIPT, "Nada", "Coisa");
    assert!(updated.is_empty());
    assert_eq!(new_script, SCRIPT);
}
