pub mod caldav;
pub mod carddav;
pub mod embedding_provider;
pub mod http;
pub mod in_memory;
pub mod maildir;
pub mod ollama_embedding;
pub mod sqlite_calendar;
pub mod sqlite_contacts;
pub mod sqlite_index;
pub mod sqlite_tokens;

pub use caldav::caldav_routes;
pub use carddav::carddav_routes;
pub use http::{
    app_router, app_router_with_calendar, app_router_with_contacts, app_router_with_events_tx,
    app_router_with_service_tokens,
};
pub use in_memory::InMemoryMailBackend;
pub use maildir::MaildirBackend;
pub use sqlite_calendar::SqliteCalendarStore;
pub use sqlite_contacts::SqliteContactsStore;
pub use sqlite_index::{ReconcileResult, SqliteIndexStore};
pub use sqlite_tokens::{ServiceTokenAuditEntry, SqliteServiceTokenStore, TokenVerifyOutcome};
