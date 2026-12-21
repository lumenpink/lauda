use std::collections::HashMap;
use std::sync::RwLock;

use async_trait::async_trait;
use lauda_types::{
    ComposeForm, ComposeResponse, MailboxInfo, MailboxSyncStatus, Message, MessageEnvelope,
    SearchResult, ThreadDetail, ThreadMessageItem, ThreadSummary,
};

use crate::domain::{BackendError, MailBackend};

/// Fake em memória hermético para testes automatizados rápidos sem dependência do Dovecot/Postfix.
#[derive(Debug, Default)]
pub struct InMemoryMailBackend {
    users: RwLock<HashMap<String, String>>, // username -> password
    mailboxes: RwLock<HashMap<String, Vec<MailboxInfo>>>, // username -> list of boxes
    messages: RwLock<HashMap<String, HashMap<String, Vec<Message>>>>, // username -> box -> msgs
    sent: RwLock<Vec<(String, ComposeForm)>>, // sent messages
    sieve_scripts: RwLock<HashMap<String, String>>, // username -> script
}

impl InMemoryMailBackend {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_user(&self, username: impl Into<String>, password: impl Into<String>) {
        self.users
            .write()
            .unwrap()
            .insert(username.into(), password.into());
    }

    pub fn add_mailbox(&self, username: &str, info: MailboxInfo) {
        self.mailboxes
            .write()
            .unwrap()
            .entry(username.to_string())
            .or_default()
            .push(info);
    }

    pub fn add_message(&self, username: &str, mailbox: &str, message: Message) {
        self.messages
            .write()
            .unwrap()
            .entry(username.to_string())
            .or_default()
            .entry(mailbox.to_string())
            .or_default()
            .push(message);
    }

    pub fn sent_count(&self) -> usize {
        self.sent.read().unwrap().len()
    }
}

#[async_trait]
impl MailBackend for InMemoryMailBackend {
    async fn authenticate(&self, username: &str, password: &str) -> Result<(), BackendError> {
        let users = self.users.read().unwrap();
        match users.get(username) {
            Some(expected) if expected == password => Ok(()),
            _ => Err(BackendError::AuthFailed),
        }
    }

    async fn list_mailboxes(&self, username: &str) -> Result<Vec<MailboxInfo>, BackendError> {
        let boxes = self.mailboxes.read().unwrap();
        Ok(boxes.get(username).cloned().unwrap_or_default())
    }

    // Gestão de pastas (ticket #221): o fake exerce as mesmas regras do
    // backend Maildir — mesma suíte de contrato pros dois.
    async fn create_mailbox(
        &self,
        username: &str,
        name: &str,
    ) -> Result<MailboxInfo, BackendError> {
        let valid = lauda_types::mailbox::validate_mailbox_name(name)
            .map_err(BackendError::Unprocessable)?;
        let mut boxes = self.mailboxes.write().unwrap();
        let user_boxes = boxes.entry(username.to_string()).or_default();
        if user_boxes
            .iter()
            .any(|m| m.name.eq_ignore_ascii_case(&valid))
        {
            return Err(BackendError::Conflict(format!(
                "A caixa '{}' já existe",
                valid
            )));
        }
        // Pastas-mãe viram caixas de verdade, como no disco.
        let mut prefix = String::new();
        let segments: Vec<&str> = valid.split('/').collect();
        for (i, segment) in segments.iter().enumerate() {
            if i > 0 {
                prefix.push('/');
            }
            prefix.push_str(segment);
            if i + 1 < segments.len() && !user_boxes.iter().any(|m| m.name == prefix) {
                user_boxes.push(MailboxInfo {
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
        user_boxes.push(info.clone());
        Ok(info)
    }

    async fn rename_mailbox(
        &self,
        username: &str,
        old_name: &str,
        new_name: &str,
    ) -> Result<lauda_types::MailboxMutationOutcome, BackendError> {
        let from = old_name.trim();
        if lauda_types::mailbox::is_special_mailbox(from) {
            return Err(BackendError::Unprocessable(format!(
                "A caixa '{}' é do sistema e não pode ser renomeada",
                from
            )));
        }
        let to = lauda_types::mailbox::validate_mailbox_name(new_name)
            .map_err(BackendError::Unprocessable)?;
        if to == from {
            return Err(BackendError::Unprocessable(
                "O novo nome é igual ao nome atual".to_string(),
            ));
        }
        if to.starts_with(&format!("{}/", from)) {
            return Err(BackendError::Unprocessable(
                "A pasta não pode ser renomeada para dentro de si mesma".to_string(),
            ));
        }

        {
            let boxes = self.mailboxes.read().unwrap();
            let user_boxes = boxes.get(username).cloned().unwrap_or_default();
            if !user_boxes.iter().any(|m| m.name == from) {
                return Err(BackendError::NotFound(format!(
                    "Caixa postal '{}' não encontrada",
                    from
                )));
            }
            if user_boxes
                .iter()
                .any(|m| m.name != from && m.name.eq_ignore_ascii_case(&to))
            {
                return Err(BackendError::Conflict(format!(
                    "A caixa '{}' já existe",
                    to
                )));
            }
        }

        // Sieve primeiro, como no Maildir: reescreve as referências antes
        // de mexer nas caixas.
        let script = self.get_sieve_script(username).await?;
        let (new_script, updated_rules) =
            lauda_types::sieve::rename_fileinto_references(&script, from, &to);
        if new_script != script {
            self.put_sieve_script(username, &new_script).await?;
        }

        let prefix = format!("{}/", from);
        {
            let mut boxes = self.mailboxes.write().unwrap();
            if let Some(user_boxes) = boxes.get_mut(username) {
                for info in user_boxes.iter_mut() {
                    if info.name == from {
                        info.name = to.clone();
                    } else if let Some(rest) = info.name.strip_prefix(&prefix) {
                        info.name = format!("{}/{}", to, rest);
                    }
                }
            }
        }
        {
            let mut msgs = self.messages.write().unwrap();
            if let Some(user_boxes) = msgs.get_mut(username) {
                let keys: Vec<String> = user_boxes
                    .keys()
                    .filter(|k| k.as_str() == from || k.starts_with(&prefix))
                    .cloned()
                    .collect();
                for key in keys {
                    if let Some(value) = user_boxes.remove(&key) {
                        let new_key = if key == from {
                            to.clone()
                        } else {
                            format!("{}/{}", to, &key[prefix.len()..])
                        };
                        user_boxes.insert(new_key, value);
                    }
                }
            }
        }

        Ok(lauda_types::MailboxMutationOutcome {
            name: to,
            previous_name: Some(from.to_string()),
            sieve_rules_updated: updated_rules,
            sieve_rules_affected: Vec::new(),
        })
    }

    async fn delete_mailbox(
        &self,
        username: &str,
        name: &str,
    ) -> Result<lauda_types::MailboxMutationOutcome, BackendError> {
        let target = name.trim();
        if lauda_types::mailbox::is_special_mailbox(target) {
            return Err(BackendError::Unprocessable(format!(
                "A caixa '{}' é do sistema e não pode ser excluída",
                target
            )));
        }

        let prefix = format!("{}/", target);
        {
            let boxes = self.mailboxes.read().unwrap();
            let user_boxes = boxes.get(username).cloned().unwrap_or_default();
            let Some(info) = user_boxes.iter().find(|m| m.name == target) else {
                return Err(BackendError::NotFound(format!(
                    "Caixa postal '{}' não encontrada",
                    target
                )));
            };
            let subfolders: Vec<&str> = user_boxes
                .iter()
                .map(|m| m.name.as_str())
                .filter(|n| n.starts_with(&prefix))
                .collect();
            if !subfolders.is_empty() {
                return Err(BackendError::Conflict(format!(
                    "A pasta '{}' possui subpastas ({}); exclua ou mova as subpastas antes",
                    target,
                    subfolders.join(", ")
                )));
            }
            let in_map = self
                .messages
                .read()
                .unwrap()
                .get(username)
                .and_then(|b| b.get(target))
                .map(|v| v.len() as u32)
                .unwrap_or(0);
            let total = in_map.max(info.total_messages);
            if total > 0 {
                return Err(BackendError::Conflict(format!(
                    "A pasta '{}' ainda tem {} mensagem(ns); esvazie a pasta antes de excluir",
                    target, total
                )));
            }
        }

        let script = self.get_sieve_script(username).await?;
        let affected = lauda_types::sieve::fileinto_references(&script, target);
        if !affected.is_empty() {
            return Err(BackendError::Conflict(format!(
                "Regras do Sieve apontam para a pasta '{}': {}; ajuste as regras antes de excluir",
                target,
                affected.join(", ")
            )));
        }

        {
            let mut boxes = self.mailboxes.write().unwrap();
            if let Some(user_boxes) = boxes.get_mut(username) {
                user_boxes.retain(|m| m.name != target);
            }
        }
        {
            let mut msgs = self.messages.write().unwrap();
            if let Some(user_boxes) = msgs.get_mut(username) {
                user_boxes.remove(target);
            }
        }

        Ok(lauda_types::MailboxMutationOutcome {
            name: target.to_string(),
            previous_name: None,
            sieve_rules_updated: Vec::new(),
            sieve_rules_affected: Vec::new(),
        })
    }

    async fn list_messages(
        &self,
        username: &str,
        mailbox: &str,
        limit: Option<usize>,
        offset: Option<usize>,
    ) -> Result<Vec<MessageEnvelope>, BackendError> {
        let msgs = self.messages.read().unwrap();
        if let Some(user_boxes) = msgs.get(username)
            && let Some(box_msgs) = user_boxes.get(mailbox)
        {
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
        username: &str,
        mailbox: &str,
        uid: u32,
    ) -> Result<Message, BackendError> {
        let msgs = self.messages.read().unwrap();
        if let Some(user_boxes) = msgs.get(username)
            && let Some(box_msgs) = user_boxes.get(mailbox)
            && let Some(msg) = box_msgs.iter().find(|m| m.envelope.uid == uid)
        {
            return Ok(msg.clone());
        }
        Err(BackendError::NotFound(format!(
            "Mensagem UID {uid} não encontrada"
        )))
    }

    async fn send_message(
        &self,
        username: &str,
        form: &ComposeForm,
    ) -> Result<ComposeResponse, BackendError> {
        use crate::domain::threading::{
            compute_thread_id_from_root, format_angle_message_id, normalize_subject,
        };

        self.sent
            .write()
            .unwrap()
            .push((username.to_string(), form.clone()));
        let msg_id = format!("<{}@inmemory.lauda>", uuid::Uuid::new_v4());
        let thread_id = if let Some(ref tid) = form.thread_id {
            tid.clone()
        } else if let Some(ref parent) = form.in_reply_to_message_id {
            compute_thread_id_from_root(parent)
        } else {
            compute_thread_id_from_root(&format_angle_message_id(&msg_id))
        };
        let _ = normalize_subject(&form.subject);
        Ok(ComposeResponse {
            message_id: msg_id,
            thread_id,
            uid: None,
        })
    }

    async fn list_threads(
        &self,
        username: &str,
        mailbox: &str,
        limit: Option<usize>,
        offset: Option<usize>,
    ) -> Result<Vec<ThreadSummary>, BackendError> {
        let envs = self.list_messages(username, mailbox, None, None).await?;
        let mut by_tid: std::collections::HashMap<String, ThreadSummary> =
            std::collections::HashMap::new();
        for env in envs {
            let tid = env
                .thread_id
                .clone()
                .unwrap_or_else(|| format!("uid-{}", env.uid));
            let entry = by_tid.entry(tid.clone()).or_insert_with(|| ThreadSummary {
                thread_id: tid,
                subject: env.subject.clone(),
                participants: Vec::new(),
                count: 0,
                unread_count: 0,
                last_date: env.date.clone(),
                last_uid: env.uid,
            });
            entry.count += 1;
            if !env.is_read {
                entry.unread_count += 1;
            }
            if !entry.participants.contains(&env.sender) {
                entry.participants.push(env.sender.clone());
            }
            if env.date >= entry.last_date {
                entry.last_date = env.date.clone();
                entry.last_uid = env.uid;
            }
        }
        let mut threads: Vec<ThreadSummary> = by_tid.into_values().collect();
        threads.sort_by(|a, b| b.last_date.cmp(&a.last_date));
        let off = offset.unwrap_or(0);
        let lim = limit.unwrap_or(usize::MAX);
        Ok(threads.into_iter().skip(off).take(lim).collect())
    }

    async fn get_thread(
        &self,
        username: &str,
        thread_id: &str,
    ) -> Result<ThreadDetail, BackendError> {
        let guard = self.messages.read().unwrap();
        let user_boxes = guard
            .get(username)
            .ok_or_else(|| BackendError::NotFound("Usuário não encontrado".to_string()))?;
        let mut items = Vec::new();
        for (box_name, msgs) in user_boxes {
            if box_name.eq_ignore_ascii_case("Drafts") {
                continue;
            }
            for m in msgs {
                if m.envelope.thread_id.as_deref() == Some(thread_id) {
                    items.push(ThreadMessageItem {
                        mailbox: box_name.clone(),
                        message: m.clone(),
                    });
                }
            }
        }
        if items.is_empty() {
            return Err(BackendError::NotFound(format!(
                "Thread '{}' não encontrada",
                thread_id
            )));
        }
        items.sort_by(|a, b| {
            a.message
                .envelope
                .date
                .cmp(&b.message.envelope.date)
                .then_with(|| a.message.envelope.uid.cmp(&b.message.envelope.uid))
        });
        let subject = items[0].message.envelope.subject.clone();
        Ok(ThreadDetail {
            thread_id: thread_id.to_string(),
            subject,
            messages: items,
        })
    }

    async fn mark_message_read(
        &self,
        username: &str,
        mailbox: &str,
        uid: u32,
        read: bool,
    ) -> Result<(), BackendError> {
        let mut msgs = self.messages.write().unwrap();
        if let Some(user_boxes) = msgs.get_mut(username)
            && let Some(box_msgs) = user_boxes.get_mut(mailbox)
            && let Some(msg) = box_msgs.iter_mut().find(|m| m.envelope.uid == uid)
        {
            msg.envelope.is_read = read;
            return Ok(());
        }
        Err(BackendError::NotFound(format!(
            "Mensagem UID {uid} não encontrada"
        )))
    }

    async fn delete_message(
        &self,
        username: &str,
        mailbox: &str,
        uid: u32,
    ) -> Result<(), BackendError> {
        let mut msgs = self.messages.write().unwrap();
        if let Some(user_boxes) = msgs.get_mut(username)
            && let Some(box_msgs) = user_boxes.get_mut(mailbox)
            && let Some(pos) = box_msgs.iter().position(|m| m.envelope.uid == uid)
        {
            let msg = box_msgs.remove(pos);
            if mailbox != "Trash" {
                user_boxes.entry("Trash".to_string()).or_default().push(msg);
            }
            return Ok(());
        }
        Err(BackendError::NotFound(format!(
            "Mensagem UID {uid} não encontrada"
        )))
    }

    async fn mark_message_flagged(
        &self,
        username: &str,
        mailbox: &str,
        uid: u32,
        flagged: bool,
    ) -> Result<(), BackendError> {
        let mut msgs = self.messages.write().unwrap();
        if let Some(user_boxes) = msgs.get_mut(username)
            && let Some(box_msgs) = user_boxes.get_mut(mailbox)
            && let Some(msg) = box_msgs.iter_mut().find(|m| m.envelope.uid == uid)
        {
            msg.envelope.is_flagged = flagged;
            return Ok(());
        }
        Err(BackendError::NotFound(format!(
            "Mensagem UID {uid} não encontrada"
        )))
    }

    async fn move_message(
        &self,
        username: &str,
        src_box: &str,
        dest_box: &str,
        uid: u32,
    ) -> Result<(), BackendError> {
        let mut msgs = self.messages.write().unwrap();
        if let Some(user_boxes) = msgs.get_mut(username) {
            let msg_opt = if let Some(src_msgs) = user_boxes.get_mut(src_box) {
                src_msgs
                    .iter()
                    .position(|m| m.envelope.uid == uid)
                    .map(|pos| src_msgs.remove(pos))
            } else {
                None
            };

            if let Some(msg) = msg_opt {
                user_boxes
                    .entry(dest_box.to_string())
                    .or_default()
                    .push(msg);
                return Ok(());
            }
        }
        Err(BackendError::NotFound(format!(
            "Mensagem UID {uid} não encontrada"
        )))
    }

    async fn get_attachment(
        &self,
        username: &str,
        mailbox: &str,
        uid: u32,
        attachment_id: usize,
    ) -> Result<(String, String, Vec<u8>), BackendError> {
        let msgs = self.messages.read().unwrap();
        if let Some(user_boxes) = msgs.get(username)
            && let Some(box_msgs) = user_boxes.get(mailbox)
            && let Some(msg) = box_msgs.iter().find(|m| m.envelope.uid == uid)
            && let Some(att) = msg.attachments.iter().find(|a| a.id == attachment_id)
        {
            return Ok((
                att.filename.clone(),
                att.content_type.clone(),
                format!("Conteúdo simulado de {}", att.filename).into_bytes(),
            ));
        }
        Err(BackendError::NotFound(format!(
            "Anexo {attachment_id} da mensagem UID {uid} não encontrado"
        )))
    }

    async fn list_contacts(
        &self,
        username: &str,
    ) -> Result<Vec<lauda_types::ContactInfo>, BackendError> {
        let msgs = self.messages.read().unwrap();
        let mut map: HashMap<String, (Option<String>, usize)> = HashMap::new();

        if let Some(user_boxes) = msgs.get(username) {
            for box_msgs in user_boxes.values() {
                for msg in box_msgs {
                    let sender = &msg.envelope.sender;
                    let (name, email) = if sender.contains('<') && sender.contains('>') {
                        let parts: Vec<&str> = sender.split('<').collect();
                        let n = parts[0].trim().to_string();
                        let e = parts[1].trim_matches('>').trim().to_string();
                        (if n.is_empty() { None } else { Some(n) }, e)
                    } else {
                        (None, sender.clone())
                    };

                    let entry = map.entry(email).or_insert((name, 0));
                    entry.1 += 1;
                }
            }
        }

        let mut contacts: Vec<lauda_types::ContactInfo> = map
            .into_iter()
            .map(|(email, (name, count))| lauda_types::ContactInfo {
                email,
                name,
                message_count: count,
                has_autocrypt: false,
                autocrypt_fingerprint: None,
                birthday: None,
            })
            .collect();

        contacts.sort_by_key(|c| std::cmp::Reverse(c.message_count));
        Ok(contacts)
    }

    async fn search_messages(
        &self,
        username: &str,
        mailbox: &str,
        query: &str,
    ) -> Result<SearchResult, BackendError> {
        let msgs_lock = self.messages.read().unwrap();
        let empty_map = HashMap::new();
        let user_boxes = msgs_lock.get(username).unwrap_or(&empty_map);
        let empty_vec = Vec::new();
        let msgs = user_boxes.get(mailbox).unwrap_or(&empty_vec);
        let indexed_count = msgs.len() as u64;
        let total_count = {
            let boxes_lock = self.mailboxes.read().unwrap();
            boxes_lock
                .get(username)
                .and_then(|boxes| boxes.iter().find(|b| b.name == mailbox))
                .map(|b| b.total_messages as u64)
                .unwrap_or(indexed_count)
        };
        let sync_status = MailboxSyncStatus::new(indexed_count, total_count);

        if query.trim().is_empty() {
            let mut list: Vec<MessageEnvelope> = msgs.iter().map(|m| m.envelope.clone()).collect();
            list.sort_by_key(|e| std::cmp::Reverse(e.uid));
            return Ok(SearchResult {
                messages: list,
                sync_status,
            });
        }

        let mut index = lauda_index::MessageIndex::new();
        let provider = lauda_index::SimpleCpuEmbeddingProvider;

        for msg in msgs {
            index.index_message_semantic(mailbox, msg, &provider);
        }

        let results = index.search_hybrid(query, &provider, 0.5);

        let mut envelopes = Vec::new();
        for res in results {
            if let Some(found) = msgs.iter().find(|m| m.envelope.uid == res.uid) {
                envelopes.push(found.envelope.clone());
            }
        }

        Ok(SearchResult {
            messages: envelopes,
            sync_status,
        })
    }

    async fn get_sieve_script(&self, username: &str) -> Result<String, BackendError> {
        let scripts = self.sieve_scripts.read().unwrap();
        Ok(scripts.get(username).cloned().unwrap_or_default())
    }

    async fn put_sieve_script(&self, username: &str, script: &str) -> Result<(), BackendError> {
        let mut scripts = self.sieve_scripts.write().unwrap();
        scripts.insert(username.to_string(), script.to_string());
        Ok(())
    }
}
