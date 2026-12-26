//! A política por casca (spec do lauda#273, decisão 2): o padrão
//! de credencial é o da §11.5 da spec de desenho, o pedido de
//! armazenamento persistente é o da §8.3, e a promessa de device
//! é a da §9 com o veredito do estudo de particionamento.

use cochicho_cascas::casca::{
    Casca, ContextoIframe, ModoBackend, PoliticaArmazenamento, PoliticaCredencial, PromessaDevice,
    declaracao_armazenamento, texto_confianca,
};

#[test]
fn credencial_embutida_nao_persiste_por_padrao() {
    // §11.5: em casca de terceiro, credencial gravada é
    // credencial entregue ao anfitrião.
    assert_eq!(
        Casca::EmbutidoInPage.politica_credencial(),
        PoliticaCredencial::NaoPersistir
    );
    assert_eq!(
        Casca::EmbutidoIframe.politica_credencial(),
        PoliticaCredencial::NaoPersistir
    );
}

#[test]
fn credencial_autonoma_e_declarada_pela_casca() {
    // §11.5: nas origens dela, o padrão é a sessão injetada ou o
    // login lembrado, conforme a casca declarar.
    assert_eq!(
        Casca::Autonoma.politica_credencial(),
        PoliticaCredencial::DeclaradaPelaCasca
    );
}

#[test]
fn armazenamento_persistente_tem_momento_por_casca() {
    // §8.3: a autônoma pede na abertura.
    assert_eq!(
        Casca::Autonoma.politica_armazenamento(),
        PoliticaArmazenamento::PedirNaAbertura
    );
    // Iframe: o estudo mediu que a concessão não troca o
    // balde do IndexedDB — o device vive na partição desde a
    // abertura, e é sobre ela que o pedido faz sentido.
    assert_eq!(
        Casca::EmbutidoIframe.politica_armazenamento(),
        PoliticaArmazenamento::PedirNaAbertura
    );
    // In-page: a origem é do anfitrião; a casca não pede.
    assert_eq!(
        Casca::EmbutidoInPage.politica_armazenamento(),
        PoliticaArmazenamento::NaoPedir
    );
}

#[test]
fn promessa_da_autonoma_e_um_device() {
    for contexto in [
        ContextoIframe::PrimeiraParte,
        ContextoIframe::TerceiroSemConcessao,
        ContextoIframe::TerceiroComConcessao,
    ] {
        assert_eq!(
            Casca::Autonoma.promessa_device(contexto),
            PromessaDevice::UmDevice
        );
    }
}

#[test]
fn promessa_in_page_e_um_device_por_anfitriao() {
    for contexto in [
        ContextoIframe::PrimeiraParte,
        ContextoIframe::TerceiroSemConcessao,
        ContextoIframe::TerceiroComConcessao,
    ] {
        assert_eq!(
            Casca::EmbutidoInPage.promessa_device(contexto),
            PromessaDevice::UmDevicePorAnfitriao
        );
    }
}

#[test]
fn promessa_iframe_segue_o_contexto_medido() {
    // O veredito do estudo (bancada do #273, Chromium): o
    // IndexedDB do iframe de terceiro é particionado por site
    // anfitrião, e a concessão da Storage Access API NÃO troca
    // o balde — ela concede cookies, não a origem. Um device só
    // vale em primeira parte.
    assert_eq!(
        Casca::EmbutidoIframe.promessa_device(ContextoIframe::PrimeiraParte),
        PromessaDevice::UmDevice
    );
    assert_eq!(
        Casca::EmbutidoIframe.promessa_device(ContextoIframe::TerceiroSemConcessao),
        PromessaDevice::UmDevicePorAnfitriao
    );
    assert_eq!(
        Casca::EmbutidoIframe.promessa_device(ContextoIframe::TerceiroComConcessao),
        PromessaDevice::UmDevicePorAnfitriao
    );
}

#[test]
fn texto_de_confianca_diz_o_modo_sem_esconder() {
    // §10: no direto embutido in-page, o anfitrião alcança o
    // texto claro e a chave — dito em voz alta.
    let in_page = texto_confianca(Casca::EmbutidoInPage, ModoBackend::Direto);
    assert!(in_page.contains("anfitrião"), "{in_page}");
    assert!(in_page.contains("chave"), "{in_page}");

    // No iframe, o anfitrião ganha a janela, não as chaves.
    let iframe = texto_confianca(Casca::EmbutidoIframe, ModoBackend::Direto);
    assert!(iframe.contains("janela"), "{iframe}");
    assert!(iframe.contains("origem do Cochicho"), "{iframe}");

    // No modo Sereno, quem cifra é o Sereno — em qualquer casca.
    for casca in [
        Casca::Autonoma,
        Casca::EmbutidoInPage,
        Casca::EmbutidoIframe,
    ] {
        let texto = texto_confianca(casca, ModoBackend::Sereno);
        assert!(texto.contains("Sereno"), "{texto}");
    }

    // Na autônoma direta, o device mora no navegador.
    let autonoma = texto_confianca(Casca::Autonoma, ModoBackend::Direto);
    assert!(autonoma.contains("navegador"), "{autonoma}");
}

#[test]
fn declaracao_de_armazenamento_nomeia_a_particao() {
    // Iframe sem concessão: a declaração diz que o device é
    // separado por site — ninguém promete "um device só".
    let particionado = declaracao_armazenamento(
        Casca::EmbutidoIframe,
        ContextoIframe::TerceiroSemConcessao,
    );
    assert!(particionado.contains("por site"), "{particionado}");
    assert!(particionado.contains("separado"), "{particionado}");

    // Com concessão, a declaração continua sendo a da partição:
    // o estudo mediu que a concessão não funde os devices.
    let concedido = declaracao_armazenamento(
        Casca::EmbutidoIframe,
        ContextoIframe::TerceiroComConcessao,
    );
    assert!(concedido.contains("por site"), "{concedido}");
    assert!(concedido.contains("separado"), "{concedido}");

    // Em primeira parte, a declaração é a da origem.
    let origem = declaracao_armazenamento(Casca::EmbutidoIframe, ContextoIframe::PrimeiraParte);
    assert!(origem.contains("origem do Cochicho"), "{origem}");

    // Autônoma: a declaração é a da origem, sempre.
    let autonoma = declaracao_armazenamento(Casca::Autonoma, ContextoIframe::PrimeiraParte);
    assert!(autonoma.contains("origem do Cochicho"), "{autonoma}");

    // In-page: o armazenamento é na casa do anfitrião.
    let in_page = declaracao_armazenamento(
        Casca::EmbutidoInPage,
        ContextoIframe::PrimeiraParte,
    );
    assert!(in_page.contains("anfitrião"), "{in_page}");
}
