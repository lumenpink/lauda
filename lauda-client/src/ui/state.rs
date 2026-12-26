/// Telas de navegação da interface mobile-first do Lauda Smolclient.
#[derive(Default, Clone, PartialEq, Debug)]
pub enum Screen {
    /// Formulário de autenticação e conexão com servidor.
    #[default]
    Login,
    /// Lista de mensagens da caixa postal ativa.
    Inbox,
    /// Visualizador trifocal de mensagem aberta.
    MessageDetail(u32),
    /// Redação de nova mensagem, resposta ou encaminhamento.
    Compose {
        reply_to: Option<String>,
        reply_cc: Option<String>,
        reply_subject: Option<String>,
        initial_body: Option<String>,
    },
    /// Painel de contatos e chaves criptográficas Autocrypt.
    Contacts,
    /// Aba do Cochicho, o cliente XMPP (lauda#272).
    Cochicho,
    /// Agenda soberana com Quick-Add bar e Timeline Stream.
    Calendar,
    /// Editor duplo de regras de correio ManageSieve.
    Rules {
        initial_rule: Option<lauda_types::sieve::SieveRule>,
    },
}
