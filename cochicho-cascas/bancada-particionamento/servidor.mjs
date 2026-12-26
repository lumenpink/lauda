// Servidor da bancada de particionamento (lauda#273, decisão
// 6): serve as páginas-sonda por Host, em três origens locais
// distintas — anfitriao.test, cochicho.test, terceiro.test —
// resolvidas pro 127.0.0.1 pelo --host-resolver-rules do
// navegador. Sem dependências: http puro do Node.
//
// Uso: node servidor.mjs [porta]   (padrão: 8800)

import { createServer } from "node:http";
import { readFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const porta = Number(process.argv[2] || 8800);
const base = join(dirname(fileURLToPath(import.meta.url)), "paginas");

// Qual página cada origem serve em cada caminho. A sonda é a
// página do iframe (cochicho.test/sonda.html); a de topo é a
// mesma origem em primeira parte (cochicho.test/).
const ROTAS = {
  "anfitriao.test": { "/": "anfitriao.html" },
  "terceiro.test": { "/": "terceiro.html" },
  "cochicho.test": { "/": "topo.html", "/sonda.html": "sonda.html" },
};

createServer(async (req, res) => {
  const host = (req.headers.host || "").split(":")[0];
  const rotas = ROTAS[host];
  const arquivo = rotas && rotas[req.url];
  if (!arquivo) {
    res.writeHead(404, { "content-type": "text/plain; charset=utf-8" });
    res.end("fora da bancada");
    return;
  }
  try {
    const corpo = await readFile(join(base, arquivo));
    res.writeHead(200, { "content-type": "text/html; charset=utf-8" });
    res.end(corpo);
  } catch (erro) {
    res.writeHead(500, { "content-type": "text/plain; charset=utf-8" });
    res.end(String(erro));
  }
}).listen(porta, "127.0.0.1", () => {
  console.log(`bancada ouvindo em 127.0.0.1:${porta}`);
});
