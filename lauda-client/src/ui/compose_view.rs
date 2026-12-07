use dioxus::prelude::*;
use lauda_types::{ComposeForm, MessageEnvelope};

use crate::adapters::HttpApiClient;
use crate::domain::ports::MailApiClient;
use crate::domain::session::SessionConfig;
use crate::ui::state::Screen;

#[component]
pub fn ComposeView(
    screen: Signal<Screen>,
    session: Signal<SessionConfig>,
    reply_to: Option<String>,
    reply_cc: Option<String>,
    reply_subject: Option<String>,
    initial_body: Option<String>,
    current_mailbox: Signal<String>,
    messages: Signal<Vec<MessageEnvelope>>,
) -> Element {
    let sess = session.read().clone();
    let initial_from = session
        .read()
        .identities
        .first()
        .cloned()
        .unwrap_or_else(|| {
            if sess.username.contains('@') {
                sess.username.clone()
            } else {
                format!("{}@2lp.in", sess.username)
            }
        });

    let mut from_input = use_signal(|| initial_from);
    let mut show_from_dropdown = use_signal(|| false);
    let mut to_input = use_signal(|| reply_to.unwrap_or_default());
    let mut cc_input = use_signal(|| reply_cc.clone().unwrap_or_default());
    let mut bcc_input = use_signal(String::new);
    let has_reply_cc = reply_cc.as_ref().is_some_and(|c| !c.trim().is_empty());
    let mut show_cc_bcc = use_signal(|| has_reply_cc);
    let mut subject_input = use_signal(|| reply_subject.unwrap_or_default());
    let mut body_input = use_signal(|| initial_body.unwrap_or_default());
    let mut attached_files = use_signal(Vec::<lauda_types::AttachmentUpload>::new);
    let mut to_suggestions = use_signal(Vec::<lauda_types::contact::ContactEntry>::new);

    let is_sending = use_signal(|| false);
    let mut error_msg = use_signal(|| None::<String>);

    let handle_send = move |_| {
        let to = to_input.read().trim().to_string();
        let subject = subject_input.read().trim().to_string();
        let from = from_input.read().trim().to_string();
        let cc_val = cc_input.read().trim().to_string();
        let cc = if cc_val.is_empty() {
            None
        } else {
            Some(cc_val)
        };
        let bcc_val = bcc_input.read().trim().to_string();
        let bcc = if bcc_val.is_empty() {
            None
        } else {
            Some(bcc_val)
        };
        let body = body_input.read().clone();
        let attachments = attached_files.read().clone();

        if to.is_empty() {
            error_msg.set(Some("Destinatário (Para) é obrigatório.".to_string()));
            return;
        }

        if subject.is_empty() {
            error_msg.set(Some("Assunto é obrigatório.".to_string()));
            return;
        }

        if !from.is_empty() {
            session.write().add_identity(&from);
            let sess_path = crate::domain::session::get_default_session_path();
            let _ = crate::domain::session::save_session(&session.read(), Some(&sess_path));
        }

        let sess_snapshot = session.read().clone();
        if sess_snapshot.token.is_some() {
            let form = ComposeForm {
                from,
                to,
                cc,
                bcc,
                subject,
                body,
                attachments,
                ..Default::default()
            };

            // Enfileirar optimistamente na Outbox local
            let cache_dir = crate::domain::cache::get_default_cache_dir();
            let queue = crate::domain::outbox::OutboxQueue::new(&cache_dir);
            let now_unix = crate::domain::time::current_unix_timestamp();

            if let Err(err) = queue.enqueue(form.clone(), now_unix) {
                error_msg.set(Some(format!(
                    "Falha ao enfileirar mensagem na Outbox: {}",
                    err
                )));
                return;
            }

            // Fechar tela de composição imediatamente (Optimistic UI - 0ms de bloqueio)
            screen.set(Screen::Inbox);

            // Disparar envio em segundo plano
            if let Some(token) = sess_snapshot.token {
                let box_name = current_mailbox.read().clone();
                spawn(async move {
                    let client = HttpApiClient::new(sess_snapshot.server_url.clone());
                    let items = queue.list().unwrap_or_default();
                    for item in items {
                        let _ = queue.update_status(
                            &item.id,
                            crate::domain::outbox::OutboxStatus::Sending,
                            false,
                        );
                        match client.send_message(&token, &item.form).await {
                            Ok(_) => {
                                let _ = queue.remove(&item.id);
                                if let Ok(msgs) = client
                                    .list_messages(&token, &box_name, Some(50), Some(0))
                                    .await
                                {
                                    messages.set(msgs);
                                }
                            }
                            Err(err) => {
                                let _ = queue.update_status(
                                    &item.id,
                                    crate::domain::outbox::OutboxStatus::Failed(err.to_string()),
                                    true,
                                );
                            }
                        }
                    }
                });
            }
        }
    };

    rsx! {
        div {
            style: "border: 2px solid #0a0a0a; background: #fff; padding: 1.5rem; box-shadow: 6px 6px 0 #0a0a0a; display: flex; flex-direction: column; gap: 1rem; max-width: 680px; margin: 0 auto;",

            // Barra de Navegação do Compositor
            div {
                style: "display: flex; justify-content: space-between; align-items: center; flex-wrap: wrap; gap: 0.6rem; border-bottom: 2px solid #0a0a0a; padding-bottom: 0.8rem;",
                div {
                    span {
                        style: "background: #dc143c; color: #fff; padding: 0.2rem 0.5rem; font-weight: bold; font-size: 0.8rem;",
                        "REDAÇÃO RÁPIDA"
                    }
                    h2 {
                        style: "font-size: 1.3rem; margin: 0.3rem 0 0 0; color: #0a0a0a;",
                        "NOVA MENSAGEM"
                    }
                }
                div {
                    style: "display: flex; gap: 0.5rem; flex-wrap: wrap;",
                    button {
                        style: "background: #fff; color: #0a0a0a; border: 2px solid #0a0a0a; padding: 0.4rem 0.8rem; font-weight: bold; cursor: pointer; white-space: nowrap;",
                        onclick: move |_| screen.set(Screen::Inbox),
                        "← CANCELAR"
                    }
                    button {
                        style: if *is_sending.read() { "background: #666; color: #fff; border: 2px solid #0a0a0a; padding: 0.4rem 0.8rem; font-weight: bold; cursor: not-allowed; white-space: nowrap;" } else { "background: #dc143c; color: #fff; border: 2px solid #0a0a0a; padding: 0.4rem 0.8rem; font-weight: bold; cursor: pointer; box-shadow: 2px 2px 0 #0a0a0a; white-space: nowrap;" },
                        disabled: *is_sending.read(),
                        onclick: handle_send,
                        if *is_sending.read() { "ENVIANDO..." } else { "ENVIAR ✉" }
                    }
                }
            }

            if let Some(err) = error_msg.read().as_ref() {
                div {
                    style: "border: 2px solid #dc143c; background: #ffebee; color: #b71c1c; padding: 0.6rem; font-weight: bold; font-size: 0.85rem;",
                    "⚠ {err}"
                }
            }

            div {
                style: "display: flex; flex-direction: column; gap: 0.8rem;",
                div {
                    style: "position: relative;",
                    div {
                        style: "display: flex; justify-content: space-between; align-items: center; margin-bottom: 0.2rem;",
                        label { style: "font-weight: bold; font-size: 0.8rem;", "DE:" }
                        if *show_from_dropdown.read() {
                            button {
                                r#type: "button",
                                tabindex: "-1",
                                style: "background: none; border: none; color: #888; font-size: 0.75rem; cursor: pointer; text-decoration: underline;",
                                onclick: move |_| show_from_dropdown.set(false),
                                "FECHAR LISTA ✕"
                            }
                        }
                    }
                    input {
                        id: "compose-from-input",
                        style: "width: 100%; box-sizing: border-box; padding: 0.5rem; border: 1px solid #0a0a0a; font-family: monospace; background: #fff;",
                        value: "{from_input}",
                        oninput: move |evt| {
                            from_input.set(evt.value());
                            show_from_dropdown.set(true);
                        },
                        onfocus: move |_| {
                            show_from_dropdown.set(true);
                            let _ = dioxus::document::eval("document.getElementById('compose-from-input')?.select()");
                        },
                        onclick: move |_| {
                            show_from_dropdown.set(true);
                        },
                        placeholder: "Nome <email@dominio.com> ou email@dominio.com",
                    }
                    if *show_from_dropdown.read() {
                        {
                            let pool = session.read().get_or_default_identities();
                            let filtered = crate::domain::view::filter_identities(&pool, &from_input.read());
                            let cur_val = from_input.read().trim().to_string();
                            let already_saved = pool.iter().any(|id| id.eq_ignore_ascii_case(&cur_val));

                            rsx! {
                                div {
                                    style: "border: 2px solid #0a0a0a; background: #fff; box-shadow: 4px 4px 0 #0a0a0a; display: flex; flex-direction: column; margin-top: 0.2rem; max-height: 200px; overflow-y: auto; z-index: 20;",
                                    for id in filtered {
                                        {
                                            let id_val = id.clone();
                                            let id_for_click = id.clone();
                                            let id_to_remove = id.clone();
                                            let (name, email) = crate::domain::view::parse_identity(&id_val);
                                            let email_display = format!("<{email}>");
                                            rsx! {
                                                div {
                                                    key: "{id_val}",
                                                    style: "border-bottom: 1px solid #eee; display: flex; justify-content: space-between; align-items: center; padding: 0.4rem 0.6rem; background: #fff;",
                                                    button {
                                                        r#type: "button",
                                                        style: "background: none; border: none; text-align: left; cursor: pointer; display: flex; gap: 0.5rem; align-items: center; flex: 1; padding: 0;",
                                                        onclick: move |_| {
                                                            from_input.set(id_for_click.clone());
                                                            show_from_dropdown.set(false);
                                                        },
                                                        if let Some(ref n) = name {
                                                            span { style: "font-weight: bold; color: #0a0a0a; font-size: 0.85rem;", "{n}" }
                                                        }
                                                        span { style: "font-family: monospace; color: #555; font-size: 0.8rem;", "{email_display}" }
                                                    }
                                                    button {
                                                        r#type: "button",
                                                        tabindex: "-1",
                                                        style: "background: none; border: none; color: #999; font-size: 0.75rem; cursor: pointer; padding: 0.2rem 0.4rem;",
                                                        onclick: move |_| {
                                                            session.write().remove_identity(&id_to_remove);
                                                            let sess_path = crate::domain::session::get_default_session_path();
                                                            let _ = crate::domain::session::save_session(&session.read(), Some(&sess_path));
                                                        },
                                                        title: "Remover identidade",
                                                        "✕"
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    if !already_saved && !cur_val.is_empty() && (cur_val.contains('@') || cur_val.contains('<')) {
                                        button {
                                            r#type: "button",
                                            tabindex: "-1",
                                            style: "background: #f0fdf4; border: none; border-top: 1px dashed #0a0a0a; padding: 0.5rem 0.8rem; text-align: left; cursor: pointer; color: #166534; font-weight: bold; font-size: 0.8rem; display: flex; align-items: center; gap: 0.4rem;",
                                            onclick: move |_| {
                                                session.write().add_identity(&cur_val);
                                                let sess_path = crate::domain::session::get_default_session_path();
                                                let _ = crate::domain::session::save_session(&session.read(), Some(&sess_path));
                                                show_from_dropdown.set(false);
                                            },
                                            "➕ Cadastrar '{cur_val}' como identidade"
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                div {
                    label { style: "display: block; font-weight: bold; font-size: 0.8rem; margin-bottom: 0.2rem;", "PARA:" }
                    input {
                        style: "width: 100%; box-sizing: border-box; padding: 0.5rem; border: 2px solid #0a0a0a; font-family: monospace;",
                        value: "{to_input}",
                        oninput: move |evt| {
                            let val = evt.value();
                            to_input.set(val.clone());
                            let query = val.trim().to_string();
                            if query.is_empty() {
                                to_suggestions.set(Vec::new());
                            } else {
                                spawn(async move {
                                    let cache_dir = crate::domain::cache::get_default_cache_dir();
                                    let matches = crate::domain::view::search_contacts_async(cache_dir, query, 5).await;
                                    to_suggestions.set(matches);
                                });
                            }
                        },
                        placeholder: "destinatario@dominio.com",
                    }
                    if !to_suggestions.read().is_empty() {
                        div {
                            style: "border: 2px solid #0a0a0a; background: #fff; box-shadow: 4px 4px 0 #0a0a0a; display: flex; flex-direction: column; margin-top: 0.2rem; max-height: 180px; overflow-y: auto;",
                            for c in to_suggestions.read().clone() {
                                {
                                    let c_id = c.id.clone();
                                    let name = c.display_name.clone();
                                    let email = c.primary_email.clone();
                                    let email_display = format!("<{email}>");
                                    let has_auto = c.has_autocrypt;
                                    let recipient = crate::domain::contacts_cache::format_contact_recipient(name.as_deref(), &email);
                                    rsx! {
                                        button {
                                            key: "{c_id}",
                                            style: "background: #fff; border: none; border-bottom: 1px solid #ddd; padding: 0.5rem 0.8rem; text-align: left; cursor: pointer; display: flex; justify-content: space-between; align-items: center;",
                                            onclick: move |_| {
                                                to_input.set(recipient.clone());
                                                to_suggestions.set(Vec::new());
                                            },
                                            div {
                                                style: "display: flex; gap: 0.5rem; align-items: center;",
                                                if let Some(ref n) = name {
                                                    span { style: "font-weight: bold; color: #0a0a0a;", "{n}" }
                                                }
                                                span { style: "font-family: monospace; color: #555; font-size: 0.85rem;", "{email_display}" }
                                            }
                                            if has_auto {
                                                span {
                                                    style: "background: #2e8b57; color: #fff; font-size: 0.75rem; padding: 0.15rem 0.4rem; font-weight: bold;",
                                                    "🔒 PGP"
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                if !*show_cc_bcc.read() {
                    div {
                        style: "display: flex; justify-content: flex-end; margin-top: -0.4rem;",
                        button {
                            r#type: "button",
                            tabindex: "-1",
                            style: "background: none; border: none; color: #555; font-size: 0.8rem; font-weight: bold; cursor: pointer; padding: 0.2rem 0; text-decoration: underline;",
                            onclick: move |_| show_cc_bcc.set(true),
                            "+ CÓPIA (CC / CCO)"
                        }
                    }
                } else {
                    div {
                        style: "display: flex; flex-direction: column; gap: 0.8rem; background: #faf9f6; padding: 0.8rem; border: 1px dashed #0a0a0a;",
                        div {
                            div {
                                style: "display: flex; justify-content: space-between; align-items: center; margin-bottom: 0.2rem;",
                                label { style: "font-weight: bold; font-size: 0.8rem;", "CÓPIA (CC):" }
                                button {
                                    r#type: "button",
                                    tabindex: "-1",
                                    style: "background: none; border: none; color: #888; font-size: 0.75rem; cursor: pointer; text-decoration: underline;",
                                    onclick: move |_| show_cc_bcc.set(false),
                                    "OCULTAR CÓPIAS ✕"
                                }
                            }
                            input {
                                style: "width: 100%; box-sizing: border-box; padding: 0.5rem; border: 1px solid #0a0a0a; font-family: monospace; background: #fff;",
                                value: "{cc_input}",
                                oninput: move |evt| cc_input.set(evt.value()),
                                placeholder: "copia@dominio.com",
                            }
                        }
                        div {
                            label { style: "display: block; font-weight: bold; font-size: 0.8rem; margin-bottom: 0.2rem;", "CÓPIA OCULTA (CCO):" }
                            input {
                                style: "width: 100%; box-sizing: border-box; padding: 0.5rem; border: 1px solid #0a0a0a; font-family: monospace; background: #fff;",
                                value: "{bcc_input}",
                                oninput: move |evt| bcc_input.set(evt.value()),
                                placeholder: "copia.oculta@dominio.com",
                            }
                        }
                    }
                }
                div {
                    label { style: "display: block; font-weight: bold; font-size: 0.8rem; margin-bottom: 0.2rem;", "ASSUNTO:" }
                    input {
                        style: "width: 100%; box-sizing: border-box; padding: 0.5rem; border: 2px solid #0a0a0a; font-family: monospace;",
                        value: "{subject_input}",
                        oninput: move |evt| subject_input.set(evt.value()),
                        placeholder: "Assunto da mensagem",
                    }
                }
                div {
                    label { style: "display: block; font-weight: bold; font-size: 0.8rem; margin-bottom: 0.2rem;", "MENSAGEM (TEXTO PURO / MARKDOWN):" }
                    textarea {
                        style: "width: 100%; box-sizing: border-box; padding: 0.6rem; border: 2px solid #0a0a0a; font-family: monospace; min-height: 180px; font-size: 0.95rem; line-height: 1.4;",
                        value: "{body_input}",
                        oninput: move |evt| body_input.set(evt.value()),
                        placeholder: "Escreva sua mensagem aqui...",
                    }
                }

                // Seção de Anexos
                div {
                    style: "border-top: 1px dashed #0a0a0a; padding-top: 0.8rem; display: flex; flex-direction: column; gap: 0.5rem;",
                    div {
                        style: "display: flex; justify-content: space-between; align-items: center;",
                        span { style: "font-weight: bold; font-size: 0.85rem; color: #0a0a0a;", "📎 ANEXOS ({attached_files.read().len()}):" }
                    }

                    if !attached_files.read().is_empty() {
                        div {
                            style: "display: flex; flex-direction: column; gap: 0.4rem;",
                            for (idx, att) in attached_files.read().iter().enumerate() {
                                div {
                                    key: "{idx}",
                                    style: "display: flex; justify-content: space-between; align-items: center; background: #faf9f6; border: 1px solid #0a0a0a; padding: 0.3rem 0.6rem;",
                                    span { style: "font-size: 0.85rem; font-family: monospace; font-weight: bold;", "{att.filename}" }
                                    button {
                                        style: "background: #dc143c; color: #fff; border: none; padding: 0.2rem 0.5rem; font-size: 0.75rem; font-weight: bold; cursor: pointer;",
                                        onclick: move |_| {
                                            attached_files.write().remove(idx);
                                        },
                                        "REMOVER ✕"
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
