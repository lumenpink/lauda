use dioxus::prelude::*;
use lauda_types::{MailboxInfo, Message, MessageEnvelope, message::SignatureStatus};
use std::collections::HashSet;

use crate::adapters::HttpApiClient;
use crate::domain::cache::{LocalMessageCache, get_default_cache_dir};
use crate::domain::ports::MailApiClient;
use crate::domain::session::SessionConfig;
use crate::domain::sync::ActionType;
#[cfg(not(target_arch = "wasm32"))]
use crate::domain::sync::ActionsQueue;
use crate::domain::time::current_unix_timestamp;
use crate::ui::state::Screen;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InboxFilter {
    #[default]
    All,
    Unread,
    Flagged,
    Attachments,
}

/// Enfileira um lote de ações offline e dispara a sincronização oportunista em background.
fn enqueue_and_dispatch_batch(
    sess: SessionConfig,
    actions_list: Vec<crate::domain::sync::QueuedAction>,
) {
    if actions_list.is_empty() {
        return;
    }

    #[cfg(not(target_arch = "wasm32"))]
    let mut queued_ids: Vec<(crate::domain::sync::QueuedAction, String)> =
        Vec::with_capacity(actions_list.len());
    #[cfg(target_arch = "wasm32")]
    let queued_ids: Vec<(crate::domain::sync::QueuedAction, String)> = actions_list
        .iter()
        .map(|a| (a.clone(), a.id.clone()))
        .collect();

    #[cfg(not(target_arch = "wasm32"))]
    {
        let cache_dir = get_default_cache_dir();
        let queue = ActionsQueue::new(&cache_dir);
        for act in actions_list {
            let final_id = queue
                .enqueue(
                    act.uid,
                    &act.mailbox,
                    act.action.clone(),
                    act.created_at_unix,
                )
                .map(|q| q.id)
                .unwrap_or_else(|_| act.id.clone());
            queued_ids.push((act, final_id));
        }
    }

    #[cfg(target_arch = "wasm32")]
    {
        let to_idb = actions_list.clone();
        wasm_bindgen_futures::spawn_local(async move {
            for act in to_idb {
                let _ = LocalMessageCache::enqueue_action_idb(&act).await;
            }
        });
    }

    if let Some(token) = sess.token {
        let server_url = sess.server_url;
        spawn(async move {
            let client = HttpApiClient::new(server_url);
            #[cfg(not(target_arch = "wasm32"))]
            let queue = ActionsQueue::new(get_default_cache_dir());

            for (act, act_id) in queued_ids {
                let ok = match &act.action {
                    ActionType::Delete => client
                        .delete_message(&token, &act.mailbox, act.uid)
                        .await
                        .is_ok(),
                    ActionType::Move { dest_box } => client
                        .move_message(&token, act.uid, &act.mailbox, dest_box)
                        .await
                        .is_ok(),
                    ActionType::MarkRead { read } => client
                        .mark_read(&token, &act.mailbox, act.uid, *read)
                        .await
                        .is_ok(),
                    ActionType::MarkFlagged { flagged } => client
                        .mark_flagged(&token, &act.mailbox, act.uid, *flagged)
                        .await
                        .is_ok(),
                };

                if ok {
                    #[cfg(not(target_arch = "wasm32"))]
                    {
                        let _ = queue.remove(&act_id);
                    }
                    #[cfg(target_arch = "wasm32")]
                    {
                        let _ = LocalMessageCache::remove_action_idb(&act_id).await;
                    }
                }
            }
        });
    }
}

#[component]
pub fn InboxView(
    mut screen: Signal<Screen>,
    mut session: Signal<SessionConfig>,
    mut mailboxes: Signal<Vec<MailboxInfo>>,
    mut current_mailbox: Signal<String>,
    mut messages: Signal<Vec<MessageEnvelope>>,
    mut active_message: Signal<Option<Message>>,
    mut search_query: Signal<String>,
    mut search_envelopes: Signal<Option<Vec<MessageEnvelope>>>,
) -> Element {
    let mut is_refreshing = use_signal(|| false);
    let mut is_loading_more = use_signal(|| false);
    let mut has_more = use_signal(|| true);
    let mut active_filter = use_signal(|| InboxFilter::All);
    let mut is_drawer_open = use_signal(|| false);
    let mut error_msg = use_signal(|| None::<String>);
    let mut loading_uid = use_signal(|| None::<u32>);
    let mut selected_uids = use_signal(HashSet::<u32>::new);
    let mut last_interacted_uid = use_signal(|| None::<u32>);

    let mut last_mailbox = use_signal(|| current_mailbox.read().clone());
    use_effect(move || {
        let current = current_mailbox.read().clone();
        if *last_mailbox.read() != current {
            last_mailbox.set(current);
            search_query.set(String::new());
            search_envelopes.set(None);
            has_more.set(true);
            selected_uids.write().clear();
            last_interacted_uid.set(None);
        }
    });

    let handle_refresh = move |_| {
        let sess = session.read().clone();
        if let Some(token) = sess.token.clone() {
            let box_name = current_mailbox.read().clone();
            is_refreshing.set(true);

            spawn(async move {
                let client = HttpApiClient::new(sess.server_url);
                if let Ok(boxes) = client.list_mailboxes(&token).await {
                    mailboxes.set(boxes);
                }
                if let Ok(msgs) = client
                    .list_messages(&token, &box_name, Some(50), Some(0))
                    .await
                {
                    has_more.set(msgs.len() == 50);
                    messages.set(msgs.clone());

                    #[cfg(not(target_arch = "wasm32"))]
                    {
                        let cache = LocalMessageCache::new(get_default_cache_dir());
                        let _ = cache.save_envelopes(&box_name, &msgs);
                        let now_unix = crate::domain::time::current_unix_timestamp();
                        let _ = crate::domain::prefetch_missing_bodies(
                            &client, &token, &box_name, &msgs, &cache, 5, now_unix,
                        )
                        .await;
                    }
                }
                // Sincroniza a fatia de 90 dias em background no cache local
                if let Ok(docs) = client.fetch_index_slice(&token, &box_name, 90).await {
                    let cache = LocalMessageCache::new(get_default_cache_dir());
                    let _ = cache.save_index_slice(&box_name, &docs);
                }
                is_refreshing.set(false);
            });
        }
    };

    let handle_load_more = move |_| {
        let sess = session.read().clone();
        if let Some(token) = sess.token.clone() {
            let box_name = current_mailbox.read().clone();
            let current_count = messages.read().len();
            is_loading_more.set(true);

            spawn(async move {
                let client = HttpApiClient::new(sess.server_url);
                if let Ok(more_msgs) = client
                    .list_messages(&token, &box_name, Some(50), Some(current_count))
                    .await
                {
                    if more_msgs.len() < 50 {
                        has_more.set(false);
                    }
                    #[cfg(not(target_arch = "wasm32"))]
                    {
                        let cache = LocalMessageCache::new(get_default_cache_dir());
                        let _ = cache.save_envelopes(&box_name, &more_msgs);
                        let now_unix = crate::domain::time::current_unix_timestamp();
                        let client_clone = client;
                        let token_clone = token.clone();
                        let box_name_clone = box_name.clone();
                        let msgs_clone = more_msgs.clone();
                        spawn(async move {
                            let _ = crate::domain::prefetch_missing_bodies(
                                &client_clone,
                                &token_clone,
                                &box_name_clone,
                                &msgs_clone,
                                &cache,
                                5,
                                now_unix,
                            )
                            .await;
                        });
                    }
                    messages.write().extend(more_msgs);
                }
                is_loading_more.set(false);
            });
        }
    };

    let handle_logout = move |_| {
        let current_session = session.read().clone();
        let cache_dir = get_default_cache_dir();
        let clean_session =
            crate::domain::session::logout_and_wipe(&current_session, None, &cache_dir);
        session.set(clean_session);
        mailboxes.set(Vec::new());
        messages.set(Vec::new());
        active_message.set(None);
        screen.set(Screen::Login);
    };

    let username = session.read().username.clone();

    let mut is_remote_searching = use_signal(|| false);
    let mut search_status_detail = use_signal(String::new);
    let mut fast_local_results = use_signal(Vec::<MessageEnvelope>::new);

    let search_resource = use_resource(move || {
        let q = search_query.read().trim().to_string();
        let box_name = current_mailbox.read().clone();
        let sess = session.read().clone();
        async move {
            if !crate::domain::is_search_active(&q) {
                is_remote_searching.set(false);
                search_status_detail.set(String::new());
                fast_local_results.set(Vec::new());
                None
            } else {
                // 1. Busca Local Imediata (Fast-First nos 90 dias locais)
                #[cfg(target_arch = "wasm32")]
                let local_index_res = LocalMessageCache::load_index_slice_idb(&box_name).await;
                #[cfg(not(target_arch = "wasm32"))]
                let cache = LocalMessageCache::new(get_default_cache_dir());
                #[cfg(not(target_arch = "wasm32"))]
                let local_index_res = cache.load_index_slice(&box_name);

                let local_envelopes: Vec<MessageEnvelope> =
                    if let Ok(Some(local_index)) = local_index_res {
                        let matched_uids = local_index.search(&q);
                        let docs = local_index.documents();
                        matched_uids
                            .into_iter()
                            .filter_map(|uid| {
                                docs.get(&uid).map(|doc| MessageEnvelope {
                                    uid: doc.uid,
                                    subject: doc.subject.clone(),
                                    sender: doc.sender.clone(),
                                    date: doc.date.clone(),
                                    cc: None,
                                    has_attachments: doc.has_attachments,
                                    is_read: doc.is_read,
                                    is_flagged: doc.is_flagged,
                                    crypto_meta: None,
                                    ..Default::default()
                                })
                            })
                            .collect()
                    } else {
                        Vec::new()
                    };

                let local_count = local_envelopes.len();
                fast_local_results.set(local_envelopes.clone());

                if let Some(token) = sess.token {
                    is_remote_searching.set(true);
                    search_status_detail.set(format!(
                        "{} locais • buscando no acervo do servidor...",
                        local_count
                    ));

                    let client = HttpApiClient::new(sess.server_url);
                    match client.search_messages(&token, &box_name, &q).await {
                        Ok(remote_result) => {
                            is_remote_searching.set(false);
                            let remote_count = remote_result.messages.len();
                            let merged = crate::domain::view::merge_search_results(
                                &local_envelopes,
                                &remote_result.messages,
                            );
                            let total = merged.len();
                            search_status_detail.set(format!(
                                "{} mensagens encontradas ({} locais, {} no servidor)",
                                total, local_count, remote_count
                            ));

                            // Prefetch eager em background dos corpos das mensagens remotas (0 RTT no clique)
                            let client_clone = client.clone();
                            let token_clone = token.clone();
                            let box_clone = box_name.clone();
                            let envs_to_fetch = remote_result.messages.clone();
                            spawn(async move {
                                let c = LocalMessageCache::new(get_default_cache_dir());
                                let _ = crate::domain::sync::prefetch_search_result_bodies(
                                    &client_clone,
                                    &token_clone,
                                    &box_clone,
                                    &envs_to_fetch,
                                    &c,
                                    5,
                                )
                                .await;
                            });

                            Some((merged, false, Some(remote_result.sync_status)))
                        }
                        Err(_) => {
                            is_remote_searching.set(false);
                            search_status_detail
                                .set(format!("{} mensagens locais (modo offline)", local_count));
                            Some((local_envelopes, true, None))
                        }
                    }
                } else {
                    is_remote_searching.set(false);
                    search_status_detail
                        .set(format!("{} mensagens locais (sem sessão)", local_count));
                    Some((local_envelopes, true, None))
                }
            }
        }
    });

    let current_filt = *active_filter.read();
    let query_str = search_query.read().trim().to_string();
    let is_searching = crate::domain::is_search_active(&query_str);

    let (base_list, is_offline_search, search_sync_status) = match &*search_resource.read() {
        Some(Some((result_messages, is_offline, sync_status))) => {
            (result_messages.clone(), *is_offline, sync_status.clone())
        }
        _ => {
            let local_fast = fast_local_results.read().clone();
            if !local_fast.is_empty() {
                (local_fast, false, None)
            } else {
                (
                    crate::domain::fast_filter_envelopes(&messages.read(), &query_str),
                    false,
                    None,
                )
            }
        }
    };

    let filtered_messages: Vec<MessageEnvelope> = if !is_searching {
        messages
            .read()
            .iter()
            .filter(|env| match current_filt {
                InboxFilter::All => true,
                InboxFilter::Unread => !env.is_read,
                InboxFilter::Flagged => env.is_flagged,
                InboxFilter::Attachments => env.has_attachments,
            })
            .cloned()
            .collect()
    } else {
        base_list
            .into_iter()
            .filter(|env| match current_filt {
                InboxFilter::All => true,
                InboxFilter::Unread => !env.is_read,
                InboxFilter::Flagged => env.is_flagged,
                InboxFilter::Attachments => env.has_attachments,
            })
            .collect()
    };

    // Sincronizar envelopes de busca com o signal elevado para governar navegacao sequencial
    {
        let current_search_envs = filtered_messages.clone();
        use_effect(move || {
            let q = search_query.read().trim().to_string();
            if crate::domain::is_search_active(&q) {
                // Rastreia reatividade de busca remota e local para atualizar envelopes da busca
                let _ = search_resource.read();
                let _ = fast_local_results.read();
                search_envelopes.set(Some(current_search_envs.clone()));
            } else {
                search_envelopes.set(None);
            }
        });
    }

    let filtered_rc = std::rc::Rc::new(filtered_messages);
    let selection_count = selected_uids.read().len();
    let is_selection_active = selection_count > 0;
    let all_count = filtered_rc.len();
    let is_all_selected = all_count > 0
        && filtered_rc
            .iter()
            .all(|m| selected_uids.read().contains(&m.uid));
    let selection_label = if selection_count == 1 {
        "1 SELECIONADA".to_string()
    } else {
        format!("{} SELECIONADAS", selection_count)
    };
    let msgs_cab = filtered_rc.clone();

    rsx! {
            div {
                style: "display: flex; flex-direction: column; gap: 1rem;",

                if let Some(ref err) = *error_msg.read() {
                    div {
                        style: "border: 2px solid #dc143c; background: #ffebee; color: #b71c1c; padding: 0.8rem 1rem; font-weight: bold; font-size: 0.9rem; display: flex; justify-content: space-between; align-items: center;",
                        span { "⚠ {err}" }
                        button {
                            style: "background: none; border: none; font-weight: bold; cursor: pointer; color: #b71c1c;",
                            onclick: move |_| error_msg.set(None),
                            "✕"
                        }
                    }
                }

                // Barra de Controle e Ações
                div {
                    style: "border: 2px solid #0a0a0a; background: #fff; padding: 1rem; box-shadow: 4px 4px 0 #0a0a0a; display: flex; flex-wrap: wrap; justify-content: space-between; align-items: center; gap: 0.8rem;",
                    div {
                        style: "display: flex; align-items: center; gap: 0.8rem; flex-wrap: wrap;",
                        span {
                            style: "background: #0a0a0a; color: #fff; padding: 0.3rem 0.6rem; font-weight: bold; font-size: 0.85rem;",
                            "CONTA: {username}"
                        }
                        button {
                            style: "background: #0a0a0a; color: #fff; border: 2px solid #0a0a0a; padding: 0.4rem 0.8rem; font-weight: bold; cursor: pointer; box-shadow: 2px 2px 0 #dc143c; display: flex; align-items: center; gap: 0.4rem;",
                            onclick: move |_| {
                                let curr = *is_drawer_open.read();
                                is_drawer_open.set(!curr);
                            },
                            span { "☰ PASTAS" }
                            span {
                                style: "background: #dc143c; color: #fff; padding: 0.1rem 0.4rem; font-size: 0.75rem; border-radius: 2px;",
                                "{current_mailbox.read()}"
                            }
                        }
                    }
                    div {
                        style: crate::domain::view::MOBILE_SAFE_FLEX_ROW,
                        button {
                            style: "background: #dc143c; color: #fff; border: 2px solid #0a0a0a; padding: 0.4rem 0.8rem; font-weight: bold; cursor: pointer; box-shadow: 2px 2px 0 #0a0a0a; white-space: nowrap;",
                            onclick: move |_| screen.set(Screen::Compose {
                                reply_to: None,
                                reply_cc: None,
                                reply_subject: None,
                                initial_body: None,
                            }),
                            "+ NOVA MENSAGEM"
                        }
                        button {
                            style: "background: #fff; color: #0a0a0a; border: 2px solid #0a0a0a; padding: 0.4rem 0.8rem; font-weight: bold; cursor: pointer; box-shadow: 2px 2px 0 #0a0a0a; white-space: nowrap;",
                            onclick: move |_| screen.set(Screen::Calendar),
                            "📅 AGENDA"
                        }
                        button {
                            style: "background: #fff; color: #0a0a0a; border: 2px solid #0a0a0a; padding: 0.4rem 0.8rem; font-weight: bold; cursor: pointer; box-shadow: 2px 2px 0 #0a0a0a; white-space: nowrap;",
                            onclick: move |_| screen.set(Screen::Contacts),
                            "👥 CONTATOS"
                        }
                        button {
                            style: "background: #fff; color: #0a0a0a; border: 2px solid #0a0a0a; padding: 0.4rem 0.8rem; font-weight: bold; cursor: pointer; box-shadow: 2px 2px 0 #0a0a0a; white-space: nowrap;",
                            onclick: move |_| screen.set(Screen::Rules { initial_rule: None }),
                            "⚙ REGRAS"
                        }
                        button {
                            style: "background: #fff; color: #0a0a0a; border: 2px solid #0a0a0a; padding: 0.4rem 0.8rem; font-weight: bold; cursor: pointer; white-space: nowrap;",
                            onclick: handle_refresh,
                            if *is_refreshing.read() { "..." } else { "🔄" }
                        }
                        button {
                            style: "background: #fff; color: #8b0000; border: 1px solid #8b0000; padding: 0.4rem 0.8rem; font-size: 0.85rem; cursor: pointer; white-space: nowrap;",
                            onclick: handle_logout,
                            "SAIR"
                        }
                    }
                }

                // Modal / Drawer Retrátil de Navegação (Mobile-friendly com backdrop)
                if *is_drawer_open.read() {
                    div {
                        style: "position: fixed; inset: 0; background: rgba(10, 10, 10, 0.7); z-index: 999; display: flex; justify-content: flex-start; align-items: stretch;",
                        onclick: move |_| is_drawer_open.set(false),

                        div {
                            style: "background: #f4efe6; width: 320px; max-width: 85vw; height: 100%; border-right: 3px solid #0a0a0a; box-shadow: 5px 0 0 #dc143c; padding: 1.2rem; box-sizing: border-box; overflow-y: auto; display: flex; flex-direction: column; gap: 1rem;",
                            onclick: move |e| e.stop_propagation(),

                            div {
                                style: "display: flex; justify-content: space-between; align-items: center; border-bottom: 2px solid #0a0a0a; padding-bottom: 0.6rem;",
                                span { style: "font-weight: bold; font-size: 1.1rem; color: #0a0a0a;", "NAVEGAÇÃO" }
                                button {
                                    style: "background: #0a0a0a; color: #fff; border: none; padding: 0.3rem 0.6rem; font-weight: bold; cursor: pointer;",
                                    onclick: move |_| is_drawer_open.set(false),
                                    "✕ FECHAR"
                                }
                            }

                            crate::ui::mailbox_nav::MailboxNavigation {
                                session,
                                mailboxes,
                                current_mailbox,
                                messages,
                                active_filter,
                                is_drawer_open,
                            }
                        }
                    }
                }

                // Área Principal com Suporte a Visualizador Colunar / Sidebar no Desktop
                div {
                    style: "display: flex; gap: 1.2rem; align-items: flex-start;",

                    // Sidebar fixada visível em telas largas (Desktop)
                    div {
                        class: "desktop-mailbox-sidebar",
                        style: "width: 280px; min-width: 250px; display: none; flex-direction: column; gap: 1rem;",
                        crate::ui::mailbox_nav::MailboxNavigation {
                            session,
                            mailboxes,
                            current_mailbox,
                            messages,
                            active_filter,
                            is_drawer_open,
                        }
                    }

                    // Coluna Central de Mensagens
                    div {
                        style: "flex: 1; min-width: 0; display: flex; flex-direction: column; gap: 0.8rem;",

                        // Barra de Busca Rápida com Fast-First e Spinners Discretos
                        style {
                            r#"
                            @keyframes lauda-spin {{
                                from {{ transform: rotate(0deg); }}
                                to {{ transform: rotate(360deg); }}
                            }}
                            .lauda-spin {{
                                display: inline-block;
                                animation: lauda-spin 1s linear infinite;
                            }}
                            "#
                        }
                        if is_selection_active {
                            div {
                                style: "border: 2px solid #0a0a0a; background: #fff5f5; padding: 0.6rem 0.8rem; box-shadow: 3px 3px 0 #dc143c; display: flex; align-items: center; justify-content: space-between; gap: 0.8rem; flex-wrap: wrap;",
                                div {
                                    style: "display: flex; align-items: center; gap: 0.6rem; flex-wrap: wrap;",
                                    button {
                                        style: "background: #0a0a0a; color: #fff; border: 1px solid #0a0a0a; padding: 0.3rem 0.6rem; font-weight: bold; cursor: pointer; font-size: 0.85rem;",
                                        title: "Limpar seleção (Esc)",
                                        onclick: move |_| {
                                            selected_uids.write().clear();
                                            last_interacted_uid.set(None);
                                        },
                                        "✕"
                                    }
                                    span {
                                        style: "font-family: monospace; font-weight: bold; font-size: 0.9rem; color: #0a0a0a;",
                                        "{selection_label}"
                                    }
                                    button {
                                        style: "background: #fff; color: #0a0a0a; border: 1px solid #0a0a0a; padding: 0.3rem 0.6rem; font-size: 0.75rem; font-weight: bold; cursor: pointer;",
                                        onclick: move |_| {
                                            if is_all_selected {
                                                selected_uids.write().clear();
                                            } else {
                                                crate::domain::view::select_all(&msgs_cab, &mut selected_uids.write());
                                            }
                                        },
                                        if is_all_selected { "DESMARCAR TODAS" } else { "SELECIONAR TODAS ({all_count})" }
                                    }
                                }
                                div {
                                    style: "display: flex; align-items: center; gap: 0.4rem; flex-wrap: wrap;",
                                    button {
                                        style: "background: #dc143c; color: #fff; border: 2px solid #0a0a0a; padding: 0.3rem 0.6rem; font-weight: bold; font-size: 0.8rem; cursor: pointer; box-shadow: 2px 2px 0 #0a0a0a; white-space: nowrap;",
                                        onclick: move |_| {
                                            let uids: Vec<u32> = selected_uids.read().iter().copied().collect();
                                            let box_name = current_mailbox.read().clone();
                                            let sess = session.read().clone();
                                            let now_unix = current_unix_timestamp();

                                            let unread_removed = messages
                                                .read()
                                                .iter()
                                                .filter(|m| uids.contains(&m.uid) && !m.is_read)
                                                .count() as u32;
                                            if unread_removed > 0
                                                && let Some(mb) = mailboxes.write().iter_mut().find(|mb| mb.name == box_name)
                                            {
                                                mb.unread_messages = mb.unread_messages.saturating_sub(unread_removed);
                                            }

                                            crate::domain::sync::apply_batch_removal(
                                                &uids,
                                                &mut messages.write(),
                                                search_envelopes.write().as_mut(),
                                            );
                                            selected_uids.write().clear();
                                            last_interacted_uid.set(None);

                                            let batch = crate::domain::sync::create_batch_queued_actions(
                                                &uids,
                                                &box_name,
                                                |_| ActionType::Delete,
                                                now_unix,
                                            );
                                            enqueue_and_dispatch_batch(sess, batch);
                                        },
                                        "🗑 EXCLUIR"
                                    }
                                    button {
                                        style: "background: #fff; color: #0a0a0a; border: 2px solid #0a0a0a; padding: 0.3rem 0.6rem; font-weight: bold; font-size: 0.8rem; cursor: pointer; box-shadow: 2px 2px 0 #0a0a0a; white-space: nowrap;",
                                        onclick: move |_| {
                                            let uids: Vec<u32> = selected_uids.read().iter().copied().collect();
                                            let box_name = current_mailbox.read().clone();
                                            let sess = session.read().clone();
                                            let now_unix = current_unix_timestamp();

                                            let unread_removed = messages
                                                .read()
                                                .iter()
                                                .filter(|m| uids.contains(&m.uid) && !m.is_read)
                                                .count() as u32;
                                            if unread_removed > 0
                                                && let Some(mb) = mailboxes.write().iter_mut().find(|mb| mb.name == box_name)
                                            {
                                                mb.unread_messages = mb.unread_messages.saturating_sub(unread_removed);
                                            }

                                            crate::domain::sync::apply_batch_removal(
                                                &uids,
                                                &mut messages.write(),
                                                search_envelopes.write().as_mut(),
                                            );
                                            selected_uids.write().clear();
                                            last_interacted_uid.set(None);

                                            let batch = crate::domain::sync::create_batch_queued_actions(
                                                &uids,
                                                &box_name,
                                                |_| ActionType::Move {
                                                    dest_box: "Archive".to_string(),
                                                },
                                                now_unix,
                                            );
                                            enqueue_and_dispatch_batch(sess, batch);
                                        },
                                        "📦 ARQUIVAR"
                                    }
                                    button {
                                        style: "background: #fff; color: #0a0a0a; border: 2px solid #0a0a0a; padding: 0.3rem 0.6rem; font-weight: bold; font-size: 0.8rem; cursor: pointer; box-shadow: 2px 2px 0 #0a0a0a; white-space: nowrap;",
                                        onclick: move |_| {
                                            let uids: Vec<u32> = selected_uids.read().iter().copied().collect();
                                            let box_name = current_mailbox.read().clone();
                                            let sess = session.read().clone();
                                            let now_unix = current_unix_timestamp();

                                            let target_read = messages
                                                .read()
                                                .iter()
                                                .any(|m| uids.contains(&m.uid) && !m.is_read);
                                            let changed = crate::domain::sync::apply_batch_read_status(
                                                &uids,
                                                &mut messages.write(),
                                                target_read,
                                            ) as u32;
                                            if let Some(search_list) = search_envelopes.write().as_mut() {
                                                crate::domain::sync::apply_batch_read_status(
                                                    &uids,
                                                    search_list,
                                                    target_read,
                                                );
                                            }
                                            if changed > 0
                                                && let Some(mb) = mailboxes.write().iter_mut().find(|mb| mb.name == box_name)
                                            {
                                                if target_read {
                                                    mb.unread_messages = mb.unread_messages.saturating_sub(changed);
                                                } else {
                                                    mb.unread_messages += changed;
                                                }
                                            }

                                            let cache = LocalMessageCache::new(get_default_cache_dir());
                                            for &uid in &uids {
                                                let _ = cache.mark_envelope_read(&box_name, uid, target_read);
                                            }

                                            selected_uids.write().clear();
                                            last_interacted_uid.set(None);

                                            let batch = crate::domain::sync::create_batch_queued_actions(
                                                &uids,
                                                &box_name,
                                                |_| ActionType::MarkRead { read: target_read },
                                                now_unix,
                                            );
                                            enqueue_and_dispatch_batch(sess, batch);
                                        },
                                        "✉ LIDA/NÃO LIDA"
                                    }
                                    button {
                                        style: "background: #fff; color: #dc143c; border: 2px solid #0a0a0a; padding: 0.3rem 0.6rem; font-weight: bold; font-size: 0.8rem; cursor: pointer; box-shadow: 2px 2px 0 #0a0a0a; white-space: nowrap;",
                                        onclick: move |_| {
                                            let uids: Vec<u32> = selected_uids.read().iter().copied().collect();
                                            let box_name = current_mailbox.read().clone();
                                            let sess = session.read().clone();
                                            let now_unix = current_unix_timestamp();

                                            let target_flagged = messages
                                                .read()
                                                .iter()
                                                .any(|m| uids.contains(&m.uid) && !m.is_flagged);
                                            crate::domain::sync::apply_batch_flag_status(
                                                &uids,
                                                &mut messages.write(),
                                                target_flagged,
                                            );
                                            if let Some(search_list) = search_envelopes.write().as_mut() {
                                                crate::domain::sync::apply_batch_flag_status(
                                                    &uids,
                                                    search_list,
                                                    target_flagged,
                                                );
                                            }

                                            selected_uids.write().clear();
                                            last_interacted_uid.set(None);

                                            let batch = crate::domain::sync::create_batch_queued_actions(
                                                &uids,
                                                &box_name,
                                                |_| ActionType::MarkFlagged {
                                                    flagged: target_flagged,
                                                },
                                                now_unix,
                                            );
                                            enqueue_and_dispatch_batch(sess, batch);
                                        },
                                        "★ FAVORITAR"
                                    }
                                }
                            }
                        } else {
                            div {
                                style: "border: 2px solid #0a0a0a; background: #fff; padding: 0.6rem 0.8rem; box-shadow: 3px 3px 0 #0a0a0a; display: flex; align-items: center; gap: 0.5rem;",
                                span { style: "color: #dc143c; font-weight: bold;", "🔍" }
                                input {
                                    style: "border: none; outline: none; width: 100%; font-family: monospace; font-size: 0.95rem; background: transparent; color: #0a0a0a;",
                                    placeholder: "Pesquisar por assunto, remetente ou em linguagem natural...",
                                    value: "{search_query.read()}",
                                    oninput: move |e| search_query.set(e.value()),
                                }
                                if is_searching {
                                    if *is_remote_searching.read() {
                                        span {
                                            class: "lauda-spin",
                                            title: "Buscando no servidor...",
                                            style: "font-size: 0.95rem; cursor: wait; margin-right: 0.2rem;",
                                            "🌐"
                                        }
                                    } else {
                                        span {
                                            title: "Resultados sincronizados",
                                            style: "font-size: 0.85rem; color: #2e7d32; font-weight: bold; margin-right: 0.2rem;",
                                            "⚡"
                                        }
                                    }
                                }
                                if !search_query.read().is_empty() {
                                    button {
                                        style: "background: none; border: none; cursor: pointer; color: #888; font-weight: bold; font-family: monospace;",
                                        onclick: move |_| {
                                            search_query.set(String::new());
                                            search_envelopes.set(None);
                                            fast_local_results.set(Vec::new());
                                            is_remote_searching.set(false);
                                        },
                                        "✕"
                                    }
                                }
                            }
                        }

                        if is_searching && !search_status_detail.read().is_empty() {
                            div {
                                style: "font-family: monospace; font-size: 0.75rem; color: #555; padding: 0.1rem 0.4rem; display: flex; align-items: center; gap: 0.4rem;",
                                if *is_remote_searching.read() {
                                    span { class: "lauda-spin", "🌐" }
                                } else {
                                    span { style: "color: #2e7d32; font-weight: bold;", "✓" }
                                }
                                span { "{search_status_detail.read()}" }
                            }
                        }

                        if let Some(hint_msg) = crate::domain::format_search_hint(&search_query.read()) {
                            div {
                                style: "border: 1px solid #0a0a0a; background: #fff5f5; color: #dc143c; padding: 0.3rem 0.6rem; font-family: monospace; font-size: 0.75rem; font-weight: bold; display: flex; align-items: center; gap: 0.4rem; box-shadow: 2px 2px 0 #0a0a0a;",
                                span { "ℹ" }
                                span { "{hint_msg}" }
                            }
                        }

                        if is_offline_search && is_searching {
                            div {
                                style: "border: 2px solid #dc143c; background: #0a0a0a; color: #fff; padding: 0.5rem 0.8rem; font-family: monospace; font-size: 0.8rem; font-weight: bold; display: flex; align-items: center; gap: 0.5rem; box-shadow: 2px 2px 0 #dc143c;",
                                span { "⚡" }
                                span { "MODO OFFLINE: PESQUISANDO NO HISTÓRICO LOCAL DOS ÚLTIMOS 90 DIAS" }
                            }
                        }

                        if is_searching {
                            if let Some(sync) = &search_sync_status {
                                if !sync.is_synced && !is_offline_search {
                                    div {
                                        style: "border: 2px solid #dc143c; background: #fff5f5; color: #0a0a0a; padding: 0.6rem 0.8rem; font-family: monospace; font-size: 0.8rem; box-shadow: 3px 3px 0 #dc143c; display: flex; flex-direction: column; gap: 0.3rem;",
                                        div {
                                            style: "display: flex; align-items: center; gap: 0.4rem; font-weight: bold; color: #dc143c;",
                                            span { "⚠️" }
                                            span { "ÍNDICE EM SINCRONIZAÇÃO: {sync.indexed_count} de {sync.total_count} e-mails indexados (faltam {sync.remaining_count})" }
                                        }
                                        div {
                                            style: "font-size: 0.75rem; color: #444;",
                                            "A busca cobriu apenas o acervo já indexado. É possível que o e-mail procurado ainda não tenha entrado no índice."
                                        }
                                    }
                                }
                            }
                        }

                        // Barra de Filtros Rápidos (Pills)
                        div {
                            style: "display: flex; gap: 0.4rem; flex-wrap: wrap; align-items: center;",
                            button {
                                style: if *active_filter.read() == InboxFilter::All {
                                    "background: #0a0a0a; color: #fff; border: 2px solid #0a0a0a; padding: 0.3rem 0.6rem; font-size: 0.75rem; font-weight: bold; cursor: pointer; box-shadow: 2px 2px 0 #dc143c;"
                                } else {
                                    "background: #fff; color: #0a0a0a; border: 1px solid #0a0a0a; padding: 0.3rem 0.6rem; font-size: 0.75rem; font-weight: bold; cursor: pointer;"
                                },
                                onclick: move |_| active_filter.set(InboxFilter::All),
                                "TODOS"
                            }
                            button {
                                style: if *active_filter.read() == InboxFilter::Unread {
                                    "background: #0a0a0a; color: #fff; border: 2px solid #0a0a0a; padding: 0.3rem 0.6rem; font-size: 0.75rem; font-weight: bold; cursor: pointer; box-shadow: 2px 2px 0 #dc143c;"
                                } else {
                                    "background: #fff; color: #0a0a0a; border: 1px solid #0a0a0a; padding: 0.3rem 0.6rem; font-size: 0.75rem; font-weight: bold; cursor: pointer;"
                                },
                                onclick: move |_| active_filter.set(InboxFilter::Unread),
                                "NÃO LIDOS"
                            }
                            button {
                                style: if *active_filter.read() == InboxFilter::Flagged {
                                    "background: #0a0a0a; color: #fff; border: 2px solid #0a0a0a; padding: 0.3rem 0.6rem; font-size: 0.75rem; font-weight: bold; cursor: pointer; box-shadow: 2px 2px 0 #dc143c;"
                                } else {
                                    "background: #fff; color: #0a0a0a; border: 1px solid #0a0a0a; padding: 0.3rem 0.6rem; font-size: 0.75rem; font-weight: bold; cursor: pointer;"
                                },
                                onclick: move |_| active_filter.set(InboxFilter::Flagged),
                                "★ FAVORITOS"
                            }
                            button {
                                style: if *active_filter.read() == InboxFilter::Attachments {
                                    "background: #0a0a0a; color: #fff; border: 2px solid #0a0a0a; padding: 0.3rem 0.6rem; font-size: 0.75rem; font-weight: bold; cursor: pointer; box-shadow: 2px 2px 0 #dc143c;"
                                } else {
                                    "background: #fff; color: #0a0a0a; border: 1px solid #0a0a0a; padding: 0.3rem 0.6rem; font-size: 0.75rem; font-weight: bold; cursor: pointer;"
                                },
                                onclick: move |_| active_filter.set(InboxFilter::Attachments),
                                "📎 COM ANEXOS"
                            }
                        }

                // Lista de Mensagens
                div {
                    style: "display: flex; flex-direction: column; gap: 0.6rem;",
                    if filtered_rc.is_empty() {
                        div {
                            style: "border: 2px dashed #666; background: #fff; padding: 2rem; text-align: center; color: #555;",
                            if let Some(hint_msg) = crate::domain::format_search_hint(&query_str) {
                                "{hint_msg}"
                            } else if is_searching {
                                "Nenhuma mensagem encontrada para \"{query_str}\" nos filtros ativos."
                            } else if messages.read().is_empty() {
                                "⌛ SINCRONIZANDO OU NENHUMA MENSAGEM NA CAIXA..."
                            } else {
                                "Nenhuma mensagem corresponde aos filtros ativos."
                            }
                        }
                    }
                    for env in filtered_rc.iter() {
                        {
                            let uid = env.uid;
                            let unread = !env.is_read;
                            let is_flagged = env.is_flagged;
                            let has_att = env.has_attachments;
                            let sender = env.sender.clone();
                            let subject = env.subject.clone();
                            let date = crate::domain::time::format_local_date_display(&env.date);
                            let font_weight = if unread { "bold" } else { "normal" };
                            let is_selected = selected_uids.read().contains(&uid);
                            let msgs_card = filtered_rc.clone();
                            let msgs_bullet = filtered_rc.clone();

                            rsx! {
                                div {
                                    key: "{uid}",
                                    style: crate::domain::view::mobile_card_style(is_selected, unread),
                                    oncontextmenu: move |e| {
                                        e.prevent_default();
                                        crate::domain::view::toggle_selection(&mut selected_uids.write(), uid);
                                        last_interacted_uid.set(Some(uid));
                                    },
                                    onclick: move |e| {
                                        let has_selection = !selected_uids.read().is_empty();
                                        let is_shift = e.modifiers().shift();

                                        if has_selection || is_shift {
                                            if is_shift {
                                                if let Some(last_uid) = *last_interacted_uid.read() {
                                                    crate::domain::view::select_range(
                                                        &msgs_card,
                                                        last_uid,
                                                        uid,
                                                        &mut selected_uids.write(),
                                                    );
                                                } else {
                                                    crate::domain::view::toggle_selection(&mut selected_uids.write(), uid);
                                                }
                                            } else {
                                                crate::domain::view::toggle_selection(&mut selected_uids.write(), uid);
                                            }
                                            last_interacted_uid.set(Some(uid));
                                            return;
                                        }

                                        let sess = session.read().clone();
                                        let box_name = current_mailbox.read().clone();
                                        let cache_dir = get_default_cache_dir();
                                        let cache = LocalMessageCache::new(&cache_dir);
                                        #[cfg(not(target_arch = "wasm32"))]
                                        let actions = ActionsQueue::new(&cache_dir);
                                        let now_unix = current_unix_timestamp();

                                        let was_unread = unread;
                                        if was_unread {
                                            // Atualização reativa imediata na UI local (optimistic update)
                                            if let Some(m) = messages.write().iter_mut().find(|m| m.uid == uid) {
                                                m.is_read = true;
                                            }
                                            if let Some(mb) = mailboxes.write().iter_mut().find(|mb| mb.name == box_name)
                                                && mb.unread_messages > 0
                                            {
                                                mb.unread_messages -= 1;
                                            }
                                            // Persiste imediatamente no cache local (SQLite / Storage)
                                            let _ = cache.mark_envelope_read(&box_name, uid, true);
                                            // Enfileira na fila offline para garantir resiliência
                                            #[cfg(not(target_arch = "wasm32"))]
                                            let _ = actions.enqueue(uid, &box_name, ActionType::MarkRead { read: true }, now_unix);

                                            #[cfg(target_arch = "wasm32")]
                                            {
                                                let act = crate::domain::sync::QueuedAction {
                                                    id: format!("{}_{}_{}", box_name, uid, now_unix),
                                                    uid,
                                                    mailbox: box_name.clone(),
                                                    action: ActionType::MarkRead { read: true },
                                                    created_at_unix: now_unix,
                                                };
                                                let token_opt = sess.token.clone();
                                                let server_url = sess.server_url.clone();
                                                let b_name = box_name.clone();
                                                wasm_bindgen_futures::spawn_local(async move {
                                                    let _ = LocalMessageCache::enqueue_action_idb(&act).await;
                                                    if let Some(t) = token_opt {
                                                        let client = HttpApiClient::new(server_url);
                                                        if client.mark_read(&t, &b_name, uid, true).await.is_ok() {
                                                            let _ = LocalMessageCache::remove_action_idb(&act.id).await;
                                                        }
                                                    }
                                                });
                                            }
                                        }

                                        // 1. Abertura atômica imediata via cache local síncrono (0ms de latência)
                                        if let Ok(Some(mut cached_msg)) = cache.load_message(&box_name, uid) {
                                            if was_unread {
                                                cached_msg.envelope.is_read = true;
                                            }
                                            active_message.set(Some(cached_msg));
                                            screen.set(Screen::MessageDetail(uid));
                                            return;
                                        }

                                        // 2. Se for WASM, tenta buscar no IndexedDB antes de bater na rede
                                        #[cfg(target_arch = "wasm32")]
                                        {
                                            let b_name = box_name.clone();
                                            let token_opt = sess.token.clone();
                                            let server_url = sess.server_url.clone();
                                            loading_uid.set(Some(uid));
                                            error_msg.set(None);

                                            wasm_bindgen_futures::spawn_local(async move {
                                                if let Ok(Some(mut idb_msg)) = LocalMessageCache::load_message_idb(&b_name, uid).await {
                                                    if was_unread {
                                                        idb_msg.envelope.is_read = true;
                                                    }
                                                    active_message.set(Some(idb_msg));
                                                    screen.set(Screen::MessageDetail(uid));
                                                    loading_uid.set(None);
                                                    return;
                                                }

                                                // 3. Se não estiver no IndexedDB, busca na rede
                                                if let Some(token) = token_opt {
                                                    let client = HttpApiClient::new(server_url);
                                                    match client.get_message(&token, &b_name, uid).await {
                                                        Ok(mut msg) => {
                                                            if was_unread {
                                                                msg.envelope.is_read = true;
                                                            }
                                                            let _ = LocalMessageCache::save_message_idb(&b_name, &msg).await;
                                                            active_message.set(Some(msg));
                                                            screen.set(Screen::MessageDetail(uid));
                                                        }
                                                        Err(e) => {
                                                            if was_unread {
                                                                if let Some(m) = messages.write().iter_mut().find(|m| m.uid == uid) {
                                                                    m.is_read = false;
                                                                }
                                                                if let Some(mb) = mailboxes.write().iter_mut().find(|mb| mb.name == b_name) {
                                                                    mb.unread_messages += 1;
                                                                }
                                                                let cache = LocalMessageCache::new(get_default_cache_dir());
                                                                let _ = cache.mark_envelope_read(&b_name, uid, false);
                                                            }
                                                            error_msg.set(Some(format!("Falha ao abrir mensagem #{}: {}", uid, e)));
                                                        }
                                                    }
                                                }
                                                loading_uid.set(None);
                                            });
                                            return;
                                        }

                                        // 4. Se não estiver no cache local desktop/mobile, busca na rede
                                        #[cfg(not(target_arch = "wasm32"))]
                                        if let Some(token) = sess.token.clone() {
                                            loading_uid.set(Some(uid));
                                            error_msg.set(None);

                                            spawn(async move {
                                                let client = HttpApiClient::new(sess.server_url.clone());
                                                match client.get_message(&token, &box_name, uid).await {
                                                    Ok(mut msg) => {
                                                        if was_unread {
                                                            msg.envelope.is_read = true;
                                                        }
                                                        let cache = LocalMessageCache::new(get_default_cache_dir());
                                                        let _ = cache.save_message(&box_name, &msg);

                                                        active_message.set(Some(msg));
                                                        screen.set(Screen::MessageDetail(uid));
                                                    }
                                                    Err(e) => {
                                                        // Reverter estado se falhou ao abrir a mensagem
                                                        if was_unread {
                                                            if let Some(m) = messages.write().iter_mut().find(|m| m.uid == uid) {
                                                                m.is_read = false;
                                                            }
                                                            if let Some(mb) = mailboxes.write().iter_mut().find(|mb| mb.name == box_name) {
                                                                mb.unread_messages += 1;
                                                            }
                                                            let _ = cache.mark_envelope_read(&box_name, uid, false);
                                                        }
                                                        error_msg.set(Some(format!("Falha ao abrir mensagem #{}: {}", uid, e)));
                                                    }
                                                }
                                                loading_uid.set(None);
                                            });
                                        }
                                    },
                                    div {
                                        style: "display: flex; justify-content: space-between; align-items: flex-start; gap: 0.4rem; flex-wrap: wrap; max-width: 100%;",
                                        div {
                                            style: "display: flex; align-items: center; gap: 0.5rem; min-width: 0; flex: 1 1 140px; max-width: 100%;",
                                            span {
                                                style: "display: inline-flex; align-items: center; cursor: pointer; flex-shrink: 0; padding: 0.15rem 0.25rem 0.15rem 0;",
                                                title: "Selecionar mensagem",
                                                onclick: move |e| {
                                                    e.stop_propagation();
                                                    if e.modifiers().shift() {
                                                        if let Some(last_uid) = *last_interacted_uid.read() {
                                                            crate::domain::view::select_range(
                                                                &msgs_bullet,
                                                                last_uid,
                                                                uid,
                                                                &mut selected_uids.write(),
                                                            );
                                                        } else {
                                                            crate::domain::view::toggle_selection(&mut selected_uids.write(), uid);
                                                        }
                                                    } else {
                                                        crate::domain::view::toggle_selection(&mut selected_uids.write(), uid);
                                                    }
                                                    last_interacted_uid.set(Some(uid));
                                                },
                                                if is_selected {
                                                    span { style: "color: #dc143c; font-size: 1.1rem; font-weight: bold;", "[✓]" }
                                                } else if unread {
                                                    span { style: "color: #dc143c; font-size: 1.1rem;", "●" }
                                                } else {
                                                    span { style: "color: #999; font-size: 1.1rem;", "○" }
                                                }
                                            }
                                            span { style: crate::domain::view::MOBILE_SAFE_ELLIPSIS_TEXT, "{sender}" }
                                        }
                                        div {
                                            style: "display: flex; align-items: center; gap: 0.4rem; flex-wrap: wrap;",
                                            if let Some(ref crypto) = env.crypto_meta {
                                                if crypto.is_encrypted {
                                                    span {
                                                        style: "background: #0a0a0a; color: #fff; font-size: 0.75rem; font-weight: bold; padding: 0.1rem 0.35rem; border: 1px solid #0a0a0a; letter-spacing: 0.05em;",
                                                        "[🔒]"
                                                    }
                                                }
                                                if crypto.signature_status == SignatureStatus::Valid {
                                                    span {
                                                        style: "background: #d1fae5; color: #047857; font-size: 0.75rem; font-weight: bold; padding: 0.1rem 0.35rem; border: 1px solid #059669; letter-spacing: 0.05em;",
                                                        "[✓ PGP]"
                                                    }
                                                } else if crypto.signature_status == SignatureStatus::Invalid {
                                                    span {
                                                        style: "background: #fee2e2; color: #dc2626; font-size: 0.75rem; font-weight: bold; padding: 0.1rem 0.35rem; border: 1px solid #dc2626; letter-spacing: 0.05em;",
                                                        "[⚠ INVÁLIDA]"
                                                    }
                                                }
                                            }
                                            if has_att {
                                                span { style: "font-size: 0.85rem; color: #444;", "📎" }
                                            }
                                            if is_flagged {
                                                span { style: "color: #dc143c; font-size: 0.95rem; font-weight: bold;", "★" }
                                            }
                                            if *loading_uid.read() == Some(uid) {
                                                span { style: "color: #dc143c; font-size: 0.8rem; font-weight: bold; animation: pulse 1s infinite;", "CARREGANDO..." }
                                            }
                                            span { style: "font-size: 0.8rem; color: #666; margin-left: 0.3rem; white-space: nowrap; flex-shrink: 0;", "{date}" }
                                        }
                                    }
                                    div {
                                        style: "font-size: 1.05rem; font-weight: {font_weight}; color: #0a0a0a; margin-top: 0.2rem; overflow-wrap: anywhere; word-break: break-word;",
                                        "{subject}"
                                    }
                                }
                            }
                        }
                    }
                    if !is_searching && *has_more.read() && !filtered_rc.is_empty() {
                        button {
                            style: "width: 100%; padding: 0.8rem; margin-top: 1rem; border: 2px solid #0a0a0a; background: #faf9f6; color: #0a0a0a; font-family: monospace; font-weight: bold; cursor: pointer; box-shadow: 3px 3px 0 #dc143c; text-align: center; text-transform: uppercase;",
                            disabled: *is_loading_more.read(),
                            onclick: handle_load_more,
                            if *is_loading_more.read() {
                                "CARREGANDO MAIS MENSAGENS..."
                            } else {
                                "[ + CARREGAR MAIS 50 MENSAGENS ]"
                            }
                        }
                    }
                }
            }
        }
    }
    }
}
