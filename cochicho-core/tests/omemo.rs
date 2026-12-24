//! Suíte do device OMEMO local (lauda#270): cripto de verdade
//! entre devices de verdade sobre o `StoreMemoria`, no roteiro
//! do spike (lauda#228) — nada de dublê de cripto. O plano de
//! teste é o da spec de implementação
//! (`docs/specs/270-device-omemo-local-spec.md`).

use base64::Engine;
use base64::engine::general_purpose::STANDARD as Base64;
use cochicho_core::omemo::ParDispositivo;
use cochicho_core::omemo::pep::{self, ErroPublicacao};
use cochicho_core::{Confianca, DispositivoOmemo, ErroOmemo, StoreMemoria};
use jid::BareJid;
use minidom::Element;

const ALICE: &str = "alice@lumen.pink";
const BOB: &str = "bob@lumen.pink";
const CAROL: &str = "carol@lumen.pink";
const DAVE: &str = "dave@lumen.pink";

fn jid(texto: &str) -> BareJid {
    texto.parse().expect("jid de teste válido")
}

fn elemento(xml: &str) -> Element {
    xml.parse().expect("xml de teste válido")
}

/// Um device novo na conta e com o id dados, sobre um store
/// próprio — devolve o device e o store (que os testes de
/// restart reusam).
fn novo_device(conta: &str, id: u32) -> (DispositivoOmemo, StoreMemoria) {
    let store = StoreMemoria::novo();
    let device = DispositivoOmemo::abrir(jid(conta), Some(id), Box::new(store.clone()))
        .expect("abrir device de teste");
    (device, store)
}

/// O payload `<list>` de uma devicelist com os ids dados.
fn lista(ids: &[u32]) -> Element {
    let devices: String = ids.iter().map(|i| format!("<device id='{i}'/>")).collect();
    elemento(&format!(
        "<list xmlns='{}'>{devices}</list>",
        pep::NS_AXOLOTL
    ))
}

/// Dois bundles são o mesmo bundle se a signedPreKey (id e
/// chave), a identityKey e o conjunto de prekeys são idênticos.
/// A `signedPreKeySignature` fica fora da comparação de bytes:
/// o XEdDSA da dziber assina com nonce aleatório, então os bytes
/// da assinatura mudam a cada montagem mesmo sem nada mudar no
/// estado — quem prova que ela é a mesma assinatura é a
/// verificação criptográfica (`assinatura_do_bundle_confere`).
fn bundles_equivalentes(a: &Element, b: &Element) -> bool {
    let filho = |el: &Element, nome: &str| el.get_child(nome, pep::NS_AXOLOTL).cloned();
    let spk = |el: &Element| {
        filho(el, "signedPreKeyPublic")
            .map(|s| (s.attr("signedPreKeyId").map(str::to_owned), s.text()))
    };
    let ik = |el: &Element| filho(el, "identityKey").map(|s| s.text());
    let prekeys = |el: &Element| {
        filho(el, "prekeys").map(|p| {
            let mut lista: Vec<(String, String)> = p
                .children()
                .map(|pk| {
                    (
                        pk.attr("preKeyId").unwrap_or_default().to_owned(),
                        pk.text(),
                    )
                })
                .collect();
            lista.sort();
            lista
        })
    };
    spk(a) == spk(b) && ik(a) == ik(b) && prekeys(a) == prekeys(b)
}

/// A `signedPreKeySignature` de um bundle verifica, pela
/// XEdDSA, contra a identityKey do próprio bundle — a prova de
/// que o bundle reaberto assina com a mesma identidade.
fn assinatura_do_bundle_confere(bundle: &Element) -> bool {
    use xeddsa::Verify;
    use xeddsa::xed25519::PublicKey as ChaveXeddsa;

    let texto_filho = |nome: &str| -> Option<String> {
        bundle.get_child(nome, pep::NS_AXOLOTL).map(|el| el.text())
    };
    let (Some(spk_txt), Some(ik_txt), Some(sig_txt)) = (
        texto_filho("signedPreKeyPublic"),
        texto_filho("identityKey"),
        texto_filho("signedPreKeySignature"),
    ) else {
        return false;
    };
    let Ok(spk) = Base64.decode(spk_txt) else {
        return false;
    };
    let Ok(ik_prefixed) = Base64.decode(ik_txt) else {
        return false;
    };
    let Ok(sig) = Base64.decode(sig_txt) else {
        return false;
    };
    let ik: [u8; 32] = match ik_prefixed.as_slice() {
        [0x05, resto @ ..] => match resto.try_into() {
            Ok(bytes) => bytes,
            Err(_) => return false,
        },
        _ => return false,
    };
    let Ok(assinatura): Result<[u8; 64], _> = sig.as_slice().try_into() else {
        return false;
    };
    ChaveXeddsa(ik).verify(&spk, &assinatura).is_ok()
}

/// Os `rid`s das `<key>` do header OMEMO de uma stanza.
fn rids(stanza: &Element) -> Vec<u32> {
    let enc = stanza
        .get_child("encrypted", pep::NS_AXOLOTL)
        .expect("stanza com <encrypted>");
    let header = enc
        .get_child("header", pep::NS_AXOLOTL)
        .expect("<encrypted> com <header>");
    let mut ids: Vec<u32> = header
        .children()
        .filter(|c| c.name() == "key")
        .filter_map(|k| k.attr("rid").and_then(|r| r.parse().ok()))
        .collect();
    ids.sort_unstable();
    ids
}

/// Se alguma `<key>` da stanza é de abertura de sessão (`kex`).
fn tem_kex(stanza: &Element) -> bool {
    let enc = stanza
        .get_child("encrypted", pep::NS_AXOLOTL)
        .expect("stanza com <encrypted>");
    let header = enc
        .get_child("header", pep::NS_AXOLOTL)
        .expect("<encrypted> com <header>");
    header
        .children()
        .filter(|c| c.name() == "key")
        .any(|k| k.attr("prekey") == Some("true"))
}

#[test]
fn nascimento_id_fingerprint_e_bundle() {
    let (device, _store) = novo_device(ALICE, 11111);
    assert_eq!(device.device_id(), 11111);
    assert_eq!(device.nosso_jid(), &jid(ALICE));

    // Fingerprint: 64 hex em 8 grupos de 8, separados por espaço.
    let fp = device.fingerprint_proprio();
    let texto = fp.texto();
    let grupos: Vec<&str> = texto.split(' ').collect();
    assert_eq!(grupos.len(), 8, "fingerprint em 8 grupos: {texto}");
    assert!(
        grupos
            .iter()
            .all(|g| g.len() == 8 && g.chars().all(|c| c.is_ascii_hexdigit())),
        "cada grupo com 8 hex: {texto}"
    );

    // O bundle próprio faz parse e a chave de identidade dele é a
    // do fingerprint (o base64 do bundle carrega o prefixo 0x05).
    let bundle = device.bundle_proprio().expect("bundle próprio");
    assert_eq!(bundle.name(), "bundle");
    assert_eq!(bundle.ns(), pep::NS_AXOLOTL);
    let ik_b64 = bundle
        .get_child("identityKey", pep::NS_AXOLOTL)
        .expect("bundle com identityKey")
        .text();
    let ik = Base64.decode(ik_b64).expect("identityKey em base64");
    let ik_sem_prefixo: &[u8] = if ik.len() == 33 && ik[0] == 0x05 {
        &ik[1..]
    } else {
        &ik
    };
    assert_eq!(ik_sem_prefixo, fp.bytes().as_slice());
    let prekeys = bundle
        .get_child("prekeys", pep::NS_AXOLOTL)
        .expect("bundle com prekeys");
    assert!(prekeys.children().count() > 0, "bundle publica prekeys");
}

#[test]
fn ciclo_local_dois_devices() {
    let (mut alice, _sa) = novo_device(ALICE, 11111);
    let (mut bob, _sb) = novo_device(BOB, 22222);

    alice
        .registrar_devicelist(&jid(BOB), &lista(&[22222]))
        .unwrap();
    alice
        .registrar_bundle(&jid(BOB), 22222, &bob.bundle_proprio().unwrap())
        .unwrap();

    // Primeira mensagem: abertura de sessão (kex).
    let (stanza1, cobertura) = alice
        .cifrar(&jid(BOB), "primeira mensagem omemo do cochicho", "c1")
        .unwrap();
    assert!(tem_kex(&stanza1), "a primeira mensagem abre sessão");
    assert_eq!(cobertura.contato, vec![22222]);
    assert!(cobertura.sem_sessao.is_empty());
    let texto1 = bob.decifrar(&jid(ALICE), &stanza1).unwrap();
    assert_eq!(texto1, "primeira mensagem omemo do cochicho");

    // A resposta NÃO busca o bundle do remetente (recusa §13.9 da
    // spec de desenho): a sessão criada pela PreKeyMessage é o
    // caminho; a devicelist registrada é só estado local com o
    // device vindo do sid do header.
    bob.registrar_devicelist(&jid(ALICE), &lista(&[11111]))
        .unwrap();
    let (stanza2, _) = bob.cifrar(&jid(ALICE), "resposta do bob", "c2").unwrap();
    let texto2 = alice.decifrar(&jid(BOB), &stanza2).unwrap();
    assert_eq!(texto2, "resposta do bob");

    // Segunda mensagem da Alice: ratchet puro, sem kex.
    let (stanza3, _) = alice
        .cifrar(&jid(BOB), "segunda: o ratchet avancou", "c3")
        .unwrap();
    assert!(!tem_kex(&stanza3), "a segunda mensagem é ratchet puro");
    let texto3 = bob.decifrar(&jid(ALICE), &stanza3).unwrap();
    assert_eq!(texto3, "segunda: o ratchet avancou");
}

#[test]
fn fan_out_multi_device() {
    let (mut alice1, _sa1) = novo_device(ALICE, 11111);
    let (mut alice2, _sa2) = novo_device(ALICE, 11112);
    let (mut bob1, _sb1) = novo_device(BOB, 22221);
    let (mut bob2, _sb2) = novo_device(BOB, 22222);

    alice1
        .registrar_devicelist(&jid(BOB), &lista(&[22221, 22222]))
        .unwrap();
    alice1
        .registrar_bundle(&jid(BOB), 22221, &bob1.bundle_proprio().unwrap())
        .unwrap();
    alice1
        .registrar_bundle(&jid(BOB), 22222, &bob2.bundle_proprio().unwrap())
        .unwrap();
    // O outro device da própria conta também é destino de fan-out.
    alice1
        .registrar_devicelist(&jid(ALICE), &lista(&[11111, 11112]))
        .unwrap();
    alice1
        .registrar_bundle(&jid(ALICE), 11112, &alice2.bundle_proprio().unwrap())
        .unwrap();

    let (stanza, cobertura) = alice1.cifrar(&jid(BOB), "oi pra todo mundo", "f1").unwrap();
    assert_eq!(
        rids(&stanza),
        vec![11112, 22221, 22222],
        "chaves pros dois devices do bob e pro outro device da alice — e não pro próprio"
    );
    assert_eq!(cobertura.contato, vec![22221, 22222]);
    assert_eq!(cobertura.proprios, vec![11112]);
    assert!(cobertura.sem_sessao.is_empty());

    assert_eq!(
        bob1.decifrar(&jid(ALICE), &stanza).unwrap(),
        "oi pra todo mundo"
    );
    assert_eq!(
        bob2.decifrar(&jid(ALICE), &stanza).unwrap(),
        "oi pra todo mundo"
    );
    assert_eq!(
        alice2.decifrar(&jid(ALICE), &stanza).unwrap(),
        "oi pra todo mundo",
        "a cópia pro outro device da conta decifra (carbon)"
    );
}

#[test]
fn restart_mecanico_bundle_identico_e_sessao_viva() {
    let store_alice = StoreMemoria::novo();
    let mut alice =
        DispositivoOmemo::abrir(jid(ALICE), Some(11111), Box::new(store_alice.clone())).unwrap();
    let (mut bob, _sb) = novo_device(BOB, 22222);

    // O Bob cifra pra Alice: a decifragem consome uma prekey dela
    // e faz nascer a sessão dos dois lados.
    bob.registrar_devicelist(&jid(ALICE), &lista(&[11111]))
        .unwrap();
    bob.registrar_bundle(&jid(ALICE), 11111, &alice.bundle_proprio().unwrap())
        .unwrap();
    let (s1, _) = bob.cifrar(&jid(ALICE), "antes do restart", "r1").unwrap();
    alice
        .registrar_devicelist(&jid(BOB), &lista(&[22222]))
        .unwrap();
    assert_eq!(alice.decifrar(&jid(BOB), &s1).unwrap(), "antes do restart");

    // Confiança marcada à mão, pra provar que ela também persiste.
    alice
        .definir_confianca(&jid(BOB), 22222, Confianca::Recusado)
        .unwrap();

    // Uma terceira conta com quem a Alice NÃO tem sessão: só a
    // devicelist anunciada e o bundle em cache. É o caso que
    // distingue a carga da devicelist e do cache de bundles da
    // união com as sessões (a mutação da ph7 mostrou que, com
    // sessão existente, a união escondia uma carga vazia).
    let (mut carol, _sc) = novo_device(CAROL, 33333);
    alice
        .registrar_devicelist(&jid(CAROL), &lista(&[33333]))
        .unwrap();
    alice
        .registrar_bundle(&jid(CAROL), 33333, &carol.bundle_proprio().unwrap())
        .unwrap();

    let id_antes = alice.device_id();
    let fp_antes = alice.fingerprint_proprio();
    let bundle_antes = alice.bundle_proprio().unwrap();

    // Destrói o contexto: só o store sobrevive.
    drop(alice);
    let mut alice2 = DispositivoOmemo::abrir(jid(ALICE), None, Box::new(store_alice.clone()))
        .expect("reabrir do mesmo store");

    assert_eq!(alice2.device_id(), id_antes, "o device id é o da conta");
    assert_eq!(alice2.fingerprint_proprio(), fp_antes);
    let bundle_depois = alice2.bundle_proprio().unwrap();
    assert!(
        bundles_equivalentes(&bundle_antes, &bundle_depois),
        "o bundle reaberto é o mesmo: mesma signedPreKey, mesma identityKey \
         e o mesmo conjunto de prekeys (a consumida não volta, nenhuma se perde)"
    );
    // A assinatura XEdDSA é aleatorizada: os bytes mudam a cada
    // `self_bundle()`, então a equivalência se prova verificando
    // a assinatura nova contra a chave de identidade.
    assert!(
        assinatura_do_bundle_confere(&bundle_depois),
        "a assinatura do bundle reaberto verifica contra a identityKey dele"
    );
    assert_eq!(
        alice2.confianca(&jid(BOB), 22222),
        Some(Confianca::Recusado),
        "a confiança marcada sobrevive ao restart"
    );

    // A sessão sobreviveu: a próxima mensagem do Bob é ratchet
    // puro e decifra no device reaberto…
    let (s2, _) = bob.cifrar(&jid(ALICE), "depois do restart", "r2").unwrap();
    assert!(!tem_kex(&s2), "a sessão continuou: sem novo kex");
    assert_eq!(
        alice2.decifrar(&jid(BOB), &s2).unwrap(),
        "depois do restart"
    );

    // …e o device reaberto cifra de volta na mesma sessão.
    let (s3, _) = alice2
        .cifrar(&jid(BOB), "resposta apos restart", "r3")
        .unwrap();
    assert_eq!(
        bob.decifrar(&jid(ALICE), &s3).unwrap(),
        "resposta apos restart"
    );

    // A devicelist da Carol — sem sessão que a sustente — voltou
    // da persistência, exata.
    assert_eq!(
        alice2.dispositivos_conhecidos(&jid(CAROL)),
        vec![33333],
        "a devicelist persistida sobrevive ao restart sem sessão por trás"
    );
    // E o bundle dela continuava em cache: a primeira cifra pra
    // Carol depois do restart nasce do bundle (kex novo), sem
    // ninguém re-registrar nada.
    let (s4, _) = alice2
        .cifrar(&jid(CAROL), "oi depois do restart", "r4")
        .unwrap();
    assert!(
        tem_kex(&s4),
        "sem sessão prévia, a cifra usa o bundle em cache"
    );
    assert_eq!(
        carol.decifrar(&jid(ALICE), &s4).unwrap(),
        "oi depois do restart"
    );
}

#[test]
fn recusas_nomeadas() {
    let (mut carol, _sc) = novo_device(CAROL, 33333);

    // Sem nenhum device conhecido do destinatário.
    let erro = carol.cifrar(&jid(DAVE), "oi", "x1").unwrap_err();
    assert_eq!(erro, ErroOmemo::SemDispositivos(jid(DAVE)));

    // Device conhecido, mas sem sessão: a cifra não sai e o erro
    // nomeia o faltante.
    carol
        .registrar_devicelist(&jid(DAVE), &lista(&[44444]))
        .unwrap();
    let erro = carol.cifrar(&jid(DAVE), "oi", "x2").unwrap_err();
    assert_eq!(
        erro,
        ErroOmemo::SemSessao(vec![ParDispositivo {
            jid: jid(DAVE),
            device_id: 44444,
        }])
    );

    // Mensagem cifrada pra outro device: sem chave pra este.
    let (mut alice, _sa) = novo_device(ALICE, 11111);
    let (bob, _sb) = novo_device(BOB, 22222);
    alice
        .registrar_devicelist(&jid(BOB), &lista(&[22222]))
        .unwrap();
    alice
        .registrar_bundle(&jid(BOB), 22222, &bob.bundle_proprio().unwrap())
        .unwrap();
    let (stanza, _) = alice.cifrar(&jid(BOB), "so pro bob", "x3").unwrap();
    let erro = carol.decifrar(&jid(ALICE), &stanza).unwrap_err();
    assert_eq!(erro, ErroOmemo::SemChavePraEsteDevice);

    // Elemento sem <encrypted>: formato inválido.
    let sem_omemo = elemento("<message xmlns='jabber:client'><body>oi</body></message>");
    let erro = carol.decifrar(&jid(ALICE), &sem_omemo).unwrap_err();
    assert!(
        matches!(erro, ErroOmemo::FormatoInvalido(_)),
        "esperava FormatoInvalido, veio {erro:?}"
    );

    // Bundle malformado no registro: formato inválido.
    let bundle_vazio = elemento(&format!("<bundle xmlns='{}'/>", pep::NS_AXOLOTL));
    let erro = carol
        .registrar_bundle(&jid(DAVE), 44444, &bundle_vazio)
        .unwrap_err();
    assert!(
        matches!(erro, ErroOmemo::FormatoInvalido(_)),
        "esperava FormatoInvalido, veio {erro:?}"
    );
}

#[test]
fn dispositivos_sem_sessao_some_depois_do_bundle() {
    let (mut alice, _sa) = novo_device(ALICE, 11111);
    let (bob, _sb) = novo_device(BOB, 22222);

    alice
        .registrar_devicelist(&jid(BOB), &lista(&[22222]))
        .unwrap();
    assert_eq!(alice.dispositivos_conhecidos(&jid(BOB)), vec![22222]);
    assert_eq!(alice.dispositivos_sem_sessao(&jid(BOB)), vec![22222]);

    alice
        .registrar_bundle(&jid(BOB), 22222, &bob.bundle_proprio().unwrap())
        .unwrap();
    assert_eq!(
        alice.dispositivos_sem_sessao(&jid(BOB)),
        Vec::<u32>::new(),
        "com a sessão aberta, nada falta"
    );
}

#[test]
fn confianca_e_fingerprint_de_contato() {
    let (mut alice, _sa) = novo_device(ALICE, 11111);
    let (bob, _sb) = novo_device(BOB, 22222);

    // Sem bundle registrado, não há fingerprint conhecido.
    assert_eq!(alice.fingerprint(&jid(BOB), 22222), None);

    alice
        .registrar_devicelist(&jid(BOB), &lista(&[22222]))
        .unwrap();
    // O update_device_list da dziber aceita tudo (TOFU da crate,
    // decisão 8 da spec): device de devicelist entra Verificado.
    assert_eq!(
        alice.confianca(&jid(BOB), 22222),
        Some(Confianca::Verificado)
    );

    alice
        .registrar_bundle(&jid(BOB), 22222, &bob.bundle_proprio().unwrap())
        .unwrap();
    assert_eq!(
        alice.fingerprint(&jid(BOB), 22222),
        Some(bob.fingerprint_proprio()),
        "o fingerprint do contato é o da chave de identidade do bundle"
    );

    alice
        .definir_confianca(&jid(BOB), 22222, Confianca::Indeciso)
        .unwrap();
    assert_eq!(alice.confianca(&jid(BOB), 22222), Some(Confianca::Indeciso));
    alice
        .definir_confianca(&jid(BOB), 22222, Confianca::Recusado)
        .unwrap();
    assert_eq!(alice.confianca(&jid(BOB), 22222), Some(Confianca::Recusado));

    // A consulta é pelo par (jid, device): mesmo jid com outro
    // device, ou outro jid com o mesmo device, não acham a
    // entrada (a mutação da ph7 trocou o && do par por || e
    // ninguém via).
    assert_eq!(alice.confianca(&jid(BOB), 99999), None);
    assert_eq!(alice.confianca(&jid(CAROL), 22222), None);
}

#[test]
fn formas_pep() {
    // Publish da devicelist: nó, item current e as publish-options
    // provadas ao vivo.
    let publish = pep::publicar_devicelist(&[11111, 22222]);
    assert_eq!(publish.name(), "pubsub");
    assert_eq!(publish.ns(), pep::NS_PUBSUB);
    let no_publicar = publish
        .get_child("publish", pep::NS_PUBSUB)
        .expect("publish presente");
    // O nome do nó é conferido como literal, não contra a
    // própria função que o produz (mutação da ph7 pegou isso).
    assert_eq!(
        pep::no_devicelist(),
        "eu.siacs.conversations.axolotl.devicelist"
    );
    assert_eq!(
        no_publicar.attr("node"),
        Some(pep::no_devicelist().as_str())
    );
    let item = no_publicar
        .get_child("item", pep::NS_PUBSUB)
        .expect("item presente");
    assert_eq!(item.attr("id"), Some("current"));
    let lista_el = item
        .get_child("list", pep::NS_AXOLOTL)
        .expect("payload é a <list>");
    assert_eq!(lista_el.children().count(), 2);
    let opcoes = publish
        .get_child("publish-options", pep::NS_PUBSUB)
        .expect("publish-options presente");
    let formulario = opcoes
        .get_child("x", "jabber:x:data")
        .expect("formulário de opções");
    let campo = |var: &str| -> Option<String> {
        formulario
            .children()
            .find(|f| f.attr("var") == Some(var))
            .and_then(|f| f.get_child("value", "jabber:x:data"))
            .map(|v| v.text())
    };
    assert_eq!(campo("pubsub#access_model").as_deref(), Some("open"));
    assert_eq!(campo("pubsub#persist_items").as_deref(), Some("true"));
    assert_eq!(campo("pubsub#max_items").as_deref(), Some("1"));

    // Publish do bundle: o payload é o próprio elemento bundle.
    let bundle = elemento(&format!("<bundle xmlns='{}'/>", pep::NS_AXOLOTL));
    let publish_bundle = pep::publicar_bundle(22222, &bundle);
    let pub_b = publish_bundle
        .get_child("publish", pep::NS_PUBSUB)
        .expect("publish presente");
    assert_eq!(
        pep::no_bundle(22222),
        "eu.siacs.conversations.axolotl.bundles:22222"
    );
    assert_eq!(pub_b.attr("node"), Some(pep::no_bundle(22222).as_str()));
    assert!(
        pub_b
            .get_child("item", pep::NS_PUBSUB)
            .and_then(|i| i.get_child("bundle", pep::NS_AXOLOTL))
            .is_some(),
        "o item carrega o bundle"
    );

    // Pedido de items: o nó inteiro, sem filtro por id de item
    // (o item nem sempre se chama `current` — ver
    // `busca_items_aceita_o_item_presente_no_no`).
    let pedido = pep::pedir_items(&pep::no_devicelist());
    let items = pedido
        .get_child("items", pep::NS_PUBSUB)
        .expect("items presente");
    assert_eq!(items.attr("node"), Some(pep::no_devicelist().as_str()));
    assert!(
        items.get_child("item", pep::NS_PUBSUB).is_none(),
        "o pedido não filtra por id de item"
    );

    // Extração do payload de uma resposta de items.
    let resposta = elemento(&format!(
        "<iq xmlns='jabber:client' type='result'>\
           <pubsub xmlns='{pubsub}'><items node='{no}'>\
             <item id='current'><list xmlns='{axolotl}'><device id='22222'/></list></item>\
           </items></pubsub></iq>",
        pubsub = pep::NS_PUBSUB,
        no = pep::no_devicelist(),
        axolotl = pep::NS_AXOLOTL,
    ));
    let payload = pep::extrair_payload(&resposta, &pep::no_devicelist()).expect("payload extraído");
    assert_eq!(payload.name(), "list");
    assert_eq!(
        pep::extrair_payload(&resposta, &pep::no_bundle(22222)),
        None,
        "nó diferente não extrai"
    );

    // O erro de publish: precondition-not-met é fato nomeado.
    let iq_erro = elemento(
        "<iq xmlns='jabber:client' type='error'>\
           <error type='cancel'>\
             <precondition-not-met xmlns='http://jabber.org/protocol/pubsub#errors'/>\
           </error></iq>",
    );
    assert_eq!(
        pep::erro_de_publicacao(&iq_erro),
        Some(ErroPublicacao::PrecondicaoFaltante)
    );
    let iq_erro2 = elemento(
        "<iq xmlns='jabber:client' type='error'>\
           <error type='cancel'>\
             <item-not-found xmlns='urn:ietf:params:xml:ns:xmpp-stanzas'/>\
           </error></iq>",
    );
    assert_eq!(
        pep::erro_de_publicacao(&iq_erro2),
        Some(ErroPublicacao::RecusaDoServidor(
            "item-not-found".to_owned()
        ))
    );
    let iq_ok = elemento("<iq xmlns='jabber:client' type='result'/>");
    assert_eq!(pep::erro_de_publicacao(&iq_ok), None);
}

/// O roteiro da prova viva de 2026-12-24 (lauda#270): o nó da
/// devicelist da conta de bancada já existia no Prosody (criado
/// na era de outro cliente) com configuração própria, e o
/// publish com publish-options divergentes foi recusado com
/// `conflict` — o XEP-0060 manda o serviço recusar quando as
/// opções não casam com a config do nó. A conduta nomeada é
/// republicar **sem** publish-options: o nó existente impõe a
/// config dele.
#[test]
fn formas_pep_conflito_republica_sem_opcoes() {
    // 1. Publicar (com opções): a forma de sempre.
    let publish = pep::publicar_devicelist(&[703762365]);
    assert!(
        publish
            .get_child("publish-options", pep::NS_PUBSUB)
            .is_some(),
        "o publish normal carrega publish-options"
    );

    // 2. O servidor recusa com `conflict`: fato nomeado próprio —
    //    nem precondição faltante, nem recusa genérica.
    let iq_conflito = elemento(
        "<iq xmlns='jabber:client' type='error'>\
           <error type='cancel'>\
             <conflict xmlns='urn:ietf:params:xml:ns:xmpp-stanzas'/>\
           </error></iq>",
    );
    assert_eq!(
        pep::erro_de_publicacao(&iq_conflito),
        Some(ErroPublicacao::ConflitoDeOpcoes)
    );

    // 3. Republicar sem opções: mesmo nó, mesmo item, mesmo
    //    payload — e nenhum <publish-options> pro serviço
    //    recusar de novo.
    let republicado = pep::publicar_devicelist_sem_opcoes(&[703762365]);
    let pub_r = republicado
        .get_child("publish", pep::NS_PUBSUB)
        .expect("publish presente");
    assert_eq!(
        pub_r.attr("node"),
        Some("eu.siacs.conversations.axolotl.devicelist")
    );
    assert!(
        republicado
            .get_child("publish-options", pep::NS_PUBSUB)
            .is_none(),
        "a republicação não carrega publish-options"
    );
    let lista = pub_r
        .get_child("item", pep::NS_PUBSUB)
        .and_then(|i| i.get_child("list", pep::NS_AXOLOTL))
        .expect("payload é a <list>");
    let ids: Vec<Option<&str>> = lista.children().map(|d| d.attr("id")).collect();
    assert_eq!(ids, vec![Some("703762365")]);

    // O bundle tem a mesma forma sem opções.
    let bundle = elemento(&format!("<bundle xmlns='{}'/>", pep::NS_AXOLOTL));
    let republicado_bundle = pep::publicar_bundle_sem_opcoes(703762365, &bundle);
    assert!(
        republicado_bundle
            .get_child("publish-options", pep::NS_PUBSUB)
            .is_none(),
        "o bundle republicado não carrega publish-options"
    );
    assert_eq!(
        republicado_bundle
            .get_child("publish", pep::NS_PUBSUB)
            .and_then(|p| p.attr("node")),
        Some("eu.siacs.conversations.axolotl.bundles:703762365")
    );

    // 4. Aceito: a resposta ao publish republicado é um result —
    //    nenhum erro de publicação a classificar.
    let iq_ok = elemento("<iq xmlns='jabber:client' type='result'/>");
    assert_eq!(pep::erro_de_publicacao(&iq_ok), None);
}

/// O segundo sintoma da prova viva de 2026-12-24 (lauda#270):
/// a busca da devicelist da conta principal voltava "sem item"
/// com os devices dela vivos e publicados. Os dois formatos de
/// resposta dublados aqui separam as hipóteses:
/// - **item com outro id**: o cliente dela não publica o item
///   como `current`; um pedido filtrado por esse id recebe
///   `<items/>` vazio de um nó que tem item. A leitura correta
///   considera o item presente no nó, qualquer que seja o id —
///   é este o defeito corrigido (`pedir_items` sem filtro).
/// - **erro do servidor**: um IQ de erro (ex.: `not-authorized`
///   por assinatura) é recusa nomeada, nunca "nó vazio" — quem
///   chama classifica o erro antes de extrair, e os dois fatos
///   não se confundem.
#[test]
fn busca_items_aceita_o_item_presente_no_no() {
    // Item presente com id que não é `current`: extrai. O dublê
    // usa o formato que a auditoria do servidor (tulipa-infra#440)
    // achou na conta principal de verdade: um item só, de id
    // UUID, declarando os devices vivos dela. A mesma função
    // serve à leitura da lista de terceiros e da própria — o
    // caminho é um só.
    let resposta_outro_id = elemento(&format!(
        "<iq xmlns='jabber:client' type='result'>\
           <pubsub xmlns='{pubsub}'><items node='{no}'>\
             <item id='f65187fd-e5cd-422e-bdc3-830fdfd709d0'>\
               <list xmlns='{axolotl}'><device id='1888458401'/><device id='915384781'/></list>\
             </item>\
           </items></pubsub></iq>",
        pubsub = pep::NS_PUBSUB,
        no = pep::no_devicelist(),
        axolotl = pep::NS_AXOLOTL,
    ));
    let payload = pep::extrair_payload(&resposta_outro_id, &pep::no_devicelist())
        .expect("o item presente no nó é extraído, qualquer que seja o id");
    assert_eq!(payload.name(), "list");
    assert_eq!(payload.children().count(), 2);

    // Mais de um item no nó: vale o mais recente (o último na
    // ordem de publicação do resultado) — a lista velha não
    // pode sombrear a nova.
    let resposta_dois_itens = elemento(&format!(
        "<iq xmlns='jabber:client' type='result'>\
           <pubsub xmlns='{pubsub}'><items node='{no}'>\
             <item id='f65187fd-e5cd-422e-bdc3-830fdfd709d0'>\
               <list xmlns='{axolotl}'><device id='1367928533'/></list>\
             </item>\
             <item id='current'>\
               <list xmlns='{axolotl}'><device id='1888458401'/><device id='915384781'/></list>\
             </item>\
           </items></pubsub></iq>",
        pubsub = pep::NS_PUBSUB,
        no = pep::no_devicelist(),
        axolotl = pep::NS_AXOLOTL,
    ));
    let payload_recente = pep::extrair_payload(&resposta_dois_itens, &pep::no_devicelist())
        .expect("com dois itens, o mais recente é extraído");
    assert_eq!(payload_recente.children().count(), 2);

    // Nó vazio de verdade: `<items/>` sem item é `None` — vazio
    // é vazio, e se diz como vazio.
    let resposta_vazia = elemento(&format!(
        "<iq xmlns='jabber:client' type='result'>\
           <pubsub xmlns='{pubsub}'><items node='{no}'/></pubsub></iq>",
        pubsub = pep::NS_PUBSUB,
        no = pep::no_devicelist(),
    ));
    assert_eq!(
        pep::extrair_payload(&resposta_vazia, &pep::no_devicelist()),
        None
    );

    // Erro do servidor: classificável pelo nome, fato distinto
    // do vazio — nunca passa por "sem item".
    let iq_erro_acesso = elemento(
        "<iq xmlns='jabber:client' type='error'>\
           <error type='auth'>\
             <not-authorized xmlns='urn:ietf:params:xml:ns:xmpp-stanzas'/>\
           </error></iq>",
    );
    assert_eq!(
        pep::erro_de_publicacao(&iq_erro_acesso),
        Some(ErroPublicacao::RecusaDoServidor(
            "not-authorized".to_owned()
        ))
    );
}

/// O contrato do `StoreMemoria` direto na trait da dziber: a
/// mutação da ph7 mostrou que as cargas de devicelists e do
/// cache de bundles passavam sem ninguém conferir o conteúdo
/// (a união com as sessões escondia), e que a guarda de chave
/// da conta não tinha caso de chave errada.
#[test]
fn store_memoria_contrato_da_trait() {
    use dziber_omemo::OmemoStore;
    use std::collections::HashMap;

    // Conta: store vazio não tem conta; chave errada não a
    // devolve; a chave certa, sim.
    let vazio = StoreMemoria::novo();
    let chave_vazio = vazio.load_or_generate_pickle_key();
    assert!(vazio.load_account(&chave_vazio).unwrap().is_none());
    let (_device, store) = novo_device(ALICE, 11111);
    let chave = store.load_or_generate_pickle_key();
    assert!(store.load_account(&chave).unwrap().is_some());
    assert!(
        store.load_account(&[7u8; 32]).unwrap().is_none(),
        "com a chave errada a conta não sai do store"
    );

    // Devicelists: ida e volta exatas.
    let store = StoreMemoria::novo();
    let mut listas: HashMap<String, Vec<u32>> = HashMap::new();
    listas.insert(BOB.to_string(), vec![22222, 22223]);
    listas.insert(CAROL.to_string(), vec![33333]);
    store.save_device_lists(&listas).unwrap();
    assert_eq!(store.load_device_lists().unwrap(), listas);

    // Cache de bundles: ida e volta com o conteúdo conferido.
    let mut por_device: HashMap<u32, dziber_omemo::CachedBundle> = HashMap::new();
    por_device.insert(
        22222,
        dziber_omemo::CachedBundle {
            identity_key: [3u8; 32],
        },
    );
    let mut cache: HashMap<String, HashMap<u32, dziber_omemo::CachedBundle>> = HashMap::new();
    cache.insert(BOB.to_string(), por_device);
    store.save_bundle_cache(&cache).unwrap();
    let lido = store.load_bundle_cache().unwrap();
    assert_eq!(lido.len(), 1);
    assert_eq!(
        lido[BOB][&22222].identity_key, [3u8; 32],
        "o bundle em cache volta com a mesma chave de identidade"
    );
}
