use async_trait::async_trait;
use lauda_types::{
    ComposeForm, LoginRequest, MailboxInfo, MailboxMutationOutcome, Message, MessageEnvelope,
    SearchResult, TokenResponse,
};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ClientError {
    #[error("Falha de autenticação")]
    AuthFailed,
    #[error("Erro de rede / requisição: {0}")]
    Network(String),
    #[error("Recurso não encontrado")]
    NotFound,
    #[error("Erro interno no cliente: {0}")]
    Internal(String),
}

/// Resposta de sincronização incremental de eventos de calendário.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct CalendarSyncResponse {
    pub sync_token: String,
    pub updated: Vec<lauda_types::calendar::CalendarEvent>,
    pub deleted_ids: Vec<String>,
}

/// Porta de comunicação com a API remota do Lauda.
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
pub trait MailApiClient: Send + Sync {
    async fn login(&self, req: &LoginRequest) -> Result<TokenResponse, ClientError>;
    async fn list_mailboxes(&self, token: &str) -> Result<Vec<MailboxInfo>, ClientError>;
    /// Gestão de pastas (ticket #221).
    async fn create_mailbox(&self, token: &str, name: &str) -> Result<MailboxInfo, ClientError>;
    async fn rename_mailbox(
        &self,
        token: &str,
        from: &str,
        to: &str,
    ) -> Result<MailboxMutationOutcome, ClientError>;
    async fn delete_mailbox(
        &self,
        token: &str,
        name: &str,
    ) -> Result<MailboxMutationOutcome, ClientError>;
    async fn list_messages(
        &self,
        token: &str,
        mailbox: &str,
        limit: Option<usize>,
        offset: Option<usize>,
    ) -> Result<Vec<MessageEnvelope>, ClientError>;
    async fn get_message(
        &self,
        token: &str,
        mailbox: &str,
        uid: u32,
    ) -> Result<Message, ClientError>;
    async fn send_message(&self, token: &str, form: &ComposeForm) -> Result<(), ClientError>;
    async fn mark_read(
        &self,
        token: &str,
        mailbox: &str,
        uid: u32,
        read: bool,
    ) -> Result<(), ClientError>;
    async fn mark_flagged(
        &self,
        token: &str,
        mailbox: &str,
        uid: u32,
        flagged: bool,
    ) -> Result<(), ClientError>;
    async fn move_message(
        &self,
        token: &str,
        uid: u32,
        src_box: &str,
        dest_box: &str,
    ) -> Result<(), ClientError>;
    async fn search_messages(
        &self,
        token: &str,
        mailbox: &str,
        query: &str,
    ) -> Result<SearchResult, ClientError>;
    fn attachment_url(&self, mailbox: &str, uid: u32, attachment_id: usize) -> String;
    async fn fetch_attachment(
        &self,
        token: &str,
        mailbox: &str,
        uid: u32,
        attachment_id: usize,
    ) -> Result<(String, String, Vec<u8>), ClientError>;
    async fn delete_message(&self, token: &str, mailbox: &str, uid: u32)
    -> Result<(), ClientError>;
    async fn list_contacts(
        &self,
        token: &str,
    ) -> Result<Vec<lauda_types::ContactInfo>, ClientError>;
    async fn sync_contacts(
        &self,
        token: &str,
        req: &lauda_types::contact::ContactSyncRequest,
    ) -> Result<lauda_types::contact::ContactSyncResponse, ClientError>;
    async fn sync_calendar(
        &self,
        token: &str,
        sync_token: Option<&str>,
    ) -> Result<CalendarSyncResponse, ClientError> {
        let _ = (token, sync_token);
        Ok(CalendarSyncResponse {
            sync_token: sync_token.unwrap_or("ts:0").to_string(),
            updated: vec![],
            deleted_ids: vec![],
        })
    }
    async fn get_rules(
        &self,
        token: &str,
    ) -> Result<lauda_types::sieve::SieveScriptBundle, ClientError>;
    async fn save_rules(
        &self,
        token: &str,
        bundle: &lauda_types::sieve::SieveScriptBundle,
    ) -> Result<(), ClientError>;
    /// Aplicação retroativa de regras (ticket #222): prévia sem mover,
    /// início do job, estado/relatório e cancelamento.
    async fn preview_rule_apply(
        &self,
        token: &str,
        mailbox: &str,
    ) -> Result<lauda_types::rule_apply::RuleApplyPreview, ClientError>;
    async fn start_rule_apply(
        &self,
        token: &str,
        mailbox: &str,
    ) -> Result<lauda_types::rule_apply::RuleApplyStartResponse, ClientError>;
    async fn get_rule_apply_status(
        &self,
        token: &str,
        job_id: &str,
    ) -> Result<lauda_types::rule_apply::RuleApplyJobView, ClientError>;
    async fn cancel_rule_apply(
        &self,
        token: &str,
        job_id: &str,
    ) -> Result<bool, ClientError>;
    async fn fetch_index_slice(
        &self,
        token: &str,
        mailbox: &str,
        days: u32,
    ) -> Result<Vec<lauda_index::IndexedDoc>, ClientError>;
}
