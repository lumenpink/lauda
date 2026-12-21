use std::collections::HashMap;
use std::sync::RwLock;

use async_trait::async_trait;
use lauda_types::{
    ComposeForm, LoginRequest, MailboxInfo, MailboxSyncStatus, Message, MessageEnvelope,
    SearchResult, TokenResponse,
};

use lauda_types::mailbox::{MailboxMutationOutcome, is_special_mailbox, validate_mailbox_name};

use crate::domain::{ClientError, MailApiClient};

/// Fake em memória para testes do cliente sem necessidade de servidor HTTP rodando.
#[derive(Debug, Default)]
pub struct InMemoryApiClient {
    mailboxes: RwLock<Vec<MailboxInfo>>,
    messages: RwLock<HashMap<String, Vec<Message>>>, // mailbox -> msgs
    sent: RwLock<Vec<ComposeForm>>,
    contacts_delta: RwLock<Option<lauda_types::contact::ContactSyncResponse>>,
    calendar_delta: RwLock<Option<crate::domain::ports::CalendarSyncResponse>>,
}

impl InMemoryApiClient {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_contacts_sync_response(&self, resp: lauda_types::contact::ContactSyncResponse) {
        *self.contacts_delta.write().unwrap() = Some(resp);
    }

    pub fn set_calendar_sync_response(&self, resp: crate::domain::ports::CalendarSyncResponse) {
        *self.calendar_delta.write().unwrap() = Some(resp);
    }

    pub fn add_mailbox(&self, info: MailboxInfo) {
        self.mailboxes.write().unwrap().push(info);
    }

    pub fn add_message(&self, mailbox: &str, message: Message) {
        self.messages
            .write()
            .unwrap()
            .entry(mailbox.to_string())
            .or_default()
            .push(message);
    }

    pub fn sent_count(&self) -> usize {
        self.sent.read().unwrap().len()
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
impl MailApiClient for InMemoryApiClient {
    async fn login(&self, req: &LoginRequest) -> Result<TokenResponse, ClientError> {
        if req.username == "lumen" && req.password == "secret" {
            Ok(TokenResponse {
                token: "in_memory_fake_jwt".to_string(),
                expires_at: 9999999999,
                username: req.username.clone(),
            })
        } else {
            Err(ClientError::AuthFailed)
        }
    }

    async fn create_mailbox(&self, _token: &str, name: &str) -> Result<MailboxInfo, ClientError> {
        let valid = validate_mailbox_name(name).map_err(ClientError::Internal)?;
        let mut boxes = self.mailboxes.write().unwrap();
        if boxes.iter().any(|m| m.name.eq_ignore_ascii_case(&valid)) {
            return Err(ClientError::Internal(format!(
                "A caixa '{}' já existe",
                valid
            )));
        }
        // Pastas-mãe viram caixas, como no servidor.
        let mut prefix = String::new();
        let segments: Vec<&str> = valid.split('/').collect();
        for (i, segment) in segments.iter().enumerate() {
            if i > 0 {
                prefix.push('/');
            }
            prefix.push_str(segment);
            if i + 1 < segments.len() && !boxes.iter().any(|m| m.name == prefix) {
                boxes.push(MailboxInfo {
                    name: prefix.clone(),
                    total_messages: 0,
                    unread_messages: 0,
                });
            }
        }
        let info = MailboxInfo {
            name: valid,
            total_messages: 0,
            unread_messages: 0,
        };
        boxes.push(info.clone());
        Ok(info)
    }

    async fn rename_mailbox(
        &self,
        _token: &str,
        from: &str,
        to: &str,
    ) -> Result<MailboxMutationOutcome, ClientError> {
        if is_special_mailbox(from) {
            return Err(ClientError::Internal(format!(
                "A caixa '{}' é do sistema e não pode ser renomeada",
                from
            )));
        }
        let valid = validate_mailbox_name(to).map_err(ClientError::Internal)?;
        if valid == from {
            return Err(ClientError::Internal(
                "O novo nome é igual ao nome atual".to_string(),
            ));
        }
        let prefix = format!("{}/", from);
        if valid.starts_with(&prefix) {
            return Err(ClientError::Internal(
                "A pasta não pode ser renomeada para dentro de si mesma".to_string(),
            ));
        }
        {
            let mut boxes = self.mailboxes.write().unwrap();
            if !boxes.iter().any(|m| m.name == from) {
                return Err(ClientError::NotFound);
            }
            if boxes
                .iter()
                .any(|m| m.name != from && m.name.eq_ignore_ascii_case(&valid))
            {
                return Err(ClientError::Internal(format!(
                    "A caixa '{}' já existe",
                    valid
                )));
            }
            for info in boxes.iter_mut() {
                if info.name == from {
                    info.name = valid.clone();
                } else if let Some(rest) = info.name.strip_prefix(&prefix) {
                    info.name = format!("{}/{}", valid, rest);
                }
            }
        }
        {
            let mut msgs = self.messages.write().unwrap();
            let keys: Vec<String> = msgs
                .keys()
                .filter(|k| k.as_str() == from || k.starts_with(&prefix))
                .cloned()
                .collect();
            for key in keys {
                if let Some(value) = msgs.remove(&key) {
                    let new_key = if key == from {
                        valid.clone()
                    } else {
                        format!("{}/{}", valid, &key[prefix.len()..])
                    };
                    msgs.insert(new_key, value);
                }
            }
        }
        Ok(MailboxMutationOutcome {
            name: valid,
            previous_name: Some(from.to_string()),
            sieve_rules_updated: Vec::new(),
            sieve_rules_affected: Vec::new(),
        })
    }

    async fn delete_mailbox(
        &self,
        _token: &str,
        name: &str,
    ) -> Result<MailboxMutationOutcome, ClientError> {
        if is_special_mailbox(name) {
            return Err(ClientError::Internal(format!(
                "A caixa '{}' é do sistema e não pode ser excluída",
                name
            )));
        }
        let prefix = format!("{}/", name);
        {
            let boxes = self.mailboxes.read().unwrap();
            if !boxes.iter().any(|m| m.name == name) {
                return Err(ClientError::NotFound);
            }
            let subfolders: Vec<&str> = boxes
                .iter()
                .map(|m| m.name.as_str())
                .filter(|n| n.starts_with(&prefix))
                .collect();
            if !subfolders.is_empty() {
                return Err(ClientError::Internal(format!(
                    "A pasta '{}' possui subpastas ({}); exclua ou mova as subpastas antes",
                    name,
                    subfolders.join(", ")
                )));
            }
        }
        {
            let msgs = self.messages.read().unwrap();
            if msgs.get(name).is_some_and(|v| !v.is_empty()) {
                return Err(ClientError::Internal(format!(
                    "A pasta '{}' ainda tem mensagens; esvazie a pasta antes de excluir",
                    name
                )));
            }
        }
        self.mailboxes.write().unwrap().retain(|m| m.name != name);
        self.messages.write().unwrap().remove(name);
        Ok(MailboxMutationOutcome {
            name: name.to_string(),
            previous_name: None,
            sieve_rules_updated: Vec::new(),
            sieve_rules_affected: Vec::new(),
        })
    }

    async fn list_mailboxes(&self, _token: &str) -> Result<Vec<MailboxInfo>, ClientError> {
        Ok(self.mailboxes.read().unwrap().clone())
    }

    async fn list_messages(
        &self,
        _token: &str,
        mailbox: &str,
        limit: Option<usize>,
        offset: Option<usize>,
    ) -> Result<Vec<MessageEnvelope>, ClientError> {
        let msgs = self.messages.read().unwrap();
        if let Some(box_msgs) = msgs.get(mailbox) {
            let offset = offset.unwrap_or(0);
            let envelopes: Vec<MessageEnvelope> =
                box_msgs.iter().map(|m| m.envelope.clone()).collect();
            let paged = if let Some(limit) = limit {
                envelopes.into_iter().skip(offset).take(limit).collect()
            } else {
                envelopes.into_iter().skip(offset).collect()
            };
            return Ok(paged);
        }
        Ok(Vec::new())
    }

    async fn get_message(
        &self,
        _token: &str,
        mailbox: &str,
        uid: u32,
    ) -> Result<Message, ClientError> {
        let msgs = self.messages.read().unwrap();
        if let Some(box_msgs) = msgs.get(mailbox)
            && let Some(msg) = box_msgs.iter().find(|m| m.envelope.uid == uid)
        {
            return Ok(msg.clone());
        }
        Err(ClientError::NotFound)
    }

    async fn send_message(&self, _token: &str, form: &ComposeForm) -> Result<(), ClientError> {
        self.sent.write().unwrap().push(form.clone());
        Ok(())
    }

    async fn mark_read(
        &self,
        _token: &str,
        mailbox: &str,
        uid: u32,
        read: bool,
    ) -> Result<(), ClientError> {
        let mut msgs = self.messages.write().unwrap();
        if let Some(box_msgs) = msgs.get_mut(mailbox)
            && let Some(msg) = box_msgs.iter_mut().find(|m| m.envelope.uid == uid)
        {
            msg.envelope.is_read = read;
            return Ok(());
        }
        Err(ClientError::NotFound)
    }

    async fn delete_message(
        &self,
        _token: &str,
        mailbox: &str,
        uid: u32,
    ) -> Result<(), ClientError> {
        let mut msgs = self.messages.write().unwrap();
        if let Some(box_msgs) = msgs.get_mut(mailbox)
            && let Some(pos) = box_msgs.iter().position(|m| m.envelope.uid == uid)
        {
            let msg = box_msgs.remove(pos);
            if mailbox != "Trash" {
                msgs.entry("Trash".to_string()).or_default().push(msg);
            }
            return Ok(());
        }
        Err(ClientError::NotFound)
    }

    async fn mark_flagged(
        &self,
        _token: &str,
        mailbox: &str,
        uid: u32,
        flagged: bool,
    ) -> Result<(), ClientError> {
        let mut msgs = self.messages.write().unwrap();
        if let Some(box_msgs) = msgs.get_mut(mailbox)
            && let Some(msg) = box_msgs.iter_mut().find(|m| m.envelope.uid == uid)
        {
            msg.envelope.is_flagged = flagged;
            return Ok(());
        }
        Err(ClientError::NotFound)
    }

    async fn move_message(
        &self,
        _token: &str,
        uid: u32,
        src_box: &str,
        dest_box: &str,
    ) -> Result<(), ClientError> {
        let mut msgs = self.messages.write().unwrap();
        let msg = {
            let Some(box_msgs) = msgs.get_mut(src_box) else {
                return Err(ClientError::NotFound);
            };
            let Some(pos) = box_msgs.iter().position(|m| m.envelope.uid == uid) else {
                return Err(ClientError::NotFound);
            };
            box_msgs.remove(pos)
        };
        msgs.entry(dest_box.to_string()).or_default().push(msg);
        Ok(())
    }

    async fn search_messages(
        &self,
        _token: &str,
        mailbox: &str,
        query: &str,
    ) -> Result<SearchResult, ClientError> {
        let msgs = self.messages.read().unwrap();
        let empty = Vec::new();
        let box_msgs = msgs.get(mailbox).unwrap_or(&empty);
        let total_count = box_msgs.len() as u64;
        let sync_status = MailboxSyncStatus::new(total_count, total_count);

        if query.trim().is_empty() {
            let mut list: Vec<MessageEnvelope> =
                box_msgs.iter().map(|m| m.envelope.clone()).collect();
            list.sort_by_key(|e| std::cmp::Reverse(e.uid));
            return Ok(SearchResult {
                messages: list,
                sync_status,
            });
        }

        let mut index = lauda_index::MessageIndex::new();

        for msg in box_msgs {
            index.index_message(mailbox, msg);
        }

        let results = index.search(query);

        let mut envelopes = Vec::new();
        for uid in results {
            if let Some(found) = box_msgs.iter().find(|m| m.envelope.uid == uid) {
                envelopes.push(found.envelope.clone());
            }
        }

        Ok(SearchResult {
            messages: envelopes,
            sync_status,
        })
    }

    fn attachment_url(&self, mailbox: &str, uid: u32, attachment_id: usize) -> String {
        format!("in-memory://{mailbox}/{uid}/{attachment_id}")
    }

    async fn fetch_attachment(
        &self,
        _token: &str,
        mailbox: &str,
        uid: u32,
        attachment_id: usize,
    ) -> Result<(String, String, Vec<u8>), ClientError> {
        let msgs = self.messages.read().unwrap();
        let Some(box_msgs) = msgs.get(mailbox) else {
            return Err(ClientError::NotFound);
        };
        let Some(msg) = box_msgs.iter().find(|m| m.envelope.uid == uid) else {
            return Err(ClientError::NotFound);
        };
        let Some(meta) = msg.attachments.get(attachment_id) else {
            return Err(ClientError::NotFound);
        };
        Ok((
            meta.filename.clone(),
            meta.content_type.clone(),
            b"dummy content".to_vec(),
        ))
    }

    async fn list_contacts(
        &self,
        _token: &str,
    ) -> Result<Vec<lauda_types::ContactInfo>, ClientError> {
        let msgs = self.messages.read().unwrap();
        let mut map: std::collections::HashMap<String, usize> = std::collections::HashMap::new();

        for box_msgs in msgs.values() {
            for m in box_msgs {
                *map.entry(m.envelope.sender.clone()).or_insert(0) += 1;
            }
        }

        let mut contacts: Vec<lauda_types::ContactInfo> = map
            .into_iter()
            .map(|(sender, count)| {
                let (name, email) = if sender.contains('<') && sender.contains('>') {
                    let parts: Vec<&str> = sender.split('<').collect();
                    let n = parts[0].trim().to_string();
                    let e = parts[1].trim_matches('>').trim().to_string();
                    (if n.is_empty() { None } else { Some(n) }, e)
                } else {
                    (None, sender)
                };
                lauda_types::ContactInfo {
                    email,
                    name,
                    message_count: count,
                    has_autocrypt: false,
                    autocrypt_fingerprint: None,
                    birthday: None,
                }
            })
            .collect();

        contacts.sort_by_key(|c| std::cmp::Reverse(c.message_count));
        Ok(contacts)
    }

    async fn sync_contacts(
        &self,
        _token: &str,
        _req: &lauda_types::contact::ContactSyncRequest,
    ) -> Result<lauda_types::contact::ContactSyncResponse, ClientError> {
        if let Some(ref delta) = *self.contacts_delta.read().unwrap() {
            return Ok(delta.clone());
        }
        Ok(lauda_types::contact::ContactSyncResponse {
            sync_token: "ts:in-memory".to_string(),
            updated: vec![],
            deleted_ids: vec![],
            has_more: false,
        })
    }

    async fn sync_calendar(
        &self,
        _token: &str,
        sync_token: Option<&str>,
    ) -> Result<crate::domain::ports::CalendarSyncResponse, ClientError> {
        if let Some(ref delta) = *self.calendar_delta.read().unwrap() {
            return Ok(delta.clone());
        }
        Ok(crate::domain::ports::CalendarSyncResponse {
            sync_token: sync_token.unwrap_or("ts:in-memory").to_string(),
            updated: vec![],
            deleted_ids: vec![],
        })
    }

    async fn get_rules(
        &self,
        _token: &str,
    ) -> Result<lauda_types::sieve::SieveScriptBundle, ClientError> {
        Ok(lauda_types::sieve::SieveScriptBundle {
            raw_script: String::new(),
            rules: vec![],
        })
    }

    async fn save_rules(
        &self,
        _token: &str,
        _bundle: &lauda_types::sieve::SieveScriptBundle,
    ) -> Result<(), ClientError> {
        Ok(())
    }

    async fn fetch_index_slice(
        &self,
        _token: &str,
        _mailbox: &str,
        _days: u32,
    ) -> Result<Vec<lauda_index::IndexedDoc>, ClientError> {
        Ok(vec![])
    }
}
