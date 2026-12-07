use super::*;
use super::transfer_counts_tests::{fixture, seed_old_transfers};

fn names_column_count(database: &Database) -> i64 {
    database.open().unwrap().query_row(
        "SELECT COUNT(*) FROM pragma_table_info('file_transfers') WHERE name = 'top_level_names'",
        [], |row| row.get(0),
    ).unwrap()
}

#[test]
fn v32_initializes_fresh_database_and_upgrades_v31_without_guessing_names() {
    let (_root, fresh) = fixture(0);
    fresh.initialize().unwrap();
    assert_eq!(names_column_count(&fresh), 1);
    assert_eq!(latest_applied_migration(&fresh.open().unwrap()).unwrap(), 32);

    let (_root, database) = fixture(31);
    seed_old_transfers(&database);
    // This v31 fixture was seeded through the old write format; restore its v31 counts.
    database.open().unwrap().execute("UPDATE file_transfers SET file_count = item_count", []).unwrap();
    assert_eq!(names_column_count(&database), 0);
    database.initialize().unwrap();
    let records = database.load_transfers(10).unwrap();
    assert_eq!(records.len(), 5);
    for record in records {
        assert!(record.top_level_names.is_empty());
        assert_eq!(record.file_name, "kept.txt");
        assert_eq!(record.file_count, record.item_count);
        assert_eq!(record.dir_count, 0);
        assert_eq!((record.file_size, record.transferred_bytes, record.created_at, record.updated_at), (123, 42, 11, 22));
        assert_eq!(record.result_json.as_deref(), Some("{\"future\":true}"));
    }
    let connection = database.open().unwrap();
    let preserved: i64 = connection.query_row(
        "SELECT COUNT(*) FROM file_transfers WHERE future_detail = 'preserved' AND top_level_names = '[]'",
        [], |row| row.get(0),
    ).unwrap();
    assert_eq!(preserved, 5);
    let unchanged_markers: i64 = connection.query_row(
        "SELECT COUNT(*) FROM schema_migrations WHERE version <= 31 AND applied_at = 123",
        [], |row| row.get(0),
    ).unwrap();
    assert_eq!(unchanged_markers, 31);
    assert_eq!(latest_applied_migration(&connection).unwrap(), 32);
}

#[test]
fn v32_round_trips_names_and_does_not_rerun_on_restart() {
    let (_root, database) = fixture(30);
    seed_old_transfers(&database);
    database.initialize().unwrap();
    let mut record = database.load_transfer("multi").unwrap().unwrap();
    let names = vec!["文件夹".to_string(), "a\"b.txt".to_string(), "back\\slash".to_string(), "line\nbreak".to_string()];
    record.top_level_names = names.clone();
    database.save_transfer(&record).unwrap();
    record.file_id = "new".into();
    database.save_transfer(&record).unwrap();
    database.open().unwrap().execute("UPDATE schema_migrations SET applied_at = 456 WHERE version = 32", []).unwrap();
    database.initialize().unwrap();
    for id in ["multi", "new"] {
        let loaded = database.load_transfer(id).unwrap().unwrap();
        assert_eq!(loaded.top_level_names, names);
        let mut json = serde_json::to_value(&loaded).unwrap();
        assert_eq!(json["topLevelNames"], serde_json::json!(names));
        json.as_object_mut().unwrap().remove("topLevelNames");
        assert!(serde_json::from_value::<FileTransferRecord>(json).is_err());
        for rows in [database.load_transfers(10).unwrap(), database.load_unfinished_transfers().unwrap()] {
            assert_eq!(rows.iter().find(|row| row.file_id == id).unwrap().top_level_names, names);
        }
    }
    let marker: i64 = database.open().unwrap().query_row(
        "SELECT applied_at FROM schema_migrations WHERE version = 32", [], |row| row.get(0),
    ).unwrap();
    assert_eq!(marker, 456);
}

#[test]
fn v32_rolls_back_column_and_marker_when_marker_insert_fails() {
    let (_root, database) = fixture(31);
    database.open().unwrap().execute_batch(
        "CREATE TRIGGER reject_v32 BEFORE INSERT ON schema_migrations
         WHEN NEW.version = 32 BEGIN SELECT RAISE(ABORT, 'reject v32'); END;",
    ).unwrap();
    assert!(database.initialize().is_err());
    assert_eq!(names_column_count(&database), 0);
    assert_eq!(latest_applied_migration(&database.open().unwrap()).unwrap(), 31);
    database.open().unwrap().execute("DROP TRIGGER reject_v32", []).unwrap();
    database.initialize().unwrap();
    assert_eq!(names_column_count(&database), 1);
}

#[test]
fn v32_validation_failure_rolls_back_and_preserves_corrupt_record_for_diagnosis() {
    let (_root, database) = fixture(31);
    seed_old_transfers(&database);
    database.open().unwrap().execute("UPDATE file_transfers SET file_size = 'corrupt' WHERE file_id = 'single'", []).unwrap();
    assert!(database.initialize().is_err());
    assert_eq!(names_column_count(&database), 0);
    assert_eq!(latest_applied_migration(&database.open().unwrap()).unwrap(), 31);
    let value: String = database.open().unwrap().query_row(
        "SELECT file_size FROM file_transfers WHERE file_id = 'single'", [], |row| row.get(0),
    ).unwrap();
    assert_eq!(value, "corrupt");
}

#[test]
fn current_reads_and_startup_reject_invalid_name_arrays() {
    for invalid in ["{", "{}", "null", "[1]", "[null]", "[\"a\",\"b\"]"] {
        let (_root, database) = fixture(30);
        seed_old_transfers(&database);
        database.initialize().unwrap();
        database.open().unwrap().execute(
            "UPDATE file_transfers SET top_level_names = ?1 WHERE file_id = 'single'", [invalid],
        ).unwrap();
        assert!(database.initialize().is_err(), "{invalid}");
        assert!(database.load_transfer("single").is_err(), "{invalid}");
        assert!(database.load_transfers(10).is_err(), "{invalid}");
        assert!(database.load_unfinished_transfers().is_err(), "{invalid}");
    }
    let (_root, database) = fixture(30);
    seed_old_transfers(&database);
    database.initialize().unwrap();
    let too_many = serde_json::to_string(&vec!["name"; 33]).unwrap();
    database.open().unwrap().execute(
        "UPDATE file_transfers SET item_count = 33, file_count = 33, top_level_names = ?1 WHERE file_id = 'multi'", [too_many],
    ).unwrap();
    assert!(database.initialize().is_err());
    assert!(database.load_transfer("multi").is_err());
}

#[test]
fn save_transfer_checks_name_limits_before_insert_or_update() {
    let (_root, database) = fixture(30);
    seed_old_transfers(&database);
    database.initialize().unwrap();
    let original = database.load_transfer("single").unwrap().unwrap();
    let mut record = original.clone();
    record.top_level_names = vec!["a".into(), "b".into()];
    assert!(database.save_transfer(&record).is_err());
    assert!(database.load_transfer("single").unwrap().unwrap().top_level_names.is_empty());
    record.file_id = "invalid".into();
    record.item_count = 33;
    record.file_count = 33;
    record.top_level_names = vec!["name".into(); 33];
    assert!(database.save_transfer(&record).is_err());
    assert!(database.load_transfer("invalid").unwrap().is_none());
    record.top_level_names.pop();
    database.save_transfer(&record).unwrap();
    assert_eq!(database.load_transfer("invalid").unwrap().unwrap().top_level_names.len(), 32);
}

#[test]
fn startup_rejects_missing_names_and_future_schema_without_migrating() {
    let (_root, database) = fixture(32);
    database.open().unwrap().execute("ALTER TABLE file_transfers DROP COLUMN top_level_names", []).unwrap();
    assert!(database.initialize().is_err());
    assert_eq!(names_column_count(&database), 0);
    let (_root, database) = fixture(31);
    database.open().unwrap().execute(
        "INSERT INTO schema_migrations (version, name, applied_at) VALUES (33, 'future', 789)", [],
    ).unwrap();
    assert!(database.initialize().unwrap_err().to_string().contains("newer than this application supports"));
    assert_eq!(names_column_count(&database), 0);
    assert_eq!(latest_applied_migration(&database.open().unwrap()).unwrap(), 33);
}
