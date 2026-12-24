use super::*;
use super::super::{latest_applied_migration, MIGRATIONS};
use crate::models::AppSettings;

/// Settings in the shape v32 stored, before v34 added the `cliControl*` fields.
fn v32_settings() -> serde_json::Value {
    let mut settings = serde_json::to_value(AppSettings::new("/downloads".into())).unwrap();
    let object = settings.as_object_mut().unwrap();
    for key in ["cliControlEnabled", "cliControlAllowBrowser", "cliControlAllowRemote"] {
        object.remove(key).unwrap();
    }
    settings
}

fn fixture(version: i64) -> (tempfile::TempDir, Database) {
    let root = tempfile::tempdir().unwrap();
    let database = Database::new(root.path().join("colink.db"));
    let mut connection = database.open().unwrap();
    connection.execute_batch("CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, name TEXT NOT NULL, applied_at INTEGER NOT NULL)").unwrap();
    for migration in MIGRATIONS.iter().filter(|migration| migration.version <= version) {
        let transaction = connection.transaction().unwrap();
        (migration.run)(&transaction).unwrap();
        transaction.execute("INSERT INTO schema_migrations VALUES (?1, ?2, 123)", params![migration.version, migration.name]).unwrap();
        transaction.commit().unwrap();
    }
    (root, database)
}

fn credentials(remember: bool) -> SavedLoginCredentials {
    SavedLoginCredentials { identifier: " alice ".into(), password: Some("private password 测试".into()), remember_password: remember }
}

#[test]
fn v33_fresh_database_and_incremental_upgrade() {
    for version in [0, 1, 32] {
        let (_root, database) = fixture(version);
        database.initialize().unwrap();
        assert_eq!(latest_applied_migration(&database.open().unwrap()).unwrap(), 34);
        assert!(database.get_saved_login("https://example.com").unwrap().is_none());
        database.save_saved_login("https://example.com", &credentials(true)).unwrap();
    }
}

#[test]
fn v33_preserves_old_settings_unknown_fields_and_local_server() {
    let (_root, database) = fixture(32);
    let mut settings = v32_settings();
    settings["serverUrl"] = "http://127.0.0.1:8080".into();
    settings["futureField"] = serde_json::json!({"keep": true});
    database.open().unwrap().execute("INSERT INTO kv_store VALUES ('settings', ?1, 1)", [settings.to_string()]).unwrap();
    database.initialize().unwrap();
    let raw: String = database.open().unwrap().query_row("SELECT value FROM kv_store WHERE key = 'settings'", [], |row| row.get(0)).unwrap();
    let mut expected = settings;
    expected["cliControlEnabled"] = true.into();
    expected["cliControlAllowBrowser"] = false.into();
    expected["cliControlAllowRemote"] = false.into();
    assert_eq!(serde_json::from_str::<serde_json::Value>(&raw).unwrap(), expected);
}

#[test]
fn v33_normalizes_settings_and_is_idempotent() {
    let (_root, database) = fixture(32);
    let mut settings = v32_settings();
    settings["serverUrl"] = " HTTPS://Example.COM/Path/// ".into();
    database.open().unwrap().execute("INSERT INTO kv_store VALUES ('settings', ?1, 1)", [settings.to_string()]).unwrap();
    database.initialize().unwrap();
    assert_eq!(database.load_settings().unwrap().unwrap().server_url, "https://example.com/Path");
    database.save_saved_login("https://example.com", &credentials(true)).unwrap();
    database.open().unwrap().execute("UPDATE schema_migrations SET applied_at = 456 WHERE version = 33", []).unwrap();
    database.initialize().unwrap();
    let marker: i64 = database.open().unwrap().query_row("SELECT applied_at FROM schema_migrations WHERE version = 33", [], |row| row.get(0)).unwrap();
    assert_eq!(marker, 456);
    assert_eq!(database.get_saved_login("https://example.com").unwrap().unwrap().password, credentials(true).password);
}

#[test]
fn v33_preserves_notes_and_attachment_cache_when_server_case_changes() {
    use sha2::{Digest, Sha256};
    let (root, database) = fixture(32);
    let old_scope = "HTTPS://Example.COM\nalice";
    let new_scope = "https://example.com\nalice";
    let old_cache = root.path().join("notes-attachments").join(format!("{:x}", Sha256::digest(old_scope.as_bytes())));
    let new_cache = root.path().join("notes-attachments").join(format!("{:x}", Sha256::digest(new_scope.as_bytes())));
    std::fs::create_dir_all(&old_cache).unwrap();
    std::fs::write(old_cache.join("attachment"), b"attachment data").unwrap();
    let connection = database.open().unwrap();
    connection.execute("INSERT INTO notes (account_scope, id, title, created_at, updated_at) VALUES (?1, 'note', 'keep', 1, 1)", [old_scope]).unwrap();
    connection.execute("INSERT INTO note_attachments (account_scope, id, kind, file_name, created_at) VALUES (?1, 'attachment', 'file', 'file.txt', 1)", [old_scope]).unwrap();
    connection.execute_batch("CREATE TRIGGER reject_v33 BEFORE INSERT ON schema_migrations WHEN NEW.version = 33 BEGIN SELECT RAISE(ABORT, 'reject'); END;").unwrap();
    assert!(database.initialize().is_err());
    let scope: String = connection.query_row("SELECT account_scope FROM notes", [], |row| row.get(0)).unwrap();
    assert_eq!(scope, old_scope);
    assert_eq!(std::fs::read(old_cache.join("attachment")).unwrap(), b"attachment data");
    connection.execute("DROP TRIGGER reject_v33", []).unwrap();
    database.initialize().unwrap();
    for table in ["notes", "note_attachments"] {
        let scope: String = connection.query_row(&format!("SELECT account_scope FROM {table}"), [], |row| row.get(0)).unwrap();
        assert_eq!(scope, new_scope);
    }
    assert_eq!(std::fs::read(new_cache.join("attachment")).unwrap(), b"attachment data");
    database.initialize().unwrap();
}

#[test]
fn v33_rejects_future_version() {
    let (_root, database) = fixture(33);
    database.open().unwrap().execute("INSERT INTO schema_migrations VALUES (35, 'future', 1)", []).unwrap();
    assert!(database.initialize().is_err());
    assert_eq!(latest_applied_migration(&database.open().unwrap()).unwrap(), 35);
}

#[test]
fn v33_rolls_back_schema_settings_and_marker_together() {
    let (_root, database) = fixture(32);
    let mut settings = v32_settings();
    settings["serverUrl"] = " HTTPS://Example.COM/// ".into();
    let connection = database.open().unwrap();
    connection.execute("INSERT INTO kv_store VALUES ('settings', ?1, 1)", [settings.to_string()]).unwrap();
    connection.execute_batch("CREATE TRIGGER reject_v33 BEFORE INSERT ON schema_migrations WHEN NEW.version = 33 BEGIN SELECT RAISE(ABORT, 'reject'); END;").unwrap();
    assert!(database.initialize().is_err());
    assert_eq!(latest_applied_migration(&connection).unwrap(), 32);
    let tables: i64 = connection.query_row("SELECT count(*) FROM sqlite_master WHERE name IN ('saved_logins', 'credential_key')", [], |row| row.get(0)).unwrap();
    assert_eq!(tables, 0);
    let raw: String = connection.query_row("SELECT value FROM kv_store WHERE key = 'settings'", [], |row| row.get(0)).unwrap();
    assert_eq!(serde_json::from_str::<serde_json::Value>(&raw).unwrap(), settings);
}

#[test]
fn v33_rejects_corrupt_settings_and_missing_required_fields() {
    for value in ["{", "{}", "{\"serverUrl\":42}"] {
        let (_root, database) = fixture(32);
        database.open().unwrap().execute("INSERT INTO kv_store VALUES ('settings', ?1, 1)", [value]).unwrap();
        assert!(database.initialize().is_err());
        assert_eq!(latest_applied_migration(&database.open().unwrap()).unwrap(), 32);
    }
}

#[test]
fn save_boundaries_normalize_and_credentials_are_encrypted_and_server_isolated() {
    let (_root, database) = fixture(33);
    let mut settings = AppSettings::new(" /downloads ".into());
    settings.server_url = " HTTPS://Example.COM:443/Path/// ".into();
    database.save_settings(&settings).unwrap();
    assert_eq!(database.load_settings().unwrap().unwrap().server_url, "https://example.com/Path");
    database.save_saved_login(&settings.server_url, &credentials(true)).unwrap();
    let saved = database.get_saved_login("https://example.com/Path").unwrap().unwrap();
    assert_eq!(saved.identifier, "alice");
    assert_eq!(saved.password, credentials(true).password);
    assert!(saved.remember_password);
    assert!(database.get_saved_login("https://other.example").unwrap().is_none());
    assert!(database.get_saved_login("https://example.com/path").unwrap().is_none());
    let encrypted: Vec<u8> = database.open().unwrap().query_row("SELECT password FROM saved_logins", [], |row| row.get(0)).unwrap();
    assert!(!encrypted.windows(8).any(|part| part == b"password"));
    database.save_saved_login(&settings.server_url, &credentials(true)).unwrap();
    let next: Vec<u8> = database.open().unwrap().query_row("SELECT password FROM saved_logins", [], |row| row.get(0)).unwrap();
    assert_ne!(encrypted, next);
    database.save_saved_login(&settings.server_url, &credentials(false)).unwrap();
    let saved = database.get_saved_login(&settings.server_url).unwrap().unwrap();
    assert_eq!(saved.identifier, "alice");
    assert!(saved.password.is_none());
    assert!(!saved.remember_password);
    assert!(database.save_saved_login("ftp://example.com", &credentials(true)).is_err());
    settings.server_url = "ftp://example.com".into();
    assert!(database.save_settings(&settings).is_err());
}

#[test]
fn damaged_ciphertext_wrong_aad_and_lost_key_silently_clear_passwords() {
    for damage in [
        "UPDATE saved_logins SET password = x'00' WHERE server_url = 'https://b.example'",
        "UPDATE saved_logins SET password = (SELECT password FROM saved_logins WHERE server_url = 'https://a.example') WHERE server_url = 'https://b.example'",
        "UPDATE credential_key SET material = x'00'",
    ] {
        let (_root, database) = fixture(33);
        database.save_saved_login("https://a.example", &credentials(true)).unwrap();
        database.save_saved_login("https://b.example", &credentials(true)).unwrap();
        database.open().unwrap().execute(damage, []).unwrap();
        database.initialize().unwrap();
        for _ in 0..2 {
            let saved = database.get_saved_login("https://b.example").unwrap().unwrap();
            assert_eq!(saved.identifier, "alice");
            assert!(saved.password.is_none());
            assert!(!saved.remember_password);
        }
        database.save_saved_login("https://b.example", &credentials(true)).unwrap();
        assert!(database.get_saved_login("https://b.example").unwrap().unwrap().password.is_some());
    }
}

#[test]
fn clear_keeps_identifier_and_does_not_touch_other_servers() {
    let (_root, database) = fixture(33);
    for server in ["https://a.example", "https://b.example"] {
        database.save_saved_login(server, &credentials(true)).unwrap();
    }
    database.clear_saved_login(" HTTPS://A.EXAMPLE/// ").unwrap();
    let saved = database.get_saved_login("https://a.example").unwrap().unwrap();
    assert_eq!(saved.identifier, "alice");
    assert!(saved.password.is_none());
    assert!(database.get_saved_login("https://b.example").unwrap().unwrap().password.is_some());
}
