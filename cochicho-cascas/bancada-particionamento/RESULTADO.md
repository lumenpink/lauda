# Resultado da bancada de particionamento — lauda#273
Gerado por `dirigir.mjs` dirigindo um navegador real por
CDP. Cada valor abaixo foi **lido do navegador** nesta
rodada; a interpretação vem depois dos fatos, separada.
## Ambiente
- Navegador: Chrome/161.0.8219.4
- Agente: Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) HeadlessChrome/161.0.0.0 Safari/537.36
- Origens: `anfitriao.test`, `cochicho.test`, `terceiro.test`
  em 127.0.0.1 (host-resolver-rules), tratadas como contextos
  seguros por flag de bancada — a flag muda o contexto
  seguro, não a chave de partição (site × origem).
- Perfil descartável, criado do zero pra rodada.
## Fatos medidos
### Cenário A — o iframe de terceiro com o próprio marcador
- `document.hasStorageAccess()` no iframe: `true`
- `navigator.storage.persisted()` no iframe: `false`
- Escrita de `device` no iframe e leitura no mesmo iframe: `"device-do-iframe"`
### Cenário B — a origem em primeira parte
- Leitura de `device` na origem do Cochicho em janela de topo: _(ausente)_
- `navigator.storage.persisted()` em primeira parte: `false`
### Cenário C — um segundo anfitrião, a mesma origem embutida
- Leitura de `device` no iframe embutido pelo segundo anfitrião: _(ausente)_
### Cenário D — a concessão da Storage Access API
- Pedido no gesto (clique via CDP): `{"estado":"concedido"}`
- `document.hasStorageAccess()` depois do pedido: `true`
- Escrita de `device-pos-saa` no iframe após a concessão, lida em primeira parte: _(ausente)_
- A escrita pré-concessão (`device`), relida em primeira parte: _(ausente)_
### Cenário E — depois da recarga, com a concessão no perfil
- `document.hasStorageAccess()` no iframe recarregado: `true`
- A escrita pós-concessão de antes da recarga (`device-pos-saa`), lida pelo iframe recarregado: `"device-unico-pos-saa"`
- A escrita pré-concessão (`device`, da partição original), lida pelo iframe recarregado: `"device-do-iframe"`
- Escrita nova no iframe recarregado (`device-pos-recarga`), lida em primeira parte: _(ausente)_
## Leitura
- **O armazenamento do iframe de terceiro é particionado**: o que o iframe gravou não aparece na origem em primeira parte. A promessa padrão da casca iframe é **um device por site anfitrião**.
- **A partição é por site anfitrião**: o segundo anfitrião não enxerga o marcador do primeiro — dois sites, dois devices, sem vazamento entre eles.
- **`document.hasStorageAccess()` não é sonda da partição do IndexedDB**: respondeu `true` no iframe de terceiro enquanto o IndexedDB estava particionado (cenários A×B). A casca não pode escolher a promessa de device por essa resposta — ela mede acesso a cookies, não a partição do armazenamento.
- **A concessão não troca o balde do IndexedDB**: depois da recarga, o iframe continua lendo a partição original (a chave pré-concessão aparece) e nada do que ele grava aparece em primeira parte. Neste navegador, a Storage Access API concede cookies — o armazenamento do device segue particionado por site anfitrião, com ou sem concessão. A promessa da casca iframe é **um device por site anfitrião**, e a concessão não entra na promessa.
## Estatuto
- Medido nesta bancada: o Chromium acima.
- Firefox e Safari: comportamento **documentado, não
  medido** aqui (o Firefox particiona por origem de topo; o
  Safari bloqueia armazenamento de terceiro sem a mesma
  API) — o adendo à spec registra os dois estatutos sem
  misturá-los.
