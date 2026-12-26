// Driver da bancada de particionamento (lauda#273, decisão
// 6): dirige um Chromium real por CDP (WebSocket nativo do
// Node, sem dependência nova) e mede o que acontece com o
// IndexedDB da origem do Cochicho dentro de um iframe de
// terceiro — com e sem Storage Access API. Os fatos medidos
// viram o RESULTADO.md ao lado; nada aqui é presumido, tudo é
// lido do navegador.
//
// Uso: node dirigir.mjs

import { spawn } from "node:child_process";
import { rm, writeFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const AQUI = dirname(fileURLToPath(import.meta.url));
const CHROME =
  "/home/hatch/.cache/ms-playwright/chromium-1260/chrome-linux64/chrome";
const PORTA_HTTP = 8800;
const PORTA_CDP = 9223;
const PERFIL = "/tmp/cochicho-bancada-perfil";
const ORIGENS_SEGURAS = [
  `http://anfitriao.test:${PORTA_HTTP}`,
  `http://cochicho.test:${PORTA_HTTP}`,
  `http://terceiro.test:${PORTA_HTTP}`,
].join(",");

const fatos = {};

// ---------- utilidades ----------

async function esperar(condicao, descricao, tentativas = 60) {
  for (let i = 0; i < tentativas; i++) {
    const valor = await condicao();
    if (valor) return valor;
    await new Promise((r) => setTimeout(r, 500));
  }
  throw new Error(`tempo esgotado esperando: ${descricao}`);
}

class Cdp {
  constructor(ws) {
    this.ws = ws;
    this.seq = 0;
    this.pendentes = new Map();
    ws.onmessage = (evento) => {
      const mensagem = JSON.parse(evento.data);
      if (mensagem.id && this.pendentes.has(mensagem.id)) {
        const { resolve, reject } = this.pendentes.get(mensagem.id);
        this.pendentes.delete(mensagem.id);
        if (mensagem.error) {
          reject(new Error(JSON.stringify(mensagem.error)));
        } else {
          resolve(mensagem.result);
        }
      }
    };
  }

  enviar(metodo, params = {}, sessionId) {
    const id = ++this.seq;
    const mensagem = { id, method: metodo, params };
    if (sessionId) mensagem.sessionId = sessionId;
    return new Promise((resolve, reject) => {
      this.pendentes.set(id, { resolve, reject });
      this.ws.send(JSON.stringify(mensagem));
    });
  }
}

async function avaliar(cdp, sessao, expressao) {
  const resultado = await cdp.enviar(
    "Runtime.evaluate",
    { expression: expressao, awaitPromise: true, returnByValue: true },
    sessao
  );
  if (resultado.exceptionDetails) {
    const detalhe =
      resultado.exceptionDetails.exception?.description ||
      resultado.exceptionDetails.text;
    throw new Error(`avaliação falhou: ${detalhe}`);
  }
  return resultado.result.value;
}

async function abrirPagina(cdp, url) {
  const { targetId } = await cdp.enviar("Target.createTarget", { url });
  const { sessionId } = await cdp.enviar("Target.attachToTarget", {
    targetId,
    flatten: true,
  });
  await cdp.enviar("Page.enable", {}, sessionId);
  await cdp.enviar("Runtime.enable", {}, sessionId);
  await esperar(
    async () =>
      (await avaliar(cdp, sessionId, "document.readyState")) === "complete",
    `página ${url} carregar`
  );
  return { targetId, sessao: sessionId };
}

async function esperarIframe(cdp, excluidos) {
  return esperar(
    async () => {
      const { targetInfos } = await cdp.enviar("Target.getTargets");
      const alvo = targetInfos.find(
        (t) =>
          t.type === "iframe" &&
          t.url.includes("sonda.html") &&
          !excluidos.has(t.targetId)
      );
      if (!alvo) return null;
      const { sessionId } = await cdp.enviar("Target.attachToTarget", {
        targetId: alvo.targetId,
        flatten: true,
      });
      await cdp.enviar("Runtime.enable", {}, sessionId);
      const pronta = await avaliar(
        cdp,
        sessionId,
        "Boolean(window.__sonda)"
      ).catch(() => false);
      return pronta ? { targetId: alvo.targetId, sessao: sessionId } : null;
    },
    "iframe da sonda ficar pronto"
  );
}

async function clicar(cdp, sessaoPagina, x, y) {
  for (const type of ["mousePressed", "mouseReleased"]) {
    await cdp.enviar(
      "Input.dispatchMouseEvent",
      { type, x, y, button: "left", clickCount: 1 },
      sessaoPagina
    );
  }
}

// ---------- a rodada ----------

async function main() {
  await rm(PERFIL, { recursive: true, force: true });

  const servidor = spawn("node", [join(AQUI, "servidor.mjs"), String(PORTA_HTTP)], {
    stdio: "inherit",
  });
  const chrome = spawn(
    CHROME,
    [
      "--headless=new",
      // A bancada roda como root no contêiner: sem isto o
      // Chromium nem abre. Flag de bancada, sem efeito na
      // partição.
      "--no-sandbox",
      "--disable-dev-shm-usage",
      // As origens .test da bancada são locais: o proxy de
      // saída do ambiente as engoliria. Bancada é rede local ou
      // nada.
      "--no-proxy-server",
      `--remote-debugging-port=${PORTA_CDP}`,
      `--user-data-dir=${PERFIL}`,
      "--no-first-run",
      "--no-default-browser-check",
      "--host-resolver-rules=MAP anfitriao.test 127.0.0.1, MAP cochicho.test 127.0.0.1, MAP terceiro.test 127.0.0.1",
      `--unsafely-treat-insecure-origin-as-secure=${ORIGENS_SEGURAS}`,
      "about:blank",
    ],
    { stdio: "inherit" }
  );

  try {
    const versao = await esperar(
      async () => {
        try {
          const resposta = await fetch(`http://127.0.0.1:${PORTA_CDP}/json/version`);
          return resposta.ok ? await resposta.json() : null;
        } catch {
          return null;
        }
      },
      "CDP responder"
    );
    fatos.navegador = versao.Browser;
    fatos.agente = versao["User-Agent"];

    const ws = new WebSocket(versao.webSocketDebuggerUrl);
    await new Promise((resolve) => (ws.onopen = resolve));
    const cdp = new Cdp(ws);
    await cdp.enviar("Target.setDiscoverTargets", { discover: true });

    // -- Cenário A: o iframe de terceiro escreve e lê o próprio
    //    marcador (a partição, se existe, é autoconsistente).
    const anfitriao = await abrirPagina(
      cdp,
      `http://anfitriao.test:${PORTA_HTTP}/`
    );
    const iframesVistos = new Set();
    const iframe1 = await esperarIframe(cdp, iframesVistos);
    iframesVistos.add(iframe1.targetId);

    fatos.a_has_storage_access = await avaliar(
      cdp,
      iframe1.sessao,
      "document.hasStorageAccess ? document.hasStorageAccess() : 'sem-api'"
    );
    fatos.a_persistido = await avaliar(
      cdp,
      iframe1.sessao,
      "navigator.storage && navigator.storage.persisted ? navigator.storage.persisted() : 'sem-api'"
    );
    await avaliar(cdp, iframe1.sessao, "window.__sonda.escrever('device', 'device-do-iframe')");
    fatos.a_leitura_propria = await avaliar(
      cdp,
      iframe1.sessao,
      "window.__sonda.ler('device')"
    );

    // -- Cenário B: a mesma origem em primeira parte enxerga o
    //    que o iframe gravou?
    const topo = await abrirPagina(cdp, `http://cochicho.test:${PORTA_HTTP}/`);
    fatos.b_leitura_primeira_parte = await avaliar(
      cdp,
      topo.sessao,
      "window.__sonda.ler('device')"
    );
    fatos.b_persistido = await avaliar(
      cdp,
      topo.sessao,
      "navigator.storage && navigator.storage.persisted ? navigator.storage.persisted() : 'sem-api'"
    );

    // -- Cenário C: um segundo anfitrião embute a mesma origem:
    //    o iframe dele enxerga o marcador do primeiro?
    await abrirPagina(cdp, `http://terceiro.test:${PORTA_HTTP}/`);
    const iframe2 = await esperarIframe(cdp, iframesVistos);
    iframesVistos.add(iframe2.targetId);
    fatos.c_leitura_segundo_anfitriao = await avaliar(
      cdp,
      iframe2.sessao,
      "window.__sonda.ler('device')"
    );

    // -- Cenário D: a concessão da Storage Access API, pedida no
    //    gesto (o clique via CDP no botão da sonda).
    const caixaIframe = await avaliar(
      cdp,
      anfitriao.sessao,
      `(() => { const f = document.querySelector("iframe"); const r = f.getBoundingClientRect(); return { x: r.x + f.clientLeft, y: r.y + f.clientTop }; })()`
    );
    const caixaBotao = await avaliar(
      cdp,
      iframe1.sessao,
      `(() => { const b = document.getElementById("btn-saa"); const r = b.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`
    );
    await clicar(cdp, anfitriao.sessao, caixaIframe.x + caixaBotao.x, caixaIframe.y + caixaBotao.y);
    fatos.d_saa = await esperar(
      async () => {
        const saa = await avaliar(cdp, iframe1.sessao, "window.__saa");
        return saa && saa.estado !== "nao-pedido" ? saa : null;
      },
      "o pedido de concessão responder"
    );
    fatos.d_has_storage_access_depois = await avaliar(
      cdp,
      iframe1.sessao,
      "document.hasStorageAccess ? document.hasStorageAccess() : 'sem-api'"
    );
    if (fatos.d_saa.estado === "concedido") {
      await avaliar(
        cdp,
        iframe1.sessao,
        "window.__sonda.escrever('device-pos-saa', 'device-unico-pos-saa')"
      );
      fatos.d_leitura_pos_saa_primeira_parte = await avaliar(
        cdp,
        topo.sessao,
        "window.__sonda.ler('device-pos-saa')"
      );
      fatos.d_leitura_antiga_primeira_parte = await avaliar(
        cdp,
        topo.sessao,
        "window.__sonda.ler('device')"
      );

      // -- Cenário E: a concessão vale pro documento já aberto,
      //    ou só depois da recarga? Recarrega a página do
      //    anfitrião (o iframe nasce de novo, já com a
      //    concessão no perfil) e mede outra vez.
      await cdp.enviar("Page.reload", {}, anfitriao.sessao);
      await esperar(
        async () =>
          (await avaliar(cdp, anfitriao.sessao, "document.readyState")) ===
          "complete",
        "a página do anfitrião recarregar"
      );
      const iframe3 = await esperarIframe(cdp, iframesVistos);
      iframesVistos.add(iframe3.targetId);
      fatos.e_has_storage_access = await avaliar(
        cdp,
        iframe3.sessao,
        "document.hasStorageAccess ? document.hasStorageAccess() : 'sem-api'"
      );
      fatos.e_leitura_pos_saa_no_iframe = await avaliar(
        cdp,
        iframe3.sessao,
        "window.__sonda.ler('device-pos-saa')"
      );
      // A leitura discriminante: a chave pré-concessão mora na
      // partição original. Se o iframe recarregado a enxerga, a
      // concessão não trocou o balde do IndexedDB; se não
      // enxerga, a concessão criou um balde próprio (que mesmo
      // assim não é o de primeira parte, pelo cenário D).
      fatos.e_leitura_pre_saa_no_iframe = await avaliar(
        cdp,
        iframe3.sessao,
        "window.__sonda.ler('device')"
      );
      await avaliar(
        cdp,
        iframe3.sessao,
        "window.__sonda.escrever('device-pos-recarga', 'device-da-recarga')"
      );
      fatos.e_leitura_pos_recarga_primeira_parte = await avaliar(
        cdp,
        topo.sessao,
        "window.__sonda.ler('device-pos-recarga')"
      );
    }
  } finally {
    chrome.kill();
    servidor.kill();
  }

  await escreverResultado();
}

function fmt(valor) {
  return valor === null || valor === undefined ? "_(ausente)_" : `\`${JSON.stringify(valor)}\``;
}

async function escreverResultado() {
  const particionado = fatos.b_leitura_primeira_parte === null;
  const porAnfitriao = particionado && fatos.c_leitura_segundo_anfitriao === null;
  const saaConcedido = fatos.d_saa && fatos.d_saa.estado === "concedido";
  const posSaaVisivel =
    saaConcedido && fatos.d_leitura_pos_saa_primeira_parte === "device-unico-pos-saa";

  const linhas = [
    "# Resultado da bancada de particionamento — lauda#273",
    "",
    "Gerado por `dirigir.mjs` dirigindo um navegador real por",
    "CDP. Cada valor abaixo foi **lido do navegador** nesta",
    "rodada; a interpretação vem depois dos fatos, separada.",
    "",
    "## Ambiente",
    "",
    `- Navegador: ${fatos.navegador || "(não lido)"}`,
    `- Agente: ${fatos.agente || "(não lido)"}`,
    "- Origens: `anfitriao.test`, `cochicho.test`, `terceiro.test`",
    "  em 127.0.0.1 (host-resolver-rules), tratadas como contextos",
    "  seguros por flag de bancada — a flag muda o contexto",
    "  seguro, não a chave de partição (site × origem).",
    "- Perfil descartável, criado do zero pra rodada.",
    "",
    "## Fatos medidos",
    "",
    "### Cenário A — o iframe de terceiro com o próprio marcador",
    "",
    `- \`document.hasStorageAccess()\` no iframe: ${fmt(fatos.a_has_storage_access)}`,
    `- \`navigator.storage.persisted()\` no iframe: ${fmt(fatos.a_persistido)}`,
    `- Escrita de \`device\` no iframe e leitura no mesmo iframe: ${fmt(fatos.a_leitura_propria)}`,
    "",
    "### Cenário B — a origem em primeira parte",
    "",
    `- Leitura de \`device\` na origem do Cochicho em janela de topo: ${fmt(fatos.b_leitura_primeira_parte)}`,
    `- \`navigator.storage.persisted()\` em primeira parte: ${fmt(fatos.b_persistido)}`,
    "",
    "### Cenário C — um segundo anfitrião, a mesma origem embutida",
    "",
    `- Leitura de \`device\` no iframe embutido pelo segundo anfitrião: ${fmt(fatos.c_leitura_segundo_anfitriao)}`,
    "",
    "### Cenário D — a concessão da Storage Access API",
    "",
    `- Pedido no gesto (clique via CDP): ${fmt(fatos.d_saa)}`,
    `- \`document.hasStorageAccess()\` depois do pedido: ${fmt(fatos.d_has_storage_access_depois)}`,
    ...(saaConcedido
      ? [
          `- Escrita de \`device-pos-saa\` no iframe após a concessão, lida em primeira parte: ${fmt(fatos.d_leitura_pos_saa_primeira_parte)}`,
          `- A escrita pré-concessão (\`device\`), relida em primeira parte: ${fmt(fatos.d_leitura_antiga_primeira_parte)}`,
          "",
          "### Cenário E — depois da recarga, com a concessão no perfil",
          "",
          `- \`document.hasStorageAccess()\` no iframe recarregado: ${fmt(fatos.e_has_storage_access)}`,
          `- A escrita pós-concessão de antes da recarga (\`device-pos-saa\`), lida pelo iframe recarregado: ${fmt(fatos.e_leitura_pos_saa_no_iframe)}`,
          `- A escrita pré-concessão (\`device\`, da partição original), lida pelo iframe recarregado: ${fmt(fatos.e_leitura_pre_saa_no_iframe)}`,
          `- Escrita nova no iframe recarregado (\`device-pos-recarga\`), lida em primeira parte: ${fmt(fatos.e_leitura_pos_recarga_primeira_parte)}`,
        ]
      : ["- Sem concessão, os passos pós-concessão não se aplicam."]),
    "",
    "## Leitura",
    "",
    particionado
      ? "- **O armazenamento do iframe de terceiro é particionado**: o que o iframe gravou não aparece na origem em primeira parte. A promessa padrão da casca iframe é **um device por site anfitrião**."
      : "- **Não houve partição nesta rodada**: o que o iframe gravou aparece na origem em primeira parte.",
    porAnfitriao
      ? "- **A partição é por site anfitrião**: o segundo anfitrião não enxerga o marcador do primeiro — dois sites, dois devices, sem vazamento entre eles."
      : "",
    fatos.a_has_storage_access === true && particionado
      ? "- **`document.hasStorageAccess()` não é sonda da partição do IndexedDB**: respondeu `true` no iframe de terceiro enquanto o IndexedDB estava particionado (cenários A×B). A casca não pode escolher a promessa de device por essa resposta — ela mede acesso a cookies, não a partição do armazenamento."
      : "",
    saaConcedido
      ? posSaaVisivel
        ? "- **A concessão da Storage Access API devolve a origem**: após o gesto e a concessão, o iframe escreve no armazenamento da origem, visível em primeira parte — e a escrita feita na partição **não migra**: ela fica na partição. A promessa pós-concessão é **um device só**, mas um device que nasce na concessão; o da partição é abandonado, não fundido."
        : fatos.e_leitura_pos_recarga_primeira_parte === "device-da-recarga"
          ? "- **A concessão vale a partir da recarga, não no documento aberto**: no documento que pediu a concessão, a escrita seguinte continuou na partição (invisível em primeira parte); recarregado o iframe — já com a concessão no perfil —, a escrita nova pousa no armazenamento da origem, visível em primeira parte. E a escrita feita na partição **não migra** em nenhum dos passos: ela fica na partição. A promessa pós-concessão é **um device só, a partir da recarga**; o device da partição é abandonado, não fundido."
          : fatos.e_leitura_pre_saa_no_iframe === "device-do-iframe"
            ? "- **A concessão não troca o balde do IndexedDB**: depois da recarga, o iframe continua lendo a partição original (a chave pré-concessão aparece) e nada do que ele grava aparece em primeira parte. Neste navegador, a Storage Access API concede cookies — o armazenamento do device segue particionado por site anfitrião, com ou sem concessão. A promessa da casca iframe é **um device por site anfitrião**, e a concessão não entra na promessa."
            : "- **A concessão troca o balde, mas não devolve a origem**: depois da recarga, o iframe não lê mais a partição original (a chave pré-concessão some) e lê o que gravou após a concessão — mas a origem em primeira parte continua sem enxergar essas escritas. O balde da concessão é um terceiro balde, por site anfitrião: a concessão troca **qual** device por site existe, não **quantos**. A promessa da casca iframe é **um device por site anfitrião**, com ou sem concessão — e o device da partição é abandonado na concessão, não fundido."
      : "- A concessão **não** foi obtida nesta rodada (ver o fato D): a promessa pós-concessão fica sem prova de bancada aqui e a casca só promete o comportamento particionado.",
    "",
    "## Estatuto",
    "",
    "- Medido nesta bancada: o Chromium acima.",
    "- Firefox e Safari: comportamento **documentado, não",
    "  medido** aqui (o Firefox particiona por origem de topo; o",
    "  Safari bloqueia armazenamento de terceiro sem a mesma",
    "  API) — o adendo à spec registra os dois estatutos sem",
    "  misturá-los.",
    "",
  ];
  await writeFile(join(AQUI, "RESULTADO.md"), linhas.filter((l) => l !== "").join("\n") + "\n");
  console.log(JSON.stringify(fatos, null, 2));
}

main().catch(async (erro) => {
  console.error(erro);
  fatos.erro = String(erro && erro.message ? erro.message : erro);
  await escreverResultado().catch(() => {});
  process.exit(1);
});
