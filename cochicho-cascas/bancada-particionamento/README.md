# Bancada de particionamento — lauda#273

O instrumento do estudo nomeado no comentário 21244 do
lauda#273 (spec de desenho, §9 e §12(b)): medir, num navegador
real, o que acontece com o IndexedDB da origem do Cochicho
dentro de um iframe de terceiro — com e sem Storage Access
API. O resultado medido está em `RESULTADO.md` (gerado pela
rodada) e o veredito virou adendo à spec de desenho.

## Como rodar

```sh
node dirigir.mjs
```

O driver sobe o `servidor.mjs` (três origens locais —
`anfitriao.test`, `cochicho.test`, `terceiro.test` — servidas
por Host na mesma porta), abre um Chromium real com perfil
descartável e o dirige por CDP (WebSocket nativo do Node, sem
dependências): escreve um marcador no IndexedDB pelo iframe,
tenta lê-lo da origem em primeira parte e do iframe de um
segundo anfitrião, pede a concessão da Storage Access API com
um clique de verdade e mede de novo — inclusive depois da
recarga, com a leitura discriminante da chave pré-concessão,
que é a que separa "a concessão trocou o balde" de "a
concessão não mexe no IndexedDB".

Flags de bancada no lançamento do navegador (sem efeito na
partição, que é chaveada por site × origem): `--no-sandbox`
(o ambiente roda como root), `--no-proxy-server` (o proxy de
saída do ambiente engoliria os `.test`),
`--unsafely-treat-insecure-origin-as-secure` pras três
origens (contexto seguro é requisito das APIs medidas) e
`--host-resolver-rules` pros nomes apontarem pro 127.0.0.1.

## Estatuto

- **Medido**: Chromium (a versão exata está no `RESULTADO.md`).
- **Documentado, não medido**: Firefox e Safari — nenhum dos
  dois está instalado neste ambiente. O adendo à spec registra
  os dois estatutos sem misturá-los.
