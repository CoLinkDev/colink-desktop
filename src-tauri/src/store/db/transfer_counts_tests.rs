use super::*;
use tempfile::TempDir;

pub(super) fn fixture(version: i64) -> (TempDir, Database) {
    let root = tempfile::tempdir().unwrap();
    let database = Database::new(root.path().join("counts.sqlite"));
    let mut connection = database.open().unwrap();
    connection.execute_batch(
        "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, name TEXT NOT NULL, applied_at INTEGER NOT NULL);",
    ).unwrap();
    for migration in MIGRATIONS.iter().filter(|migration| migration.version <= version) {
        let transaction = connection.transaction().unwrap();
        (migration.run)(&transaction).unwrap();
        transaction.execute(
            "INSERT INTO schema_migrations (version, name, applied_at) VALUES (?1, ?2, 123)",
            params![migration.version, migration.name],
        ).unwrap();
        transaction.commit().unwrap();
    }
    (root, database)
}

pub(super) fn seed_old_transfers(database: &Database) {
    let connection = database.open().unwrap();
    connection.execute("ALTER TABLE file_transfers ADD COLUMN future_detail TEXT", []).unwrap();
    for (id, protocol, count) in [("legacy", "legacy", 1), ("v2", "v2", 1), ("v3", "v3", 1), ("single", "v4", 1), ("multi", "v4", 4)] {
        connection.execute(
            r#"INSERT INTO file_transfers (
                file_id, device_id, direction, file_name, file_size, transferred_bytes,
                total_chunks, status, checksum, route, temp_path, final_path, error,
                created_at, updated_at, protocol, item_count, retry_count, result_json, future_detail
             ) VALUES (?1, 'peer', 'inbound', 'kept.txt', 123, 42, 2, 'receiving', 'none:', 'lan',
                'temp', 'final', 'kept-error', 11, 22, ?2, ?3, 3, '{"future":true}', 'preserved')"#,
            params![id, protocol, count],
        ).unwrap();
    }
}

fn has_count_column(database: &Database) -> bool {
    database.open().unwrap().query_row(
        "SELECT COUNT(*) FROM pragma_table_info('file_transfers') WHERE name IN ('file_count', 'dir_count')",
        [], |row| row.get::<_, i64>(0),
    ).unwrap() != 0
}

#[test]
fn fresh_database_has_required_transfer_counts() {
    let root = tempfile::tempdir().unwrap();
    let database = Database::new(root.path().join("fresh.sqlite"));
    database.initialize().unwrap();
    assert_eq!(latest_applied_migration(&database.open().unwrap()).unwrap(), 32);
    assert!(has_count_column(&database));
    assert!(database.load_transfers(10).unwrap().is_empty());
}

#[test]
fn v31_upgrades_v30_preserving_records_and_unknown_columns() {
    let (_root, database) = fixture(30);
    seed_old_transfers(&database);
    assert!(!has_count_column(&database));
    database.initialize().unwrap();
    assert_eq!(database.load_transfers(10).unwrap().len(), 5);
    for id in ["legacy", "v2", "v3", "single", "multi"] {
        let record = database.load_transfer(id).unwrap().unwrap();
        assert_eq!((record.file_count, record.dir_count), (if id == "multi" { 4 } else { 1 }, 0));
        assert_eq!(record.file_name, "kept.txt");
        assert_eq!((record.file_size, record.transferred_bytes, record.total_chunks), (123, 42, 2));
        assert_eq!((record.created_at, record.updated_at, record.retry_count), (11, 22, 3));
        assert_eq!(record.result_json.as_deref(), Some("{\"future\":true}"));
        assert_eq!(record.error.as_deref(), Some("kept-error"));
        assert_eq!(record.final_path.as_deref(), Some("final"));
        assert_eq!(record.temp_path.as_deref(), Some("temp"));
    }
    let connection = database.open().unwrap();
    let kept: i64 = connection.query_row(
        "SELECT COUNT(*) FROM file_transfers WHERE future_detail = 'preserved'", [], |row| row.get(0),
    ).unwrap();
    assert_eq!(kept, 5);
    let old_markers: i64 = connection.query_row(
        "SELECT COUNT(*) FROM schema_migrations WHERE version <= 30 AND applied_at = 123", [], |row| row.get(0),
    ).unwrap();
    assert_eq!(old_markers, 30);
    assert_eq!(latest_applied_migration(&connection).unwrap(), 32);
}

#[test]
fn v31_restart_does_not_backfill_again_and_all_record_paths_preserve_counts() {
    let (_root, database) = fixture(30);
    seed_old_transfers(&database);
    database.initialize().unwrap();
    let mut record = database.load_transfer("multi").unwrap().unwrap();
    record.file_count = 7;
    record.dir_count = 3;
    database.save_transfer(&record).unwrap();
    database.open().unwrap().execute("UPDATE schema_migrations SET applied_at = 456 WHERE version = 31", []).unwrap();
    database.initialize().unwrap();
    for records in [database.load_transfers(10).unwrap(), database.load_unfinished_transfers().unwrap()] {
        let record = records.iter().find(|record| record.file_id == "multi").unwrap();
        assert_eq!((record.file_count, record.dir_count), (7, 3));
    }
    let record = database.load_transfer("multi").unwrap().unwrap();
    let json = serde_json::to_value(&record).unwrap();
    assert_eq!(json["fileCount"], 7);
    assert_eq!(json["dirCount"], 3);
    for field in ["fileCount", "dirCount"] {
        let mut missing = json.clone();
        missing.as_object_mut().unwrap().remove(field);
        assert!(serde_json::from_value::<FileTransferRecord>(missing).is_err());
    }
    let marker: i64 = database.open().unwrap().query_row(
        "SELECT applied_at FROM schema_migrations WHERE version = 31", [], |row| row.get(0),
    ).unwrap();
    assert_eq!(marker, 456);
}

#[test]
fn save_transfer_rejects_noncanonical_counts_without_overwriting_the_record() {
    let (_root, database) = fixture(30);
    seed_old_transfers(&database);
    database.initialize().unwrap();
    let original = database.load_transfer("multi").unwrap().unwrap();
    for (files, directories) in [(-1, 0), (1, -1), (1, 0), (i64::MAX, 1)] {
        let mut invalid = original.clone();
        invalid.file_count = files;
        invalid.dir_count = directories;
        assert!(database.save_transfer(&invalid).is_err());
        let saved = database.load_transfer("multi").unwrap().unwrap();
        assert_eq!((saved.file_count, saved.dir_count), (4, 0));
    }
}

#[test]
fn v31_rolls_back_columns_and_backfill_when_marker_insert_fails() {
    let (_root, database) = fixture(30);
    seed_old_transfers(&database);
    database.open().unwrap().execute_batch(
        "CREATE TRIGGER reject_v31 BEFORE INSERT ON schema_migrations
         WHEN NEW.version = 31 BEGIN SELECT RAISE(ABORT, 'reject v31'); END;",
    ).unwrap();
    assert!(database.initialize().is_err());
    assert!(!has_count_column(&database));
    assert_eq!(latest_applied_migration(&database.open().unwrap()).unwrap(), 30);
    database.open().unwrap().execute("DROP TRIGGER reject_v31", []).unwrap();
    database.initialize().unwrap();
    assert_eq!(database.load_transfer("multi").unwrap().unwrap().file_count, 4);
}

#[test]
fn v31_rejects_corrupt_old_records_and_rolls_back() {
    for (field, value) in [("file_size", "'corrupt'"), ("item_count", "0"), ("item_count", "-1")] {
        let (_root, database) = fixture(30);
        seed_old_transfers(&database);
        database.open().unwrap().execute(
            &format!("UPDATE file_transfers SET {field} = {value} WHERE file_id = 'multi'"), [],
        ).unwrap();
        assert!(database.initialize().is_err());
        assert!(!has_count_column(&database));
        assert_eq!(latest_applied_migration(&database.open().unwrap()).unwrap(), 30);
    }
}

#[test]
fn startup_rejects_missing_current_fields_and_newer_schema() {
    let (_root, database) = fixture(31);
    database.open().unwrap().execute("ALTER TABLE file_transfers DROP COLUMN file_count", []).unwrap();
    assert!(database.initialize().is_err());
    let (_root, database) = fixture(31);
    database.open().unwrap().execute(
        "INSERT INTO schema_migrations (version, name, applied_at) VALUES (33, 'future', 789)", [],
    ).unwrap();
    assert!(database.initialize().unwrap_err().to_string().contains("newer than this application supports"));
    assert_eq!(latest_applied_migration(&database.open().unwrap()).unwrap(), 33);
}
