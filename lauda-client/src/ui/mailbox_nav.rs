use dioxus::prelude::*;
use lauda_types::MailboxInfo;

use crate::adapters::HttpApiClient;
use crate::domain::folders::{FolderRole, build_folder_tree};
use crate::domain::ports::MailApiClient;
use crate::domain::session::SessionConfig;
use crate::ui::inbox_view::InboxFilter;

#[component]
pub fn MailboxNavigation(
    session: Signal<SessionConfig>,
    mut mailboxes: Signal<Vec<MailboxInfo>>,
    mut current_mailbox: Signal<String>,
    mut messages: Signal<Vec<lauda_types::MessageEnvelope>>,
    mut active_filter: Signal<InboxFilter>,
    mut is_drawer_open: Signal<bool>,
) -> Element {
    let folder_tree = build_folder_tree(&mailboxes.read());

    // Gestão de pastas (ticket #221): criar, renomear e excluir a partir
    // da navegação, no padrão visual existente (o redesenho do #229 é
    // outra frente). Erro da API aparece no painel — inclusive a lista de
    // regras do Sieve afetadas que a exclusão recusada devolve.
    let mut show_create = use_signal(|| false);
    let mut new_folder_name = use_signal(String::new);
    let mut renaming = use_signal(|| Option::<String>::None);
    let mut rename_text = use_signal(String::new);
    let mut confirm_delete = use_signal(|| Option::<String>::None);
    let mut op_error = use_signal(|| Option::<String>::None);

    let mut select_mailbox = move |raw_name: String| {
        current_mailbox.set(raw_name.clone());
        is_drawer_open.set(false);

        let sess = session.read().clone();
        if let Some(token) = sess.token.clone() {
            spawn(async move {
                let client = HttpApiClient::new(sess.server_url);
                if let Ok(msgs) = client
                    .list_messages(&token, &raw_name, Some(50), Some(0))
                    .await
                {
                    messages.set(msgs);
                }
            });
        }
    };

    let submit_create = move || {
        let name = new_folder_name.read().trim().to_string();
        if name.is_empty() {
            return;
        }
        let sess = session.read().clone();
        if let Some(token) = sess.token.clone() {
            spawn(async move {
                let client = HttpApiClient::new(sess.server_url);
                match client.create_mailbox(&token, &name).await {
                    Ok(_) => {
                        op_error.set(None);
                        show_create.set(false);
                        new_folder_name.set(String::new());
                        if let Ok(boxes) = client.list_mailboxes(&token).await {
                            mailboxes.set(boxes);
                        }
                    }
                    Err(e) => op_error.set(Some(e.to_string())),
                }
            });
        }
    };

    let submit_rename = move |from: String| {
        let to = rename_text.read().trim().to_string();
        if to.is_empty() {
            return;
        }
        let sess = session.read().clone();
        if let Some(token) = sess.token.clone() {
            spawn(async move {
                let client = HttpApiClient::new(sess.server_url);
                match client.rename_mailbox(&token, &from, &to).await {
                    Ok(_) => {
                        op_error.set(None);
                        renaming.set(None);
                        if current_mailbox.read().as_str() == from.as_str() {
                            current_mailbox.set(to.clone());
                        }
                        if let Ok(boxes) = client.list_mailboxes(&token).await {
                            mailboxes.set(boxes);
                        }
                    }
                    Err(e) => op_error.set(Some(e.to_string())),
                }
            });
        }
    };

    let do_delete = move |name: String| {
        let sess = session.read().clone();
        if let Some(token) = sess.token.clone() {
            spawn(async move {
                let client = HttpApiClient::new(sess.server_url);
                match client.delete_mailbox(&token, &name).await {
                    Ok(_) => {
                        op_error.set(None);
                        confirm_delete.set(None);
                        if current_mailbox.read().as_str() == name.as_str() {
                            // A caixa aberta sumiu: volta pra INBOX.
                            current_mailbox.set("INBOX".to_string());
                            if let Ok(msgs) = client
                                .list_messages(&token, "INBOX", Some(50), Some(0))
                                .await
                            {
                                messages.set(msgs);
                            }
                        }
                        if let Ok(boxes) = client.list_mailboxes(&token).await {
                            mailboxes.set(boxes);
                        }
                    }
                    Err(e) => op_error.set(Some(e.to_string())),
                }
            });
        }
    };

    let active_box = current_mailbox.read().clone();
    let current_filt = *active_filter.read();

    rsx! {
        div {
            style: "display: flex; flex-direction: column; gap: 1rem; width: 100%;",

            // Seção: Pastas Virtuais / Filtros Rápidos
            div {
                style: "border: 2px solid #0a0a0a; background: #fff; padding: 0.8rem; box-shadow: 3px 3px 0 #0a0a0a;",
                div {
                    style: "font-size: 0.75rem; font-weight: bold; color: #dc143c; text-transform: uppercase; margin-bottom: 0.6rem; letter-spacing: 1px; border-bottom: 1px solid #0a0a0a; padding-bottom: 0.3rem;",
                    "FILTROS RÁPIDOS"
                }
                div {
                    style: "display: flex; flex-direction: column; gap: 0.3rem;",

                    button {
                        style: if current_filt == InboxFilter::All {
                            "background: #0a0a0a; color: #fff; border: 2px solid #0a0a0a; padding: 0.4rem 0.6rem; font-size: 0.85rem; font-weight: bold; cursor: pointer; text-align: left; display: flex; justify-content: space-between; align-items: center;"
                        } else {
                            "background: #fff; color: #0a0a0a; border: 1px solid transparent; padding: 0.4rem 0.6rem; font-size: 0.85rem; font-weight: bold; cursor: pointer; text-align: left; display: flex; justify-content: space-between; align-items: center;"
                        },
                        onclick: move |_| {
                            active_filter.set(InboxFilter::All);
                            is_drawer_open.set(false);
                        },
                        span { "⚡ Todas" }
                    }

                    button {
                        style: if current_filt == InboxFilter::Unread {
                            "background: #0a0a0a; color: #fff; border: 2px solid #0a0a0a; padding: 0.4rem 0.6rem; font-size: 0.85rem; font-weight: bold; cursor: pointer; text-align: left; display: flex; justify-content: space-between; align-items: center;"
                        } else {
                            "background: #fff; color: #0a0a0a; border: 1px solid transparent; padding: 0.4rem 0.6rem; font-size: 0.85rem; font-weight: bold; cursor: pointer; text-align: left; display: flex; justify-content: space-between; align-items: center;"
                        },
                        onclick: move |_| {
                            active_filter.set(InboxFilter::Unread);
                            is_drawer_open.set(false);
                        },
                        span { "✉ Não Lidas" }
                    }

                    button {
                        style: if current_filt == InboxFilter::Flagged {
                            "background: #0a0a0a; color: #fff; border: 2px solid #0a0a0a; padding: 0.4rem 0.6rem; font-size: 0.85rem; font-weight: bold; cursor: pointer; text-align: left; display: flex; justify-content: space-between; align-items: center;"
                        } else {
                            "background: #fff; color: #0a0a0a; border: 1px solid transparent; padding: 0.4rem 0.6rem; font-size: 0.85rem; font-weight: bold; cursor: pointer; text-align: left; display: flex; justify-content: space-between; align-items: center;"
                        },
                        onclick: move |_| {
                            active_filter.set(InboxFilter::Flagged);
                            is_drawer_open.set(false);
                        },
                        span { "★ Favoritos" }
                    }

                    button {
                        style: if current_filt == InboxFilter::Attachments {
                            "background: #0a0a0a; color: #fff; border: 2px solid #0a0a0a; padding: 0.4rem 0.6rem; font-size: 0.85rem; font-weight: bold; cursor: pointer; text-align: left; display: flex; justify-content: space-between; align-items: center;"
                        } else {
                            "background: #fff; color: #0a0a0a; border: 1px solid transparent; padding: 0.4rem 0.6rem; font-size: 0.85rem; font-weight: bold; cursor: pointer; text-align: left; display: flex; justify-content: space-between; align-items: center;"
                        },
                        onclick: move |_| {
                            active_filter.set(InboxFilter::Attachments);
                            is_drawer_open.set(false);
                        },
                        span { "📎 Com Anexos" }
                    }
                }
            }

            // Seção: Pastas e Subpastas Hierárquicas
            div {
                style: "border: 2px solid #0a0a0a; background: #fff; padding: 0.8rem; box-shadow: 3px 3px 0 #0a0a0a; display: flex; flex-direction: column; gap: 0.3rem;",
                div {
                    style: "font-size: 0.75rem; font-weight: bold; color: #0a0a0a; text-transform: uppercase; margin-bottom: 0.6rem; letter-spacing: 1px; border-bottom: 1px solid #0a0a0a; padding-bottom: 0.3rem; display: flex; justify-content: space-between; align-items: center;",
                    span { "PASTAS" }
                    span {
                        style: "display: flex; gap: 0.4rem; align-items: center;",
                        span { style: "color: #888; font-size: 0.7rem;", "{mailboxes.read().len()} total" }
                        button {
                            style: "background: #fff; color: #0a0a0a; border: 1px solid #0a0a0a; padding: 0.1rem 0.4rem; font-size: 0.7rem; font-weight: bold; cursor: pointer; text-transform: none;",
                            onclick: move |_| {
                                op_error.set(None);
                                let next_show = !*show_create.read();
                                show_create.set(next_show);
                            },
                            "＋ Nova pasta"
                        }
                    }
                }

                if let Some(err) = op_error.read().clone() {
                    div {
                        style: "color: #dc143c; font-size: 0.8rem; font-weight: bold; padding: 0.4rem; border: 1px solid #dc143c; background: #fff5f5;",
                        "{err}"
                    }
                }

                if *show_create.read() {
                    div {
                        style: "display: flex; gap: 0.3rem; align-items: center;",
                        input {
                            style: "flex: 1; border: 1px solid #0a0a0a; padding: 0.35rem 0.5rem; font-size: 0.85rem; min-width: 0;",
                            placeholder: "Nome da pasta (use / para subpasta)",
                            value: "{new_folder_name.read()}",
                            oninput: move |e| new_folder_name.set(e.value()),
                        }
                        button {
                            style: "background: #0a0a0a; color: #fff; border: 2px solid #0a0a0a; padding: 0.35rem 0.6rem; font-size: 0.8rem; font-weight: bold; cursor: pointer;",
                            onclick: move |_| submit_create(),
                            "Criar"
                        }
                        button {
                            style: "background: #fff; color: #0a0a0a; border: 1px solid #0a0a0a; padding: 0.35rem 0.6rem; font-size: 0.8rem; cursor: pointer;",
                            onclick: move |_| show_create.set(false),
                            "Cancelar"
                        }
                    }
                }

                if folder_tree.is_empty() {
                    div {
                        style: "color: #777; font-size: 0.8rem; padding: 0.4rem; font-style: italic;",
                        "Nenhuma pasta carregada."
                    }
                }

                for node in folder_tree.into_iter() {
                    {
                        let is_active = active_box == node.raw_name;
                        let raw = node.raw_name.clone();
                        let padding_left = format!("{}rem", 0.6 + (node.depth as f32 * 0.9));
                        let indent_prefix = if node.depth > 0 { "└── " } else { "" };
                        let icon = node.role.icon();
                        let badge_text = node.badge_text();
                        let has_unread = node.has_unread();
                        // Ações de gestão só em pasta customizada (a virtual
                        // "All" tem papel Custom no folders.rs, mas é sistema).
                        let is_custom = node.role == FolderRole::Custom
                            && !node.raw_name.eq_ignore_ascii_case("All");
                        let is_renaming = renaming.read().as_deref() == Some(raw.as_str());
                        let is_confirming = confirm_delete.read().as_deref() == Some(raw.as_str());

                        if is_renaming {
                            rsx! {
                                div {
                                    key: "rename-{raw}",
                                    style: "display: flex; gap: 0.3rem; align-items: center; width: 100%; box-sizing: border-box;",
                                    input {
                                        style: "flex: 1; border: 1px solid #0a0a0a; padding: 0.35rem 0.5rem; font-size: 0.85rem; min-width: 0;",
                                        value: "{rename_text.read()}",
                                        oninput: move |e| rename_text.set(e.value()),
                                    }
                                    button {
                                        style: "background: #0a0a0a; color: #fff; border: 2px solid #0a0a0a; padding: 0.35rem 0.6rem; font-size: 0.8rem; font-weight: bold; cursor: pointer;",
                                        onclick: move |_| submit_rename(raw.clone()),
                                        "Salvar"
                                    }
                                    button {
                                        style: "background: #fff; color: #0a0a0a; border: 1px solid #0a0a0a; padding: 0.35rem 0.6rem; font-size: 0.8rem; cursor: pointer;",
                                        onclick: move |_| renaming.set(None),
                                        "Cancelar"
                                    }
                                }
                            }
                        } else {
                            rsx! {
                                div {
                                    key: "{raw}",
                                    style: "display: flex; gap: 0.3rem; align-items: stretch; width: 100%; box-sizing: border-box;",

                                    button {
                                        style: if is_active {
                                            format!("background: #0a0a0a; color: #fff; border: 2px solid #0a0a0a; padding: 0.4rem 0.6rem 0.4rem {}; font-size: 0.85rem; font-weight: bold; cursor: pointer; text-align: left; display: flex; justify-content: space-between; align-items: center; box-shadow: 2px 2px 0 #dc143c; flex: 1; box-sizing: border-box; min-width: 0;", padding_left)
                                        } else {
                                            format!("background: #fff; color: #0a0a0a; border: 1px solid #e0e0e0; padding: 0.4rem 0.6rem 0.4rem {}; font-size: 0.85rem; font-weight: normal; cursor: pointer; text-align: left; display: flex; justify-content: space-between; align-items: center; flex: 1; box-sizing: border-box; min-width: 0;", padding_left)
                                        },
                                        onclick: move |_| select_mailbox(raw.clone()),

                                        span {
                                            style: "white-space: nowrap; overflow: hidden; text-overflow: ellipsis; margin-right: 0.5rem;",
                                            "{indent_prefix}{icon} {node.display_name}"
                                        }

                                        span {
                                            style: if has_unread {
                                                "background: #dc143c; color: #fff; padding: 0.1rem 0.4rem; font-weight: bold; font-size: 0.7rem; border-radius: 2px; white-space: nowrap;"
                                            } else if is_active {
                                                "background: #333; color: #ccc; padding: 0.1rem 0.4rem; font-size: 0.7rem; border-radius: 2px; white-space: nowrap;"
                                            } else {
                                                "background: #eee; color: #555; padding: 0.1rem 0.4rem; font-size: 0.7rem; border-radius: 2px; white-space: nowrap;"
                                            },
                                            "{badge_text}"
                                        }
                                    }

                                    if is_custom {
                                        button {
                                            title: "Renomear pasta",
                                            style: "background: #fff; color: #0a0a0a; border: 1px solid #e0e0e0; padding: 0.2rem 0.45rem; font-size: 0.8rem; cursor: pointer;",
                                            onclick: {
                                                let raw_btn = raw.clone();
                                                move |_| {
                                                    op_error.set(None);
                                                    rename_text.set(raw_btn.clone());
                                                    renaming.set(Some(raw_btn.clone()));
                                                }
                                            },
                                            "✎"
                                        }
                                        button {
                                            title: "Excluir pasta",
                                            style: if is_confirming {
                                                "background: #dc143c; color: #fff; border: 1px solid #dc143c; padding: 0.2rem 0.45rem; font-size: 0.75rem; font-weight: bold; cursor: pointer; white-space: nowrap;"
                                            } else {
                                                "background: #fff; color: #0a0a0a; border: 1px solid #e0e0e0; padding: 0.2rem 0.45rem; font-size: 0.8rem; cursor: pointer;"
                                            },
                                            onclick: {
                                                let raw_btn = raw.clone();
                                                move |_| {
                                                    if is_confirming {
                                                        do_delete(raw_btn.clone());
                                                    } else {
                                                        confirm_delete.set(Some(raw_btn.clone()));
                                                    }
                                                }
                                            },
                                            if is_confirming { "Confirma?" } else { "🗑" }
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
}
