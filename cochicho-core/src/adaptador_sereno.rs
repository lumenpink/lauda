//! O adaptador Sereno do núcleo (spec de desenho, §6; spec de
//! implementação do lauda#271): o cliente da API do bouncer que
//! alimenta o mesmo modelo de conversa do modo direto. Aqui moram
//! a **porta HTTP** (o núcleo não abre socket — quem implementa é
//! a plataforma, no molde da costura de canal do #269), o
//! **`ClienteSereno`** com as operações do contrato (sereno#14) e o
//! **parser SSE** dos eventos.
//!
//! Fronteira (spec de desenho, §3.3): tipo da API não vaza pra fora
//! deste módulo e do [`crate::sereno`]; a implementação da porta de
//! sessão (`SessaoSereno` sobre este cliente) pousa quando o PR
//! #300 mergear, com o mapeamento de erros da decisão 7 da spec de
//! implementação.

use std::collections::VecDeque;
use std::fmt;

use jid::BareJid;

use serde::Deserialize;

use crate::sereno::{
    Casca, CodigoErro, Cobertura, Confianca, ConfiancaPedido, Contato, Conversa, Dispositivo,
    DispositivoContato, DispositivoProprio, EmissaoPedido, EnvelopeErro, EnvioPedido, Escopo,
    EstadoMensagem, Evento, LeituraPedido, Mensagem, PaginaMensagens, Presenca, Sala, SessaoCriada,
    SessaoRenovada, SessaoResumo, TipoEvento,
};

/// Método HTTP dos pedidos da porta (só os que a API usa).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetodoHttp {
    /// `GET`
    Get,
    /// `POST`
    Post,
    /// `DELETE`
    Delete,
}

/// Um pedido HTTP montado pelo cliente: caminho completo (base +
/// recurso), cabeçalhos em ordem e corpo JSON em texto, quando há.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PedidoHttp {
    /// O método.
    pub metodo: MetodoHttp,
    /// A URL completa do recurso.
    pub caminho: String,
    /// Cabeçalhos `(nome, valor)`, na ordem de envio.
    pub cabecalhos: Vec<(String, String)>,
    /// O corpo JSON, quando o pedido tem corpo.
    pub corpo: Option<String>,
}

/// Uma resposta HTTP comum, inteira em memória.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RespostaHttp {
    /// O status HTTP.
    pub status: u16,
    /// O corpo em texto (JSON, nos endpoints da API).
    pub corpo: String,
}

/// A abertura de um fluxo (o SSE do `/v1/eventos`): o status vem
/// antes do primeiro pedaço, porque status de erro é envelope JSON,
/// não fluxo — o cliente drena o fluxo pra montar o erro.
#[derive(Debug)]
pub struct RespostaFluxo<F: CanalTextos> {
    /// O status HTTP da abertura.
    pub status: u16,
    /// O fluxo de pedaços de texto.
    pub fluxo: F,
}

/// Erro da porta HTTP, nomeado por estágio (no molde do
/// `ErroTransporte`): quem abre a conexão é quem viu o erro — a
/// porta classifica, o cliente não inventa estágio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ErroHttp {
    /// Resolução de nome da base falhou.
    Dns(String),
    /// A negociação TLS falhou.
    Tls(String),
    /// Conexão recusada ou host inacessível.
    Recusado(String),
    /// O canal/fluxo fechou.
    CanalFechado,
    /// A plataforma devolveu algo fora do esperado da porta.
    Protocolo(String),
}

impl fmt::Display for ErroHttp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ErroHttp::Dns(d) => write!(f, "dns: {d}"),
            ErroHttp::Tls(d) => write!(f, "tls: {d}"),
            ErroHttp::Recusado(d) => write!(f, "recusado: {d}"),
            ErroHttp::CanalFechado => write!(f, "canal-fechado"),
            ErroHttp::Protocolo(d) => write!(f, "protocolo: {d}"),
        }
    }
}

impl std::error::Error for ErroHttp {}

/// Um canal de pedaços de texto: a forma de um corpo em fluxo (o
/// `ReadableStream` do fetch, no navegador). Pedaço não é frame: o
/// corte pode cair em qualquer ponto, e quem monta frames é o
/// parser SSE do núcleo.
#[allow(async_fn_in_trait)]
pub trait CanalTextos {
    /// O próximo pedaço, ou `None` se o fluxo fechou.
    async fn receber(&mut self) -> Option<String>;

    /// Fecha o canal.
    async fn fechar(&mut self);
}

/// A porta HTTP do núcleo (spec de implementação do lauda#271,
/// decisão 2). `async fn` em trait e sem `Send` pelo mesmo motivo
/// das outras portas: implementações só desta casa, futuros
/// dirigidos pelo executor da casca, thread única do navegador.
#[allow(async_fn_in_trait)]
pub trait PortaHttp {
    /// O fluxo que `abrir_fluxo` produz.
    type Fluxo: CanalTextos;

    /// Executa um pedido comum e devolve a resposta inteira.
    async fn executar(&mut self, pedido: PedidoHttp) -> Result<RespostaHttp, ErroHttp>;

    /// Abre um pedido em fluxo (o SSE): devolve o status e o canal
    /// de pedaços, sem esperar o corpo.
    async fn abrir_fluxo(&mut self, pedido: PedidoHttp) -> Result<RespostaFluxo<Self::Fluxo>, ErroHttp>;
}

/// O erro da API já interpretado: o envelope do contrato
/// atravessou intacto — código nomeado (inclusive desconhecido,
/// preservado), status e o escopo faltante, quando nomeado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErroApi {
    /// O status HTTP da resposta.
    pub status: u16,
    /// O código nomeado do contrato.
    pub codigo: CodigoErro,
    /// A mensagem do envelope (texto pra log; quem decide é o
    /// código).
    pub mensagem: String,
    /// O escopo faltante, só em `token-escopo-insuficiente`.
    pub escopo_faltante: Option<Escopo>,
}

/// Erro do adaptador Sereno, nomeado por estágio (spec de
/// implementação, decisão 7). O detalhe nunca carrega o token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ErroSereno {
    /// O Sereno respondeu com o envelope do contrato.
    Api(ErroApi),
    /// A porta HTTP falhou, com o estágio dela.
    Transporte(ErroHttp),
    /// Resposta fora do contrato: JSON malformado, campo
    /// obrigatório faltando, status sem envelope, `dados` de
    /// evento fora da forma.
    Protocolo(String),
    /// Operação autenticada sem sessão emitida (o análogo do
    /// `ErroSessao::SessaoFechada` da porta de sessão).
    SessaoAusente,
    /// Configuração local inválida, antes de qualquer pedido.
    Configuracao(String),
}

impl fmt::Display for ErroSereno {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ErroSereno::Api(e) => {
                write!(f, "api: {} (http {})", e.codigo.texto(), e.status)
            }
            ErroSereno::Transporte(e) => write!(f, "transporte: {e}"),
            ErroSereno::Protocolo(d) => write!(f, "protocolo: {d}"),
            ErroSereno::SessaoAusente => write!(f, "sessao-ausente"),
            ErroSereno::Configuracao(d) => write!(f, "configuracao: {d}"),
        }
    }
}

impl std::error::Error for ErroSereno {}

/// Um evento cru do fluxo SSE, como o parser o entrega: os campos
/// do frame, sem interpretação do payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventoCruSse {
    /// O `id:` do frame (o cursor de reconexão).
    pub id: Option<String>,
    /// O `event:` do frame (o tipo, duplicado no payload por
    /// contrato).
    pub evento: Option<String>,
    /// O `data:` do frame, com as linhas juntas por `\n`.
    pub dados: String,
}

/// O parser SSE (spec de implementação, decisão 5): máquina pura
/// texto → frames. Acumula pedaços (o corte pode cair em qualquer
/// ponto), separa frames por linha em branco, ignora comentários e
/// campos desconhecidos — a forma da especificação do SSE.
#[derive(Debug, Default)]
pub struct AnalisadorSse {
    /// Texto recebido ainda sem frame completo.
    buffer: String,
    /// O `id:` em montagem no frame corrente.
    id: Option<String>,
    /// O `event:` em montagem no frame corrente.
    evento: Option<String>,
    /// As linhas `data:` do frame corrente.
    dados: Vec<String>,
}

impl AnalisadorSse {
    /// Um parser novo, sem nada acumulado.
    pub fn new() -> Self {
        AnalisadorSse::default()
    }

    /// Alimenta um pedaço e devolve os frames que ele completou.
    /// Frame sem `data:` não é despachado (a regra do SSE); frame
    /// incompleto no fim do fluxo é descartado, não meio-entregue.
    pub fn empurrar(&mut self, pedaco: &str) -> Vec<EventoCruSse> {
        self.buffer.push_str(pedaco);
        let mut prontos = Vec::new();
        while let Some(pos) = self.buffer.find('\n') {
            let linha: String = self.buffer.drain(..=pos).collect();
            let linha = linha.trim_end_matches(['\n', '\r']);
            self.processar_linha(linha, &mut prontos);
        }
        prontos
    }

    /// Uma linha completa do fluxo: monta o frame corrente ou, na
    /// linha em branco, despacha o que estiver montado.
    fn processar_linha(&mut self, linha: &str, prontos: &mut Vec<EventoCruSse>) {
        if linha.is_empty() {
            if !self.dados.is_empty() {
                prontos.push(EventoCruSse {
                    id: self.id.take(),
                    evento: self.evento.take(),
                    dados: self.dados.join("\n"),
                });
                self.dados.clear();
            } else {
                self.id = None;
                self.evento = None;
            }
            return;
        }
        if linha.starts_with(':') {
            return; // comentário (o keep-alive do servidor)
        }
        let (campo, valor) = match linha.split_once(':') {
            Some((campo, valor)) => (campo, valor.strip_prefix(' ').unwrap_or(valor)),
            None => (linha, ""),
        };
        match campo {
            "data" => self.dados.push(valor.to_owned()),
            "event" => self.evento = Some(valor.to_owned()),
            // `id` com NUL é ignorado (a regra do SSE contra cursor
            // envenenado).
            "id" if !valor.contains('\0') => self.id = Some(valor.to_owned()),
            _ => {} // campo desconhecido: ignora, pela especificação
        }
    }
}

/// Percent-encode de um segmento de caminho: fica legível o que é
/// `pchar` seguro pro contrato (`@` inclusive — JID sem codificar o
/// `@` é o que os logs leem); todo o resto vira `%XX`.
fn codificar_segmento(texto: &str) -> String {
    codificar(texto, true)
}

/// Percent-encode de um valor de consulta: aí nem o `@` fica —
/// valor de consulta não é endereço pra olho humano.
fn codificar_parametro(texto: &str) -> String {
    codificar(texto, false)
}

fn codificar(texto: &str, preservar_arroba: bool) -> String {
    let mut saida = String::with_capacity(texto.len());
    for &b in texto.as_bytes() {
        let seguro = b.is_ascii_alphanumeric()
            || matches!(b, b'-' | b'.' | b'_' | b'~')
            || (preservar_arroba && b == b'@');
        if seguro {
            saida.push(char::from(b));
        } else {
            saida.push_str(&format!("%{b:02X}"));
        }
    }
    saida
}

// As formas de `dados` por tipo de evento (api.md §4.7), lidas do
// objeto Evento pelo cliente: tipo conhecido com a carga fora
// destas formas é erro de protocolo, não evento pela metade.

#[derive(Deserialize)]
struct MensagemEstadoDados {
    id: String,
    #[serde(default)]
    estado: Option<EstadoMensagem>,
    #[serde(default)]
    cobertura: Option<Cobertura>,
    #[serde(default)]
    estagio: Option<String>,
}

#[derive(Deserialize)]
struct PresencaMudancaDados {
    jid: String,
    presenca: Presenca,
}

#[derive(Deserialize)]
struct JidDados {
    jid: String,
}

#[derive(Deserialize)]
struct ConfiancaMudancaDados {
    jid: String,
    device_id: u32,
    confianca: Confianca,
}

#[derive(Deserialize)]
struct SerenoConexaoDados {
    conectado: bool,
    #[serde(default)]
    desde: Option<String>,
}

/// Um evento da sessão já tipado pelo cliente (spec de
/// implementação, decisão 5): a forma de `dados` interpretada pelo
/// `tipo`. Tipo fora do vocabulário pousa em `Desconhecido` sem
/// derrubar o fluxo (o contrato evolui aditivo — api.md §7).
#[derive(Debug, Clone, PartialEq)]
pub enum EventoSessao {
    /// `mensagem.nova`: chegou mensagem (decifrada ou ilegível).
    MensagemNova(Mensagem),
    /// `mensagem.estado`: a saída mudou de estado, ou a cobertura
    /// do fan-out fechou.
    MensagemEstado {
        /// O `id` da mensagem.
        id: String,
        /// O estado novo, quando o evento o traz.
        estado: Option<crate::sereno::EstadoMensagem>,
        /// A cobertura do fan-out, quando o evento a traz.
        cobertura: Option<crate::sereno::Cobertura>,
        /// O estágio da falha, quando o evento o nomeia (api.md
        /// §4.5: `falha` com estágio).
        estagio: Option<String>,
    },
    /// `presenca.mudanca`: a presença de um contato mudou.
    PresencaMudanca {
        /// O contato.
        jid: String,
        /// A presença nova.
        presenca: crate::sereno::Presenca,
    },
    /// `dispositivos.mudanca`: a devicelist da conta ou de um
    /// contato mudou.
    DispositivosMudanca {
        /// O JID afetado.
        jid: String,
    },
    /// `confianca.mudanca`: a confiança de um device mudou (em
    /// qualquer sessão).
    ConfiancaMudanca {
        /// O contato dono do device.
        jid: String,
        /// O device.
        device_id: u32,
        /// A confiança nova.
        confianca: Confianca,
    },
    /// `sereno.conexao`: o device conectou/desconectou do Prosody.
    SerenoConexao {
        /// Se conectou (`true`) ou desconectou (`false`).
        conectado: bool,
        /// Desde quando, ISO-8601 UTC, quando o evento o traz.
        desde: Option<String>,
    },
    /// `sincronizacao.necessaria`: o cursor caiu fora da retenção
    /// — quem reage (refazer os `GET`) é a casca, não o cliente.
    SincronizacaoNecessaria,
    /// Tipo fora do vocabulário deste cliente: preservado, com a
    /// carga crua, e o fluxo segue.
    Desconhecido {
        /// O tipo como veio do fio.
        tipo: String,
        /// A carga crua.
        dados: serde_json::Value,
    },
}

/// Configuração do cliente, montada pela casca (spec de desenho,
/// §3.2): o núcleo recebe os valores prontos.
///
/// Não deriva `Debug` de propósito: a `origem` e a `casca` são
/// metade da autenticação (o vínculo da §2.6 do contrato), e o
/// cliente inteiro evita `Debug` pelo mesmo motivo do
/// `ConfigConexao` — segredo e credencial não aparecem em log.
pub struct ConfigSereno {
    /// A URL base do serviço, com o prefixo de deploy (o `/sereno`
    /// do OpenAPI é configuração de implantação).
    pub url_base: String,
    /// A casca que este cliente é.
    pub casca: Casca,
    /// A origem desta casca, apresentada no `Origin` de todo
    /// pedido (a emissão a exige; as chamadas autenticadas são
    /// conferidas contra ela pelo vínculo).
    pub origem: String,
}

/// A sessão ativa guardada no cliente: o token e o registro da
/// emissão. **Só em memória** — persistir credencial é decisão
/// visível da casca (spec de desenho, §11.4), nunca default do
/// núcleo.
struct SessaoAtiva {
    token: String,
    criada: SessaoCriada,
}

/// O fluxo de eventos aberto: o canal, o parser e os frames já
/// parseados ainda não entregues.
struct FluxoEventos<F: CanalTextos> {
    canal: F,
    analisador: AnalisadorSse,
    fila: VecDeque<EventoCruSse>,
}

/// O cliente da API do Sereno sobre a porta HTTP. Não deriva
/// `Debug`: guarda o token da sessão.
pub struct ClienteSereno<P: PortaHttp> {
    porta: P,
    config: ConfigSereno,
    sessao: Option<SessaoAtiva>,
    eventos: Option<FluxoEventos<P::Fluxo>>,
    ultimo_evento_id: Option<String>,
}

impl<P: PortaHttp> ClienteSereno<P> {
    /// Cria o cliente sobre a porta e a configuração dadas.
    /// Valida a forma local (decisão 4 da spec de implementação):
    /// `url_base` vazia, sem esquema ou em claro fora de host local
    /// de bancada é `Configuracao`, antes de qualquer pedido.
    pub fn new(porta: P, config: ConfigSereno) -> Result<Self, ErroSereno> {
        let base = config.url_base.trim();
        if base.is_empty() {
            return Err(ErroSereno::Configuracao(
                "url_base vazia: o endereço do Sereno é configuração obrigatória".to_owned(),
            ));
        }
        if let Some(resto) = base.strip_prefix("https://") {
            if resto.is_empty() {
                return Err(ErroSereno::Configuracao(
                    "url_base sem host depois do esquema".to_owned(),
                ));
            }
        } else if let Some(resto) = base.strip_prefix("http://") {
            // A exceção nomeada da decisão 4: bancada local não tem
            // TLS; fora dela, token não anda em claro.
            let host = resto.split(['/', ':']).next().unwrap_or("");
            if !matches!(host, "localhost" | "127.0.0.1" | "[::1]") {
                return Err(ErroSereno::Configuracao(format!(
                    "url_base em claro fora de host local: {base}"
                )));
            }
        } else {
            return Err(ErroSereno::Configuracao(format!(
                "url_base sem esquema https: {base}"
            )));
        }
        Ok(ClienteSereno {
            porta,
            config,
            sessao: None,
            eventos: None,
            ultimo_evento_id: None,
        })
    }

    /// A sessão ativa, se há uma emitida e vigente neste cliente.
    pub fn sessao(&self) -> Option<&SessaoCriada> {
        self.sessao.as_ref().map(|s| &s.criada)
    }

    /// Emite a sessão pela troca OIDC (api.md §3): devolve o
    /// registro com o token — a única vez em que ele aparece — e o
    /// guarda em memória pras chamadas seguintes.
    pub async fn emitir_sessao(
        &mut self,
        token_oidc: &str,
        escopos: &[Escopo],
    ) -> Result<SessaoCriada, ErroSereno> {
        let pedido = EmissaoPedido {
            casca: self.config.casca.clone(),
            token_oidc: token_oidc.to_owned(),
            escopos: if escopos.is_empty() {
                None
            } else {
                Some(escopos.to_vec())
            },
        };
        let corpo = Self::serializar(&pedido)?;
        let http = PedidoHttp {
            metodo: MetodoHttp::Post,
            caminho: self.url("v1/sessoes"),
            cabecalhos: vec![("Origin".to_owned(), self.config.origem.clone())],
            corpo: Some(corpo),
        };
        let criada: SessaoCriada = self.executar_json(http, 201).await?;
        self.sessao = Some(SessaoAtiva {
            token: criada.token.clone(),
            criada: criada.clone(),
        });
        Ok(criada)
    }

    /// Renova a sessão do token apresentado (api.md §2.5): estende
    /// a expiração sem mudar escopo, casca nem origem.
    pub async fn renovar_sessao(&mut self) -> Result<SessaoRenovada, ErroSereno> {
        let http = self.pedido(MetodoHttp::Post, "v1/sessoes/atual/renovar", None)?;
        let renovada: SessaoRenovada = self.executar_json(http, 200).await?;
        if let Some(sessao) = &mut self.sessao {
            sessao.criada.expira_em = renovada.expira_em.clone();
        }
        Ok(renovada)
    }

    /// Lista os registros de sessão da conta (escopo `sessoes`).
    pub async fn listar_sessoes(&mut self) -> Result<Vec<SessaoResumo>, ErroSereno> {
        let http = self.pedido(MetodoHttp::Get, "v1/sessoes", None)?;
        self.executar_json(http, 200).await
    }

    /// Revoga uma sessão pelo id (escopo `sessoes`).
    pub async fn revogar_sessao(&mut self, sessao_id: &str) -> Result<(), ErroSereno> {
        let recurso = format!("v1/sessoes/{}", codificar_segmento(sessao_id));
        let http = self.pedido(MetodoHttp::Delete, &recurso, None)?;
        self.executar_sem_corpo(http, 204).await
    }

    /// Revoga todas as sessões de uma casca de uma vez (escopo
    /// `sessoes`) — a resposta a "o token daquela casca vazou".
    /// Revogar a **própria** casca derruba a sessão deste cliente
    /// junto: ela é esquecida localmente.
    pub async fn revogar_sessoes_da_casca(&mut self, casca: Casca) -> Result<(), ErroSereno> {
        let recurso = format!("v1/sessoes?casca={}", codificar_parametro(casca.texto()));
        let http = self.pedido(MetodoHttp::Delete, &recurso, None)?;
        self.executar_sem_corpo(http, 204).await?;
        if casca == self.config.casca {
            self.sessao = None;
            self.eventos = None;
        }
        Ok(())
    }

    /// Revoga a própria sessão (qualquer sessão pode, sem escopo
    /// extra) e a esquece localmente.
    pub async fn revogar_a_propria_sessao(&mut self) -> Result<(), ErroSereno> {
        let id = match &self.sessao {
            Some(sessao) => sessao.criada.sessao_id.clone(),
            None => return Err(ErroSereno::SessaoAusente),
        };
        let recurso = format!("v1/sessoes/{}", codificar_segmento(&id));
        let http = self.pedido(MetodoHttp::Delete, &recurso, None)?;
        let resultado = self.executar_sem_corpo(http, 204).await;
        // Sucesso ou sessão já morta no servidor: localmente, acabou.
        self.sessao = None;
        self.eventos = None;
        resultado
    }

    /// O estado do device do Sereno (escopo `leitura`).
    pub async fn dispositivo(&mut self) -> Result<Dispositivo, ErroSereno> {
        let http = self.pedido(MetodoHttp::Get, "v1/dispositivo", None)?;
        self.executar_json(http, 200).await
    }

    /// Os devices da conta, o do Sereno marcado (escopo `leitura`).
    pub async fn dispositivos_da_conta(&mut self) -> Result<Vec<DispositivoProprio>, ErroSereno> {
        let http = self.pedido(MetodoHttp::Get, "v1/dispositivos", None)?;
        self.executar_json(http, 200).await
    }

    /// As conversas 1:1 com última mensagem, não lidas e presença
    /// (escopo `leitura`).
    pub async fn conversas(&mut self) -> Result<Vec<Conversa>, ErroSereno> {
        let http = self.pedido(MetodoHttp::Get, "v1/conversas", None)?;
        self.executar_json(http, 200).await
    }

    /// Uma página de mensagens da conversa, da mais recente pra
    /// trás (escopo `leitura`): `antes_de` é o cursor (`id` de uma
    /// mensagem) e `limite` o tamanho da página (contrato: padrão
    /// 50, teto 100 — quem valida é o servidor).
    pub async fn mensagens(
        &mut self,
        conversa: &BareJid,
        antes_de: Option<&str>,
        limite: Option<u16>,
    ) -> Result<PaginaMensagens, ErroSereno> {
        let mut recurso = format!(
            "v1/conversas/{}/mensagens",
            codificar_segmento(&conversa.to_string())
        );
        let mut parametros: Vec<String> = Vec::new();
        if let Some(cursor) = antes_de {
            parametros.push(format!("antes_de={}", codificar_parametro(cursor)));
        }
        if let Some(limite) = limite {
            parametros.push(format!("limite={limite}"));
        }
        if !parametros.is_empty() {
            recurso.push('?');
            recurso.push_str(&parametros.join("&"));
        }
        let http = self.pedido(MetodoHttp::Get, &recurso, None)?;
        self.executar_json(http, 200).await
    }

    /// Envia texto pra conversa (escopo `envio`): o Sereno cifra
    /// com fan-out e a resposta é a mensagem `pendente` do `202`;
    /// o desfecho chega pelo evento `mensagem.estado`.
    pub async fn enviar_mensagem(
        &mut self,
        conversa: &BareJid,
        texto: &str,
    ) -> Result<Mensagem, ErroSereno> {
        let recurso = format!(
            "v1/conversas/{}/mensagens",
            codificar_segmento(&conversa.to_string())
        );
        let corpo = Self::serializar(&EnvioPedido {
            texto: texto.to_owned(),
        })?;
        let http = self.pedido(MetodoHttp::Post, &recurso, Some(corpo))?;
        self.executar_json(http, 202).await
    }

    /// Marca a conversa lida até a mensagem indicada (escopo
    /// `leitura`; a leitura é da conta, não da sessão).
    pub async fn marcar_lida(&mut self, conversa: &BareJid, ate_id: &str) -> Result<(), ErroSereno> {
        let recurso = format!(
            "v1/conversas/{}/leitura",
            codificar_segmento(&conversa.to_string())
        );
        let corpo = Self::serializar(&LeituraPedido {
            ate_id: ate_id.to_owned(),
        })?;
        let http = self.pedido(MetodoHttp::Post, &recurso, Some(corpo))?;
        self.executar_sem_corpo(http, 204).await
    }

    /// Confirma que a casca processou/exibiu a mensagem — o ack
    /// que move `entregue → confirmada` na entrada (escopo
    /// `leitura`).
    pub async fn confirmar_mensagem(&mut self, mensagem_id: &str) -> Result<(), ErroSereno> {
        let recurso = format!(
            "v1/mensagens/{}/confirmacao",
            codificar_segmento(mensagem_id)
        );
        let http = self.pedido(MetodoHttp::Post, &recurso, None)?;
        self.executar_sem_corpo(http, 204).await
    }

    /// O contato e a presença básica dele (escopo `leitura`).
    pub async fn contato(&mut self, jid: &BareJid) -> Result<Contato, ErroSereno> {
        let recurso = format!("v1/contatos/{}", codificar_segmento(&jid.to_string()));
        let http = self.pedido(MetodoHttp::Get, &recurso, None)?;
        self.executar_json(http, 200).await
    }

    /// Os devices conhecidos do contato, com fingerprint e
    /// confiança (escopo `leitura`).
    pub async fn dispositivos_do_contato(
        &mut self,
        jid: &BareJid,
    ) -> Result<Vec<DispositivoContato>, ErroSereno> {
        let recurso = format!(
            "v1/contatos/{}/dispositivos",
            codificar_segmento(&jid.to_string())
        );
        let http = self.pedido(MetodoHttp::Get, &recurso, None)?;
        self.executar_json(http, 200).await
    }

    /// Marca a confiança de um device do contato (escopo
    /// `confianca`): revogar exclui o device do fan-out.
    pub async fn marcar_confianca(
        &mut self,
        jid: &BareJid,
        device_id: u32,
        estado: Confianca,
    ) -> Result<DispositivoContato, ErroSereno> {
        let recurso = format!(
            "v1/contatos/{}/dispositivos/{device_id}/confianca",
            codificar_segmento(&jid.to_string())
        );
        let corpo = Self::serializar(&ConfiancaPedido { estado })?;
        let http = self.pedido(MetodoHttp::Post, &recurso, Some(corpo))?;
        self.executar_json(http, 200).await
    }

    /// Os bookmarks de salas da conta (escopo `leitura`; leitura
    /// na v1).
    pub async fn salas(&mut self) -> Result<Vec<Sala>, ErroSereno> {
        let http = self.pedido(MetodoHttp::Get, "v1/salas", None)?;
        self.executar_json(http, 200).await
    }

    /// Abre o fluxo de eventos da sessão (escopo `leitura`),
    /// retomando do último cursor conhecido (`Last-Event-ID`),
    /// quando há um. Abrir com um fluxo já aberto fecha o anterior.
    pub async fn abrir_eventos(&mut self) -> Result<(), ErroSereno> {
        self.fechar_eventos().await;
        let mut http = self.pedido(MetodoHttp::Get, "v1/eventos", None)?;
        http.cabecalhos
            .push(("Accept".to_owned(), "text/event-stream".to_owned()));
        if let Some(cursor) = &self.ultimo_evento_id {
            http.cabecalhos
                .push(("Last-Event-ID".to_owned(), cursor.clone()));
        }
        let resposta = self
            .porta
            .abrir_fluxo(http)
            .await
            .map_err(ErroSereno::Transporte)?;
        if resposta.status != 200 {
            // Status de erro é envelope JSON, não fluxo: drena pra
            // montar o erro nomeado.
            let mut fluxo = resposta.fluxo;
            let mut corpo = String::new();
            while let Some(pedaco) = fluxo.receber().await {
                corpo.push_str(&pedaco);
            }
            return Err(self.erro_de_resposta(resposta.status, &corpo));
        }
        self.eventos = Some(FluxoEventos {
            canal: resposta.fluxo,
            analisador: AnalisadorSse::new(),
            fila: VecDeque::new(),
        });
        Ok(())
    }

    /// O próximo evento do fluxo, já tipado. Fluxo fechado (ou
    /// nunca aberto) é `Transporte(CanalFechado)` — reportado uma
    /// vez; reconectar (com o cursor guardado) é política de quem
    /// chama.
    pub async fn proximo_evento(&mut self) -> Result<EventoSessao, ErroSereno> {
        loop {
            let cru = {
                let eventos = match self.eventos.as_mut() {
                    Some(eventos) => eventos,
                    None => return Err(ErroSereno::Transporte(ErroHttp::CanalFechado)),
                };
                match eventos.fila.pop_front() {
                    Some(cru) => cru,
                    None => match eventos.canal.receber().await {
                        Some(pedaco) => {
                            let frames = eventos.analisador.empurrar(&pedaco);
                            eventos.fila.extend(frames);
                            continue;
                        }
                        None => return Err(ErroSereno::Transporte(ErroHttp::CanalFechado)),
                    },
                }
            };
            // O cursor de reconexão é o `id` do frame (o transporte),
            // não o de dentro do payload — decisão 5 da spec.
            if let Some(id) = &cru.id {
                self.ultimo_evento_id = Some(id.clone());
            }
            return self.interpretar(cru);
        }
    }

    /// Fecha o fluxo de eventos, se aberto. O cursor fica guardado
    /// pra próxima abertura.
    pub async fn fechar_eventos(&mut self) {
        if let Some(mut eventos) = self.eventos.take() {
            eventos.canal.fechar().await;
        }
    }

    /// Interpreta um frame cru no evento tipado: o objeto `Evento`
    /// do contrato, com `dados` lidos na forma do tipo. Tipo
    /// conhecido com a carga fora da forma é `Protocolo`; tipo
    /// desconhecido é `EventoSessao::Desconhecido`, sem derrubar o
    /// fluxo.
    fn interpretar(&self, cru: EventoCruSse) -> Result<EventoSessao, ErroSereno> {
        let evento: Evento = serde_json::from_str(&cru.dados).map_err(|e| {
            ErroSereno::Protocolo(format!("evento fora do contrato: {e}"))
        })?;
        let tipo = evento.tipo.texto().to_owned();
        let dados = evento.dados;
        let fora_da_forma = |e: serde_json::Error| {
            ErroSereno::Protocolo(format!("dados do evento {tipo} fora da forma: {e}"))
        };
        Ok(match evento.tipo {
            TipoEvento::MensagemNova => EventoSessao::MensagemNova(
                serde_json::from_value(dados).map_err(fora_da_forma)?,
            ),
            TipoEvento::MensagemEstado => {
                let carga: MensagemEstadoDados =
                    serde_json::from_value(dados).map_err(fora_da_forma)?;
                EventoSessao::MensagemEstado {
                    id: carga.id,
                    estado: carga.estado,
                    cobertura: carga.cobertura,
                    estagio: carga.estagio,
                }
            }
            TipoEvento::PresencaMudanca => {
                let carga: PresencaMudancaDados =
                    serde_json::from_value(dados).map_err(fora_da_forma)?;
                EventoSessao::PresencaMudanca {
                    jid: carga.jid,
                    presenca: carga.presenca,
                }
            }
            TipoEvento::DispositivosMudanca => {
                let carga: JidDados = serde_json::from_value(dados).map_err(fora_da_forma)?;
                EventoSessao::DispositivosMudanca { jid: carga.jid }
            }
            TipoEvento::ConfiancaMudanca => {
                let carga: ConfiancaMudancaDados =
                    serde_json::from_value(dados).map_err(fora_da_forma)?;
                EventoSessao::ConfiancaMudanca {
                    jid: carga.jid,
                    device_id: carga.device_id,
                    confianca: carga.confianca,
                }
            }
            TipoEvento::SerenoConexao => {
                let carga: SerenoConexaoDados =
                    serde_json::from_value(dados).map_err(fora_da_forma)?;
                EventoSessao::SerenoConexao {
                    conectado: carga.conectado,
                    desde: carga.desde,
                }
            }
            TipoEvento::SincronizacaoNecessaria => EventoSessao::SincronizacaoNecessaria,
            TipoEvento::Desconhecido(tipo_cru) => EventoSessao::Desconhecido {
                tipo: tipo_cru,
                dados,
            },
        })
    }

    /// A URL completa de um recurso (`v1/...`) sob a base da
    /// configuração.
    fn url(&self, recurso: &str) -> String {
        format!(
            "{}/{}",
            self.config.url_base.trim_end_matches('/'),
            recurso
        )
    }

    /// Monta um pedido autenticado: `Origin` sempre (o vínculo é
    /// conferido a cada chamada), `Authorization` com o token da
    /// sessão, `Content-Type` quando há corpo. Sem sessão emitida,
    /// é `SessaoAusente` **antes** de tocar na porta.
    fn pedido(
        &self,
        metodo: MetodoHttp,
        recurso: &str,
        corpo: Option<String>,
    ) -> Result<PedidoHttp, ErroSereno> {
        let sessao = self.sessao.as_ref().ok_or(ErroSereno::SessaoAusente)?;
        let mut cabecalhos = vec![
            ("Origin".to_owned(), self.config.origem.clone()),
            (
                "Authorization".to_owned(),
                format!("Bearer {}", sessao.token),
            ),
        ];
        if corpo.is_some() {
            cabecalhos.push(("Content-Type".to_owned(), "application/json".to_owned()));
        }
        Ok(PedidoHttp {
            metodo,
            caminho: self.url(recurso),
            cabecalhos,
            corpo,
        })
    }

    /// Serializa um corpo de pedido do contrato.
    fn serializar<T: serde::Serialize>(valor: &T) -> Result<String, ErroSereno> {
        serde_json::to_string(valor)
            .map_err(|e| ErroSereno::Protocolo(format!("serializar pedido do contrato: {e}")))
    }

    /// Executa um pedido comum esperando um corpo JSON no status
    /// dado.
    async fn executar_json<T: serde::de::DeserializeOwned>(
        &mut self,
        pedido: PedidoHttp,
        status_esperado: u16,
    ) -> Result<T, ErroSereno> {
        let resposta = self
            .porta
            .executar(pedido)
            .await
            .map_err(ErroSereno::Transporte)?;
        self.conferir_status(resposta.status, &resposta.corpo, status_esperado)?;
        serde_json::from_str(&resposta.corpo).map_err(|e| {
            ErroSereno::Protocolo(format!("resposta fora do contrato: {e}"))
        })
    }

    /// Executa um pedido comum cuja resposta é só o status (204).
    async fn executar_sem_corpo(
        &mut self,
        pedido: PedidoHttp,
        status_esperado: u16,
    ) -> Result<(), ErroSereno> {
        let resposta = self
            .porta
            .executar(pedido)
            .await
            .map_err(ErroSereno::Transporte)?;
        self.conferir_status(resposta.status, &resposta.corpo, status_esperado)
    }

    /// Confere o status: o esperado passa; qualquer outro vira o
    /// erro nomeado do envelope (ou `Protocolo`, se nem envelope
    /// há).
    fn conferir_status(
        &mut self,
        status: u16,
        corpo: &str,
        esperado: u16,
    ) -> Result<(), ErroSereno> {
        if status == esperado {
            return Ok(());
        }
        Err(self.erro_de_resposta(status, corpo))
    }

    /// Monta o erro de uma resposta fora do status esperado, a
    /// partir do envelope do contrato. Efeito nomeado: um
    /// `sessao-invalida` **mata a sessão local** — token revogado
    /// ou expirado não ressuscita, e a próxima chamada nem sai
    /// (decisão 7 da spec de implementação).
    fn erro_de_resposta(&mut self, status: u16, corpo: &str) -> ErroSereno {
        match serde_json::from_str::<EnvelopeErro>(corpo) {
            Ok(envelope) => {
                let erro = ErroApi {
                    status,
                    codigo: envelope.erro.codigo,
                    mensagem: envelope.erro.mensagem,
                    escopo_faltante: envelope.erro.escopo_faltante,
                };
                if erro.codigo == CodigoErro::SessaoInvalida {
                    self.sessao = None;
                    self.eventos = None;
                }
                ErroSereno::Api(erro)
            }
            Err(_) => ErroSereno::Protocolo(format!(
                "status {status} sem o envelope de erro do contrato"
            )),
        }
    }
}
