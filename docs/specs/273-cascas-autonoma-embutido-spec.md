# Spec — lauda#273: cascas autônoma (PWA) e embutido (in-page e iframe)

## Contexto

As specs vigentes são duas, e este arquivo não redefine nenhuma:

- **Spec de desenho** — `docs/dev/cochicho-core.md` (lauda#268):
  §3.2 (o que é casca: embalagem, autenticação, adaptadores de
  ambiente, tema/configuração de montagem), §8.3 (evicção é morte
  do device; `navigator.storage.persist()` na casca autônoma e na
  do Lauda), §9 (mapa de estado por casca/origem, com a **ressalva
  viva** do particionamento de armazenamento no iframe de
  terceiros — fato a provar em bancada neste ticket, com e sem
  Storage Access API), §10 (modelo de confiança por modo,
  declarado), §11 (autenticação modelo Converse + OIDC +
  só-em-memória, com o padrão de persistência de credencial **por
  casca**, §11.5) e §12(b) (a partição do iframe nomeada como
  prova viva de aceite de implementação).
- **Ticket** — lauda#273: as três embalagens montando o mesmo
  componente sem fork de código, com a matriz de confiança por
  modo documentada no desenho e provada numa página de
  demonstração. O estudo do particionamento está nomeado no
  comentário 21244: bancada com navegadores reais, com e sem
  Storage Access API, e o resultado volta como **adendo à spec de
  desenho**.

**Fronteira desta rodada (dependências nomeadas):**

1. O componente `cochicho-ui` e a porta de sessão em código estão
   na branch do **PR #300** (lauda#272), aberta e verde, aguardando
   merge. Esta rodada **não copia a branch**: entrega as cascas
   completas contra a spec, na forma exata que o componente
   consome (a configuração de montagem da §3.2 e o contrato de
   montagem da decisão 3), e a fiação casca → componente pousa
   sobre o #300 quando ele mergear — o mesmo molde do lauda#279
   com o `resolver_endpoint`.
2. A sessão ao vivo (`SessaoDireta` sobre o device do lauda#270,
   PR #282) também não está na main: as cascas nascem na postura
   de prévia honesta que a aba do Lauda estreou no #272 — a
   superfície declara o estado, sem fingir conversa ao vivo que
   ainda não existe.

## Decisões

### 1. Crate nova `cochicho-cascas`: a lógica das cascas, sem Dioxus

As cascas são código de plataforma (spec de desenho, §3.2), não
núcleo — mas a parte delas que é **decisão** (política por casca,
protocolo com o anfitrião, contrato de injeção, manifesto) é pura
e testável sem navegador, no molde das outras fronteiras desta
casa (a descoberta do #279 mora no núcleo pelo mesmo motivo; a
casca mora numa crate própria porque ela **é** a borda). A crate
não conhece Dioxus nem DOM: ela produz os valores, os textos
declarados e os artefatos (páginas, manifesto, service worker,
carregador) que a embalagem serve. O componente entra pelo
contrato de montagem (decisão 3), nunca por dependência de
código — é o que permite esta rodada ser verde na main sem o
#300, e as três embalagens dividirem tudo exceto a embalagem.

Dependências: `serde_json` (a mesma do #279) e nada mais.

### 2. A política de cada casca é dado nomeado, não convenção

`Casca::{Autonoma, EmbutidoInPage, EmbutidoIframe}` carrega, por
função pura e testada:

- **Persistência de credencial** (§11.5): autônoma — a sessão
  injetada ou o login lembrado, como a casca declarar; embutido
  (os dois modos) — **não persistir** por padrão: em origem de
  terceiro, credencial gravada é credencial entregue.
- **Persistência de armazenamento** (§8.3): autônoma e iframe
  pedem `navigator.storage.persist()` na abertura — no iframe,
  sobre a partição onde o device de fato vive (o estudo mediu
  que a concessão não troca o balde; pedir "depois da
  concessão" era a hipótese pré-estudo e caiu com ela);
  in-page não pede (a origem é do anfitrião; quem decide é
  ele).
- **Promessa de device** (§9, com o veredito do estudo):
  autônoma — um device, na origem do Cochicho; in-page — um
  device **por site anfitrião**, na casa dele; iframe — um
  device **por site anfitrião** em qualquer contexto de
  terceiro, **com ou sem concessão** (o estudo mediu que a
  concessão da Storage Access API não troca o balde do
  IndexedDB — ela concede cookies, não a origem; um device só
  vale em primeira parte), e a declaração que a casca mostra
  sai desta função, pra nenhuma superfície prometer o que a
  plataforma não entrega.
- **Texto de confiança** (§10) por casca × modo (direto/Sereno):
  a frase que a superfície pode mostrar sem mentir — incluindo o
  aviso do in-page em terceiro (o JS do anfitrião alcança texto
  claro, token e, no direto, a chave).

### 3. Um contrato de montagem só, pras três embalagens

Toda embalagem monta o componente do mesmo jeito: o bundle do
`cochicho-ui` (o mesmo artefato, servido da origem do Cochicho)
é carregado e `Cochicho.montar(elemento, config)` é chamado com
a configuração de montagem da §3.2 (backend, origem das
credenciais, tema, conta) serializada em JSON. A string do
contrato (URL do bundle, nome da entrada, id do elemento) é
**uma constante** da crate, e a suíte prova que as três
embalagens a referenciam identicamente — "o mesmo componente
sem fork" é, nesta camada, um fato mecânico conferível, não uma
intenção. A fiação com o bundle real pousa sobre o merge do
#300 (fronteira nomeada acima); até lá, o ponto de montagem das
páginas exibe o estado declarado da casca (prévia, login,
confiança), que é superfície da casca, não do componente.

### 4. Embutido in-page: carregador + contrato de injeção

- `embutido.js`: o carregador que o anfitrião inclui. Expõe
  `CochichoEmbutido.montar(elemento, config)`, valida a forma da
  config (o espelho em JS da validação da decisão 5) e chama o
  contrato de montagem.
- **Injeção** (§11.1–11.3): a config do anfitrião traz uma de —
  sessão injetada (JID + segredo, ou JID + token de sessão),
  token OIDC, ou nenhuma (login próprio da casca). A validação é
  função pura em `injecao.rs`: forma errada é erro nomeado por
  estágio (`injecao-sem-jid`, `injecao-ambigua`,
  `token-sem-tipo`…), nunca aceitação silenciosa.
- **Credencial pronta é só-em-memória por construção**: o tipo
  que sai da validação não tem caminho de serialização pra
  armazenamento; persistir (ou não) é a política da decisão 2
  aplicada pela casca sobre a *decisão de login*, não sobre este
  tipo. É a separação que a §11.4 manda não confundir: credencial
  ≠ estado do device.

### 5. Embutido iframe: página própria + postMessage estrito

- `iframe.html`: a página servida da **origem do Cochicho** que o
  terceiro embute — login e device vivem nela; o anfitrião ganha
  a janela, não as chaves (§9). A declaração de armazenamento
  sai do **contexto** (embutido × janela de topo), nunca de
  `hasStorageAccess()` — o estudo mediu que essa API responde
  pelo acesso a cookies e **não enxerga** a partição do
  IndexedDB (decisão 6). A concessão via
  `requestStorageAccess()` continua oferecida no gesto da
  usuária, pelo que ela de fato entrega — continuidade da
  sessão neste site — e a página diz que o device continua
  separado por site, em vez de prometer a fusão que a
  plataforma não faz.
- **Integração com a página só via `postMessage`** (§9, [M]):
  do anfitrião pra casca — `tema` (rótulo + escuro) e
  `abrir-conversa` (JID bare); da casca pro anfitrião — `pronto`
  e `altura` (px, pra janela acompanhar o conteúdo). Envelope
  JSON com `tipo` fechado: tipo desconhecido é erro nomeado
  (`mensagem-tipo-desconhecido`), campo faltando idem — nada de
  aceitar-e-ignorar. A **origem é conferida por igualdade
  exata** contra a origem esperada (a do Cochicho, do lado do
  anfitrião; a do anfitrião declarado, do lado da casca) —
  curinga é recusado na validação da config
  (`origem-curinga-recusada`). Os tipos e a conferência moram em
  `protocolo.rs`, puros; o JS das páginas é o espelho fino.

### 6. O estudo do particionamento é bancada com navegador real

Bancada em `cochicho-cascas/bancada-particionamento/`:

- Três origens locais distintas servidas pela mesma máquina
  (`anfitriao.test`, `cochicho.test`, `terceiro.test` via
  `--host-resolver-rules`, tratadas como contextos seguros por
  flag de bancada — a flag muda o contexto seguro, não a chave
  de partição, que é site × origem).
- Páginas-sonda: o iframe do Cochicho escreve um marcador no
  IndexedDB; a leitura é tentada (a) dentro do próprio iframe,
  (b) na origem do Cochicho em janela de primeira parte, (c) no
  mesmo iframe embutido por um **segundo** anfitrião; e o fluxo
  SAA é exercitado com gesto real (clique via CDP):
  `hasStorageAccess()` antes, `requestStorageAccess()` no
  gesto, escrita nova e leitura de primeira parte depois.
- Motor: Chromium real dirigido por CDP (Node, sem dependência
  nova). Firefox não está instalado neste ambiente — o adendo
  registra o Chromium como **medido** e o comportamento de
  Firefox/Safari como **documentado, não medido**, sem misturar
  os dois estatutos.
- Saída: `RESULTADO.md` na bancada (cenário a cenário, com os
  valores lidos) + o **adendo à spec de desenho**: a ressalva
  viva da §9 vira veredito medido, a promessa de device da
  decisão 2 sai dele, e o item (b) da §12 é marcado como provado
  (no Chromium) — a decisão que os dados sustentam, nomeada:
  o que a casca iframe promete por padrão, o que ela promete
  após a concessão, e o que ela **recusa** prometer.

**Veredito medido nesta rodada** (Chromium 161, `RESULTADO.md`
da bancada): o IndexedDB do iframe de terceiro é particionado
por (site anfitrião × origem) — a escrita do iframe não
aparece em primeira parte nem no iframe de um segundo
anfitrião; a partição é autoconsistente (o iframe lê o que
gravou). A concessão da Storage Access API, pedida no gesto e
concedida, **não troca o balde do IndexedDB**: depois da
recarga, o iframe continua lendo a partição original (a chave
pré-concessão aparece ao lado da pós-concessão) e nada do que
ele grava aparece em primeira parte — a API concede cookies,
não a origem. E `document.hasStorageAccess()` respondeu
`true` o tempo todo, com o IndexedDB particionado: **não é
sonda da partição**. A decisão que os dados sustentam: a casca
iframe promete **um device por site anfitrião** em qualquer
contexto de terceiro e **recusa** prometer device único via
concessão; a concessão entra na casca como continuidade de
sessão, nunca como promessa de device.

### 7. Autônoma: PWA com offline honesto

- `manifest.webmanifest` gerado por função pura (`pwa.rs`) a
  partir da config da casca: `display: standalone`, `start_url`
  e `scope` na origem do Cochicho, ícones declarados — e a
  suíte confere o manifesto servido contra o gerado.
- `sw.js`: cache-first **só** do esqueleto (páginas da casca,
  manifesto, ícones e o bundle), nome de cache versionado com
  limpeza na ativação; **rede-sempre** pra todo o resto — o
  service worker nunca cacheia tráfego XMPP/API nem resposta de
  conversa. Offline, a casca **abre** e declara o estado (a
  conversa exige conexão): é o comportamento da spec, sem
  prometer histórico nem envio que não existem.
- `autonomo.html`: registra o service worker, pede o
  armazenamento persistente (decisão 2), liga o manifesto e
  monta pelo contrato único (decisão 3).

### 8. A página de demonstração é o aceite encenado

`anfitriao.html` (nos assets da crate) é uma página anfitriã
completa: embute o iframe com a fiação postMessage funcionando
(tema, abrir-conversa, altura), monta o in-page pelo carregador,
linka a autônoma — e mostra, ao lado de cada embalagem, a linha
da **matriz de confiança** (§10) que vale pra ela. É a página
que a inspeção visual desta rodada fotografa nas duas larguras
(desktop e celular) e a que qualquer pessoa abre pra ver as três
embalagens dividindo um componente só.

## Fora de escopo

- O bundle WASM do componente e a fiação final casca →
  componente (merge do #300); a sessão ao vivo nas cascas
  (cadeia do #282); deploy das origens do Cochicho (infra é
  frente própria); OMEMO 2 (lauda#231); BOSH (§13.5 da spec de
  desenho).
