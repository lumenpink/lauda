# Spec — lauda#270: device OMEMO local do cochicho-core (legado primeiro)

## Contexto

A spec vigente é a do desenho: `docs/dev/cochicho-core.md` (lauda#268),
§5.3 (o device OMEMO local), §7.1 (o que migra do spike), §8 (a
persistência do device no navegador) e §3.1 (o device é área do
núcleo). Este arquivo é a spec de **implementação** do lauda#270: o
que a spec de desenho deixou como contrato, aqui vira módulo, porta
e plano de teste. Onde este arquivo decide o que a spec de desenho
não nomeava, a decisão está registrada com o porquê.

Escopo do ticket: device OMEMO legado (XEP-0384 0.3.0, perfil v0
`eu.siacs.conversations.axolotl`) no `cochicho-core` — identidade,
prekeys, sessões, fan-out multi-device, persistência pelo trait de
store, fingerprints pra superfície da casca, e o teste mecânico de
restart. OMEMO 2 fica fora (lauda#231 fechou a prova, mas o perfil
v2 entra como passo próprio depois — nota de premissa do ticket).

## Decisões

### 1. Módulo `omemo` sobre a dziber-omemo 0.0.3, reuso cirúrgico

A cripto é a crate `dziber-omemo` 0.0.3 — a mesma do spike
(lauda#228), que provou interop ao vivo com o Conversations real
nos dois sentidos. O que migra do spike é o **uso validado** da API
(`OmemoManager`, `build_bundle_element_v0`,
`build_device_list_element_v0`, `build_message_stanza`,
`parse_bundle`, `parse_encrypted_message`), reescrito como módulo
do núcleo — não o `main.rs` de bancada (spec de desenho §7.1). A
crate `omemo2` do spike não migra (§7.3 da spec de desenho).

O módulo nasce atrás da fronteira de perfil que a spec de desenho
§7.3 pede: o código do núcleo fala com o device pela API deste
módulo (`DispositivoOmemo`), nunca com tipos da dziber — o dia em
que o perfil v2 entrar, entra atrás da mesma superfície.

### 2. A porta de persistência é o `OmemoStore` da dziber — e store de verdade persiste o device id

A spec de desenho §8.1 nomeia a porta: o trait `Store` da
dziber-omemo (`OmemoStore`: pickle da conta, sessões legadas,
devicelists, cache de bundles, confiança). O device recebe
`Box<dyn OmemoStore>` na abertura; a implementação sobre IndexedDB
é da casca (spec §8.1, ticket da casca), fora desta rodada.

**Achado que vira requisito:** o pickle da conta **não carrega o
device id** — `OmemoAccount::unpickle` devolve `device_id = 0`, e o
`OmemoManager::load_or_generate` trata id 0 como incompatível e
**regenera a identidade inteira**. Um store que queira restart de
verdade tem que persistir o device id junto do pickle e restaurá-lo
na carga. O `MemoryStore` da própria dziber não faz isso (ele é
andaime de teste da crate e perde o device a cada carga — com ele,
"restart" é device novo). Por isso esta rodada entrega o
**`StoreMemoria` do núcleo**: implementação em memória do
`OmemoStore`, compartilhável entre instâncias do device (clonar o
store é apontar pro mesmo estado), que persiste e restaura o device
id. É ele que o teste mecânico de restart (§8.3 da spec de desenho)
usa — e é a referência de comportamento pras implementações de
casca: quem implementar `OmemoStore` sobre IndexedDB sem guardar o
device id repete o defeito.

### 3. Write-through: mutação grava antes do efeito externo

O `OmemoManager` não salva sozinho: quem chama `save()` é o
hospedeiro. A regra da spec de desenho (princípio 5, §8.2 regra 2)
vira desenho deste módulo: **toda operação que muta estado OMEMO
termina em `save()` antes de devolver o efeito** —

- `cifrar` salva depois de cifrar e **antes** de devolver a stanza
  (a stanza só sai depois que o avanço do ratchet está persistido);
- `decifrar` salva depois de decifrar e **antes** de devolver o
  texto (consumo de prekey e sessão nascida na decifragem já estão
  no store quando a mensagem é dada como processada);
- `registrar_bundle`, `registrar_devicelist` e `definir_confianca`
  salvam antes de devolver.

Falha de `save()` é erro nomeado (`Persistencia`), nunca ignorada:
devolver efeito sem persistir é exatamente a janela do lauda#231.

### 4. A fricção minidom 0.18 × 0.19 fica num ponto só: `omemo::fronteira`

A dziber pinou minidom 0.18; o núcleo usa 0.19 (spec de desenho
§5.1). A conversão entre as duas `Element` é por serialização
(o mesmo expediente provado do `live.rs` do spike), mas **contida
num submódulo só** (`omemo::fronteira`, duas funções), em vez das
`to_x`/`to_d` espalhadas do spike (recusa §7.2 da spec de desenho).
Nenhum tipo 0.18 cruza a superfície do módulo: bundle, devicelist e
stanza entram e saem como `minidom` 0.19.

### 5. Fan-out com cobertura auditável, nunca silenciosa

O `encrypt_message` da dziber já faz o fan-out (decisão 5 do
lauda#227): itera a devicelist do contato **e** os outros devices
da própria conta, uma sessão por device. Mas ele **pula em silêncio**
o device sem sessão. Silêncio aqui é o defeito que o princípio 7 da
spec de desenho proíbe, então:

- `cifrar` devolve, junto da stanza, a **cobertura**: quais devices
  do contato receberam chave, quais dos nossos outros devices
  receberam cópia, e quais ficaram de fora por falta de sessão
  (`sem_sessao`, como pares JID+device). A camada de sessão decide
  o que fazer com o buraco (buscar o bundle e tentar de novo, ou
  enviar assim mesmo sabendo) — o device não finge que cifrou pra
  todo mundo.
- `dispositivos_sem_sessao(jid)` expõe a mesma conta antes da
  cifra, pra camada de sessão buscar os bundles que faltam no PEP
  sem tentativa-e-erro.
- Sem nenhum device conhecido pro destinatário, `cifrar` é
  `ErroOmemo::SemDispositivos`; com devices conhecidos mas nenhuma
  sessão, é `ErroOmemo::SemSessao` nomeando os faltantes — nunca
  uma stanza vazia nem um `None` mudo.

### 6. Recusa de decifragem é erro nomeado por estágio

O `decrypt_message` da dziber devolve `Option<String>` — o `None`
não diz o estágio. O módulo classifica o que dá pra classificar
**antes** de delegar, a partir da própria stanza e do estado local
(vocabulário de estágios no espírito do sereno#3 §3.5):

- elemento fora do formato v0 → `FormatoInvalido`;
- nenhum `<key>` com `rid` igual ao nosso device (na mensagem
  inteira) → `SemChavePraEsteDevice` (a mensagem foi cifrada pra
  outro device — o estado "cifrada pra outro device" da §5.3 da
  spec de desenho, não um erro genérico);
- `<key>` nossa não-`kex` e nenhuma sessão local pro (remetente,
  `sid`) → `SessaoAusente`;
- a dziber recusou mesmo assim (MAC, prekey já consumida, ratchet
  fora de ordem) → `DecifragemRecusada`, estágio genérico nomeado.

O caminho da resposta segue a §5.3 da spec de desenho e a recusa
§13.9 dela: **nunca** buscar o bundle do remetente pra responder —
a sessão que a decifragem da PreKeyMessage criou é o caminho, com
o device de origem vindo do `sid` do header.

### 7. Formas de stanza PEP em `omemo::pep` (minidom 0.19)

As formas de fio que o Prosody dela aceitou ao vivo (lauda#228,
`probe/src/bin/live.rs`) viram funções puras de elemento:

- `publicar_devicelist(&[u32])` — `<pubsub>` de publish no nó
  `eu.siacs.conversations.axolotl.devicelist`, item `current`, com
  publish-options (`access_model=open`, `persist_items=true`,
  `max_items=1`);
- `publicar_bundle(device_id, &Element)` — publish no nó
  `…axolotl.bundles:<id>`, mesmas options sem `max_items`;
- `publicar_devicelist_sem_opcoes(&[u32])` e
  `publicar_bundle_sem_opcoes(device_id, &Element)` — as mesmas
  formas **sem** publish-options: a republicação que responde ao
  `conflict` (correção da prova viva de 2026-12-24, abaixo);
- `pedir_items(node)` — `<pubsub><items node='…'/>`: **todos**
  os items do nó, sem filtro por id (correção da prova viva de
  2026-12-24, abaixo);
- `extrair_payload(&Element, node)` — da resposta de items, o
  elemento payload (list/bundle) do item presente no nó,
  qualquer que seja o id dele; com mais de um item, vale o mais
  recente (o último na ordem de publicação do resultado). A
  auditoria do servidor (tulipa-infra#440) confirmou o formato
  real: a devicelist da conta principal vive num item de id
  UUID, sem item `current` nenhum;
- `erro_de_publicacao(&Element)` — classifica o IQ de erro de um
  publish: `precondition-not-met` vira o fato nomeado
  `PrecondicaoFaltante` (a spec de desenho §5.3: criar o nó com as
  opções certas e republicar — decisão da camada de sessão, não
  erro fatal); `conflict` vira `ConflitoDeOpcoes` (idem:
  republicar sem publish-options); outras conditions viram
  `RecusaDoServidor(String)`.

**Correções da prova viva (2026-12-24, pós-ph8):** dois
defeitos que a suíte não via e a bancada ao vivo desmascarou.
(1) A devicelist da conta de bancada já existia no Prosody,
criada na era de outro cliente, com configuração própria; o
publish com publish-options divergentes foi recusado com
`conflict` (XEP-0060: as opções têm que casar com a config do
nó) e o device ficou invisível. Conduta: `conflict` é fato
nomeado e a camada de sessão republica sem publish-options — o
nó existente impõe a config dele. (2) A busca da devicelist da
conta principal voltava vazia com os devices dela vivos e
publicados: o pedido filtrava pelo item de id `current`, e o
cliente dela publica o item com outro id — o serviço respondia
`<items/>` vazio pra um item que existe. Conduta: o pedido não
filtra por id e a leitura considera o item presente no nó; erro
do servidor segue fato distinto de vazio (quem chama classifica
o erro antes de extrair — erro nunca vira "sem item").

O módulo monta **payloads** de IQ; quem embrulha em `<iq>` e
correlaciona por id é o transporte/motor (o `iq_set` do #269 é do
transporte). Nenhuma forma aqui abre canal.

### 8. Fingerprints e confiança na superfície do núcleo

- `Fingerprint([u8; 32])`: os bytes da chave de identidade e o
  texto no formato que os clientes mostram — hex minúsculo em 8
  grupos de 8, separados por espaço (o formato do Conversations).
  Igualdade de fingerprint é igualdade de bytes.
- Fingerprint próprio: da chave de identidade da conta. De
  contato: do `identity_key` do cache de bundles (preenchido a cada
  `registrar_bundle`) — device de contato sem bundle registrado não
  tem fingerprint conhecido, e a API devolve `None` em vez de
  inventar.
- Confiança: `Confianca::{Indeciso, Verificado, Recusado}` espelha
  o `TrustStatus` da dziber (`Undecided`, `Trusted`, `Untrusted`).
  `definir_confianca` persiste (decisão 3). **Comportamento herdado
  registrado:** o `update_device_list` da dziber chama
  `accept_all` — device que aparece numa devicelist entra como
  `Trusted` (TOFU automático da crate). Esta rodada expõe o estado
  como ele é, sem fingir um fluxo de verificação que a crate não
  faz; mudar o TOFU é decisão de produto nomeada pra outro ticket,
  não efeito colateral deste.

### 9. Abertura do device

`DispositivoOmemo::abrir(jid, device_id_opcional, store)`:

- com conta no store, carrega (o device id é o da conta — o
  argumento é ignorado, e o `StoreMemoria` o restaura pela decisão
  2);
- sem conta, gera com o id dado ou, sem id, com um id compatível
  aleatório da crate (`generate_compatible_device_id`, 31 bits);
- `set_our_jid` com o JID bare da conta — o fan-out pros nossos
  outros devices e a decifragem de carbons dependem dele.

## Plano de teste (suíte do módulo)

Contra `StoreMemoria` e managers reais da dziber — nada de dublê de
cripto: a suíte usa a cripto de verdade entre devices de verdade,
como o spike fazia em `omemo/src/main.rs`.

1. **Nascimento:** gerar devolve device id estável, fingerprint no
   formato (64 hex em 8 grupos), bundle próprio que faz parse de
   volta com prekeys.
2. **Ciclo local dois devices** (o roteiro do spike): A registra o
   bundle de B e cifra (primeira é `kex`); B decifra; B responde
   **sem** bundle de A (sessão da PreKeyMessage, `sid` do header);
   A decifra; segunda mensagem de A é ratchet puro (sem `kex`) e B
   decifra.
3. **Fan-out:** B com dois devices, A com dois (segundo device da
   mesma conta, store próprio). A1 cifra pra B: a stanza tem chaves
   pros dois devices de B e pro A2, e **não** pro A1; B1, B2 e A2
   decifram o mesmo texto; a cobertura devolvida confere com as
   chaves da stanza.
4. **Restart mecânico** (§8.3 da spec de desenho): store
   compartilhado; B cifra pra A (consome uma prekey de A), A
   decifra; captura o bundle de A serializado; **destrói o device
   A**; reabre do mesmo store — device id, fingerprint e bundle
   serializado **byte a byte idênticos** (a prekey consumida
   continua consumida, fora do bundle); A reaberto decifra a
   próxima mensagem de B (a sessão sobreviveu) e cifra de volta.
5. **Recusas nomeadas:** cifrar sem devices → `SemDispositivos`;
   cifrar com device sem sessão → `SemSessao` nomeando o faltante;
   decifrar mensagem sem chave pro nosso device →
   `SemChavePraEsteDevice`; decifrar elemento malformado →
   `FormatoInvalido`; registrar bundle malformado →
   `FormatoInvalido`.
6. **Confiança e fingerprint de contato:** após `registrar_bundle`,
   o fingerprint do device do contato é o da chave de identidade do
   bundle; `definir_confianca` + leitura de volta, e a confiança
   sobrevive ao restart do item 4.
7. **Formas PEP:** publish de devicelist carrega as publish-options
   provadas; `extrair_payload` tira o payload de uma resposta items
   montada; `erro_de_publicacao` classifica `precondition-not-met`.
8. **`dispositivos_sem_sessao`:** lista o device da devicelist sem
   bundle e some depois do `registrar_bundle`.

## Aceite interno desta rodada

- Suíte verde (`cargo test -p cochicho-core`), incluindo o restart
  mecânico do item 4.
- `cargo check -p cochicho-core --target wasm32-unknown-unknown`
  verde (a árvore da dziber em wasm32, com o `getrandom` em feature
  `js` que a crate já declara pro alvo).
- Hygiene (fmt + clippy `-D warnings`) verde.

## Nota de bancada (ph5, 2026-12-23): "bundle idêntico" é equivalência de chaves, não de bytes da assinatura

A §8.3 da spec de desenho pede "bundle byte a byte idêntico"
após o restart. A bancada desta rodada mostrou o refinamento
honesto: o `self_bundle()` da dziber **reassina** a signedPreKey
a cada montagem, e o XEdDSA usa nonce aleatório — os bytes da
`signedPreKeySignature` mudam entre duas montagens do mesmo
estado, sem nada ter mudado. A garantia mecânica que o teste de
restart prova é a que importa: **device id, identityKey,
signedPreKey (id e chave) e o conjunto completo de prekeys
idênticos** antes e depois, **e** a assinatura do bundle
reaberto **verifica** contra a identityKey dele. Identidade de
bytes da assinatura não é propriedade que esta crate ofereça —
nem que faça falta: quem recebe o bundle verifica a assinatura,
não a compara.

## Fora desta rodada (passos nomeados)

- **Interop viva com o Conversations dela pelo Prosody dela** — o
  aceite final do ticket. Depende da casca/bench no navegador
  (entropia WebCrypto e IndexedDB reais, spec de desenho §12) e da
  participação da Lumen com o Conversations dela; não se improvisa
  desta bancada. Fica pendente nomeada no PR e no laudo parcial;
  **o ticket não fecha nesta rodada**.
- A implementação `OmemoStore` sobre IndexedDB (casca, §8.1) e o
  estudo de partição de armazenamento do iframe (§9 da spec de
  desenho).
- O motor XMPP completo e a porta de sessão (§4.2 da spec de
  desenho) como superfície de conversas: o device entrega a
  cripto e as formas; roster/MAM/carbons são tickets irmãos.
- OMEMO 2 (lauda#231 provou; perfil v2 é passo próprio).
