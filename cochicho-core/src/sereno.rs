//! Os tipos de fio da API do Sereno (contrato do sereno#14:
//! `docs/dev/api.md` + `docs/openapi.yaml` no repo do Sereno),
//! espelhados type-first: cada schema do OpenAPI é um tipo serde
//! com os nomes do JSON, sem renomear campo.
//!
//! Regras de leitura (spec de implementação do lauda#271, decisão
//! 3): campo novo é tolerado (a v1 do contrato só evolui aditiva —
//! api.md §7), mas a estrutura é estrita: campo obrigatório
//! faltando ou tipo errado é erro de protocolo nomeado por quem
//! consome. Enums de resposta preservam o nome desconhecido na
//! variante `Desconhecido`, porque o contrato admite valor novo em
//! enum de resposta que a casca trate como desconhecido sem
//! quebrar — e erro nomeado nunca perde o nome.
//!
//! Este módulo é só forma: quem fala HTTP é o
//! [`crate::adaptador_sereno`].

use serde::{Deserialize, Serialize};

/// Macro das enums de fio: variantes conhecidas pelo texto do
/// contrato + `Desconhecido(String)` com o texto cru preservado,
/// nos dois sentidos da serialização.
macro_rules! enum_fio {
    ($nome:ident { $($variante:ident => $texto:literal),+ $(,)? }) => {
        #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(from = "String", into = "String")]
        pub enum $nome {
            $(
                #[doc = concat!("`", $texto, "`")]
                $variante,
            )+
            /// Valor fora do vocabulário conhecido desta versão do
            /// cliente: o texto do contrato, preservado.
            Desconhecido(String),
        }

        impl From<String> for $nome {
            fn from(texto: String) -> Self {
                // ph4: stub — toda variante cai em Desconhecido até a
                // implementação (ph5) preencher os braços do match.
                $nome::Desconhecido(texto)
            }
        }

        impl From<$nome> for String {
            fn from(valor: $nome) -> Self {
                // ph4: stub — idem, no sentido da serialização.
                match valor {
                    $nome::Desconhecido(texto) => texto,
                    _ => String::new(),
                }
            }
        }

        impl $nome {
            /// O texto do contrato desta variante (o próprio texto
            /// cru, se desconhecida).
            pub fn texto(&self) -> &str {
                // ph4: stub.
                match self {
                    $nome::Desconhecido(texto) => texto,
                    _ => "",
                }
            }
        }
    };
}

enum_fio!(Casca {
    Lauda => "lauda",
    Autonomo => "autonomo",
    Embutido => "embutido",
});

enum_fio!(Escopo {
    Leitura => "leitura",
    Envio => "envio",
    Confianca => "confianca",
    Sessoes => "sessoes",
});

enum_fio!(Confianca {
    Desconhecida => "desconhecida",
    Verificada => "verificada",
    Revogada => "revogada",
});

enum_fio!(Direcao {
    Entrada => "entrada",
    Saida => "saida",
});

enum_fio!(EstadoMensagem {
    Pendente => "pendente",
    Entregue => "entregue",
    Confirmada => "confirmada",
    Falha => "falha",
});

enum_fio!(EstadoPresenca {
    Disponivel => "disponivel",
    Ausente => "ausente",
    Ocupado => "ocupado",
    NaoPerturbe => "nao-perturbe",
    Indisponivel => "indisponivel",
    Desconhecida => "desconhecida",
});

enum_fio!(TipoEvento {
    MensagemNova => "mensagem.nova",
    MensagemEstado => "mensagem.estado",
    PresencaMudanca => "presenca.mudanca",
    DispositivosMudanca => "dispositivos.mudanca",
    ConfiancaMudanca => "confianca.mudanca",
    SerenoConexao => "sereno.conexao",
    SincronizacaoNecessaria => "sincronizacao.necessaria",
});

enum_fio!(PerfilDispositivo {
    Legado => "legado",
});

// Os 13 códigos de erro nomeados do contrato (api.md §6): erro
// novo exige alteração da spec do Sereno; código que este cliente
// não conhece pousa em `Desconhecido` com o nome intacto.
enum_fio!(CodigoErro {
    CredencialRecusada => "credencial-recusada",
    SessaoInvalida => "sessao-invalida",
    ContaDivergente => "conta-divergente",
    OrigemNaoPermitida => "origem-nao-permitida",
    OrigemDivergente => "origem-divergente",
    TokenEscopoInsuficiente => "token-escopo-insuficiente",
    SessaoInexistente => "sessao-inexistente",
    ConversaInexistente => "conversa-inexistente",
    DispositivoInexistente => "dispositivo-inexistente",
    MensagemVazia => "mensagem-vazia",
    MensagemMuitoGrande => "mensagem-muito-grande",
    ConfiancaInvalida => "confianca-invalida",
    EmissaoNaoConfigurada => "emissao-nao-configurada",
});

/// Pedido de emissão de sessão (a troca OIDC, api.md §3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmissaoPedido {
    /// A casca que pede a sessão.
    pub casca: Casca,
    /// O ID token OIDC que a casca obteve (spec de desenho, §11).
    pub token_oidc: String,
    /// Escopos pedidos; a resposta devolve os efetivos (pedido ∩
    /// teto da casca). Ausente = nenhum escopo pedido.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub escopos: Option<Vec<Escopo>>,
}

/// A sessão recém-emitida: o token aparece **aqui e só aqui**
/// (api.md §2.3) — o Sereno guarda só o hash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessaoCriada {
    /// O identificador opaco da sessão.
    pub sessao_id: String,
    /// O token da sessão, apresentado uma única vez.
    pub token: String,
    /// A casca da sessão.
    pub casca: Casca,
    /// A origem observada pelo servidor na emissão.
    pub origem: String,
    /// Os escopos efetivos (já cortados pelo teto da casca).
    pub escopos: Vec<Escopo>,
    /// ISO-8601 UTC.
    pub criada_em: String,
    /// ISO-8601 UTC.
    pub expira_em: String,
}

/// Resposta da renovação (api.md §2.5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessaoRenovada {
    /// A sessão renovada (a do token apresentado).
    pub sessao_id: String,
    /// A nova expiração, ISO-8601 UTC.
    pub expira_em: String,
}

/// O registro público de uma sessão (listagem, api.md §2.2): sem
/// token, sem hash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessaoResumo {
    /// O identificador opaco da sessão.
    pub id: String,
    /// A casca da sessão.
    pub casca: Casca,
    /// A origem registrada.
    pub origem: String,
    /// Os escopos da sessão.
    pub escopos: Vec<Escopo>,
    /// ISO-8601 UTC.
    pub criada_em: String,
    /// ISO-8601 UTC, ou `null` se nunca usada.
    #[serde(default)]
    pub ultimo_uso_em: Option<String>,
    /// ISO-8601 UTC.
    pub expira_em: String,
    /// ISO-8601 UTC quando revogada; `null` enquanto vigente.
    #[serde(default)]
    pub revogada_em: Option<String>,
}

/// Estado do device do Sereno (api.md §4.2): nunca o estado cru —
/// `bundle_integro` é a checagem de boot exposta como booleano.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dispositivo {
    /// O id OMEMO do device do Sereno.
    pub device_id: u32,
    /// O perfil OMEMO (a v1 é legado).
    pub perfil: PerfilDispositivo,
    /// Fingerprint de exibição: 8 grupos de 8 hex, separados por
    /// espaço (api.md §4.8).
    pub fingerprint: String,
    /// Se a sessão XMPP do device está de pé no Prosody.
    pub conectado: bool,
    /// Desde quando conectado, ISO-8601 UTC; `null` se desligado.
    #[serde(default)]
    pub conectado_desde: Option<String>,
    /// Se a checagem de integridade do bundle passou.
    pub bundle_integro: bool,
}

/// Um device da própria conta (api.md §4.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DispositivoProprio {
    /// O id OMEMO do device.
    pub device_id: u32,
    /// `true` só pro device do próprio Sereno.
    pub sereno: bool,
    /// Fingerprint de exibição (8 grupos de 8 hex).
    pub fingerprint: String,
    /// Se consta da devicelist vigente da conta.
    pub ativo: bool,
}

/// Um device de um contato, com fingerprint e confiança (api.md
/// §4.8).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DispositivoContato {
    /// O id OMEMO do device.
    pub device_id: u32,
    /// Fingerprint de exibição (8 grupos de 8 hex).
    pub fingerprint: String,
    /// O estado de confiança do device.
    pub confianca: Confianca,
    /// Se consta da devicelist vigente do contato.
    pub ativo: bool,
}

/// Presença básica (api.md §4.6), embutida onde a casca precisa
/// dela.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Presenca {
    /// O estado de presença.
    pub estado: EstadoPresenca,
    /// O texto livre de status, ou `null`.
    #[serde(default)]
    pub texto: Option<String>,
}

/// Um contato e a presença dele (api.md §4.6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Contato {
    /// Bare JID do contato.
    pub jid: String,
    /// A presença básica do contato.
    pub presenca: Presenca,
}

/// O marcador de ilegibilidade de uma mensagem: o estágio nomeado
/// da recusa (vocabulário do store do Sereno, sereno#3 §3.5),
/// preservado como texto — o cliente carrega, não interpreta.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ilegivel {
    /// O estágio da recusa de decifragem.
    pub estagio: String,
}

/// Uma mensagem da conversa (api.md §4.4): a representação é uma
/// só, venha da fila de entrega ou do MAM.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mensagem {
    /// Identificador da API e cursor de paginação (opaco).
    pub id: String,
    /// Bare JID do par.
    pub conversa_jid: String,
    /// Entrada ou saída.
    pub direcao: Direcao,
    /// O texto em claro; `null` sse `ilegivel` está preenchido.
    pub texto: Option<String>,
    /// Preenchido sse a mensagem é ilegível neste device.
    pub ilegivel: Option<Ilegivel>,
    /// Estado de entrega; só saída (`null` na entrada).
    #[serde(default)]
    pub estado: Option<EstadoMensagem>,
    /// ISO-8601 UTC.
    pub enviada_em: String,
    /// O stanza-id de arquivo (XEP-0359), chave de deduplicação
    /// entre histórico e tempo real; `null` quando não há.
    #[serde(default)]
    pub arquivo_id: Option<String>,
}

/// Uma conversa 1:1 da listagem (api.md §4.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conversa {
    /// Bare JID do par.
    pub jid: String,
    /// Resumo da última mensagem, ou `null` se a conversa está
    /// vazia.
    #[serde(default)]
    pub ultima_mensagem: Option<Box<Mensagem>>,
    /// Mensagens não lidas (deriva do `lida_ate` da conta).
    pub nao_lidas: u32,
    /// A presença básica do par.
    pub presenca: Presenca,
}

/// Uma página de mensagens (api.md §4.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaginaMensagens {
    /// As mensagens da página, da mais recente pra trás.
    pub mensagens: Vec<Mensagem>,
    /// Se há página mais antiga depois desta.
    pub tem_mais: bool,
}

/// Pedido de envio (api.md §4.5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvioPedido {
    /// O texto a enviar (até 64 KiB em UTF-8).
    pub texto: String,
}

/// Pedido de marcação de leitura (api.md §4.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeituraPedido {
    /// O `id` da última mensagem lida.
    pub ate_id: String,
}

/// Pedido de marcação de confiança (api.md §4.8).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfiancaPedido {
    /// O novo estado de confiança do device.
    pub estado: Confianca,
}

/// A cobertura do fan-out de um envio (api.md §4.5): quem recebeu,
/// quem estava sem sessão (reportado, nunca pulado em silêncio) e
/// quem ficou fora por revogação.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cobertura {
    /// Device ids que receberam sessão no fan-out.
    pub cobertos: Vec<u32>,
    /// Devices da devicelist sem sessão viva.
    pub sem_sessao: Vec<u32>,
    /// Devices fora do fan-out por confiança revogada.
    pub revogados: Vec<u32>,
}

/// Um evento do fluxo SSE, como o fio o carrega (api.md §4.7): a
/// forma de `dados` varia por `tipo` e é interpretada pelo cliente
/// (decisão 5 da spec de implementação).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Evento {
    /// Cursor do fluxo (o `Last-Event-ID` da reconexão).
    pub id: String,
    /// O tipo do evento.
    pub tipo: TipoEvento,
    /// A carga, cuja forma é a do tipo.
    pub dados: serde_json::Value,
}

/// Um bookmark de sala (api.md §4.9; leitura na v1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sala {
    /// JID da sala.
    pub jid: String,
    /// Nome da sala, ou `null`.
    #[serde(default)]
    pub nome: Option<String>,
    /// Se a sala é de entrada automática.
    pub autojoin: bool,
}

/// O corpo do envelope de erro do contrato (api.md §6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CorpoErro {
    /// O código nomeado do erro.
    pub codigo: CodigoErro,
    /// Texto pra log e depuração; quem decide comportamento é o
    /// `codigo`.
    pub mensagem: String,
    /// O escopo que faltou; só em `token-escopo-insuficiente`.
    #[serde(default)]
    pub escopo_faltante: Option<Escopo>,
}

/// O envelope de erro: toda resposta de erro da API tem esta forma
/// e nenhuma outra (api.md §5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvelopeErro {
    /// O erro.
    pub erro: CorpoErro,
}

/// Converte um carimbo ISO-8601 do contrato (UTC, com fração
/// opcional e `Z` ou offset numérico) pra segundos Unix — a forma
/// que o modelo de conversa usa. Valida o calendário inteiro (mês,
/// dia do mês, bissexto) sem `chrono`, na disciplina da pilha;
/// texto fora da forma devolve `None` nomeado, nunca um número
/// inventado.
pub fn instante_unix(_texto: &str) -> Option<i64> {
    unimplemented!("ph4: stub do adaptador Sereno (lauda#271)")
}
