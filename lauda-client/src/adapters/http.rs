use async_trait::async_trait;
use lauda_types::{
    ComposeForm, CreateMailboxRequest, DeleteMailboxRequest, LoginRequest, MailboxInfo,
    MailboxMutationOutcome, MailboxSyncStatus, Message, MessageEnvelope, RenameMailboxRequest,
    SearchResult, TokenResponse,
};
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue};
use reqwest::{Client, StatusCode};

use crate::domain::ports::{ClientError, MailApiClient};

/// Cliente HTTP real para consumo da API REST do Lauda Server.
#[derive(Debug, Clone)]
pub struct HttpApiClient {
    base_url: String,
    client: Client,
}

impl HttpApiClient {
    pub fn new(base_url: impl Into<String>) -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        let client = Client::builder()
            .timeout(std::time::Duration::from_secs(30))
            .connect_timeout(std::time::Duration::from_secs(10))
            .tcp_keepalive(Some(std::time::Duration::from_secs(30)))
            .pool_idle_timeout(Some(std::time::Duration::from_secs(15)))
            .build()
            .unwrap_or_default();
        #[cfg(target_arch = "wasm32")]
        let client = Client::builder().build().unwrap_or_default();

        Self {
            base_url: base_url.into().trim_end_matches('/').to_string(),
            client,
        }
    }

    fn auth_headers(token: &str) -> Result<HeaderMap, ClientError> {
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        let auth_val = format!("Bearer {}", token);
        let header_val = HeaderValue::from_str(&auth_val)
            .map_err(|e| ClientError::Internal(format!("Token JWT inválido: {}", e)))?;
        headers.insert(AUTHORIZATION, header_val);
        Ok(headers)
    }

    /// POST de mutação de pasta (ticket #221). Diferente das demais
    /// chamadas, o corpo do erro é lido e devolvido na mensagem: é ele que
    /// carrega o motivo legível da recusa (ex.: as regras do Sieve
    /// afetadas na exclusão), que a interface mostra pra usuária.
    async fn mailbox_mutation<T: serde::Serialize, R: serde::de::DeserializeOwned>(
        &self,
        token: &str,
        path: &str,
        payload: &T,
    ) -> Result<R, ClientError> {
        let url = format!("{}{}", self.base_url, path);
        let headers = Self::auth_headers(token)?;
        let resp = self
            .client
            .post(&url)
            .headers(headers)
            .json(payload)
            .send()
            .await
            .map_err(|e| ClientError::Network(e.to_string()))?;

        match resp.status() {
            StatusCode::OK | StatusCode::CREATED => resp
                .json::<R>()
                .await
                .map_err(|e| ClientError::Network(format!("Erro ao deserializar resposta: {}", e))),
            StatusCode::UNAUTHORIZED => Err(ClientError::AuthFailed),
            StatusCode::NOT_FOUND => Err(ClientError::NotFound),
            status => {
                let body = resp.text().await.unwrap_or_default();
                if body.trim().is_empty() {
                    Err(ClientError::Network(format!(
                        "Status inesperado: {}",
                        status
                    )))
                } else {
                    Err(ClientError::Network(body))
                }
            }
        }
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
impl MailApiClient for HttpApiClient {
    async fn login(&self, req: &LoginRequest) -> Result<TokenResponse, ClientError> {
        let url = format!("{}/auth/login", self.base_url);
        let resp = self
            .client
            .post(&url)
            .json(req)
            .send()
            .await
            .map_err(|e| ClientError::Network(e.to_string()))?;

        match resp.status() {
            StatusCode::OK => resp
                .json::<TokenResponse>()
                .await
                .map_err(|e| ClientError::Network(format!("Erro ao deserializar login: {}", e))),
            StatusCode::UNAUTHORIZED => Err(ClientError::AuthFailed),
            status => Err(ClientError::Network(format!(
                "Status inesperado: {}",
                status
            ))),
        }
    }

    async fn list_mailboxes(&self, token: &str) -> Result<Vec<MailboxInfo>, ClientError> {
        let url = format!("{}/mailboxes", self.base_url);
        let headers = Self::auth_headers(token)?;
        let resp = self
            .client
            .get(&url)
            .headers(headers)
            .send()
            .await
            .map_err(|e| ClientError::Network(e.to_string()))?;

        match resp.status() {
            StatusCode::OK => resp.json::<Vec<MailboxInfo>>().await.map_err(|e| {
                ClientError::Network(format!("Erro ao deserializar caixas postais: {}", e))
            }),
            StatusCode::UNAUTHORIZED => Err(ClientError::AuthFailed),
            status => Err(ClientError::Network(format!(
                "Status inesperado: {}",
                status
            ))),
        }
    }

    async fn create_mailbox(&self, token: &str, name: &str) -> Result<MailboxInfo, ClientError> {
        self.mailbox_mutation(
            token,
            "/mailboxes",
            &CreateMailboxRequest {
                name: name.to_string(),
            },
        )
        .await
    }

    async fn rename_mailbox(
        &self,
        token: &str,
        from: &str,
        to: &str,
    ) -> Result<MailboxMutationOutcome, ClientError> {
        self.mailbox_mutation(
            token,
            "/mailboxes/rename",
            &RenameMailboxRequest {
                from: from.to_string(),
                to: to.to_string(),
            },
        )
        .await
    }

    async fn delete_mailbox(
        &self,
        token: &str,
        name: &str,
    ) -> Result<MailboxMutationOutcome, ClientError> {
        self.mailbox_mutation(
            token,
            "/mailboxes/delete",
            &DeleteMailboxRequest {
                name: name.to_string(),
            },
        )
        .await
    }

    async fn list_messages(
        &self,
        token: &str,
        mailbox: &str,
        limit: Option<usize>,
        offset: Option<usize>,
    ) -> Result<Vec<MessageEnvelope>, ClientError> {
        let mut url = format!("{}/messages?box={}", self.base_url, mailbox);
        if let Some(l) = limit {
            url.push_str(&format!("&limit={}", l));
        }
        if let Some(o) = offset {
            url.push_str(&format!("&offset={}", o));
        }
        let headers = Self::auth_headers(token)?;
        let resp = self
            .client
            .get(&url)
            .headers(headers)
            .send()
            .await
            .map_err(|e| ClientError::Network(e.to_string()))?;

        match resp.status() {
            StatusCode::OK => resp.json::<Vec<MessageEnvelope>>().await.map_err(|e| {
                ClientError::Network(format!("Erro ao deserializar mensagens: {}", e))
            }),
            StatusCode::UNAUTHORIZED => Err(ClientError::AuthFailed),
            status => Err(ClientError::Network(format!(
                "Status inesperado: {}",
                status
            ))),
        }
    }

    async fn get_message(
        &self,
        token: &str,
        mailbox: &str,
        uid: u32,
    ) -> Result<Message, ClientError> {
        let url = format!("{}/messages/{}?box={}", self.base_url, uid, mailbox);
        let headers = Self::auth_headers(token)?;

        let mut attempts = 0;
        let resp = loop {
            attempts += 1;
            match self.client.get(&url).headers(headers.clone()).send().await {
                Ok(r) => break r,
                Err(e) => {
                    if attempts >= 3 {
                        return Err(ClientError::Network(e.to_string()));
                    }
                    crate::domain::time::async_sleep(std::time::Duration::from_millis(
                        attempts * 150,
                    ))
                    .await;
                }
            }
        };

        match resp.status() {
            StatusCode::OK => {
                let text = resp.text().await.map_err(|e| {
                    ClientError::Network(format!("Erro ao ler corpo da mensagem: {}", e))
                })?;
                serde_json::from_str::<Message>(&text).map_err(|e| {
                    #[cfg(target_arch = "wasm32")]
                    web_sys::console::error_1(
                        &format!(
                            "Erro ao deserializar mensagem UID {}: {} (body snippet: {})",
                            uid,
                            e,
                            &text[..text.len().min(200)]
                        )
                        .into(),
                    );
                    ClientError::Network(format!("Erro ao deserializar mensagem: {}", e))
                })
            }
            StatusCode::UNAUTHORIZED => Err(ClientError::AuthFailed),
            StatusCode::NOT_FOUND => Err(ClientError::NotFound),
            status => Err(ClientError::Network(format!(
                "Status inesperado: {}",
                status
            ))),
        }
    }

    async fn send_message(&self, token: &str, form: &ComposeForm) -> Result<(), ClientError> {
        let url = format!("{}/compose", self.base_url);
        let headers = Self::auth_headers(token)?;
        let resp = self
            .client
            .post(&url)
            .headers(headers)
            .json(form)
            .send()
            .await
            .map_err(|e| ClientError::Network(e.to_string()))?;

        match resp.status() {
            StatusCode::OK | StatusCode::CREATED => Ok(()),
            StatusCode::UNAUTHORIZED => Err(ClientError::AuthFailed),
            status => Err(ClientError::Network(format!(
                "Erro ao enviar mensagem: {}",
                status
            ))),
        }
    }

    async fn mark_read(
        &self,
        token: &str,
        mailbox: &str,
        uid: u32,
        read: bool,
    ) -> Result<(), ClientError> {
        let url = format!(
            "{}/messages/{}/read?box={}&read={}",
            self.base_url, uid, mailbox, read
        );
        let headers = Self::auth_headers(token)?;
        let resp = self
            .client
            .patch(&url)
            .headers(headers)
            .send()
            .await
            .map_err(|e| ClientError::Network(e.to_string()))?;

        match resp.status() {
            StatusCode::OK | StatusCode::NO_CONTENT => Ok(()),
            StatusCode::UNAUTHORIZED => Err(ClientError::AuthFailed),
            StatusCode::NOT_FOUND => Err(ClientError::NotFound),
            status => Err(ClientError::Network(format!(
                "Erro ao alterar status de leitura: {}",
                status
            ))),
        }
    }

    async fn delete_message(
        &self,
        token: &str,
        mailbox: &str,
        uid: u32,
    ) -> Result<(), ClientError> {
        let url = format!("{}/messages/{}?box={}", self.base_url, uid, mailbox);
        let headers = Self::auth_headers(token)?;
        let resp = self
            .client
            .delete(&url)
            .headers(headers)
            .send()
            .await
            .map_err(|e| ClientError::Network(e.to_string()))?;

        match resp.status() {
            StatusCode::OK | StatusCode::NO_CONTENT => Ok(()),
            StatusCode::UNAUTHORIZED => Err(ClientError::AuthFailed),
            StatusCode::NOT_FOUND => Err(ClientError::NotFound),
            status => Err(ClientError::Network(format!(
                "Erro ao excluir mensagem: {}",
                status
            ))),
        }
    }

    async fn mark_flagged(
        &self,
        token: &str,
        mailbox: &str,
        uid: u32,
        flagged: bool,
    ) -> Result<(), ClientError> {
        let url = format!(
            "{}/messages/{}/flag?box={}&flagged={}",
            self.base_url, uid, mailbox, flagged
        );
        let headers = Self::auth_headers(token)?;
        let resp = self
            .client
            .patch(&url)
            .headers(headers)
            .send()
            .await
            .map_err(|e| ClientError::Network(e.to_string()))?;

        match resp.status() {
            StatusCode::OK | StatusCode::NO_CONTENT => Ok(()),
            StatusCode::UNAUTHORIZED => Err(ClientError::AuthFailed),
            StatusCode::NOT_FOUND => Err(ClientError::NotFound),
            status => Err(ClientError::Network(format!(
                "Erro ao alterar status de favorito: {}",
                status
            ))),
        }
    }

    async fn move_message(
        &self,
        token: &str,
        uid: u32,
        src_box: &str,
        dest_box: &str,
    ) -> Result<(), ClientError> {
        let url = format!(
            "{}/messages/{}/move?src={}&dest={}",
            self.base_url, uid, src_box, dest_box
        );
        let headers = Self::auth_headers(token)?;
        let resp = self
            .client
            .post(&url)
            .headers(headers)
            .send()
            .await
            .map_err(|e| ClientError::Network(e.to_string()))?;

        match resp.status() {
            StatusCode::OK | StatusCode::NO_CONTENT => Ok(()),
            StatusCode::UNAUTHORIZED => Err(ClientError::AuthFailed),
            StatusCode::NOT_FOUND => Err(ClientError::NotFound),
            status => Err(ClientError::Network(format!(
                "Erro ao mover mensagem: {}",
                status
            ))),
        }
    }

    async fn search_messages(
        &self,
        token: &str,
        mailbox: &str,
        query: &str,
    ) -> Result<SearchResult, ClientError> {
        let url = format!("{}/messages/search", self.base_url);
        let headers = Self::auth_headers(token)?;
        let resp = self
            .client
            .get(&url)
            .headers(headers)
            .query(&[("box", mailbox), ("q", query)])
            .send()
            .await
            .map_err(|e| ClientError::Network(e.to_string()))?;

        match resp.status() {
            StatusCode::OK => {
                let text = resp
                    .text()
                    .await
                    .map_err(|e| ClientError::Network(e.to_string()))?;
                if let Ok(structured) = serde_json::from_str::<SearchResult>(&text) {
                    Ok(structured)
                } else if let Ok(messages) = serde_json::from_str::<Vec<MessageEnvelope>>(&text) {
                    let total = messages.len() as u64;
                    Ok(SearchResult {
                        messages,
                        sync_status: MailboxSyncStatus::new(total, total),
                    })
                } else {
                    Err(ClientError::Network(
                        "Erro ao deserializar resultados de busca".to_string(),
                    ))
                }
            }
            StatusCode::UNAUTHORIZED => Err(ClientError::AuthFailed),
            status => Err(ClientError::Network(format!(
                "Status inesperado na busca: {}",
                status
            ))),
        }
    }

    fn attachment_url(&self, mailbox: &str, uid: u32, attachment_id: usize) -> String {
        format!(
            "{}/messages/{}/attachments/{}?box={}",
            self.base_url, uid, attachment_id, mailbox
        )
    }

    async fn fetch_attachment(
        &self,
        token: &str,
        mailbox: &str,
        uid: u32,
        attachment_id: usize,
    ) -> Result<(String, String, Vec<u8>), ClientError> {
        let url = self.attachment_url(mailbox, uid, attachment_id);
        let headers = Self::auth_headers(token)?;
        let resp = self
            .client
            .get(&url)
            .headers(headers)
            .send()
            .await
            .map_err(|e| ClientError::Network(e.to_string()))?;

        if resp.status() == StatusCode::UNAUTHORIZED {
            return Err(ClientError::AuthFailed);
        }
        if resp.status() == StatusCode::NOT_FOUND {
            return Err(ClientError::NotFound);
        }
        if !resp.status().is_success() {
            return Err(ClientError::Network(format!(
                "Erro ao baixar anexo: status {}",
                resp.status()
            )));
        }

        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("application/octet-stream")
            .to_string();

        let filename = resp
            .headers()
            .get(reqwest::header::CONTENT_DISPOSITION)
            .and_then(|v| v.to_str().ok())
            .and_then(|cd| {
                if let Some(pos) = cd.find("filename=\"") {
                    let rest = &cd[pos + 10..];
                    rest.split('"').next()
                } else if let Some(pos) = cd.find("filename=") {
                    let rest = &cd[pos + 9..];
                    rest.split(';').next()
                } else {
                    None
                }
            })
            .unwrap_or("anexo")
            .to_string();

        let bytes = resp
            .bytes()
            .await
            .map_err(|e| ClientError::Network(format!("Erro ao ler bytes do anexo: {}", e)))?
            .to_vec();

        Ok((filename, content_type, bytes))
    }

    async fn list_contacts(
        &self,
        token: &str,
    ) -> Result<Vec<lauda_types::ContactInfo>, ClientError> {
        let url = format!("{}/contacts", self.base_url);
        let headers = Self::auth_headers(token)?;
        let resp = self
            .client
            .get(&url)
            .headers(headers)
            .send()
            .await
            .map_err(|e| ClientError::Network(e.to_string()))?;

        match resp.status() {
            StatusCode::OK => resp
                .json::<Vec<lauda_types::ContactInfo>>()
                .await
                .map_err(|e| ClientError::Network(format!("Erro ao deserializar contatos: {}", e))),
            StatusCode::UNAUTHORIZED => Err(ClientError::AuthFailed),
            status => Err(ClientError::Network(format!(
                "Status inesperado: {}",
                status
            ))),
        }
    }

    async fn sync_contacts(
        &self,
        token: &str,
        req: &lauda_types::contact::ContactSyncRequest,
    ) -> Result<lauda_types::contact::ContactSyncResponse, ClientError> {
        let url = format!("{}/contacts/sync", self.base_url);
        let headers = Self::auth_headers(token)?;
        let resp = self
            .client
            .post(&url)
            .headers(headers)
            .json(req)
            .send()
            .await
            .map_err(|e| ClientError::Network(e.to_string()))?;

        match resp.status() {
            StatusCode::OK => resp
                .json::<lauda_types::contact::ContactSyncResponse>()
                .await
                .map_err(|e| ClientError::Network(format!("Erro ao deserializar sync: {}", e))),
            StatusCode::UNAUTHORIZED => Err(ClientError::AuthFailed),
            status => Err(ClientError::Network(format!(
                "Status inesperado no sync de contatos: {}",
                status
            ))),
        }
    }

    async fn get_rules(
        &self,
        token: &str,
    ) -> Result<lauda_types::sieve::SieveScriptBundle, ClientError> {
        let url = format!("{}/rules", self.base_url);
        let headers = Self::auth_headers(token)?;
        let resp = self
            .client
            .get(&url)
            .headers(headers)
            .send()
            .await
            .map_err(|e| ClientError::Network(e.to_string()))?;

        match resp.status() {
            StatusCode::OK => resp
                .json::<lauda_types::sieve::SieveScriptBundle>()
                .await
                .map_err(|e| ClientError::Network(format!("Erro ao deserializar regras: {}", e))),
            StatusCode::UNAUTHORIZED => Err(ClientError::AuthFailed),
            status => Err(ClientError::Network(format!(
                "Status inesperado ao buscar regras: {}",
                status
            ))),
        }
    }

    async fn save_rules(
        &self,
        token: &str,
        bundle: &lauda_types::sieve::SieveScriptBundle,
    ) -> Result<(), ClientError> {
        let url = format!("{}/rules", self.base_url);
        let headers = Self::auth_headers(token)?;
        let resp = self
            .client
            .put(&url)
            .headers(headers)
            .json(bundle)
            .send()
            .await
            .map_err(|e| ClientError::Network(e.to_string()))?;

        match resp.status() {
            StatusCode::OK | StatusCode::NO_CONTENT => Ok(()),
            StatusCode::UNAUTHORIZED => Err(ClientError::AuthFailed),
            status => Err(ClientError::Network(format!(
                "Status inesperado ao salvar regras: {}",
                status
            ))),
        }
    }

    async fn preview_rule_apply(
        &self,
        token: &str,
        mailbox: &str,
    ) -> Result<lauda_types::rule_apply::RuleApplyPreview, ClientError> {
        let url = format!("{}/rules/apply/preview", self.base_url);
        let headers = Self::auth_headers(token)?;
        let resp = self
            .client
            .post(&url)
            .headers(headers)
            .json(&lauda_types::rule_apply::RuleApplyRequest {
                mailbox: mailbox.to_string(),
            })
            .send()
            .await
            .map_err(|e| ClientError::Network(e.to_string()))?;

        match resp.status() {
            StatusCode::OK => resp
                .json::<lauda_types::rule_apply::RuleApplyPreview>()
                .await
                .map_err(|e| {
                    ClientError::Network(format!("Erro ao deserializar prévia: {}", e))
                }),
            StatusCode::UNAUTHORIZED => Err(ClientError::AuthFailed),
            status => Err(ClientError::Network(format!(
                "Status inesperado na prévia de aplicação de regras: {}",
                status
            ))),
        }
    }

    async fn start_rule_apply(
        &self,
        token: &str,
        mailbox: &str,
    ) -> Result<lauda_types::rule_apply::RuleApplyStartResponse, ClientError> {
        let url = format!("{}/rules/apply", self.base_url);
        let headers = Self::auth_headers(token)?;
        let resp = self
            .client
            .post(&url)
            .headers(headers)
            .json(&lauda_types::rule_apply::RuleApplyRequest {
                mailbox: mailbox.to_string(),
            })
            .send()
            .await
            .map_err(|e| ClientError::Network(e.to_string()))?;

        match resp.status() {
            StatusCode::OK | StatusCode::ACCEPTED => resp
                .json::<lauda_types::rule_apply::RuleApplyStartResponse>()
                .await
                .map_err(|e| {
                    ClientError::Network(format!("Erro ao deserializar início do job: {}", e))
                }),
            StatusCode::UNAUTHORIZED => Err(ClientError::AuthFailed),
            status => Err(ClientError::Network(format!(
                "Status inesperado ao iniciar aplicação de regras: {}",
                status
            ))),
        }
    }

    async fn get_rule_apply_status(
        &self,
        token: &str,
        job_id: &str,
    ) -> Result<lauda_types::rule_apply::RuleApplyJobView, ClientError> {
        let url = format!("{}/rules/apply/{}", self.base_url, job_id);
        let headers = Self::auth_headers(token)?;
        let resp = self
            .client
            .get(&url)
            .headers(headers)
            .send()
            .await
            .map_err(|e| ClientError::Network(e.to_string()))?;

        match resp.status() {
            StatusCode::OK => resp
                .json::<lauda_types::rule_apply::RuleApplyJobView>()
                .await
                .map_err(|e| {
                    ClientError::Network(format!("Erro ao deserializar estado do job: {}", e))
                }),
            StatusCode::UNAUTHORIZED => Err(ClientError::AuthFailed),
            StatusCode::NOT_FOUND => Err(ClientError::NotFound),
            status => Err(ClientError::Network(format!(
                "Status inesperado ao consultar job de aplicação: {}",
                status
            ))),
        }
    }

    async fn cancel_rule_apply(
        &self,
        token: &str,
        job_id: &str,
    ) -> Result<bool, ClientError> {
        let url = format!("{}/rules/apply/{}/cancel", self.base_url, job_id);
        let headers = Self::auth_headers(token)?;
        let resp = self
            .client
            .post(&url)
            .headers(headers)
            .send()
            .await
            .map_err(|e| ClientError::Network(e.to_string()))?;

        match resp.status() {
            StatusCode::OK => {
                let body = resp
                    .json::<serde_json::Value>()
                    .await
                    .map_err(|e| {
                        ClientError::Network(format!(
                            "Erro ao deserializar cancelamento: {}",
                            e
                        ))
                    })?;
                Ok(body["cancel_sinalizado"].as_bool().unwrap_or(false))
            }
            StatusCode::UNAUTHORIZED => Err(ClientError::AuthFailed),
            StatusCode::NOT_FOUND => Err(ClientError::NotFound),
            status => Err(ClientError::Network(format!(
                "Status inesperado ao cancelar job de aplicação: {}",
                status
            ))),
        }
    }

    async fn fetch_index_slice(
        &self,
        token: &str,
        mailbox: &str,
        days: u32,
    ) -> Result<Vec<lauda_index::IndexedDoc>, ClientError> {
        let url = format!("{}/mailboxes/{}/index-slice", self.base_url, mailbox);
        let headers = Self::auth_headers(token)?;
        let resp = self
            .client
            .get(&url)
            .headers(headers)
            .query(&[("days", days.to_string())])
            .send()
            .await
            .map_err(|e| ClientError::Network(e.to_string()))?;

        match resp.status() {
            StatusCode::OK => resp
                .json::<Vec<lauda_index::IndexedDoc>>()
                .await
                .map_err(|e| {
                    ClientError::Network(format!("Erro ao deserializar fatia de índice: {}", e))
                }),
            StatusCode::UNAUTHORIZED => Err(ClientError::AuthFailed),
            status => Err(ClientError::Network(format!(
                "Status inesperado ao buscar fatia de índice: {}",
                status
            ))),
        }
    }
}
