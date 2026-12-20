//! Contrato do ticket #238: os SyncAdapters de contatos e calendário
//! reconciliam de verdade (nada de stub só com Log.i), cada um pelo seu
//! transporte — contatos via `POST /contacts/sync` estendido, calendário
//! via CalDAV embarcado — e os motores Kotlin entram na fiacao do build.

use std::path::PathBuf;

fn android_file(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("android")
        .join(name);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|_| panic!("{name} deve existir em lauda-client/android"))
}

#[test]
fn test_sync_adapters_delegate_to_real_engines() {
    let sync_kt = android_file("LaudaSyncService.kt");
    assert!(
        sync_kt.contains("LaudaContactsSync"),
        "LaudaSyncAdapter deve delegar ao motor LaudaContactsSync"
    );
    assert!(
        !sync_kt.contains("A reconciliação real consome o lote gerado pelo módulo Rust"),
        "o stub de contatos do LaudaSyncService deve ter sido removido"
    );

    let cal_kt = android_file("LaudaCalendarSyncService.kt");
    assert!(
        cal_kt.contains("LaudaCalendarSync"),
        "LaudaCalendarSyncAdapter deve delegar ao motor LaudaCalendarSync"
    );
    assert!(
        !cal_kt.contains("A reconciliação real consome o lote gerado pelo módulo Rust"),
        "o stub de calendário do LaudaCalendarSyncService deve ter sido removido"
    );
}

#[test]
fn test_contacts_engine_contract() {
    let kt = android_file("LaudaContactsSync.kt");
    for needle in [
        "ContactsContract",
        "applyBatch",
        "caller_is_syncadapter",
        "/contacts/sync",
        "upserts",
        "deleted_ids",
        "contacts_sync_token",
        "blockingGetAuthToken",
        "numIoExceptions",
        "numAuthExceptions",
    ] {
        assert!(
            kt.contains(needle),
            "LaudaContactsSync.kt deve conter {needle}"
        );
    }
}

#[test]
fn test_calendar_engine_contract() {
    let kt = android_file("LaudaCalendarSync.kt");
    for needle in [
        "CalendarContract",
        "sync-collection",
        "/dav/calendars/",
        "\"PUT\"",
        "\"DELETE\"",
        "calendar_sync_token",
        "LaudaSyncSupport",
        "numIoExceptions",
        "numAuthExceptions",
    ] {
        assert!(
            kt.contains(needle),
            "LaudaCalendarSync.kt deve conter {needle}"
        );
    }
}

#[test]
fn test_publish_nightly_copies_sync_engines() {
    let script_path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../scripts/publish-nightly.sh");
    let script = std::fs::read_to_string(&script_path).expect("publish-nightly.sh deve existir");
    assert!(
        script.contains("LaudaContactsSync.kt"),
        "publish-nightly.sh deve copiar LaudaContactsSync.kt"
    );
    assert!(
        script.contains("LaudaCalendarSync.kt"),
        "publish-nightly.sh deve copiar LaudaCalendarSync.kt"
    );
}

#[test]
fn test_contacts_sync_request_carries_push_fields() {
    // Contrato do protocolo estendido (decisão D1 da spec do #238):
    // o request aceita upserts/deleted_ids e continua válido sem eles.
    let bare: lauda_types::contact::ContactSyncRequest =
        serde_json::from_str(r#"{"sync_token":"ts:5"}"#).expect("request sem push deve parsear");
    assert!(bare.upserts.is_empty(), "upserts default deve ser vazio");
    assert!(
        bare.deleted_ids.is_empty(),
        "deleted_ids default deve ser vazio"
    );

    let full: lauda_types::contact::ContactSyncRequest =
        serde_json::from_str(r#"{"sync_token":"ts:5","deleted_ids":["c1"],"upserts":[]}"#)
            .expect("request com push deve parsear");
    assert_eq!(full.deleted_ids, vec!["c1".to_string()]);
}
