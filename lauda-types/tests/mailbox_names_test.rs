use lauda_types::mailbox::{is_special_mailbox, validate_mailbox_name};

#[test]
fn test_validate_accepts_plain_and_nested_names() {
    for name in [
        "Projetos",
        "Listas/Revistas",
        "Projetos 2027",
        "A/B/C",
        "Cartas/Sent", // segmento de subpasta com nome de papel é pasta comum
        "Família",     // unicode é bem-vindo
    ] {
        assert!(
            validate_mailbox_name(name).is_ok(),
            "nome deveria ser válido: {name:?} -> {:?}",
            validate_mailbox_name(name)
        );
    }
}

#[test]
fn test_validate_rejects_malformed_names() {
    for name in [
        "",
        "   ",
        "Projetos/",
        "/Projetos",
        "Projetos//Sub",
        "Com.Ponto",
        "Listas/Com.Ponto",
        ".",
        "..",
        "Projetos/..",
        "Aspas\"x",
        "Barra\\x",
        "Projetos /Sub", // espaço no fim do segmento
        "Projetos/ Sub", // espaço no início do segmento
        "Sino\u{7}Aqui", // caractere de controle
    ] {
        assert!(
            validate_mailbox_name(name).is_err(),
            "nome deveria ser inválido: {name:?}"
        );
    }
}

#[test]
fn test_validate_rejects_overlong_names() {
    let long = "a".repeat(129);
    assert!(validate_mailbox_name(&long).is_err());
    let ok = "a".repeat(128);
    assert!(validate_mailbox_name(&ok).is_ok());
}

#[test]
fn test_validate_rejects_special_names() {
    for name in [
        "INBOX", "Sent", "sent", "DRAFTS", "Trash", "Junk", "Spam", "Archive", "All",
    ] {
        assert!(
            validate_mailbox_name(name).is_err(),
            "nome reservado deveria ser recusado na validação: {name}"
        );
    }
}

#[test]
fn test_is_special_mailbox() {
    for name in [
        "INBOX", "inbox", "Sent", "Drafts", "Trash", "Junk", "Spam", "Archive", "All",
    ] {
        assert!(is_special_mailbox(name), "{name} deveria ser especial");
    }
    for name in ["Projetos", "Cartas/Sent", "Listas", "All/Projetos"] {
        assert!(!is_special_mailbox(name), "{name} não deveria ser especial");
    }
}
