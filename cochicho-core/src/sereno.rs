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
                match texto.as_str() {
                    $($texto => $nome::$variante,)+
                    _ => $nome::Desconhecido(texto),
                }
            }
        }

        impl From<$nome> for String {
            fn from(valor: $nome) -> Self {
                match valor {
                    $($nome::$variante => $texto.to_owned(),)+
                    $nome::Desconhecido(texto) => texto,
                }
            }
        }

        impl $nome {
            /// O texto do contrato desta variante (o próprio texto
            /// cru, se desconhecida).
            pub fn texto(&self) -> &str {
                match self {
                    $($nome::$variante => $texto,)+
                    $nome::Desconhecido(texto) => texto,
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
pub fn instante_unix(texto: &str) -> Option<i64> {
    let bytes = texto.as_bytes();
    // A forma mínima é `AAAA-MM-DDTHH:MM:SSZ` (20 caracteres).
    if bytes.len() < 20 {
        return None;
    }
    if bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[10] != b'T'
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    let ano = numero(bytes, 0, 4)?;
    let mes = numero(bytes, 5, 7)?;
    let dia = numero(bytes, 8, 10)?;
    let hora = numero(bytes, 11, 13)?;
    let minuto = numero(bytes, 14, 16)?;
    let segundo = numero(bytes, 17, 19)?;
    if !(1..=12).contains(&mes) || dia < 1 || dia > dias_no_mes(ano, mes) {
        return None;
    }
    if hora > 23 || minuto > 59 || segundo > 59 {
        return None;
    }
    // Depois dos segundos: fração opcional e o fuso, até o fim.
    let mut i = 19;
    if bytes.get(i) == Some(&b'.') {
        i += 1;
        let inicio = i;
        while bytes.get(i).is_some_and(|b| b.is_ascii_digit()) {
            i += 1;
        }
        if i == inicio {
            return None; // ponto sem dígito não é fração
        }
    }
    let deslocamento = match bytes.get(i) {
        Some(b'Z') if i + 1 == bytes.len() => 0,
        Some(sinal @ (b'+' | b'-')) => {
            if bytes.len() != i + 6 || bytes[i + 3] != b':' {
                return None;
            }
            let hh = numero(bytes, i + 1, i + 3)?;
            let mm = numero(bytes, i + 4, i + 6)?;
            if hh > 23 || mm > 59 {
                return None;
            }
            let valor = hh * 3600 + mm * 60;
            if *sinal == b'+' { valor } else { -valor }
        }
        _ => return None,
    };
    let dias = dias_desde_a_epoca(ano, mes, dia);
    Some(dias * 86_400 + hora * 3600 + minuto * 60 + segundo - deslocamento)
}

/// Lê `bytes[inicio..fim]` como número decimal; qualquer byte fora
/// de `0-9` recusa.
fn numero(bytes: &[u8], inicio: usize, fim: usize) -> Option<i64> {
    let mut valor: i64 = 0;
    for &b in bytes.get(inicio..fim)? {
        if !b.is_ascii_digit() {
            return None;
        }
        valor = valor * 10 + i64::from(b - b'0');
    }
    Some(valor)
}

/// Quantos dias o mês tem no ano dado (0 pra mês inválido).
fn dias_no_mes(ano: i64, mes: i64) -> i64 {
    match mes {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (ano % 4 == 0 && ano % 100 != 0) || ano % 400 == 0 {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// Dias de 1970-01-01 até a data civil dada (algoritmo de Hinnant,
/// `days_from_civil`): aritmética pura, sem tabela de meses.
fn dias_desde_a_epoca(ano: i64, mes: i64, dia: i64) -> i64 {
    let a = if mes <= 2 { ano - 1 } else { ano };
    let era = if a >= 0 { a } else { a - 399 } / 400;
    let ano_na_era = a - era * 400; // [0, 399]
    let mes_deslocado = (mes + 9) % 12; // março = 0 … fevereiro = 11
    let dia_no_ano = (153 * mes_deslocado + 2) / 5 + dia - 1;
    let dia_na_era = ano_na_era * 365 + ano_na_era / 4 - ano_na_era / 100 + dia_no_ano;
    era * 146_097 + dia_na_era - 719_468
}
