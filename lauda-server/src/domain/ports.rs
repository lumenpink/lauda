use async_trait::async_trait;
use lauda_types::{
    ComposeForm, ComposeResponse, Draft, MailboxInfo, MailboxMutationOutcome, Message,
    MessageEnvelope, SearchResult, ThreadDetail, ThreadSummary,
};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum BackendError {
    #[error("Credenciais inválidas")]
    AuthFailed,
    #[error("Recurso não encontrado: {0}")]
    NotFound(String),
    #[error("Conflito: {0}")]
    Conflict(String),
    #[error("Dados inválidos: {0}")]
    Unprocessable(String),
    #[error("Erro interno no backend de correio: {0}")]
    Internal(String),
}

/// Porta de abstração para o backend de e-mail (Dovecot IMAP / Sendmail ou In-Memory fake).
#[async_trait]
pub trait MailBackend: Send + Sync {
    async fn authenticate(&self, username: &str, password: &str) -> Result<(), BackendError>;
    async fn list_mailboxes(&self, username: &str) -> Result<Vec<MailboxInfo>, BackendError>;
    /// Cria uma pasta/caixa nova (ticket #221). A implementação padrão
    /// recusa: backends sem gestão de pastas não fingem suporte.
    async fn create_mailbox(
        &self,
        username: &str,
        name: &str,
    ) -> Result<MailboxInfo, BackendError> {
        let _ = (username, name);
        Err(BackendError::Internal(
            "Criação de caixas não suportada neste backend".to_string(),
        ))
    }
    /// Renomeia uma pasta/caixa, ajustando as referências do Sieve na
    /// mesma operação (ticket #221).
    async fn rename_mailbox(
        &self,
        username: &str,
        old_name: &str,
        new_name: &str,
    ) -> Result<MailboxMutationOutcome, BackendError> {
        let _ = (username, old_name, new_name);
        Err(BackendError::Internal(
            "Renomeação de caixas não suportada neste backend".to_string(),
        ))
    }
    /// Exclui uma pasta/caixa vazia e sem regras do Sieve apontando pra
    /// ela (ticket #221).
    async fn delete_mailbox(
        &self,
        username: &str,
        name: &str,
    ) -> Result<MailboxMutationOutcome, BackendError> {
        let _ = (username, name);
        Err(BackendError::Internal(
            "Exclusão de caixas não suportada neste backend".to_string(),
        ))
    }
    async fn list_messages(
        &self,
        username: &str,
        mailbox: &str,
        limit: Option<usize>,
        offset: Option<usize>,
    ) -> Result<Vec<MessageEnvelope>, BackendError>;
    async fn get_message(
        &self,
        username: &str,
        mailbox: &str,
        uid: u32,
    ) -> Result<Message, BackendError>;
    async fn send_message(
        &self,
        username: &str,
        form: &ComposeForm,
    ) -> Result<ComposeResponse, BackendError>;
    async fn list_threads(
        &self,
        username: &str,
        mailbox: &str,
        limit: Option<usize>,
        offset: Option<usize>,
    ) -> Result<Vec<ThreadSummary>, BackendError> {
        let _ = (username, mailbox, limit, offset);
        Ok(Vec::new())
    }
    async fn get_thread(
        &self,
        username: &str,
        thread_id: &str,
    ) -> Result<ThreadDetail, BackendError> {
        let _ = username;
        Err(BackendError::NotFound(format!(
            "Thread '{}' não encontrada",
            thread_id
        )))
    }
    async fn create_draft(
        &self,
        username: &str,
        form: &ComposeForm,
    ) -> Result<Draft, BackendError> {
        let _ = (username, form);
        Err(BackendError::Internal(
            "Rascunhos não suportados neste backend".to_string(),
        ))
    }
    async fn list_drafts(&self, username: &str) -> Result<Vec<Draft>, BackendError> {
        let _ = username;
        Ok(Vec::new())
    }
    async fn get_draft(&self, username: &str, draft_id: &str) -> Result<Draft, BackendError> {
        let _ = username;
        Err(BackendError::NotFound(format!(
            "Rascunho '{}' não encontrado",
            draft_id
        )))
    }
    async fn update_draft(
        &self,
        username: &str,
        draft_id: &str,
        form: &ComposeForm,
    ) -> Result<Draft, BackendError> {
        let _ = (username, form);
        Err(BackendError::NotFound(format!(
            "Rascunho '{}' não encontrado",
            draft_id
        )))
    }
    async fn delete_draft(&self, username: &str, draft_id: &str) -> Result<(), BackendError> {
        let _ = username;
        Err(BackendError::NotFound(format!(
            "Rascunho '{}' não encontrado",
            draft_id
        )))
    }
    async fn send_draft(
        &self,
        username: &str,
        draft_id: &str,
    ) -> Result<ComposeResponse, BackendError> {
        let _ = username;
        Err(BackendError::NotFound(format!(
            "Rascunho '{}' não encontrado",
            draft_id
        )))
    }
    async fn mark_message_read(
        &self,
        username: &str,
        mailbox: &str,
        uid: u32,
        read: bool,
    ) -> Result<(), BackendError>;
    async fn delete_message(
        &self,
        username: &str,
        mailbox: &str,
        uid: u32,
    ) -> Result<(), BackendError>;
    async fn mark_message_flagged(
        &self,
        username: &str,
        mailbox: &str,
        uid: u32,
        flagged: bool,
    ) -> Result<(), BackendError>;
    async fn move_message(
        &self,
        username: &str,
        src_box: &str,
        dest_box: &str,
        uid: u32,
    ) -> Result<(), BackendError>;
    async fn get_attachment(
        &self,
        username: &str,
        mailbox: &str,
        uid: u32,
        attachment_id: usize,
    ) -> Result<(String, String, Vec<u8>), BackendError>;
    async fn list_contacts(
        &self,
        username: &str,
    ) -> Result<Vec<lauda_types::ContactInfo>, BackendError>;
    async fn search_messages(
        &self,
        username: &str,
        mailbox: &str,
        query: &str,
    ) -> Result<SearchResult, BackendError>;
    async fn get_sieve_script(&self, username: &str) -> Result<String, BackendError> {
        let _ = username;
        Ok(String::new())
    }
    async fn put_sieve_script(&self, username: &str, script: &str) -> Result<(), BackendError> {
        let _ = (username, script);
        Ok(())
    }
    async fn get_index_slice(
        &self,
        username: &str,
        mailbox: &str,
        days: u32,
    ) -> Result<Vec<lauda_index::IndexedDoc>, BackendError> {
        let _ = (username, mailbox, days);
        Ok(Vec::new())
    }
}
