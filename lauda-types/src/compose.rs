use serde::{Deserialize, Serialize};

/// Dados de anexo enviado pelo compositor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentUpload {
    /// Nome original do arquivo.
    pub filename: String,
    /// Tipo MIME do anexo.
    pub content_type: String,
    /// Conteúdo bruto codificado em Base64.
    pub data_base64: String,
}

/// Formulário de composição e redação rápida sem travas.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ComposeForm {
    /// Remetente livre (pode ser alias configurado).
    pub from: String,
    /// Destinatário principal.
    pub to: String,
    /// Cópia carbono (opcional).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cc: Option<String>,
    /// Cópia carbono oculta (opcional).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bcc: Option<String>,
    /// Assunto da mensagem.
    pub subject: String,
    /// Corpo da mensagem em fonte monoespaçada.
    pub body: String,
    /// Anexos adicionados na redação.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<AttachmentUpload>,
    /// Identificador da thread ao responder uma conversa existente.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    /// Message-ID da mensagem respondida para encadear In-Reply-To e References.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_reply_to_message_id: Option<String>,
}

/// Resposta retornada pelo envio de mensagem (`/compose` ou envio de rascunho).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComposeResponse {
    pub message_id: String,
    pub thread_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uid: Option<u32>,
}

/// Rascunho persistido na caixa `Drafts` com identificador estável `draft_id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Draft {
    pub draft_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_reply_to_message_id: Option<String>,
    pub from: String,
    pub to: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cc: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bcc: Option<String>,
    pub subject: String,
    pub body: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<AttachmentUpload>,
    pub created_at: String,
    pub updated_at: String,
}
