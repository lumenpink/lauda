//! Resolução das stores de CardDAV/CalDAV no boot (ticket #215).
//!
//! Antes deste módulo, o `main` montava o roteador com `contacts_store: None`
//! e `calendar_store: None`: a descoberta DAV respondia, mas contato devolvia
//! 501 e calendário 503 (validação do #204). Aqui as duas stores SQLite são
//! abertas de verdade, seguindo o mesmo padrão do `resolve_tokens_store` do
//! binário: arquivo ao lado do maildir, com override por variável de
//! ambiente; sem maildir (modo demonstração), base em memória com o caminho
//! `None` para o log de subida avisar.
//!
//! Falha ao abrir qualquer store é erro de boot (fail-fast): quem chama
//! decide encerrar o processo ruidosamente, nunca degradar pra `None` em
//! silêncio de novo.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::adapters::sqlite_calendar::SqliteCalendarStore;
use crate::adapters::sqlite_contacts::SqliteContactsStore;

/// Variável de ambiente com o caminho da base de contatos do CardDAV.
pub const CONTACTS_DB_ENV: &str = "LAUDA_CONTACTS_DB_PATH";
/// Variável de ambiente com o caminho da base de agenda do CalDAV.
pub const CALENDAR_DB_ENV: &str = "LAUDA_CALENDAR_DB_PATH";
/// Nome do arquivo da base de contatos ao lado do maildir.
pub const CONTACTS_DB_FILE: &str = ".lauda_contacts.db";
/// Nome do arquivo da base de agenda ao lado do maildir.
pub const CALENDAR_DB_FILE: &str = ".lauda_calendar.db";

/// Stores DAV abertas no boot, com os caminhos efetivos (`None` = memória).
pub struct DavStores {
    pub contacts: Arc<SqliteContactsStore>,
    pub calendar: Arc<SqliteCalendarStore>,
    pub contacts_path: Option<PathBuf>,
    pub calendar_path: Option<PathBuf>,
}

fn store_path(env_key: &str, maildir_path: Option<&Path>, file_name: &str) -> Option<PathBuf> {
    if let Ok(custom_path) = std::env::var(env_key) {
        return Some(PathBuf::from(custom_path));
    }
    maildir_path.map(|dir| dir.join(file_name))
}

/// Abre as stores de contatos e de agenda. `Err` descreve qual base falhou;
/// o chamador deve tratar como falha de boot, não como degradação.
pub fn resolve_dav_stores(maildir_path: Option<&Path>) -> Result<DavStores, String> {
    let contacts_path = store_path(CONTACTS_DB_ENV, maildir_path, CONTACTS_DB_FILE);
    let calendar_path = store_path(CALENDAR_DB_ENV, maildir_path, CALENDAR_DB_FILE);

    let contacts = match &contacts_path {
        Some(path) => SqliteContactsStore::open(path),
        None => SqliteContactsStore::open(":memory:"),
    }
    .map_err(|e| format!("Falha ao inicializar SqliteContactsStore (CardDAV): {e}"))?;

    let calendar = match &calendar_path {
        Some(path) => SqliteCalendarStore::open(path),
        None => SqliteCalendarStore::open(":memory:"),
    }
    .map_err(|e| format!("Falha ao inicializar SqliteCalendarStore (CalDAV): {e}"))?;

    Ok(DavStores {
        contacts: Arc::new(contacts),
        calendar: Arc::new(calendar),
        contacts_path,
        calendar_path,
    })
}
