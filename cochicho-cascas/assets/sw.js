// Service worker da casca autônoma do Cochicho (lauda#273,
// decisão 7). O contrato é o da crate `cochicho-cascas`
// (`pwa.rs`): cache-first SÓ do esqueleto abaixo; todo o resto
// é rede-sempre — este arquivo nunca cacheia tráfego XMPP/API
// nem resposta de conversa. Offline, a casca abre e declara o
// estado: a conversa exige conexão.
const CACHE = "cochicho-casca-v1";
const ESQUELETO = [
  "/",
  "/autonomo.html",
  "/iframe.html",
  "/manifest.webmanifest",
  "/sw.js",
  "/cochicho.js",
  "/cochicho_bg.wasm",
  "/icones/cochicho-192.png",
  "/icones/cochicho-512.png",
];

self.addEventListener("install", (evento) => {
  evento.waitUntil(
    caches
      .open(CACHE)
      .then((cache) => cache.addAll(ESQUELETO))
      .then(() => self.skipWaiting())
  );
});

self.addEventListener("activate", (evento) => {
  // Aposenta os esqueletos de versões anteriores do cache.
  evento.waitUntil(
    caches
      .keys()
      .then((nomes) =>
        Promise.all(
          nomes
            .filter((nome) => nome !== CACHE)
            .map((nome) => caches.delete(nome))
        )
      )
      .then(() => self.clients.claim())
  );
});

self.addEventListener("fetch", (evento) => {
  const url = new URL(evento.request.url);
  const doEsqueleto =
    evento.request.method === "GET" &&
    url.origin === self.location.origin &&
    ESQUELETO.includes(url.pathname);
  if (!doEsqueleto) {
    // rede-sempre: sem respondWith, o navegador vai à rede —
    // e sem rede, falha como falha qualquer conversa: a casca
    // declara o estado, não inventa dado.
    return;
  }
  evento.respondWith(
    caches
      .match(evento.request)
      .then((emCache) => emCache || fetch(evento.request))
  );
});
