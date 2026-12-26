//! A aba do Cochicho existe na navegação do Lauda (lauda#272).

use lauda_client::ui::Screen;

#[test]
fn tela_do_cochicho_existe_e_e_distinta() {
    assert_eq!(format!("{:?}", Screen::Cochicho), "Cochicho");
    assert_ne!(Screen::Cochicho, Screen::Inbox);
    assert_ne!(Screen::Cochicho, Screen::Login);
}
