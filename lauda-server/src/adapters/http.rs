use std::sync::Arc;

use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{FromRequestParts, Path, Query, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use lauda_types::{
    ComposeForm, ComposeResponse, ContactInfo, CreateServiceTokenRequest,
    CreatedServiceTokenResponse, Draft, LoginRequest, MailboxInfo, Message, MessageEnvelope,
    ServiceTokenInfo, ServiceTokenScope, ThreadDetail, ThreadSummary, TokenResponse,
};
use serde::Deserialize;
use tokio_stream::StreamExt;
use tokio_stream::wrappers::BroadcastStream;

use crate::adapters::sqlite_tokens::{SERVICE_TOKEN_PREFIX, SqliteServiceTokenStore};
use crate::auth::{create_token, verify_token};
use crate::domain::rule_apply::{RuleApplyError, RuleApplyRegistry, preview_rule_apply};
use crate::domain::{BackendError, MailBackend};

pub type PushRegistry = Arc<tokio::sync::RwLock<std::collections::HashSet<String>>>;

#[derive(Clone)]
pub struct AppState {
    pub backend: Arc<dyn MailBackend>,
    pub jwt_secret: String,
    pub events_tx: tokio::sync::broadcast::Sender<String>,
    pub contacts_store: Option<Arc<crate::adapters::sqlite_contacts::SqliteContactsStore>>,
    pub calendar_store: Option<Arc<crate::adapters::sqlite_calendar::SqliteCalendarStore>>,
    pub service_token_store: Arc<SqliteServiceTokenStore>,
    pub push_registry: PushRegistry,
    /// Jobs de aplicação retroativa de regras (lauda#222).
    pub rule_apply_jobs: Arc<RuleApplyRegistry>,
}

#[derive(Debug, Clone)]
pub enum AuthKind {
    UserJwt,
    ServiceToken {
        token_id: String,
        scope: ServiceTokenScope,
    },
}

#[derive(Debug, Clone)]
pub struct AuthUser {
    pub username: String,
    pub kind: AuthKind,
}

impl AuthUser {
    pub fn require_scope(&self, required: ServiceTokenScope) -> Result<(), (StatusCode, String)> {
        match &self.kind {
            AuthKind::UserJwt => Ok(()),
            AuthKind::ServiceToken { scope, .. } => {
                if scope.allows(required) {
                    Ok(())
                } else {
                    Err((
                        StatusCode::FORBIDDEN,
                        format!("Escopo insuficiente: requer '{}'", required),
                    ))
                }
            }
        }
    }

    pub fn require_user_jwt(&self) -> Result<(), (StatusCode, String)> {
        match &self.kind {
            AuthKind::UserJwt => Ok(()),
            AuthKind::ServiceToken { .. } => Err((
                StatusCode::FORBIDDEN,
                "Rota restrita à conta principal (JWT)".to_string(),
            )),
        }
    }
}

fn extract_bearer_or_query_token<'a>(
    headers: &'a HeaderMap,
    query: Option<&'a str>,
) -> Result<&'a str, (StatusCode, &'static str)> {
    if let Some(auth_header) = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
    {
        auth_header
            .strip_prefix("Bearer ")
            .ok_or((StatusCode::UNAUTHORIZED, "Formato do token inválido"))
    } else if let Some(q) = query {
        q.split('&')
            .find_map(|pair| pair.strip_prefix("token="))
            .ok_or((
                StatusCode::UNAUTHORIZED,
                "Header de autorização ou token ausente",
            ))
    } else {
        Err((StatusCode::UNAUTHORIZED, "Header de autorização ausente"))
    }
}

fn authenticate_token(
    token: &str,
    state: &AppState,
) -> Result<AuthUser, (StatusCode, &'static str)> {
    if token.starts_with(SERVICE_TOKEN_PREFIX) {
        let verified = state
            .service_token_store
            .verify_token(token)
            .ok_or((StatusCode::UNAUTHORIZED, "Token inválido ou expirado"))?;
        Ok(AuthUser {
            username: verified.username,
            kind: AuthKind::ServiceToken {
                token_id: verified.id,
                scope: verified.scope,
            },
        })
    } else {
        let username = verify_token(token, &state.jwt_secret)
            .map_err(|_| (StatusCode::UNAUTHORIZED, "Token inválido ou expirado"))?;
        Ok(AuthUser {
            username,
            kind: AuthKind::UserJwt,
        })
    }
}

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = (StatusCode, &'static str);

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let token = extract_bearer_or_query_token(&parts.headers, parts.uri.query())?;
        authenticate_token(token, state)
    }
}

#[derive(Debug, Deserialize)]
pub struct MessagesQuery {
    pub r#box: Option<String>,
    pub limit: Option<usize>,
    pub offset: Option<usize>,
}

#[derive(Debug, Deserialize)]
pub struct SearchQuery {
    pub r#box: Option<String>,
    pub q: String,
}

#[derive(Debug, Deserialize)]
pub struct MailboxSearchQuery {
    pub q: String,
}

async fn search_messages_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(query): Query<SearchQuery>,
) -> Result<Response, (StatusCode, String)> {
    auth.require_scope(ServiceTokenScope::Read)?;
    // Sem caixa especificada, a busca é global (caixa virtual "All"),
    // não mais só a INBOX — ver ticket #195.
    let mailbox = query.r#box.as_deref().unwrap_or("All");
    let search_fut = state
        .backend
        .search_messages(&auth.username, mailbox, &query.q);

    let result = tokio::time::timeout(std::time::Duration::from_secs(10), search_fut)
        .await
        .map_err(|_| {
            (
                StatusCode::GATEWAY_TIMEOUT,
                "Tempo limite de 10s excedido na busca de mensagens".to_string(),
            )
        })?
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let mut resp = Json(result.clone()).into_response();
    let headers = resp.headers_mut();
    if let Ok(v) = HeaderValue::from_str(&result.sync_status.is_synced.to_string()) {
        headers.insert("x-lauda-index-synced", v);
    }
    if let Ok(v) = HeaderValue::from_str(&result.sync_status.indexed_count.to_string()) {
        headers.insert("x-lauda-index-indexed", v);
    }
    if let Ok(v) = HeaderValue::from_str(&result.sync_status.total_count.to_string()) {
        headers.insert("x-lauda-index-total", v);
    }
    if let Ok(v) = HeaderValue::from_str(&result.sync_status.remaining_count.to_string()) {
        headers.insert("x-lauda-index-remaining", v);
    }
    Ok(resp)
}

async fn search_mailbox_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(mailbox): Path<String>,
    Query(query): Query<MailboxSearchQuery>,
) -> Result<Response, (StatusCode, String)> {
    auth.require_scope(ServiceTokenScope::Read)?;
    let search_fut = state
        .backend
        .search_messages(&auth.username, &mailbox, &query.q);

    let result = tokio::time::timeout(std::time::Duration::from_secs(10), search_fut)
        .await
        .map_err(|_| {
            (
                StatusCode::GATEWAY_TIMEOUT,
                "Tempo limite de 10s excedido na busca de mensagens".to_string(),
            )
        })?
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let mut resp = Json(result.clone()).into_response();
    let headers = resp.headers_mut();
    if let Ok(v) = HeaderValue::from_str(&result.sync_status.is_synced.to_string()) {
        headers.insert("x-lauda-index-synced", v);
    }
    if let Ok(v) = HeaderValue::from_str(&result.sync_status.indexed_count.to_string()) {
        headers.insert("x-lauda-index-indexed", v);
    }
    if let Ok(v) = HeaderValue::from_str(&result.sync_status.total_count.to_string()) {
        headers.insert("x-lauda-index-total", v);
    }
    if let Ok(v) = HeaderValue::from_str(&result.sync_status.remaining_count.to_string()) {
        headers.insert("x-lauda-index-remaining", v);
    }
    Ok(resp)
}

#[derive(Debug, Deserialize)]
pub struct IndexSliceQuery {
    pub days: Option<u32>,
}

async fn get_index_slice_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(mailbox): Path<String>,
    Query(query): Query<IndexSliceQuery>,
) -> Result<Json<Vec<lauda_index::IndexedDoc>>, (StatusCode, String)> {
    auth.require_scope(ServiceTokenScope::Read)?;
    let days = query.days.unwrap_or(90);
    let slice = state
        .backend
        .get_index_slice(&auth.username, &mailbox, days)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(slice))
}

#[derive(Debug, Deserialize)]
pub struct MarkReadQuery {
    pub r#box: Option<String>,
    pub read: Option<bool>,
}

async fn healthz_handler() -> (StatusCode, &'static str) {
    (StatusCode::OK, "ok")
}

async fn login_handler(
    State(state): State<AppState>,
    Json(payload): Json<LoginRequest>,
) -> Result<Json<TokenResponse>, (StatusCode, &'static str)> {
    state
        .backend
        .authenticate(&payload.username, &payload.password)
        .await
        .map_err(|_| (StatusCode::UNAUTHORIZED, "Credenciais inválidas"))?;

    let expiry_hours = match payload.client_type.as_deref() {
        Some("web") => 12,
        _ => 8760, // 1 ano (365 dias) para clientes nativos (APK / Desktop)
    };

    let (token, expires_at) = create_token(&payload.username, &state.jwt_secret, expiry_hours)
        .map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Falha ao gerar token JWT",
            )
        })?;

    Ok(Json(TokenResponse {
        token,
        expires_at,
        username: payload.username,
    }))
}

async fn create_service_token_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(payload): Json<CreateServiceTokenRequest>,
) -> Result<(StatusCode, Json<CreatedServiceTokenResponse>), (StatusCode, String)> {
    auth.require_user_jwt()?;
    let created = state
        .service_token_store
        .create_token(
            &auth.username,
            &payload.name,
            payload.scope,
            payload.expires_in_days,
        )
        .map_err(|e| (StatusCode::UNPROCESSABLE_ENTITY, e))?;
    Ok((StatusCode::CREATED, Json(created)))
}

async fn list_service_tokens_handler(
    State(state): State<AppState>,
    auth: AuthUser,
) -> Result<Json<Vec<ServiceTokenInfo>>, (StatusCode, String)> {
    auth.require_user_jwt()?;
    let tokens = state
        .service_token_store
        .list_tokens(&auth.username)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(tokens))
}

async fn revoke_service_token_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> Result<StatusCode, (StatusCode, String)> {
    auth.require_user_jwt()?;
    let revoked = state
        .service_token_store
        .revoke_token(&auth.username, &id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    if revoked {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err((
            StatusCode::NOT_FOUND,
            "Token de serviço não encontrado".to_string(),
        ))
    }
}

async fn list_mailboxes_handler(
    State(state): State<AppState>,
    auth: AuthUser,
) -> Result<Json<Vec<MailboxInfo>>, (StatusCode, String)> {
    auth.require_scope(ServiceTokenScope::Read)?;
    let boxes = state
        .backend
        .list_mailboxes(&auth.username)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(boxes))
}

/// Gestão de pastas (ticket #221): criar exige o escopo Admin, o mesmo de
/// `PUT /rules` e `POST /contacts/sync`.
async fn create_mailbox_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(payload): Json<lauda_types::CreateMailboxRequest>,
) -> Result<(StatusCode, Json<MailboxInfo>), (StatusCode, String)> {
    auth.require_scope(ServiceTokenScope::Admin)?;
    let info = state
        .backend
        .create_mailbox(&auth.username, &payload.name)
        .await
        .map_err(map_backend_error)?;
    let _ = state.events_tx.send(format!(
        "{{\"event\":\"mailbox_updated\",\"mailbox\":\"{}\"}}",
        info.name
    ));
    Ok((StatusCode::CREATED, Json(info)))
}

async fn rename_mailbox_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(payload): Json<lauda_types::RenameMailboxRequest>,
) -> Result<Json<lauda_types::MailboxMutationOutcome>, (StatusCode, String)> {
    auth.require_scope(ServiceTokenScope::Admin)?;
    let outcome = state
        .backend
        .rename_mailbox(&auth.username, &payload.from, &payload.to)
        .await
        .map_err(map_backend_error)?;
    let _ = state.events_tx.send(format!(
        "{{\"event\":\"mailbox_updated\",\"mailbox\":\"{}\"}}",
        outcome.name
    ));
    Ok(Json(outcome))
}

async fn delete_mailbox_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(payload): Json<lauda_types::DeleteMailboxRequest>,
) -> Result<Json<lauda_types::MailboxMutationOutcome>, (StatusCode, String)> {
    auth.require_scope(ServiceTokenScope::Admin)?;
    let outcome = state
        .backend
        .delete_mailbox(&auth.username, &payload.name)
        .await
        .map_err(map_backend_error)?;
    let _ = state.events_tx.send(format!(
        "{{\"event\":\"mailbox_updated\",\"mailbox\":\"{}\"}}",
        outcome.name
    ));
    Ok(Json(outcome))
}

async fn list_messages_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(query): Query<MessagesQuery>,
) -> Result<Json<Vec<MessageEnvelope>>, (StatusCode, String)> {
    auth.require_scope(ServiceTokenScope::Read)?;
    let mailbox = query.r#box.as_deref().unwrap_or("INBOX");
    let msgs = state
        .backend
        .list_messages(&auth.username, mailbox, query.limit, query.offset)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(msgs))
}

async fn get_message_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(uid): Path<u32>,
    Query(query): Query<MessagesQuery>,
) -> Result<Json<Message>, (StatusCode, String)> {
    auth.require_scope(ServiceTokenScope::Read)?;
    let mailbox = query.r#box.as_deref().unwrap_or("INBOX");
    let msg = state
        .backend
        .get_message(&auth.username, mailbox, uid)
        .await
        .map_err(|e| match e {
            BackendError::NotFound(msg) => (StatusCode::NOT_FOUND, msg),
            other => (StatusCode::INTERNAL_SERVER_ERROR, other.to_string()),
        })?;
    Ok(Json(msg))
}

async fn mark_read_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(uid): Path<u32>,
    Query(query): Query<MarkReadQuery>,
) -> Result<StatusCode, (StatusCode, String)> {
    auth.require_scope(ServiceTokenScope::Organize)?;
    let mailbox = query.r#box.as_deref().unwrap_or("INBOX");
    let read = query.read.unwrap_or(true);
    state
        .backend
        .mark_message_read(&auth.username, mailbox, uid, read)
        .await
        .map_err(|e| match e {
            BackendError::NotFound(msg) => (StatusCode::NOT_FOUND, msg),
            other => (StatusCode::INTERNAL_SERVER_ERROR, other.to_string()),
        })?;
    let _ = state.events_tx.send(format!(
        "{{\"event\":\"read_update\",\"box\":\"{}\",\"uid\":{}}}",
        mailbox, uid
    ));
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_message_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(uid): Path<u32>,
    Query(query): Query<MessagesQuery>,
) -> Result<StatusCode, (StatusCode, String)> {
    auth.require_scope(ServiceTokenScope::Organize)?;
    let mailbox = query.r#box.as_deref().unwrap_or("INBOX");
    state
        .backend
        .delete_message(&auth.username, mailbox, uid)
        .await
        .map_err(|e| match e {
            BackendError::NotFound(msg) => (StatusCode::NOT_FOUND, msg),
            other => (StatusCode::INTERNAL_SERVER_ERROR, other.to_string()),
        })?;
    let _ = state.events_tx.send(format!(
        "{{\"event\":\"delete\",\"box\":\"{}\",\"uid\":{}}}",
        mailbox, uid
    ));
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
pub struct MarkFlagQuery {
    pub r#box: Option<String>,
    pub flagged: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct MoveMessageQuery {
    pub src: Option<String>,
    pub dest: String,
}

async fn mark_flag_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(uid): Path<u32>,
    Query(query): Query<MarkFlagQuery>,
) -> Result<StatusCode, (StatusCode, String)> {
    auth.require_scope(ServiceTokenScope::Organize)?;
    let mailbox = query.r#box.as_deref().unwrap_or("INBOX");
    let flagged = query.flagged.unwrap_or(true);
    state
        .backend
        .mark_message_flagged(&auth.username, mailbox, uid, flagged)
        .await
        .map_err(|e| match e {
            BackendError::NotFound(msg) => (StatusCode::NOT_FOUND, msg),
            other => (StatusCode::INTERNAL_SERVER_ERROR, other.to_string()),
        })?;
    let _ = state.events_tx.send(format!(
        "{{\"event\":\"flag_update\",\"box\":\"{}\",\"uid\":{}}}",
        mailbox, uid
    ));
    Ok(StatusCode::NO_CONTENT)
}

async fn move_message_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(uid): Path<u32>,
    Query(query): Query<MoveMessageQuery>,
) -> Result<StatusCode, (StatusCode, String)> {
    auth.require_scope(ServiceTokenScope::Organize)?;
    let src = query.src.as_deref().unwrap_or("INBOX");
    state
        .backend
        .move_message(&auth.username, src, &query.dest, uid)
        .await
        .map_err(|e| match e {
            BackendError::NotFound(msg) => (StatusCode::NOT_FOUND, msg),
            other => (StatusCode::INTERNAL_SERVER_ERROR, other.to_string()),
        })?;
    let _ = state.events_tx.send(format!(
        "{{\"event\":\"move\",\"src\":\"{}\",\"dest\":\"{}\",\"uid\":{}}}",
        src, query.dest, uid
    ));
    Ok(StatusCode::NO_CONTENT)
}

async fn get_attachment_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Path((uid, att_id)): Path<(u32, usize)>,
    Query(query): Query<MessagesQuery>,
) -> Result<axum::response::Response, (StatusCode, String)> {
    auth.require_scope(ServiceTokenScope::Read)?;
    let mailbox = query.r#box.as_deref().unwrap_or("INBOX");
    let (filename, content_type, bytes) = state
        .backend
        .get_attachment(&auth.username, mailbox, uid, att_id)
        .await
        .map_err(|e| match e {
            BackendError::NotFound(msg) => (StatusCode::NOT_FOUND, msg),
            other => (StatusCode::INTERNAL_SERVER_ERROR, other.to_string()),
        })?;

    let mut response = axum::response::Response::new(axum::body::Body::from(bytes));
    let headers = response.headers_mut();
    if let Ok(val) = axum::http::HeaderValue::from_str(&content_type) {
        headers.insert(axum::http::header::CONTENT_TYPE, val);
    }
    let disp = format!("attachment; filename=\"{}\"", filename);
    if let Ok(val) = axum::http::HeaderValue::from_str(&disp) {
        headers.insert(axum::http::header::CONTENT_DISPOSITION, val);
    }
    Ok(response)
}

async fn compose_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(form): Json<ComposeForm>,
) -> Result<(StatusCode, Json<ComposeResponse>), (StatusCode, String)> {
    auth.require_scope(ServiceTokenScope::Send)?;
    let resp = state
        .backend
        .send_message(&auth.username, &form)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let _ = state
        .events_tx
        .send("{\"event\":\"sent\",\"box\":\"Sent\"}".to_string());
    Ok((StatusCode::CREATED, Json(resp)))
}

fn map_backend_error(err: BackendError) -> (StatusCode, String) {
    match err {
        BackendError::AuthFailed => (StatusCode::UNAUTHORIZED, err.to_string()),
        BackendError::NotFound(msg) => (StatusCode::NOT_FOUND, msg),
        BackendError::Conflict(msg) => (StatusCode::CONFLICT, msg),
        BackendError::Unprocessable(msg) => (StatusCode::UNPROCESSABLE_ENTITY, msg),
        BackendError::Internal(msg) => (StatusCode::INTERNAL_SERVER_ERROR, msg),
    }
}

async fn create_draft_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(form): Json<ComposeForm>,
) -> Result<(StatusCode, Json<Draft>), (StatusCode, String)> {
    auth.require_scope(ServiceTokenScope::Organize)?;
    let draft = state
        .backend
        .create_draft(&auth.username, &form)
        .await
        .map_err(map_backend_error)?;
    Ok((StatusCode::CREATED, Json(draft)))
}

async fn list_drafts_handler(
    State(state): State<AppState>,
    auth: AuthUser,
) -> Result<Json<Vec<Draft>>, (StatusCode, String)> {
    auth.require_scope(ServiceTokenScope::Read)?;
    let drafts = state
        .backend
        .list_drafts(&auth.username)
        .await
        .map_err(map_backend_error)?;
    Ok(Json(drafts))
}

async fn get_draft_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(draft_id): Path<String>,
) -> Result<Json<Draft>, (StatusCode, String)> {
    auth.require_scope(ServiceTokenScope::Read)?;
    let draft = state
        .backend
        .get_draft(&auth.username, &draft_id)
        .await
        .map_err(map_backend_error)?;
    Ok(Json(draft))
}

async fn update_draft_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(draft_id): Path<String>,
    Json(form): Json<ComposeForm>,
) -> Result<Json<Draft>, (StatusCode, String)> {
    auth.require_scope(ServiceTokenScope::Organize)?;
    let draft = state
        .backend
        .update_draft(&auth.username, &draft_id, &form)
        .await
        .map_err(map_backend_error)?;
    Ok(Json(draft))
}

async fn delete_draft_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(draft_id): Path<String>,
) -> Result<StatusCode, (StatusCode, String)> {
    auth.require_scope(ServiceTokenScope::Organize)?;
    state
        .backend
        .delete_draft(&auth.username, &draft_id)
        .await
        .map_err(map_backend_error)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn send_draft_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(draft_id): Path<String>,
) -> Result<(StatusCode, Json<ComposeResponse>), (StatusCode, String)> {
    auth.require_scope(ServiceTokenScope::Send)?;
    let resp = state
        .backend
        .send_draft(&auth.username, &draft_id)
        .await
        .map_err(map_backend_error)?;
    let _ = state
        .events_tx
        .send("{\"event\":\"sent\",\"box\":\"Sent\"}".to_string());
    Ok((StatusCode::CREATED, Json(resp)))
}

async fn list_threads_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(query): Query<MessagesQuery>,
) -> Result<Json<Vec<ThreadSummary>>, (StatusCode, String)> {
    auth.require_scope(ServiceTokenScope::Read)?;
    let mailbox = query.r#box.as_deref().unwrap_or("INBOX");
    let threads = state
        .backend
        .list_threads(&auth.username, mailbox, query.limit, query.offset)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(threads))
}

async fn get_thread_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(thread_id): Path<String>,
) -> Result<Json<ThreadDetail>, (StatusCode, String)> {
    auth.require_scope(ServiceTokenScope::Read)?;
    let detail = state
        .backend
        .get_thread(&auth.username, &thread_id)
        .await
        .map_err(|e| match e {
            BackendError::NotFound(msg) => (StatusCode::NOT_FOUND, msg),
            other => (StatusCode::INTERNAL_SERVER_ERROR, other.to_string()),
        })?;
    Ok(Json(detail))
}

#[derive(Debug, Deserialize)]
pub struct WsQuery {
    pub token: Option<String>,
}

async fn ws_handler(
    State(state): State<AppState>,
    Query(query): Query<WsQuery>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Result<Response, (StatusCode, String)> {
    let token = if let Some(ref t) = query.token {
        t.as_str()
    } else if let Some(auth_header) = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
    {
        auth_header.strip_prefix("Bearer ").unwrap_or(auth_header)
    } else {
        return Err((
            StatusCode::UNAUTHORIZED,
            "Token de autorização ausente".to_string(),
        ));
    };

    let auth = authenticate_token(token, &state).map_err(|(code, msg)| (code, msg.to_string()))?;
    auth.require_scope(ServiceTokenScope::Read)?;

    let rx = state.events_tx.subscribe();
    Ok(ws.on_upgrade(move |socket| handle_ws_socket(socket, auth.username, rx)))
}

async fn handle_ws_socket(
    mut socket: WebSocket,
    _username: String,
    mut rx: tokio::sync::broadcast::Receiver<String>,
) {
    let mut interval = tokio::time::interval(std::time::Duration::from_secs(25));
    interval.tick().await;

    loop {
        tokio::select! {
            _ = interval.tick() => {
                if socket.send(WsMessage::Ping(Default::default())).await.is_err() {
                    break;
                }
            }
            event_res = rx.recv() => {
                match event_res {
                    Ok(msg) => {
                        if socket.send(WsMessage::Text(msg.into())).await.is_err() {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
            client_msg = socket.recv() => {
                match client_msg {
                    Some(Ok(WsMessage::Ping(payload))) => {
                        let _ = socket.send(WsMessage::Pong(payload)).await;
                    }
                    Some(Ok(WsMessage::Pong(_))) => {}
                    Some(Ok(WsMessage::Text(text))) => {
                        if text.contains("ping") {
                            let _ = socket.send(WsMessage::Text(r#"{"event":"pong"}"#.into())).await;
                        }
                    }
                    Some(Ok(WsMessage::Close(_))) | None | Some(Err(_)) => break,
                    _ => {}
                }
            }
        }
    }
}

async fn events_handler(
    State(state): State<AppState>,
    auth: AuthUser,
) -> Result<
    Sse<impl tokio_stream::Stream<Item = Result<Event, std::convert::Infallible>>>,
    (StatusCode, String),
> {
    auth.require_scope(ServiceTokenScope::Read)?;
    let rx = state.events_tx.subscribe();
    let stream = BroadcastStream::new(rx)
        .filter_map(|res| res.ok())
        .map(|msg| Ok(Event::default().data(msg)));

    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

async fn list_contacts_handler(
    State(state): State<AppState>,
    auth: AuthUser,
) -> Result<Json<Vec<ContactInfo>>, (StatusCode, String)> {
    auth.require_scope(ServiceTokenScope::Read)?;
    let contacts = state
        .backend
        .list_contacts(&auth.username)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(contacts))
}

async fn sync_contacts_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(payload): Json<lauda_types::contact::ContactSyncRequest>,
) -> Result<Json<lauda_types::contact::ContactSyncResponse>, (StatusCode, String)> {
    auth.require_scope(ServiceTokenScope::Admin)?;
    let store = state.contacts_store.as_ref().ok_or((
        StatusCode::NOT_IMPLEMENTED,
        "Contacts store não configurado".to_string(),
    ))?;
    // Subida do cliente (ticket #238): aplica upserts/exclusões antes da
    // descida; as entradas em que o servidor venceu o conflito voltam em
    // `updated` pra o cliente convergir pra versão do servidor.
    let mut server_wins = Vec::new();
    if !payload.upserts.is_empty() || !payload.deleted_ids.is_empty() {
        let now_ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        server_wins = store
            .push_contacts(
                &auth.username,
                &payload.upserts,
                &payload.deleted_ids,
                now_ts,
            )
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    }
    let mut resp = store
        .sync_contacts(&auth.username, &payload)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    for entry in server_wins {
        if !resp.updated.iter().any(|e| e.id == entry.id) {
            resp.updated.push(entry);
        }
    }
    Ok(Json(resp))
}

async fn get_rules_handler(
    State(state): State<AppState>,
    auth: AuthUser,
) -> Result<Json<lauda_types::sieve::SieveScriptBundle>, (StatusCode, String)> {
    auth.require_scope(ServiceTokenScope::Read)?;
    let script = state
        .backend
        .get_sieve_script(&auth.username)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let rules = lauda_types::sieve::parse_sieve_script(&script);
    Ok(Json(lauda_types::sieve::SieveScriptBundle {
        raw_script: script,
        rules,
    }))
}

async fn put_rules_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(payload): Json<lauda_types::sieve::SieveScriptBundle>,
) -> Result<StatusCode, (StatusCode, String)> {
    auth.require_scope(ServiceTokenScope::Admin)?;
    let script = if payload.raw_script.trim().is_empty() {
        lauda_types::sieve::generate_sieve_script(&payload.rules)
    } else {
        payload.raw_script
    };

    state
        .backend
        .put_sieve_script(&auth.username, &script)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(StatusCode::NO_CONTENT)
}

fn rule_apply_error_status(err: &RuleApplyError) -> (StatusCode, String) {
    let status = match err {
        RuleApplyError::VirtualMailbox => StatusCode::UNPROCESSABLE_ENTITY,
        RuleApplyError::AlreadyRunning => StatusCode::CONFLICT,
        RuleApplyError::Backend(BackendError::NotFound(_)) => StatusCode::NOT_FOUND,
        RuleApplyError::Backend(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    (status, err.to_string())
}

/// Prévia da aplicação retroativa de regras (lauda#222): contagens por
/// regra e regras não aplicáveis nomeadas, sem mover nada.
async fn preview_rule_apply_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(payload): Json<lauda_types::rule_apply::RuleApplyRequest>,
) -> Result<Json<lauda_types::rule_apply::RuleApplyPreview>, (StatusCode, String)> {
    auth.require_scope(ServiceTokenScope::Admin)?;
    let preview = preview_rule_apply(state.backend.as_ref(), &auth.username, &payload.mailbox)
        .await
        .map_err(|e| rule_apply_error_status(&e))?;
    Ok(Json(preview))
}

/// Inicia o job de aplicação retroativa de regras (lauda#222).
async fn start_rule_apply_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(payload): Json<lauda_types::rule_apply::RuleApplyRequest>,
) -> Result<
    (
        StatusCode,
        Json<lauda_types::rule_apply::RuleApplyStartResponse>,
    ),
    (StatusCode, String),
> {
    auth.require_scope(ServiceTokenScope::Admin)?;
    let job_id = state
        .rule_apply_jobs
        .start(state.backend.clone(), &auth.username, &payload.mailbox)
        .await
        .map_err(|e| rule_apply_error_status(&e))?;
    Ok((
        StatusCode::ACCEPTED,
        Json(lauda_types::rule_apply::RuleApplyStartResponse { job_id }),
    ))
}

/// Estado e relatório (parcial ou final) de um job de aplicação.
async fn get_rule_apply_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(job_id): Path<String>,
) -> Result<Json<lauda_types::rule_apply::RuleApplyJobView>, (StatusCode, String)> {
    auth.require_scope(ServiceTokenScope::Read)?;
    state
        .rule_apply_jobs
        .get(&auth.username, &job_id)
        .map(Json)
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                format!("Job de aplicação '{job_id}' não encontrado"),
            )
        })
}

/// Sinaliza o cancelamento de um job de aplicação em curso.
async fn cancel_rule_apply_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(job_id): Path<String>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    auth.require_scope(ServiceTokenScope::Admin)?;
    let sinalizado = state.rule_apply_jobs.cancel(&auth.username, &job_id);
    Ok(Json(serde_json::json!({ "cancel_sinalizado": sinalizado })))
}

fn default_service_token_store() -> Arc<SqliteServiceTokenStore> {
    Arc::new(
        SqliteServiceTokenStore::in_memory()
            .expect("Falha ao inicializar SqliteServiceTokenStore em memória"),
    )
}

pub fn app_router(backend: Arc<dyn MailBackend>, jwt_secret: impl Into<String>) -> Router {
    let (events_tx, _) = tokio::sync::broadcast::channel(128);
    app_router_with_events_tx(backend, jwt_secret, events_tx)
}

pub fn app_router_with_events_tx(
    backend: Arc<dyn MailBackend>,
    jwt_secret: impl Into<String>,
    events_tx: tokio::sync::broadcast::Sender<String>,
) -> Router {
    app_router_with_events_and_tokens(
        backend,
        jwt_secret,
        events_tx,
        default_service_token_store(),
    )
}

pub fn app_router_with_service_tokens(
    backend: Arc<dyn MailBackend>,
    jwt_secret: impl Into<String>,
    service_token_store: SqliteServiceTokenStore,
) -> Router {
    let (events_tx, _) = tokio::sync::broadcast::channel(128);
    app_router_with_events_and_tokens(
        backend,
        jwt_secret,
        events_tx,
        Arc::new(service_token_store),
    )
}

pub fn app_router_with_events_and_tokens(
    backend: Arc<dyn MailBackend>,
    jwt_secret: impl Into<String>,
    events_tx: tokio::sync::broadcast::Sender<String>,
    service_token_store: Arc<SqliteServiceTokenStore>,
) -> Router {
    let push_registry = Arc::new(tokio::sync::RwLock::new(std::collections::HashSet::new()));
    let state = AppState {
        backend,
        jwt_secret: jwt_secret.into(),
        events_tx,
        contacts_store: None,
        calendar_store: None,
        service_token_store,
        push_registry,
        rule_apply_jobs: Arc::new(RuleApplyRegistry::new()),
    };

    build_router(state)
}

/// Builder completo do caminho de produção (ticket #215): combina backend,
/// JWT, `events_tx`, o **store persistente** de tokens de serviço e as stores
/// de CardDAV/CalDAV abertas — sem trocar o token store pelo de memória,
/// que é a armadilha do `app_router_with_calendar`.
pub fn app_router_with_events_tokens_and_stores(
    backend: Arc<dyn MailBackend>,
    jwt_secret: impl Into<String>,
    events_tx: tokio::sync::broadcast::Sender<String>,
    service_token_store: Arc<SqliteServiceTokenStore>,
    contacts_store: Arc<crate::adapters::sqlite_contacts::SqliteContactsStore>,
    calendar_store: Arc<crate::adapters::sqlite_calendar::SqliteCalendarStore>,
) -> Router {
    let push_registry = Arc::new(tokio::sync::RwLock::new(std::collections::HashSet::new()));
    let state = AppState {
        backend,
        jwt_secret: jwt_secret.into(),
        events_tx,
        contacts_store: Some(contacts_store),
        calendar_store: Some(calendar_store),
        service_token_store,
        push_registry,
        rule_apply_jobs: Arc::new(RuleApplyRegistry::new()),
    };

    build_router(state)
}

pub fn app_router_with_contacts(
    backend: Arc<dyn MailBackend>,
    jwt_secret: impl Into<String>,
    contacts_store: crate::adapters::sqlite_contacts::SqliteContactsStore,
) -> Router {
    let (events_tx, _) = tokio::sync::broadcast::channel(128);
    let push_registry = Arc::new(tokio::sync::RwLock::new(std::collections::HashSet::new()));
    let state = AppState {
        backend,
        jwt_secret: jwt_secret.into(),
        events_tx,
        contacts_store: Some(Arc::new(contacts_store)),
        calendar_store: None,
        service_token_store: default_service_token_store(),
        push_registry,
        rule_apply_jobs: Arc::new(RuleApplyRegistry::new()),
    };

    build_router(state)
}

pub fn app_router_with_calendar(
    backend: Arc<dyn MailBackend>,
    jwt_secret: impl Into<String>,
    contacts_store: crate::adapters::sqlite_contacts::SqliteContactsStore,
    calendar_store: crate::adapters::sqlite_calendar::SqliteCalendarStore,
) -> Router {
    let (events_tx, _) = tokio::sync::broadcast::channel(128);
    let push_registry = Arc::new(tokio::sync::RwLock::new(std::collections::HashSet::new()));
    let state = AppState {
        backend,
        jwt_secret: jwt_secret.into(),
        events_tx,
        contacts_store: Some(Arc::new(contacts_store)),
        calendar_store: Some(Arc::new(calendar_store)),
        service_token_store: default_service_token_store(),
        push_registry,
        rule_apply_jobs: Arc::new(RuleApplyRegistry::new()),
    };

    build_router(state)
}

async fn service_token_audit_middleware(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Response {
    let method = req.method().as_str().to_string();
    let route = req.uri().path().to_string();
    let token_id = extract_bearer_or_query_token(req.headers(), req.uri().query())
        .ok()
        .filter(|t| t.starts_with(SERVICE_TOKEN_PREFIX))
        .and_then(|t| state.service_token_store.verify_token(t))
        .map(|v| v.id);

    let response = next.run(req).await;

    if let Some(tid) = token_id {
        let status = response.status().as_u16();
        state
            .service_token_store
            .record_audit(&tid, &route, &method, status);
        tracing::info!(
            token_id = %tid,
            method = %method,
            route = %route,
            status = status,
            "service_token_access"
        );
    }

    response
}

fn build_router(state: AppState) -> Router {
    let push_registry = state.push_registry.clone();
    let mut push_rx = state.events_tx.subscribe();
    tokio::spawn(async move {
        while let Ok(msg) = push_rx.recv().await {
            if msg.starts_with("mail_updated:") {
                dispatch_push_notifications(&push_registry).await;
            }
        }
    });

    let base = Router::new()
        .route("/healthz", get(healthz_handler))
        .route("/auth/login", post(login_handler))
        .route(
            "/auth/service-tokens",
            get(list_service_tokens_handler).post(create_service_token_handler),
        )
        .route(
            "/auth/service-tokens/{id}",
            axum::routing::delete(revoke_service_token_handler),
        )
        .route("/events", get(events_handler))
        .route("/ws", get(ws_handler))
        .route("/api/push/register", post(register_push_handler))
        .route(
            "/api/push/unregister",
            axum::routing::delete(unregister_push_handler),
        )
        .route("/api/push/notify", post(notify_push_handler))
        .route("/contacts", get(list_contacts_handler))
        .route("/contacts/sync", post(sync_contacts_handler))
        .route(
            "/mailboxes",
            get(list_mailboxes_handler).post(create_mailbox_handler),
        )
        .route("/mailboxes/rename", post(rename_mailbox_handler))
        .route("/mailboxes/delete", post(delete_mailbox_handler))
        .route("/mailboxes/{mailbox}/search", get(search_mailbox_handler))
        .route(
            "/mailboxes/{mailbox}/index-slice",
            get(get_index_slice_handler),
        )
        .route("/messages", get(list_messages_handler))
        .route("/threads", get(list_threads_handler))
        .route("/threads/{thread_id}", get(get_thread_handler))
        .route("/messages/search", get(search_messages_handler))
        .route(
            "/messages/{uid}",
            get(get_message_handler).delete(delete_message_handler),
        )
        .route(
            "/messages/{uid}/read",
            patch(mark_read_handler).post(mark_read_handler),
        )
        .route(
            "/messages/{uid}/flag",
            patch(mark_flag_handler).post(mark_flag_handler),
        )
        .route("/messages/{uid}/move", post(move_message_handler))
        .route(
            "/messages/{uid}/attachments/{id}",
            get(get_attachment_handler),
        )
        .route("/rules", get(get_rules_handler).put(put_rules_handler))
        .route("/rules/apply/preview", post(preview_rule_apply_handler))
        .route("/rules/apply", post(start_rule_apply_handler))
        .route("/rules/apply/{job_id}", get(get_rule_apply_handler))
        .route(
            "/rules/apply/{job_id}/cancel",
            post(cancel_rule_apply_handler),
        )
        .route("/compose", post(compose_handler))
        .route(
            "/drafts",
            get(list_drafts_handler).post(create_draft_handler),
        )
        .route(
            "/drafts/{draft_id}",
            get(get_draft_handler)
                .put(update_draft_handler)
                .delete(delete_draft_handler),
        )
        .route("/drafts/{draft_id}/send", post(send_draft_handler))
        .layer(tower_http::cors::CorsLayer::permissive());

    let carddav = crate::adapters::carddav::carddav_routes();
    let caldav = crate::adapters::caldav::caldav_routes();

    let mut router = base
        .merge(carddav)
        .merge(caldav)
        .layer(middleware::from_fn_with_state(
            state.clone(),
            service_token_audit_middleware,
        ))
        .with_state(state);

    let web_dir = std::env::var("LAUDA_WEB_DIR").unwrap_or_else(|_| "/app/web".to_string());
    let web_path = std::path::Path::new(&web_dir);
    if web_path.is_dir() {
        let index_file = web_path.join("index.html");
        let serve_dir = tower_http::services::ServeDir::new(web_path)
            .fallback(tower_http::services::ServeFile::new(index_file));
        router = router
            .nest_service("/app", serve_dir.clone())
            .fallback_service(serve_dir);
    }

    router
}

#[derive(Debug, Clone, Deserialize)]
pub struct PushRegisterRequest {
    pub endpoint: String,
    pub instance: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PushUnregisterRequest {
    pub endpoint: String,
}

async fn register_push_handler(
    State(state): State<AppState>,
    Json(payload): Json<PushRegisterRequest>,
) -> StatusCode {
    let mut guard = state.push_registry.write().await;
    guard.insert(payload.endpoint);
    StatusCode::OK
}

async fn unregister_push_handler(
    State(state): State<AppState>,
    Json(payload): Json<PushUnregisterRequest>,
) -> StatusCode {
    let mut guard = state.push_registry.write().await;
    guard.remove(&payload.endpoint);
    StatusCode::OK
}

async fn notify_push_handler(State(state): State<AppState>) -> StatusCode {
    dispatch_push_notifications(&state.push_registry).await;
    StatusCode::OK
}

pub async fn dispatch_push_notifications(registry: &PushRegistry) {
    let endpoints: Vec<String> = {
        let guard = registry.read().await;
        guard.iter().cloned().collect()
    };

    if endpoints.is_empty() {
        return;
    }

    tokio::spawn(async move {
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(3))
            .build();

        if let Ok(client) = client {
            for ep in endpoints {
                let cl = client.clone();
                tokio::spawn(async move {
                    let _ = cl
                        .post(&ep)
                        .header("Title", "Lauda")
                        .body("sync")
                        .send()
                        .await;
                });
            }
        }
    });
}
