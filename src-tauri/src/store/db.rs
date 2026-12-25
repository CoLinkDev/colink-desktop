use std::{path::PathBuf, time::Duration};

mod traffic;
mod credentials;

#[cfg(test)]
mod transfer_counts_tests;

#[cfg(test)]
mod transfer_names_tests;

use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{
    error::{AppError, AppResult},
    models::{
        unix_now, unix_now_millis, AppSettings, DeviceIdentity, DeviceInfo,
        FileTransferRecord, MusicProviderConfig, SessionRecord, TextMessageRecord,
        TrustedPeerKeyRecord,
    },
    music::provider::known_provider,
};

const SETTINGS_KEY: &str = "settings";
const SESSION_KEY: &str = "session";
const DEVICE_IDENTITY_KEY: &str = "device_identity";
const DEVICE_CACHE_KEY: &str = "device_cache";
const LAN_TRUST_KEY: &str = "lan_trust";

type MigrationFn = fn(&Transaction<'_>) -> AppResult<()>;

struct Migration {
    version: i64,
    name: &'static str,
    run: MigrationFn,
}

const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "baseline",
        run: migrate_1_baseline,
    },
    Migration {
        version: 2,
        name: "normalize_kv_records",
        run: migrate_2_normalize_kv_records,
    },
    Migration {
        version: 3,
        name: "add_device_public_key_updated_at",
        run: migrate_3_add_device_public_key_updated_at,
    },
    Migration {
        version: 4,
        name: "move_trusted_peer_keys_to_table",
        run: migrate_4_move_trusted_peer_keys_to_table,
    },
    Migration {
        version: 5,
        name: "migrate_lan_trusts_table_to_trusted_peer_keys",
        run: migrate_5_migrate_lan_trusts_table_to_trusted_peer_keys,
    },
    Migration {
        version: 6,
        name: "rename_lan_trust_device_source",
        run: migrate_6_rename_lan_trust_device_source,
    },
    Migration {
        version: 7,
        name: "add_lan_paired_to_trusted_peer_keys",
        run: migrate_7_add_lan_paired_to_trusted_peer_keys,
    },
    Migration {
        version: 8,
        name: "add_clipboard_sync_setting",
        run: migrate_8_add_clipboard_sync_setting,
    },
    Migration {
        version: 9,
        name: "add_lan_state_to_device_cache",
        run: migrate_9_add_lan_state_to_device_cache,
    },
    Migration {
        version: 10,
        name: "split_trusted_peer_key_sources",
        run: migrate_10_split_trusted_peer_key_sources,
    },
    Migration {
        version: 11,
        name: "add_device_cache_trust_flags",
        run: migrate_11_add_device_cache_trust_flags,
    },
    Migration {
        version: 12,
        name: "add_device_cache_lan_endpoint",
        run: migrate_12_add_device_cache_lan_endpoint,
    },
    Migration {
        version: 13,
        name: "add_music_providers",
        run: migrate_13_add_music_providers,
    },
    Migration {
        version: 14,
        name: "drop_device_identity_secret",
        run: migrate_14_drop_device_identity_secret,
    },
    Migration {
        version: 15,
        name: "drop_always_enabled_settings",
        run: migrate_15_drop_always_enabled_settings,
    },
    Migration {
        version: 16,
        name: "add_session_access_token_refresh_at",
        run: migrate_16_add_session_access_token_refresh_at,
    },
    Migration {
        version: 17,
        name: "add_auto_accept_file_offers_setting",
        run: migrate_17_add_auto_accept_file_offers_setting,
    },
    Migration {
        version: 18,
        name: "drop_app_logs",
        run: migrate_18_drop_app_logs,
    },
    Migration {
        version: 19,
        name: "add_notes",
        run: migrate_19_add_notes,
    },
    Migration {
        version: 20,
        name: "scope_notes_by_account",
        run: migrate_20_scope_notes_by_account,
    },
    Migration {
        version: 21,
        name: "refresh_notes_snapshot_metadata",
        run: migrate_21_refresh_notes_snapshot_metadata,
    },
    Migration {
        version: 22,
        name: "enable_local_notes_scope",
        run: migrate_22_enable_local_notes_scope,
    },
    Migration {
        version: 23,
        name: "allow_pending_duplicate_tag_names",
        run: migrate_23_allow_pending_duplicate_tag_names,
    },
    Migration {
        version: 24,
        name: "drop_clipboard_sync_setting",
        run: migrate_24_drop_clipboard_sync_setting,
    },
    Migration {
        version: 25,
        name: "add_text_delivery_receipts_and_unconfirmed_transfers",
        run: migrate_25_add_text_delivery_receipts,
    },
    Migration {
        version: 26,
        name: "add_file_transfer_v4_session_metadata",
        run: migrate_26_add_file_transfer_v4_session_metadata,
    },
    Migration {
        version: 27,
        name: "add_traffic_monitor",
        run: migrate_27_add_traffic_monitor,
    },
    Migration {
        version: 28,
        name: "add_developer_settings_fields",
        run: migrate_28_add_developer_settings_fields,
    },
    Migration {
        version: 29,
        name: "map_traffic_categories_to_transports",
        run: migrate_29_map_traffic_categories_to_transports,
    },
    Migration {
        version: 30,
        name: "remove_include_message_bodies_setting",
        run: migrate_30_remove_include_message_bodies_setting,
    },
    Migration {
        version: 31,
        name: "add_file_transfer_counts",
        run: migrate_31_add_file_transfer_counts,
    },
    Migration {
        version: 32,
        name: "add_file_transfer_top_level_names",
        run: migrate_32_add_file_transfer_top_level_names,
    },
    Migration {
        version: 33,
        name: "add_server_login_credentials",
        run: credentials::migrate_33,
    },
    Migration {
        version: 34,
        name: "add_cli_control_settings",
        run: migrate_34_add_cli_control_settings,
    },
];

const BASELINE_SCHEMA_SQL: &str = "
CREATE TABLE IF NOT EXISTS kv_store (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS messages (
    message_id TEXT PRIMARY KEY,
    device_id TEXT NOT NULL,
    direction TEXT NOT NULL,
    text TEXT NOT NULL,
    route TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    delivered_at INTEGER
);
CREATE INDEX IF NOT EXISTS idx_messages_device_created_at
    ON messages (device_id, created_at);

CREATE TABLE IF NOT EXISTS file_transfers (
    file_id TEXT PRIMARY KEY,
    device_id TEXT NOT NULL,
    direction TEXT NOT NULL,
    file_name TEXT NOT NULL,
    file_size INTEGER NOT NULL,
    transferred_bytes INTEGER NOT NULL,
    total_chunks INTEGER NOT NULL,
    status TEXT NOT NULL,
    checksum TEXT NOT NULL,
    route TEXT NOT NULL,
    temp_path TEXT,
    final_path TEXT,
    error TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_file_transfers_device_updated_at
    ON file_transfers (device_id, updated_at);

";

const TRUSTED_PEER_KEYS_SCHEMA_SQL: &str = "
CREATE TABLE IF NOT EXISTS trusted_peer_keys (
    device_id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    public_key TEXT NOT NULL,
    key_updated_at INTEGER NOT NULL,
    trusted_by_lan INTEGER NOT NULL DEFAULT 0,
    trusted_by_cloud INTEGER NOT NULL DEFAULT 0
);
";

const MUSIC_PROVIDERS_SCHEMA_SQL: &str = "
CREATE TABLE IF NOT EXISTS music_providers (
    id TEXT PRIMARY KEY,
    enabled INTEGER NOT NULL DEFAULT 1,
    priority INTEGER NOT NULL DEFAULT 0
);
";

pub(crate) const NOTES_SCHEMA_SQL: &str = "
CREATE TABLE IF NOT EXISTS notes (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL DEFAULT '',
    markdown TEXT NOT NULL DEFAULT '',
    tag_ids TEXT NOT NULL DEFAULT '[]',
    attachment_ids TEXT NOT NULL DEFAULT '[]',
    revision INTEGER NOT NULL DEFAULT 0,
    base_revision INTEGER NOT NULL DEFAULT 0,
    ancestor_revision INTEGER NOT NULL DEFAULT 0,
    sync_state TEXT NOT NULL DEFAULT 'pending',
    conflict_kind TEXT,
    conflict_title TEXT,
    conflict_markdown TEXT,
    conflict_tag_ids TEXT,
    conflict_attachment_ids TEXT,
    conflict_revision INTEGER,
    ancestor_title TEXT,
    ancestor_markdown TEXT,
    ancestor_tag_ids TEXT,
    ancestor_attachment_ids TEXT,
    deleted INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_notes_updated_at ON notes (updated_at DESC, id ASC);

CREATE TABLE IF NOT EXISTS note_tags (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    name_normalized TEXT NOT NULL,
    revision INTEGER NOT NULL DEFAULT 0,
    base_revision INTEGER NOT NULL DEFAULT 0,
    sync_state TEXT NOT NULL DEFAULT 'pending',
    deleted INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_note_tags_name_normalized
    ON note_tags (name_normalized) WHERE deleted = 0;

CREATE TABLE IF NOT EXISTS note_attachments (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    file_name TEXT NOT NULL,
    media_type TEXT NOT NULL DEFAULT '',
    size INTEGER NOT NULL DEFAULT 0,
    sha256 TEXT NOT NULL DEFAULT '',
    sync_state TEXT NOT NULL DEFAULT 'pending',
    deleted INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
);
";

const TIMESTAMP_SECONDS_CUTOFF: i64 = 10_000_000_000;

#[derive(Clone)]
pub struct Database {
    path: PathBuf,
}

impl Database {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn initialize(&self) -> AppResult<()> {
        let mut connection = self.open()?;
        let journal_mode: String =
            connection.query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))?;
        if !journal_mode.eq_ignore_ascii_case("wal") {
            tracing::warn!(journal_mode, "sqlite failed to enable WAL journal mode");
        }
        run_migrations(&mut connection)?;
        validate_transfer_records(&connection)?;
        // Validate the latest strict model on every startup, without read-time repair.
        self.load_settings()?;
        Ok(())
    }

    pub fn ensure_settings(&self, default_settings: AppSettings) -> AppResult<AppSettings> {
        if let Some(settings) = self.load_settings()? {
            return Ok(settings);
        }

        self.save_settings(&default_settings)?;
        Ok(default_settings)
    }

    pub fn load_settings(&self) -> AppResult<Option<AppSettings>> {
        self.load_record(SETTINGS_KEY)
    }

    pub fn save_settings(&self, settings: &AppSettings) -> AppResult<()> {
        self.save_record(SETTINGS_KEY, &settings.clone().normalize()?)
    }

    pub fn insert_traffic_events(
        &self,
        events: &[crate::developer::TrafficEvent],
    ) -> AppResult<()> {
        if events.is_empty() {
            return Ok(());
        }
        let mut connection = self.open()?;
        let transaction = connection.transaction()?;
        {
            let mut statement = transaction.prepare(
                "INSERT INTO traffic_events
                 (created_at, direction, category, peer_device_id, peer_name, route, kind,
                  size_bytes, status, duration_ms, attempt, correlation_id, session_id, detail, body)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )?;
            for event in events {
                statement.execute(params![
                    event.created_at,
                    event.direction,
                    event.category,
                    event.peer_device_id,
                    event.peer_name,
                    event.route,
                    event.kind,
                    event.size_bytes,
                    event.status,
                    event.duration_ms,
                    event.attempt,
                    event.correlation_id,
                    event.session_id,
                    event.detail,
                    event.body,
                ])?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    pub fn count_traffic_events(&self) -> AppResult<i64> {
        self.open()?.query_row("SELECT COUNT(*) FROM traffic_events", [], |row| row.get(0)).map_err(Into::into)
    }

    pub fn clear_traffic_events(&self) -> AppResult<()> {
        self.open()?.execute("DELETE FROM traffic_events", [])?;
        Ok(())
    }

    pub fn trim_traffic_events(&self, now_ms: i64) -> AppResult<()> {
        let connection = self.open()?;
        connection.execute(
            "DELETE FROM traffic_events WHERE created_at < ?",
            [now_ms.saturating_sub(7 * 24 * 60 * 60 * 1000)],
        )?;
        connection.execute(
            "DELETE FROM traffic_events WHERE id NOT IN
             (SELECT id FROM traffic_events ORDER BY created_at DESC, id DESC LIMIT 50000)",
            [],
        )?;
        Ok(())
    }

    pub fn load_session(&self) -> AppResult<Option<SessionRecord>> {
        self.load_record(SESSION_KEY)
    }

    pub fn save_session(&self, session: &SessionRecord) -> AppResult<()> {
        self.save_record(SESSION_KEY, session)
    }

    pub fn clear_session(&self) -> AppResult<()> {
        self.delete_record(SESSION_KEY)
    }

    pub fn load_device_identity(&self) -> AppResult<Option<DeviceIdentity>> {
        self.load_record(DEVICE_IDENTITY_KEY)
    }

    pub fn save_device_identity(&self, identity: &DeviceIdentity) -> AppResult<()> {
        self.save_record(DEVICE_IDENTITY_KEY, &identity.clone().normalize())
    }

    pub fn load_cached_devices(&self) -> AppResult<Vec<DeviceInfo>> {
        Ok(self.load_record(DEVICE_CACHE_KEY)?.unwrap_or_default())
    }

    pub fn save_cached_devices(&self, devices: &[DeviceInfo]) -> AppResult<()> {
        self.save_record(DEVICE_CACHE_KEY, devices)
    }

    pub fn clear_cached_devices(&self) -> AppResult<()> {
        self.delete_record(DEVICE_CACHE_KEY)
    }

    pub fn load_trusted_peer_keys(&self) -> AppResult<Vec<TrustedPeerKeyRecord>> {
        let connection = self.open()?;
        load_trusted_peer_keys_from_connection(&connection)
    }

    pub fn save_trusted_peer_keys(&self, records: &[TrustedPeerKeyRecord]) -> AppResult<()> {
        let mut connection = self.open()?;
        let transaction = connection.transaction()?;
        transaction.execute("DELETE FROM trusted_peer_keys", [])?;
        for record in records {
            upsert_trusted_peer_key_row_in_transaction(&transaction, record)?;
        }
        transaction.commit()?;
        Ok(())
    }

    pub fn load_music_providers(&self) -> AppResult<Vec<MusicProviderConfig>> {
        let connection = self.open()?;
        let mut statement = connection.prepare(
            "
            SELECT id, enabled, priority
            FROM music_providers
            ORDER BY priority ASC, id ASC
            ",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(MusicProviderConfig {
                id: row.get(0)?,
                enabled: row.get::<_, bool>(1)?,
                priority: row.get(2)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn save_music_providers(&self, providers: &[MusicProviderConfig]) -> AppResult<()> {
        let providers = canonicalize_music_providers(providers);
        let mut connection = self.open()?;
        let transaction = connection.transaction()?;
        transaction.execute("DELETE FROM music_providers", [])?;
        for provider in providers {
            transaction.execute(
                "
                INSERT INTO music_providers (id, enabled, priority)
                VALUES (?1, ?2, ?3)
                ",
                params![provider.id, provider.enabled, provider.priority],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    pub fn upsert_trusted_peer_key(&self, record: TrustedPeerKeyRecord) -> AppResult<()> {
        let connection = self.open()?;
        upsert_trusted_peer_key_row(&connection, &record)
    }

    pub fn clear_lan_pairing(&self, device_id: &str) -> AppResult<()> {
        let connection = self.open()?;
        connection.execute(
            "UPDATE trusted_peer_keys SET trusted_by_lan = 0 WHERE device_id = ?1",
            params![device_id],
        )?;
        Ok(())
    }

    pub fn clear_cloud_trust(&self) -> AppResult<()> {
        let connection = self.open()?;
        connection.execute("UPDATE trusted_peer_keys SET trusted_by_cloud = 0", [])?;
        connection.execute(
            "DELETE FROM trusted_peer_keys WHERE trusted_by_lan = 0 AND trusted_by_cloud = 0",
            [],
        )?;
        Ok(())
    }

    pub fn clear_device_cloud_trust(&self, device_id: &str) -> AppResult<()> {
        let mut connection = self.open()?;
        let transaction = connection.transaction()?;
        transaction.execute(
            "UPDATE trusted_peer_keys SET trusted_by_cloud = 0 WHERE device_id = ?1",
            params![device_id],
        )?;
        transaction.execute(
            "DELETE FROM trusted_peer_keys WHERE device_id = ?1 AND trusted_by_lan = 0 AND trusted_by_cloud = 0",
            params![device_id],
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub fn ensure_trusted_peer_keys_for_devices(
        &self,
        devices: &[DeviceInfo],
        local_device_id: Option<&str>,
    ) -> AppResult<()> {
        let mut records = self.load_trusted_peer_keys()?;
        let now = unix_now_millis();
        let mut changed = false;
        let mut cloud_device_ids = Vec::new();

        for device in devices {
            if local_device_id == Some(device.device_id.as_str()) {
                continue;
            }
            if device.public_key.trim().is_empty() {
                continue;
            }
            cloud_device_ids.push(device.device_id.as_str());

            if let Some(record) = records
                .iter_mut()
                .find(|record| record.device_id == device.device_id)
            {
                let key_differs = record.public_key != device.public_key;
                let cloud_timestamp_newer = device
                    .public_key_updated_at
                    .is_some_and(|updated_at| updated_at > record.key_updated_at);
                let accept_cloud_key = key_differs && cloud_timestamp_newer;

                if accept_cloud_key {
                    record.public_key = device.public_key.clone();
                    record.key_updated_at = device
                        .public_key_updated_at
                        .unwrap_or(record.key_updated_at);
                    record.trusted_by_lan = false;
                    record.trusted_by_cloud = true;
                    changed = true;
                } else if !key_differs {
                    if let Some(updated_at) = device.public_key_updated_at {
                        if updated_at > record.key_updated_at {
                            record.key_updated_at = updated_at;
                            changed = true;
                        }
                    }
                    if !record.trusted_by_cloud {
                        record.trusted_by_cloud = true;
                        changed = true;
                    }
                } else if record.trusted_by_cloud {
                    record.trusted_by_cloud = false;
                    changed = true;
                }

                if record.name != device.name {
                    record.name = device.name.clone();
                    changed = true;
                }
            } else {
                records.push(TrustedPeerKeyRecord {
                    device_id: device.device_id.clone(),
                    name: device.name.clone(),
                    public_key: device.public_key.clone(),
                    key_updated_at: device.public_key_updated_at.unwrap_or(now),
                    trusted_by_lan: false,
                    trusted_by_cloud: true,
                });
                changed = true;
            }
        }

        for record in records.iter_mut() {
            if local_device_id == Some(record.device_id.as_str()) {
                continue;
            }
            if record.trusted_by_cloud && !cloud_device_ids.contains(&record.device_id.as_str()) {
                record.trusted_by_cloud = false;
                changed = true;
            }
        }

        if changed {
            self.save_trusted_peer_keys(&records)?;
        }

        Ok(())
    }

    pub fn load_messages(&self, limit: usize) -> AppResult<Vec<TextMessageRecord>> {
        let connection = self.open()?;
        let mut statement = connection.prepare(
            "
            SELECT
                message_id,
                device_id,
                direction,
                text,
                route,
                created_at,
                delivered_at
            FROM messages
            ORDER BY created_at ASC
            LIMIT ?1
            ",
        )?;

        let rows = statement.query_map(params![limit as i64], |row| {
            Ok(TextMessageRecord {
                message_id: row.get(0)?,
                device_id: row.get(1)?,
                direction: row.get(2)?,
                text: row.get(3)?,
                route: row.get(4)?,
                created_at: row.get(5)?,
                delivered_at: row.get(6)?,
            })
        })?;

        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// The newest `limit` messages, optionally of one device and after `since` (Unix
    /// milliseconds), returned oldest first.
    pub fn load_recent_messages(
        &self,
        device_id: Option<&str>,
        since: Option<i64>,
        limit: usize,
    ) -> AppResult<Vec<TextMessageRecord>> {
        let connection = self.open()?;
        let mut statement = connection.prepare(
            "
            SELECT
                message_id,
                device_id,
                direction,
                text,
                route,
                created_at,
                delivered_at
            FROM messages
            WHERE (?1 IS NULL OR device_id = ?1) AND (?2 IS NULL OR created_at > ?2)
            ORDER BY created_at DESC
            LIMIT ?3
            ",
        )?;
        let rows = statement.query_map(params![device_id, since, limit as i64], |row| {
            Ok(TextMessageRecord {
                message_id: row.get(0)?,
                device_id: row.get(1)?,
                direction: row.get(2)?,
                text: row.get(3)?,
                route: row.get(4)?,
                created_at: row.get(5)?,
                delivered_at: row.get(6)?,
            })
        })?;
        let mut messages = rows.collect::<Result<Vec<_>, _>>()?;
        messages.reverse();
        Ok(messages)
    }

    pub fn save_message(&self, message: &TextMessageRecord) -> AppResult<()> {
        let connection = self.open()?;
        connection.execute(
            "
            INSERT INTO messages (
                message_id,
                device_id,
                direction,
                text,
                route,
                created_at,
                delivered_at
            )
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
            ON CONFLICT(message_id) DO UPDATE SET
                device_id = excluded.device_id,
                direction = excluded.direction,
                text = excluded.text,
                route = excluded.route,
                created_at = excluded.created_at,
                delivered_at = COALESCE(excluded.delivered_at, messages.delivered_at)
            ",
            params![
                message.message_id,
                message.device_id,
                message.direction,
                message.text,
                message.route,
                message.created_at,
                message.delivered_at
            ],
        )?;
        Ok(())
    }

    pub fn save_message_if_absent(&self, message: &TextMessageRecord) -> AppResult<bool> {
        let connection = self.open()?;
        let inserted = connection.execute(
            "
            INSERT OR IGNORE INTO messages (
                message_id,
                device_id,
                direction,
                text,
                route,
                created_at,
                delivered_at
            )
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
            ",
            params![
                message.message_id,
                message.device_id,
                message.direction,
                message.text,
                message.route,
                message.created_at,
                message.delivered_at
            ],
        )?;
        Ok(inserted == 1)
    }

    pub fn mark_outbound_message_delivered(
        &self,
        message_id: &str,
        device_id: &str,
        delivered_at: i64,
    ) -> AppResult<bool> {
        let connection = self.open()?;
        let updated = connection.execute(
            "
            UPDATE messages
            SET delivered_at = ?3
            WHERE message_id = ?1
              AND device_id = ?2
              AND direction = 'outbound'
              AND delivered_at IS NULL
            ",
            params![message_id, device_id, delivered_at],
        )?;
        Ok(updated == 1)
    }

    pub fn load_transfers(&self, limit: usize) -> AppResult<Vec<FileTransferRecord>> {
        let connection = self.open()?;
        let mut statement = connection.prepare(
            "
            SELECT
                file_id,
                device_id,
                direction,
                file_name,
                file_size,
                transferred_bytes,
                total_chunks,
                status,
                checksum,
                route,
                temp_path,
                final_path,
                error,
                protocol,
                item_count,
                retry_count,
                result_json,
                created_at,
                updated_at,
                file_count,
                dir_count,
                top_level_names
            FROM file_transfers
            ORDER BY updated_at DESC
            LIMIT ?1
            ",
        )?;

        let rows = statement.query_map(params![limit as i64], map_file_transfer_row)?;

        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// The `limit` most recently updated transfers, optionally of one device.
    pub fn load_recent_transfers(
        &self,
        device_id: Option<&str>,
        limit: usize,
    ) -> AppResult<Vec<FileTransferRecord>> {
        let connection = self.open()?;
        let mut statement = connection.prepare(
            "
            SELECT
                file_id,
                device_id,
                direction,
                file_name,
                file_size,
                transferred_bytes,
                total_chunks,
                status,
                checksum,
                route,
                temp_path,
                final_path,
                error,
                protocol,
                item_count,
                retry_count,
                result_json,
                created_at,
                updated_at,
                file_count,
                dir_count,
                top_level_names
            FROM file_transfers
            WHERE ?1 IS NULL OR device_id = ?1
            ORDER BY updated_at DESC
            LIMIT ?2
            ",
        )?;
        let rows = statement.query_map(params![device_id, limit as i64], map_file_transfer_row)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn clear_transfers(&self) -> AppResult<()> {
        let connection = self.open()?;
        connection.execute(
            "DELETE FROM file_transfers WHERE status NOT IN ('pending', 'offered', 'sending', 'receiving')",
            [],
        )?;
        Ok(())
    }

    pub fn load_transfer(&self, file_id: &str) -> AppResult<Option<FileTransferRecord>> {
        let connection = self.open()?;
        connection
            .query_row(
                "
                SELECT
                    file_id,
                    device_id,
                    direction,
                    file_name,
                    file_size,
                    transferred_bytes,
                    total_chunks,
                    status,
                    checksum,
                    route,
                    temp_path,
                    final_path,
                    error,
                    protocol,
                    item_count,
                    retry_count,
                    result_json,
                    created_at,
                    updated_at,
                    file_count,
                    dir_count,
                    top_level_names
                FROM file_transfers
                WHERE file_id = ?1
                ",
                params![file_id],
                map_file_transfer_row,
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn save_transfer(&self, transfer: &FileTransferRecord) -> AppResult<()> {
        validate_transfer_counts(transfer)?;
        let connection = self.open()?;
        connection.execute(
            "
            INSERT INTO file_transfers (
                file_id,
                device_id,
                direction,
                file_name,
                file_size,
                transferred_bytes,
                total_chunks,
                status,
                checksum,
                route,
                temp_path,
                final_path,
                error,
                protocol,
                item_count,
                retry_count,
                result_json,
                created_at,
                updated_at,
                file_count,
                dir_count,
                top_level_names
            )
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22)
            ON CONFLICT(file_id) DO UPDATE SET
                device_id = excluded.device_id,
                direction = excluded.direction,
                file_name = excluded.file_name,
                file_size = excluded.file_size,
                transferred_bytes = excluded.transferred_bytes,
                total_chunks = excluded.total_chunks,
                status = excluded.status,
                checksum = excluded.checksum,
                route = excluded.route,
                temp_path = excluded.temp_path,
                final_path = excluded.final_path,
                error = excluded.error,
                protocol = excluded.protocol,
                item_count = excluded.item_count,
                file_count = excluded.file_count,
                dir_count = excluded.dir_count,
                top_level_names = excluded.top_level_names,
                retry_count = excluded.retry_count,
                result_json = excluded.result_json,
                created_at = excluded.created_at,
                updated_at = excluded.updated_at
            ",
            params![
                transfer.file_id,
                transfer.device_id,
                transfer.direction,
                transfer.file_name,
                transfer.file_size,
                transfer.transferred_bytes,
                transfer.total_chunks,
                transfer.status,
                transfer.checksum,
                transfer.route,
                transfer.temp_path,
                transfer.final_path,
                transfer.error,
                transfer.protocol,
                transfer.item_count,
                transfer.retry_count,
                transfer.result_json,
                transfer.created_at,
                transfer.updated_at,
                transfer.file_count,
                transfer.dir_count,
                serde_json::to_string(&transfer.top_level_names)?
            ],
        )?;
        Ok(())
    }

    /// Advances an active transfer without allowing late progress callbacks to revive a terminal state.
    pub fn update_active_transfer_progress(
        &self,
        file_id: &str,
        transferred_bytes: i64,
        updated_at: i64,
    ) -> AppResult<bool> {
        let connection = self.open()?;
        let changed = connection.execute(
            "
            UPDATE file_transfers
            SET transferred_bytes = ?2,
                updated_at = ?3
            WHERE file_id = ?1
              AND status IN ('sending', 'receiving')
              AND transferred_bytes < ?2
            ",
            params![file_id, transferred_bytes, updated_at],
        )?;
        Ok(changed == 1)
    }

    pub fn load_unfinished_transfers(&self) -> AppResult<Vec<FileTransferRecord>> {
        let connection = self.open()?;
        let mut statement = connection.prepare(
            "
            SELECT
                file_id,
                device_id,
                direction,
                file_name,
                file_size,
                transferred_bytes,
                total_chunks,
                status,
                checksum,
                route,
                temp_path,
                final_path,
                error,
                protocol,
                item_count,
                retry_count,
                result_json,
                created_at,
                updated_at,
                file_count,
                dir_count,
                top_level_names
            FROM file_transfers
            WHERE status IN ('pending', 'offered', 'sending', 'receiving')
            ORDER BY updated_at DESC
            ",
        )?;

        let rows = statement.query_map([], map_file_transfer_row)?;

        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub(crate) fn open(&self) -> AppResult<Connection> {
        let connection = Connection::open(&self.path)?;
        connection.busy_timeout(Duration::from_secs(5))?;
        Ok(connection)
    }

    pub(crate) fn load_plain_kv(&self, key: &str) -> AppResult<Option<String>> {
        let connection = self.open()?;
        let value: Option<String> = connection
            .query_row(
                "SELECT value FROM kv_store WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()?;
        Ok(value)
    }

    #[cfg(test)]
    pub(crate) fn save_plain_kv(&self, key: &str, value: &str) -> AppResult<()> {
        let connection = self.open()?;
        connection.execute(
            "
            INSERT INTO kv_store (key, value, updated_at)
            VALUES (?1, ?2, ?3)
            ON CONFLICT(key) DO UPDATE SET
                value = excluded.value,
                updated_at = excluded.updated_at
            ",
            params![key, value, unix_now()],
        )?;
        Ok(())
    }

    pub(crate) fn delete_plain_kv(&self, key: &str) -> AppResult<()> {
        let connection = self.open()?;
        connection.execute("DELETE FROM kv_store WHERE key = ?1", params![key])?;
        Ok(())
    }

    fn load_record<T>(&self, key: &str) -> AppResult<Option<T>>
    where
        T: DeserializeOwned,
    {
        let connection = self.open()?;
        let value: Option<String> = connection
            .query_row(
                "SELECT value FROM kv_store WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()?;

        value
            .map(|json| serde_json::from_str(&json))
            .transpose()
            .map_err(Into::into)
    }

    fn save_record<T>(&self, key: &str, value: &T) -> AppResult<()>
    where
        T: Serialize + ?Sized,
    {
        let connection = self.open()?;
        let json = serde_json::to_string(value)?;
        connection.execute(
            "
            INSERT INTO kv_store (key, value, updated_at)
            VALUES (?1, ?2, ?3)
            ON CONFLICT(key)
            DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at
            ",
            params![key, json, unix_now()],
        )?;
        Ok(())
    }

    fn delete_record(&self, key: &str) -> AppResult<()> {
        let connection = self.open()?;
        connection.execute("DELETE FROM kv_store WHERE key = ?1", params![key])?;
        Ok(())
    }
}

fn validate_transfer_records(connection: &Connection) -> AppResult<()> {
    let mut statement = connection.prepare(
        "SELECT file_id, device_id, direction, file_name, file_size, transferred_bytes,
                total_chunks, status, checksum, route, temp_path, final_path, error,
                protocol, item_count, retry_count, result_json, created_at, updated_at,
                file_count, dir_count, top_level_names FROM file_transfers",
    )?;
    for record in statement.query_map([], map_file_transfer_row)? {
        validate_transfer_counts(&record?)?;
    }
    Ok(())
}

fn validate_transfer_counts(record: &FileTransferRecord) -> AppResult<()> {
    if record.item_count < 1 || record.file_count < 0 || record.dir_count < 0
        || record.file_count.checked_add(record.dir_count).is_none_or(|total| total < record.item_count)
    {
        return Err(AppError::message("invalid persisted transfer counts"));
    }
    if record.top_level_names.len() > 32 || record.top_level_names.len() as i64 > record.item_count {
        return Err(AppError::message("invalid persisted transfer names"));
    }
    Ok(())
}

fn map_file_transfer_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<FileTransferRecord> {
    let record = FileTransferRecord {
        file_id: row.get(0)?,
        device_id: row.get(1)?,
        direction: row.get(2)?,
        file_name: row.get(3)?,
        file_size: row.get(4)?,
        transferred_bytes: row.get(5)?,
        total_chunks: row.get(6)?,
        status: row.get(7)?,
        checksum: row.get(8)?,
        route: row.get(9)?,
        temp_path: row.get(10)?,
        final_path: row.get(11)?,
        error: row.get(12)?,
        protocol: row.get(13)?,
        item_count: row.get(14)?,
        retry_count: row.get(15)?,
        result_json: row.get(16)?,
        created_at: row.get(17)?,
        updated_at: row.get(18)?,
        file_count: row.get(19)?,
        dir_count: row.get(20)?,
        top_level_names: serde_json::from_str::<Vec<String>>(&row.get::<_, String>(21)?).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(21, rusqlite::types::Type::Text, Box::new(error))
        })?,
    };
    validate_transfer_counts(&record).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(21, rusqlite::types::Type::Text, Box::new(error))
    })?;
    Ok(record)
}

fn load_trusted_peer_keys_from_connection(
    connection: &Connection,
) -> AppResult<Vec<TrustedPeerKeyRecord>> {
    let mut statement = connection.prepare(
        "
        SELECT device_id, name, public_key, key_updated_at, trusted_by_lan, trusted_by_cloud
        FROM trusted_peer_keys
        ORDER BY name COLLATE NOCASE ASC, device_id ASC
        ",
    )?;
    let rows = statement.query_map([], map_trusted_peer_key_row)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
}

fn load_trusted_peer_keys_from_transaction(
    transaction: &Transaction<'_>,
) -> AppResult<Vec<TrustedPeerKeyRecord>> {
    let mut statement = transaction.prepare(
        "
        SELECT device_id, name, public_key, key_updated_at, trusted_by_lan, trusted_by_cloud
        FROM trusted_peer_keys
        ORDER BY name COLLATE NOCASE ASC, device_id ASC
        ",
    )?;
    let rows = statement.query_map([], map_trusted_peer_key_row)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
}

fn map_trusted_peer_key_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<TrustedPeerKeyRecord> {
    Ok(TrustedPeerKeyRecord {
        device_id: row.get(0)?,
        name: row.get(1)?,
        public_key: row.get(2)?,
        key_updated_at: row.get(3)?,
        trusted_by_lan: row.get(4)?,
        trusted_by_cloud: row.get(5)?,
    })
}

fn upsert_trusted_peer_key_row(
    connection: &Connection,
    record: &TrustedPeerKeyRecord,
) -> AppResult<()> {
    connection.execute(
        "
        INSERT INTO trusted_peer_keys (device_id, name, public_key, key_updated_at, trusted_by_lan, trusted_by_cloud)
        VALUES (?1, ?2, ?3, ?4, ?5, ?6)
        ON CONFLICT(device_id) DO UPDATE SET
            name = excluded.name,
            public_key = excluded.public_key,
            key_updated_at = excluded.key_updated_at,
            trusted_by_lan = excluded.trusted_by_lan,
            trusted_by_cloud = excluded.trusted_by_cloud
        ",
        params![
            record.device_id.trim(),
            record.name.trim(),
            record.public_key.trim(),
            normalize_timestamp_millis(record.key_updated_at),
            record.trusted_by_lan,
            record.trusted_by_cloud,
        ],
    )?;
    Ok(())
}

fn upsert_trusted_peer_key_row_in_transaction(
    transaction: &Transaction<'_>,
    record: &TrustedPeerKeyRecord,
) -> AppResult<()> {
    transaction.execute(
        "
        INSERT INTO trusted_peer_keys (device_id, name, public_key, key_updated_at, trusted_by_lan, trusted_by_cloud)
        VALUES (?1, ?2, ?3, ?4, ?5, ?6)
        ON CONFLICT(device_id) DO UPDATE SET
            name = excluded.name,
            public_key = excluded.public_key,
            key_updated_at = excluded.key_updated_at,
            trusted_by_lan = excluded.trusted_by_lan,
            trusted_by_cloud = excluded.trusted_by_cloud
        ",
        params![
            record.device_id.trim(),
            record.name.trim(),
            record.public_key.trim(),
            normalize_timestamp_millis(record.key_updated_at),
            record.trusted_by_lan,
            record.trusted_by_cloud,
        ],
    )?;
    Ok(())
}

fn run_migrations(connection: &mut Connection) -> AppResult<()> {
    connection.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS schema_migrations (
            version INTEGER PRIMARY KEY,
            name TEXT NOT NULL,
            applied_at INTEGER NOT NULL
        );
        ",
    )?;

    let latest_applied = latest_applied_migration(connection)?;
    let latest_known = MIGRATIONS
        .last()
        .map(|migration| migration.version)
        .unwrap_or(0);
    if latest_applied > latest_known {
        return Err(AppError::message(format!(
            "database schema version {latest_applied} is newer than this application supports ({latest_known})"
        )));
    }

    for migration in MIGRATIONS
        .iter()
        .filter(|migration| migration.version > latest_applied)
    {
        let transaction = connection.transaction()?;
        (migration.run)(&transaction)?;
        transaction.execute(
            "
            INSERT INTO schema_migrations (version, name, applied_at)
            VALUES (?1, ?2, ?3)
            ",
            params![migration.version, migration.name, unix_now()],
        )?;
        transaction.commit()?;
    }

    Ok(())
}

fn latest_applied_migration(connection: &Connection) -> AppResult<i64> {
    connection
        .query_row(
            "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
            [],
            |row| row.get(0),
        )
        .map_err(Into::into)
}

fn table_exists(connection: &Transaction<'_>, table_name: &str) -> AppResult<bool> {
    let count: i64 = connection.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
        params![table_name],
        |row| row.get(0),
    )?;
    Ok(count > 0)
}

fn table_has_column(
    connection: &Transaction<'_>,
    table_name: &str,
    column_name: &str,
) -> AppResult<bool> {
    let mut statement = connection.prepare(&format!("PRAGMA table_info({table_name})"))?;
    let columns = statement
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(columns.iter().any(|column| column == column_name))
}

fn migrate_1_baseline(transaction: &Transaction<'_>) -> AppResult<()> {
    transaction.execute_batch(BASELINE_SCHEMA_SQL)?;
    Ok(())
}

fn migrate_2_normalize_kv_records(transaction: &Transaction<'_>) -> AppResult<()> {
    migrate_json_record(
        transaction,
        SETTINGS_KEY,
        normalize_settings_before_clipboard_json,
    )?;
    migrate_json_record(transaction, SESSION_KEY, normalize_session_json)?;
    migrate_json_record(
        transaction,
        DEVICE_IDENTITY_KEY,
        normalize_device_identity_json,
    )?;
    migrate_json_record(transaction, DEVICE_CACHE_KEY, normalize_device_cache_json)
}

fn migrate_3_add_device_public_key_updated_at(transaction: &Transaction<'_>) -> AppResult<()> {
    migrate_json_record(transaction, DEVICE_CACHE_KEY, normalize_device_cache_json)
}

fn migrate_4_move_trusted_peer_keys_to_table(transaction: &Transaction<'_>) -> AppResult<()> {
    transaction.execute_batch(TRUSTED_PEER_KEYS_SCHEMA_SQL)?;

    let Some(raw) = transaction
        .query_row(
            "SELECT value FROM kv_store WHERE key = ?1",
            params![LAN_TRUST_KEY],
            |row| row.get::<_, String>(0),
        )
        .optional()?
    else {
        return Ok(());
    };

    let trusts = normalize_legacy_lan_trust_json(serde_json::from_str(&raw)?)?;
    for record in trusts {
        upsert_trusted_peer_key_row_in_transaction(transaction, &record)?;
    }

    transaction.execute(
        "DELETE FROM kv_store WHERE key = ?1",
        params![LAN_TRUST_KEY],
    )?;
    let _ = load_trusted_peer_keys_from_transaction(transaction)?;
    Ok(())
}

fn migrate_5_migrate_lan_trusts_table_to_trusted_peer_keys(
    transaction: &Transaction<'_>,
) -> AppResult<()> {
    transaction.execute_batch(TRUSTED_PEER_KEYS_SCHEMA_SQL)?;
    if !table_exists(transaction, "lan_trusts")? {
        return Ok(());
    }

    let mut statement = transaction.prepare(
        "
        SELECT device_id, name, public_key, trusted_at
        FROM lan_trusts
        ORDER BY name COLLATE NOCASE ASC, device_id ASC
        ",
    )?;
    let records = statement
        .query_map([], |row| {
            let trusted_at = normalize_timestamp_millis(row.get::<_, i64>(3)?);
            Ok(TrustedPeerKeyRecord {
                device_id: row.get(0)?,
                name: row.get(1)?,
                public_key: row.get(2)?,
                key_updated_at: trusted_at,
                trusted_by_lan: true,
                trusted_by_cloud: false,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    drop(statement);

    for record in records {
        upsert_trusted_peer_key_row_in_transaction(transaction, &record)?;
    }
    transaction.execute("DROP TABLE lan_trusts", [])?;
    Ok(())
}

fn migrate_6_rename_lan_trust_device_source(transaction: &Transaction<'_>) -> AppResult<()> {
    migrate_json_record(transaction, DEVICE_CACHE_KEY, normalize_device_cache_json)
}

fn migrate_7_add_lan_paired_to_trusted_peer_keys(transaction: &Transaction<'_>) -> AppResult<()> {
    transaction.execute_batch(TRUSTED_PEER_KEYS_SCHEMA_SQL)?;
    let has_trusted_at = table_has_column(transaction, "trusted_peer_keys", "trusted_at")?;
    if has_trusted_at && !table_has_column(transaction, "trusted_peer_keys", "lan_paired")? {
        transaction.execute(
            "ALTER TABLE trusted_peer_keys ADD COLUMN lan_paired INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }
    if has_trusted_at {
        transaction.execute(
            "UPDATE trusted_peer_keys SET lan_paired = 1 WHERE trusted_at IS NOT NULL",
            [],
        )?;
    }
    Ok(())
}

fn migrate_8_add_clipboard_sync_setting(transaction: &Transaction<'_>) -> AppResult<()> {
    migrate_json_record(
        transaction,
        SETTINGS_KEY,
        normalize_legacy_settings_with_clipboard_json,
    )
}

fn migrate_9_add_lan_state_to_device_cache(transaction: &Transaction<'_>) -> AppResult<()> {
    migrate_json_record(transaction, DEVICE_CACHE_KEY, normalize_device_cache_json)
}

fn migrate_10_split_trusted_peer_key_sources(transaction: &Transaction<'_>) -> AppResult<()> {
    transaction.execute_batch(TRUSTED_PEER_KEYS_SCHEMA_SQL)?;
    let has_trusted_by_lan = table_has_column(transaction, "trusted_peer_keys", "trusted_by_lan")?;
    let has_trusted_by_cloud =
        table_has_column(transaction, "trusted_peer_keys", "trusted_by_cloud")?;
    let has_lan_paired = table_has_column(transaction, "trusted_peer_keys", "lan_paired")?;
    let has_trusted_at = table_has_column(transaction, "trusted_peer_keys", "trusted_at")?;

    let trusted_by_lan_expr = if has_trusted_by_lan {
        "trusted_by_lan"
    } else if has_lan_paired {
        "lan_paired"
    } else if has_trusted_at {
        "CASE WHEN trusted_at IS NOT NULL THEN 1 ELSE 0 END"
    } else {
        "0"
    };
    let trusted_by_cloud_expr = if has_trusted_by_cloud {
        "trusted_by_cloud"
    } else {
        "0"
    };

    transaction.execute(
        "ALTER TABLE trusted_peer_keys RENAME TO trusted_peer_keys_old",
        [],
    )?;
    transaction.execute_batch(TRUSTED_PEER_KEYS_SCHEMA_SQL)?;
    transaction.execute(
        &format!(
            "
            INSERT INTO trusted_peer_keys (
                device_id,
                name,
                public_key,
                key_updated_at,
                trusted_by_lan,
                trusted_by_cloud
            )
            SELECT
                device_id,
                name,
                public_key,
                key_updated_at,
                {trusted_by_lan_expr},
                {trusted_by_cloud_expr}
            FROM trusted_peer_keys_old
            "
        ),
        [],
    )?;
    transaction.execute("DROP TABLE trusted_peer_keys_old", [])?;
    let _ = load_trusted_peer_keys_from_transaction(transaction)?;
    Ok(())
}

fn migrate_11_add_device_cache_trust_flags(transaction: &Transaction<'_>) -> AppResult<()> {
    migrate_json_record(transaction, DEVICE_CACHE_KEY, normalize_device_cache_json)
}

fn migrate_12_add_device_cache_lan_endpoint(transaction: &Transaction<'_>) -> AppResult<()> {
    migrate_json_record(transaction, DEVICE_CACHE_KEY, normalize_device_cache_json)
}

fn migrate_13_add_music_providers(transaction: &Transaction<'_>) -> AppResult<()> {
    transaction.execute_batch(MUSIC_PROVIDERS_SCHEMA_SQL)?;
    transaction.execute(
        "
        INSERT INTO music_providers (id, enabled, priority)
        VALUES ('qqmusic', 1, 0), ('ncm', 1, 1)
        ON CONFLICT(id) DO NOTHING
        ",
        [],
    )?;
    Ok(())
}

fn migrate_14_drop_device_identity_secret(transaction: &Transaction<'_>) -> AppResult<()> {
    migrate_json_record(
        transaction,
        DEVICE_IDENTITY_KEY,
        normalize_device_identity_json,
    )
}

fn migrate_15_drop_always_enabled_settings(transaction: &Transaction<'_>) -> AppResult<()> {
    migrate_json_record(
        transaction,
        SETTINGS_KEY,
        normalize_settings_without_always_enabled_json,
    )
}

fn migrate_16_add_session_access_token_refresh_at(transaction: &Transaction<'_>) -> AppResult<()> {
    migrate_json_record(transaction, SESSION_KEY, normalize_session_json)
}

fn migrate_17_add_auto_accept_file_offers_setting(transaction: &Transaction<'_>) -> AppResult<()> {
    migrate_json_record(
        transaction,
        SETTINGS_KEY,
        normalize_legacy_settings_with_clipboard_json,
    )
}

fn migrate_18_drop_app_logs(transaction: &Transaction<'_>) -> AppResult<()> {
    transaction.execute_batch("DROP TABLE IF EXISTS app_logs;")?;
    Ok(())
}

fn migrate_19_add_notes(transaction: &Transaction<'_>) -> AppResult<()> {
    transaction.execute_batch(NOTES_SCHEMA_SQL)?;
    Ok(())
}

fn migrate_20_scope_notes_by_account(transaction: &Transaction<'_>) -> AppResult<()> {
    let has_kv_store = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'kv_store')",
        [],
        |row| row.get::<_, bool>(0),
    )?;
    let read_json = |key: &str| -> AppResult<Option<Value>> {
        if !has_kv_store {
            return Ok(None);
        }
        let raw = transaction
            .query_row(
                "SELECT value FROM kv_store WHERE key = ?1",
                params![key],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        raw.map(|value| serde_json::from_str(&value).map_err(Into::into))
            .transpose()
    };
    let settings = read_json(SETTINGS_KEY)?;
    let session = read_json(SESSION_KEY)?;
    let legacy_scope = settings
        .as_ref()
        .and_then(|value| value.get("serverUrl"))
        .and_then(Value::as_str)
        .zip(
            session
                .as_ref()
                .and_then(|value| value.get("userId"))
                .and_then(Value::as_str),
        )
        .map(|(server_url, user_id)| format!("{}\n{}", server_url.trim().trim_end_matches('/'), user_id.trim()))
        .filter(|scope| !scope.ends_with('\n'))
        .unwrap_or_else(|| "__legacy_unassigned__".to_string());

    transaction.execute_batch(
        "
        CREATE TABLE notes_scoped (
            account_scope TEXT NOT NULL,
            id TEXT NOT NULL,
            title TEXT NOT NULL DEFAULT '', markdown TEXT NOT NULL DEFAULT '',
            tag_ids TEXT NOT NULL DEFAULT '[]', attachment_ids TEXT NOT NULL DEFAULT '[]',
            revision INTEGER NOT NULL DEFAULT 0, base_revision INTEGER NOT NULL DEFAULT 0,
            ancestor_revision INTEGER NOT NULL DEFAULT 0, sync_state TEXT NOT NULL DEFAULT 'pending',
            conflict_kind TEXT, conflict_title TEXT, conflict_markdown TEXT,
            conflict_tag_ids TEXT, conflict_attachment_ids TEXT, conflict_revision INTEGER,
            ancestor_title TEXT, ancestor_markdown TEXT, ancestor_tag_ids TEXT,
            ancestor_attachment_ids TEXT, deleted INTEGER NOT NULL DEFAULT 0,
            created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL,
            PRIMARY KEY (account_scope, id)
        );
        CREATE TABLE note_tags_scoped (
            account_scope TEXT NOT NULL, id TEXT NOT NULL, name TEXT NOT NULL,
            name_normalized TEXT NOT NULL, revision INTEGER NOT NULL DEFAULT 0,
            base_revision INTEGER NOT NULL DEFAULT 0, sync_state TEXT NOT NULL DEFAULT 'pending',
            deleted INTEGER NOT NULL DEFAULT 0, created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL, PRIMARY KEY (account_scope, id)
        );
        CREATE TABLE note_attachments_scoped (
            account_scope TEXT NOT NULL, id TEXT NOT NULL, kind TEXT NOT NULL,
            file_name TEXT NOT NULL, media_type TEXT NOT NULL DEFAULT '', size INTEGER NOT NULL DEFAULT 0,
            sha256 TEXT NOT NULL DEFAULT '', sync_state TEXT NOT NULL DEFAULT 'pending',
            deleted INTEGER NOT NULL DEFAULT 0, created_at INTEGER NOT NULL,
            PRIMARY KEY (account_scope, id)
        );
        ",
    )?;
    transaction.execute(
        "INSERT INTO notes_scoped SELECT ?1, id, title, markdown, tag_ids, attachment_ids,
         revision, base_revision, ancestor_revision, sync_state, conflict_kind, conflict_title,
         conflict_markdown, conflict_tag_ids, conflict_attachment_ids, conflict_revision,
         ancestor_title, ancestor_markdown, ancestor_tag_ids, ancestor_attachment_ids,
         deleted, created_at, updated_at FROM notes",
        params![legacy_scope],
    )?;
    transaction.execute(
        "INSERT INTO note_tags_scoped SELECT ?1, id, name, name_normalized, revision,
         base_revision, sync_state, deleted, created_at, updated_at FROM note_tags",
        params![legacy_scope],
    )?;
    transaction.execute(
        "INSERT INTO note_attachments_scoped SELECT ?1, id, kind, file_name, media_type,
         size, sha256, sync_state, deleted, created_at FROM note_attachments",
        params![legacy_scope],
    )?;
    transaction.execute_batch(
        "
        DROP TABLE notes;
        ALTER TABLE notes_scoped RENAME TO notes;
        CREATE INDEX idx_notes_updated_at ON notes (account_scope, updated_at DESC, id ASC);
        DROP TABLE note_tags;
        ALTER TABLE note_tags_scoped RENAME TO note_tags;
        CREATE UNIQUE INDEX idx_note_tags_name_normalized
            ON note_tags (account_scope, name_normalized) WHERE deleted = 0;
        DROP TABLE note_attachments;
        ALTER TABLE note_attachments_scoped RENAME TO note_attachments;
        ",
    )?;
    if has_kv_store {
        transaction.execute(
            "UPDATE kv_store SET key = ?1 WHERE key = ?2",
            params![format!("notes_sync_cursor:{legacy_scope}"), crate::store::notes::NOTES_SYNC_CURSOR_KEY],
        )?;
    }
    Ok(())
}

fn migrate_21_refresh_notes_snapshot_metadata(transaction: &Transaction<'_>) -> AppResult<()> {
    if table_exists(transaction, "kv_store")? {
        transaction.execute(
            "DELETE FROM kv_store WHERE key = 'notes_sync_cursor' OR key LIKE 'notes_sync_cursor:%'",
            [],
        )?;
    }
    Ok(())
}

fn migrate_22_enable_local_notes_scope(transaction: &Transaction<'_>) -> AppResult<()> {
    for table in ["notes", "note_tags", "note_attachments"] {
        if table_exists(transaction, table)? {
            transaction.execute(
                &format!("UPDATE {table} SET account_scope = ?1 WHERE account_scope = ?2"),
                params![
                    crate::store::notes::LOCAL_ACCOUNT_SCOPE,
                    "__legacy_unassigned__"
                ],
            )?;
        }
    }
    if table_exists(transaction, "kv_store")? {
        transaction.execute(
            "DELETE FROM kv_store WHERE key IN (?1, ?2)",
            params![
                format!("notes_sync_cursor:{}", crate::store::notes::LOCAL_ACCOUNT_SCOPE),
                "notes_sync_cursor:__legacy_unassigned__"
            ],
        )?;
    }
    Ok(())
}

fn migrate_23_allow_pending_duplicate_tag_names(transaction: &Transaction<'_>) -> AppResult<()> {
    transaction.execute("DROP INDEX IF EXISTS idx_note_tags_name_normalized", [])?;
    Ok(())
}

fn migrate_24_drop_clipboard_sync_setting(transaction: &Transaction<'_>) -> AppResult<()> {
    migrate_json_record(transaction, SETTINGS_KEY, normalize_current_settings_json)
}

fn migrate_25_add_text_delivery_receipts(transaction: &Transaction<'_>) -> AppResult<()> {
    if !table_has_column(transaction, "messages", "delivered_at")? {
        transaction.execute("ALTER TABLE messages ADD COLUMN delivered_at INTEGER", [])?;
    }
    Ok(())
}

fn migrate_26_add_file_transfer_v4_session_metadata(
    transaction: &Transaction<'_>,
) -> AppResult<()> {
    if !table_exists(transaction, "file_transfers")? {
        return Ok(());
    }
    for (column, definition) in [
        ("protocol", "TEXT NOT NULL DEFAULT 'legacy'"),
        ("item_count", "INTEGER NOT NULL DEFAULT 1"),
        ("retry_count", "INTEGER NOT NULL DEFAULT 0"),
        ("result_json", "TEXT"),
    ] {
        if !table_has_column(transaction, "file_transfers", column)? {
            transaction.execute(
                &format!("ALTER TABLE file_transfers ADD COLUMN {column} {definition}"),
                [],
            )?;
        }
    }
    Ok(())
}

fn migrate_31_add_file_transfer_counts(transaction: &Transaction<'_>) -> AppResult<()> {
    if !table_has_column(transaction, "file_transfers", "file_count")? {
        transaction.execute(
            "ALTER TABLE file_transfers ADD COLUMN file_count INTEGER NOT NULL DEFAULT 1 CHECK(file_count >= 0)",
            [],
        )?;
        // Old summaries were not persisted: conservatively treat each top-level item as a file.
        transaction.execute(
            "UPDATE file_transfers SET file_count = CASE WHEN protocol = 'v4' THEN item_count ELSE 1 END",
            [],
        )?;
    }
    if !table_has_column(transaction, "file_transfers", "dir_count")? {
        transaction.execute(
            "ALTER TABLE file_transfers ADD COLUMN dir_count INTEGER NOT NULL DEFAULT 0 CHECK(dir_count >= 0)",
            [],
        )?;
    }
    // v31 predates the names column. Supply the explicit v32 backfill only while
    // validating this historical migration; normal reads require the stored column.
    let mut statement = transaction.prepare(
        "SELECT file_id, device_id, direction, file_name, file_size, transferred_bytes,
                total_chunks, status, checksum, route, temp_path, final_path, error,
                protocol, item_count, retry_count, result_json, created_at, updated_at,
                file_count, dir_count, '[]' FROM file_transfers",
    )?;
    for record in statement.query_map([], map_file_transfer_row)? {
        record?;
    }
    Ok(())
}

fn migrate_32_add_file_transfer_top_level_names(transaction: &Transaction<'_>) -> AppResult<()> {
    if !table_has_column(transaction, "file_transfers", "top_level_names")? {
        transaction.execute(
            "ALTER TABLE file_transfers ADD COLUMN top_level_names TEXT NOT NULL DEFAULT '[]'",
            [],
        )?;
    }
    validate_transfer_records(transaction)
}

fn migrate_27_add_traffic_monitor(transaction: &Transaction<'_>) -> AppResult<()> {
    transaction.execute_batch(
        "CREATE TABLE IF NOT EXISTS traffic_events (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            created_at INTEGER NOT NULL,
            direction TEXT NOT NULL,
            category TEXT NOT NULL,
            peer_device_id TEXT,
            peer_name TEXT,
            route TEXT,
            kind TEXT NOT NULL,
            size_bytes INTEGER NOT NULL,
            status TEXT NOT NULL,
            duration_ms INTEGER NOT NULL,
            attempt INTEGER,
            correlation_id TEXT,
            session_id TEXT,
            detail TEXT NOT NULL,
            body TEXT
        );
        CREATE INDEX IF NOT EXISTS idx_traffic_events_created_at
            ON traffic_events (created_at);",
    )?;
    Ok(())
}

fn migrate_28_add_developer_settings_fields(transaction: &Transaction<'_>) -> AppResult<()> {
    migrate_json_record(transaction, SETTINGS_KEY, add_developer_settings_fields_json)
}

/// Traffic categories moved from message kinds (`message`, `ws`, `rest`) to
/// transports (`lan`, `cloud`, `tunnel`, `server`). Old envelope and WebSocket
/// rows are mapped by their stored `route`; a row whose route does not identify
/// the transport becomes `other` instead of being guessed. `tunnel`, `data`, and
/// `other` rows keep their category.
fn migrate_29_map_traffic_categories_to_transports(transaction: &Transaction<'_>) -> AppResult<()> {
    transaction.execute_batch(
        "UPDATE traffic_events SET category = CASE
            WHEN category IN ('message', 'ws') THEN CASE
                WHEN route = 'lan' THEN 'lan'
                WHEN route IN ('relay', 'cloud') THEN 'cloud'
                WHEN category = 'ws' AND route = 'server' THEN 'cloud'
                WHEN route = 'tunnel' THEN 'tunnel'
                ELSE 'other' END
            WHEN category = 'rest' THEN 'server'
            ELSE category END
         WHERE category IN ('message', 'ws', 'rest');",
    )?;
    Ok(())
}

fn migrate_30_remove_include_message_bodies_setting(
    transaction: &Transaction<'_>,
) -> AppResult<()> {
    migrate_json_record(
        transaction,
        SETTINGS_KEY,
        remove_include_message_bodies_setting_json,
    )
}

fn migrate_34_add_cli_control_settings(transaction: &Transaction<'_>) -> AppResult<()> {
    migrate_json_record(transaction, SETTINGS_KEY, add_cli_control_settings_json)
}

fn canonicalize_music_providers(providers: &[MusicProviderConfig]) -> Vec<MusicProviderConfig> {
    let mut normalized = Vec::new();
    for provider in providers {
        let id = provider.id.trim();
        let Some(meta) = known_provider(id) else {
            continue;
        };
        if normalized
            .iter()
            .any(|item: &MusicProviderConfig| item.id == meta.id)
        {
            continue;
        }
        normalized.push(MusicProviderConfig {
            id: meta.id.to_string(),
            enabled: provider.enabled && meta.implemented,
            priority: normalized.len() as i32,
        });
    }
    normalized
}

fn migrate_json_record(
    transaction: &Transaction<'_>,
    key: &str,
    normalize: fn(Value) -> AppResult<Value>,
) -> AppResult<()> {
    let Some(raw) = transaction
        .query_row(
            "SELECT value FROM kv_store WHERE key = ?1",
            params![key],
            |row| row.get::<_, String>(0),
        )
        .optional()?
    else {
        return Ok(());
    };

    let value = normalize(serde_json::from_str(&raw)?)?;
    let json = serde_json::to_string(&value)?;
    transaction.execute(
        "
        UPDATE kv_store
        SET value = ?2, updated_at = ?3
        WHERE key = ?1
        ",
        params![key, json, unix_now()],
    )?;
    Ok(())
}

fn normalize_settings_before_clipboard_json(value: Value) -> AppResult<Value> {
    let object = normalize_settings_base_json(value)?;
    serde_json::from_value::<AppSettingsBeforeClipboard>(Value::Object(object.clone()))?;
    Ok(Value::Object(object))
}

fn normalize_legacy_settings_with_clipboard_json(value: Value) -> AppResult<Value> {
    let mut object = normalize_settings_base_json(value)?;
    object
        .entry("clipboardSync".to_string())
        .or_insert(Value::Bool(true));
    object
        .entry("autoAcceptFileOffers".to_string())
        .or_insert(Value::Bool(true));
    serde_json::from_value::<AppSettingsWithClipboard>(Value::Object(object.clone()))?;
    Ok(Value::Object(object))
}

fn normalize_settings_without_always_enabled_json(value: Value) -> AppResult<Value> {
    let mut object = normalize_settings_base_json(value)?;
    object
        .entry("clipboardSync".to_string())
        .or_insert(Value::Bool(true));
    object
        .entry("autoAcceptFileOffers".to_string())
        .or_insert(Value::Bool(true));
    object.remove("lanDiscovery");
    object.remove("notifications");
    serde_json::from_value::<AppSettingsWithClipboard>(Value::Object(object.clone()))?;
    Ok(Value::Object(object))
}

fn normalize_current_settings_json(value: Value) -> AppResult<Value> {
    let mut object = normalize_settings_base_json(value)?;
    object
        .entry("autoAcceptFileOffers".to_string())
        .or_insert(Value::Bool(true));
    object.remove("clipboardSync");
    serde_json::from_value::<AppSettingsBeforeDeveloper>(Value::Object(object.clone()))?;
    Ok(Value::Object(object))
}

fn add_developer_settings_fields_json(value: Value) -> AppResult<Value> {
    let mut object = into_object(value, SETTINGS_KEY)?;
    object
        .entry("developerEnabled".to_string())
        .or_insert(Value::Bool(cfg!(debug_assertions)));
    object
        .entry("recordTraffic".to_string())
        .or_insert(Value::Bool(true));
    object
        .entry("includeMessageBodies".to_string())
        .or_insert(Value::Bool(false));
    serde_json::from_value::<AppSettingsWithIncludeBodies>(Value::Object(object.clone()))?;
    Ok(Value::Object(object))
}

fn remove_include_message_bodies_setting_json(value: Value) -> AppResult<Value> {
    let mut object = into_object(value, SETTINGS_KEY)?;
    object.remove("includeMessageBodies");
    serde_json::from_value::<AppSettingsBeforeCliControl>(Value::Object(object.clone()))?;
    Ok(Value::Object(object))
}

/// Existing installs get the same defaults as new ones: command-line control on, web pages
/// and other addresses refused.
fn add_cli_control_settings_json(value: Value) -> AppResult<Value> {
    let mut object = into_object(value, SETTINGS_KEY)?;
    for (key, default) in [
        ("cliControlEnabled", true),
        ("cliControlAllowBrowser", false),
        ("cliControlAllowRemote", false),
    ] {
        object.entry(key.to_string()).or_insert(Value::Bool(default));
    }
    serde_json::from_value::<AppSettings>(Value::Object(object.clone()))?;
    Ok(Value::Object(object))
}

fn normalize_settings_base_json(value: Value) -> AppResult<Map<String, Value>> {
    let mut object = into_object(value, SETTINGS_KEY)?;
    trim_string_field(&mut object, "serverUrl")?;
    if let Some(server_url) = object.get("serverUrl").and_then(Value::as_str) {
        object.insert(
            "serverUrl".to_string(),
            Value::String(crate::models::normalize_server_url(server_url)?),
        );
    }
    trim_string_field(&mut object, "downloadPath")?;
    let language = match object.get("language") {
        Some(Value::String(language)) => crate::i18n::resolve_language(Some(language)).to_string(),
        Some(_) => return Err(AppError::message("language must be a string")),
        None => crate::i18n::default_language_code(),
    };
    object.insert("language".to_string(), Value::String(language));
    Ok(object)
}

#[allow(dead_code)]
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AppSettingsBeforeClipboard {
    server_url: String,
    auto_start: bool,
    start_minimized: bool,
    lan_discovery: bool,
    download_path: String,
    notifications: bool,
    language: String,
}

#[allow(dead_code)]
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AppSettingsWithClipboard {
    server_url: String,
    auto_start: bool,
    start_minimized: bool,
    download_path: String,
    clipboard_sync: bool,
    auto_accept_file_offers: bool,
    language: String,
}

#[allow(dead_code)]
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AppSettingsBeforeDeveloper {
    server_url: String,
    auto_start: bool,
    start_minimized: bool,
    download_path: String,
    auto_accept_file_offers: bool,
    language: String,
}

#[allow(dead_code)]
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AppSettingsWithIncludeBodies {
    server_url: String,
    auto_start: bool,
    start_minimized: bool,
    download_path: String,
    auto_accept_file_offers: bool,
    developer_enabled: bool,
    record_traffic: bool,
    include_message_bodies: bool,
    language: String,
}

/// Settings as stored from v30 until v34 added the `cliControl*` fields.
#[allow(dead_code)]
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AppSettingsBeforeCliControl {
    server_url: String,
    auto_start: bool,
    start_minimized: bool,
    download_path: String,
    auto_accept_file_offers: bool,
    developer_enabled: bool,
    record_traffic: bool,
    language: String,
}

fn normalize_session_json(value: Value) -> AppResult<Value> {
    let mut object = into_object(value, SESSION_KEY)?;
    object
        .entry("username".to_string())
        .or_insert_with(|| Value::String(String::new()));
    if !object.contains_key("accessTokenRefreshAt") {
        let expires_at = object
            .get("accessTokenExpiresAt")
            .and_then(Value::as_i64)
            .ok_or_else(|| AppError::message("accessTokenExpiresAt must be an integer"))?;
        object.insert(
            "accessTokenRefreshAt".to_string(),
            Value::from(expires_at.saturating_sub(60)),
        );
    }
    serde_json::from_value::<SessionRecord>(Value::Object(object.clone()))?;
    Ok(Value::Object(object))
}

fn normalize_device_identity_json(value: Value) -> AppResult<Value> {
    let mut object = into_object(value, DEVICE_IDENTITY_KEY)?;
    normalize_optional_string_field(&mut object, "userId")?;
    object.remove("deviceSecret");
    trim_string_field(&mut object, "name")?;
    trim_string_field(&mut object, "deviceType")?;
    trim_string_field(&mut object, "publicKey")?;
    trim_string_field(&mut object, "privateKey")?;
    object
        .entry("cloudKeySyncPending".to_string())
        .or_insert(Value::Bool(false));
    serde_json::from_value::<DeviceIdentity>(Value::Object(object.clone()))?;
    Ok(Value::Object(object))
}

fn normalize_device_cache_json(value: Value) -> AppResult<Value> {
    let Value::Array(devices) = value else {
        return Err(AppError::message("device_cache must be a JSON array"));
    };

    let mut normalized = Vec::with_capacity(devices.len());
    for device in devices {
        let mut object = into_object(device, DEVICE_CACHE_KEY)?;
        let online = object
            .get("online")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        object.entry("lastSeen".to_string()).or_insert(Value::Null);
        object
            .entry("cloudAvailable".to_string())
            .or_insert(Value::Bool(online));
        object
            .entry("lanAvailable".to_string())
            .or_insert(Value::Bool(false));
        if !object.contains_key("lanState") {
            let lan_state = if object
                .get("lanAvailable")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                "alive"
            } else {
                "unavailable"
            };
            object.insert("lanState".to_string(), Value::String(lan_state.to_string()));
        }
        normalize_lan_state_json(&mut object)?;
        object
            .entry("activeRoute".to_string())
            .or_insert(Value::Null);
        object
            .entry("deviceSources".to_string())
            .or_insert_with(|| Value::Array(Vec::new()));
        object
            .entry("trustedByLan".to_string())
            .or_insert(Value::Bool(false));
        object
            .entry("trustedByCloud".to_string())
            .or_insert(Value::Bool(false));
        normalize_device_sources_json(&mut object)?;
        object
            .entry("securityState".to_string())
            .or_insert_with(|| Value::String("unverified".to_string()));
        object
            .entry("publicKeyUpdatedAt".to_string())
            .or_insert(Value::Null);
        object.entry("localIp".to_string()).or_insert(Value::Null);
        object.entry("localPort".to_string()).or_insert(Value::Null);
        normalized.push(Value::Object(object));
    }

    serde_json::from_value::<Vec<DeviceInfo>>(Value::Array(normalized.clone()))?;
    Ok(Value::Array(normalized))
}

fn normalize_lan_state_json(object: &mut Map<String, Value>) -> AppResult<()> {
    let state = object
        .get("lanState")
        .and_then(Value::as_str)
        .unwrap_or("unavailable")
        .trim();
    let normalized = match state {
        "alive" | "suspect" => state,
        "unavailable" | "" => "unavailable",
        _ => {
            return Err(AppError::message(
                "lanState must be alive, suspect, or unavailable",
            ))
        }
    };
    object.insert(
        "lanState".to_string(),
        Value::String(normalized.to_string()),
    );
    Ok(())
}

fn normalize_device_sources_json(object: &mut Map<String, Value>) -> AppResult<()> {
    let Some(value) = object.get_mut("deviceSources") else {
        return Ok(());
    };
    let Value::Array(sources) = value else {
        return Err(AppError::message("deviceSources must be a JSON array"));
    };
    for source in sources {
        let Some(raw) = source.as_str() else {
            return Err(AppError::message("deviceSources items must be strings"));
        };
        if raw == "lan_trust" {
            *source = Value::String("trusted_peer_key".to_string());
        }
    }
    Ok(())
}

fn normalize_legacy_lan_trust_json(value: Value) -> AppResult<Vec<TrustedPeerKeyRecord>> {
    let Value::Array(records) = value else {
        return Err(AppError::message("lan_trust must be a JSON array"));
    };

    let mut normalized = Vec::with_capacity(records.len());
    for record in records {
        let mut object = into_object(record, LAN_TRUST_KEY)?;
        trim_string_field(&mut object, "deviceId")?;
        trim_string_field(&mut object, "name")?;
        trim_string_field(&mut object, "publicKey")?;
        let trusted_at = object
            .get("trustedAt")
            .and_then(Value::as_i64)
            .ok_or_else(|| AppError::message("trustedAt must be an integer"))?;
        let timestamp = normalize_timestamp_millis(trusted_at);
        object.insert("keyUpdatedAt".to_string(), Value::Number(timestamp.into()));
        object.insert("trustedByLan".to_string(), Value::Bool(true));
        object.insert("trustedByCloud".to_string(), Value::Bool(false));
        object.remove("trustedAt");
        normalized.push(Value::Object(object));
    }

    Ok(serde_json::from_value::<Vec<TrustedPeerKeyRecord>>(
        Value::Array(normalized),
    )?)
}

fn normalize_timestamp_millis(value: i64) -> i64 {
    if value > 0 && value < TIMESTAMP_SECONDS_CUTOFF {
        value * 1000
    } else {
        value
    }
}

fn into_object(value: Value, key: &str) -> AppResult<Map<String, Value>> {
    match value {
        Value::Object(object) => Ok(object),
        _ => Err(AppError::message(format!("{key} must be a JSON object"))),
    }
}

fn trim_string_field(object: &mut Map<String, Value>, field: &str) -> AppResult<()> {
    let Some(value) = object.get_mut(field) else {
        return Ok(());
    };
    let Some(raw) = value.as_str() else {
        return Err(AppError::message(format!("{field} must be a string")));
    };
    *value = Value::String(raw.trim().to_string());
    Ok(())
}

fn normalize_optional_string_field(object: &mut Map<String, Value>, field: &str) -> AppResult<()> {
    let Some(value) = object.get_mut(field) else {
        object.insert(field.to_string(), Value::Null);
        return Ok(());
    };
    if value.is_null() {
        return Ok(());
    }
    let Some(raw) = value.as_str() else {
        return Err(AppError::message(format!(
            "{field} must be a string or null"
        )));
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        *value = Value::Null;
    } else {
        *value = Value::String(trimmed.to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use rusqlite::{params, Connection};
    use serde_json::Value;
    use uuid::Uuid;

    use super::Database;
    use crate::models::{
        AppSettings, DeviceIdentity, DeviceInfo, FileTransferRecord, MusicProviderConfig,
        SessionRecord, TextMessageRecord, TrustedPeerKeyRecord,
    };
    use crate::store::notes::{
        account_notes_scope, NoteAttachmentRecord, NoteRecord, NoteTagRecord,
        LOCAL_ACCOUNT_SCOPE, NOTE_STATE_PENDING_DELETE,
    };

    #[test]
    fn persists_structured_records() {
        let path = std::env::temp_dir().join(format!("colink-db-{}.sqlite", Uuid::new_v4()));
        let database = Database::new(path.clone());
        database.initialize().expect("db init");

        let settings = AppSettings::new("D:/downloads".to_string()).normalize().unwrap();
        database.save_settings(&settings).expect("save settings");
        assert_eq!(
            database
                .load_settings()
                .expect("load settings")
                .expect("settings")
                .download_path,
            "D:/downloads"
        );

        let message = TextMessageRecord {
            message_id: "m1".to_string(),
            device_id: "d1".to_string(),
            direction: "outbound".to_string(),
            text: "hello".to_string(),
            route: "cloud".to_string(),
            created_at: 1,
            delivered_at: None,
        };
        database.save_message(&message).expect("save message");
        assert_eq!(database.load_messages(10).expect("messages").len(), 1);
        assert!(!database
            .mark_outbound_message_delivered("m1", "other-device", 2)
            .expect("ignore wrong peer receipt"));
        assert!(database
            .mark_outbound_message_delivered("m1", "d1", 2)
            .expect("mark delivered"));
        assert_eq!(
            database.load_messages(10).expect("messages")[0].delivered_at,
            Some(2)
        );
        database
            .save_message(&message)
            .expect("save message without clearing delivery receipt");
        assert_eq!(
            database.load_messages(10).expect("messages")[0].delivered_at,
            Some(2)
        );

        database
            .save_transfer(&FileTransferRecord {
                file_id: "f1".to_string(),
                device_id: "d1".to_string(),
                direction: "outbound".to_string(),
                file_name: "a.txt".to_string(),
                file_size: 12,
                transferred_bytes: 12,
                total_chunks: 1,
                status: "completed".to_string(),
                checksum: "sha256:test".to_string(),
                route: "cloud".to_string(),
                temp_path: None,
                final_path: Some("D:/downloads/a.txt".to_string()),
                error: None,
                protocol: "v3".to_string(),
                item_count: 1,
                file_count: 1,
                dir_count: 0,
                top_level_names: Vec::new(),
                retry_count: 0,
                result_json: None,
                created_at: 1,
                updated_at: 2,
            })
            .expect("save transfer");
        assert_eq!(database.load_transfers(10).expect("transfers").len(), 1);

        let _ = fs::remove_file(path);
    }

    #[test]
    fn notes_and_cursors_are_isolated_by_server_and_account() {
        let path = temp_db_path();
        let database = Database::new(path.clone());
        database.initialize().expect("db init");

        let mut settings = AppSettings::new("D:/downloads".to_string());
        settings.server_url = "https://one.example".to_string();
        database.save_settings(&settings).expect("save settings one");
        let session = |user_id: &str| SessionRecord {
            user_id: user_id.to_string(),
            username: user_id.to_string(),
            access_token: "token".to_string(),
            refresh_token: "refresh".to_string(),
            access_token_expires_at: i64::MAX,
            access_token_refresh_at: i64::MAX,
        };
        database.save_session(&session("user-a")).expect("save session a");
        let mut first = NoteRecord::new("same-note-id".to_string(), 1);
        first.title = "Account A".to_string();
        database.save_note(&first).expect("save note a");
        database.save_notes_sync_cursor("cursor-a").expect("save cursor a");

        settings.server_url = "https://two.example".to_string();
        database.save_settings(&settings).expect("save settings two");
        database.save_session(&session("user-b")).expect("save session b");
        assert!(database.load_note("same-note-id").expect("load empty b").is_none());
        assert!(database.load_notes_sync_cursor().expect("load empty cursor b").is_none());
        let mut second = NoteRecord::new("same-note-id".to_string(), 2);
        second.title = "Account B".to_string();
        database.save_note(&second).expect("save note b");
        database.save_notes_sync_cursor("cursor-b").expect("save cursor b");

        settings.server_url = "https://one.example".to_string();
        database.save_settings(&settings).expect("restore settings one");
        database.save_session(&session("user-a")).expect("restore session a");
        assert_eq!(database.load_note("same-note-id").unwrap().unwrap().title, "Account A");
        assert_eq!(database.load_notes_sync_cursor().unwrap().as_deref(), Some("cursor-a"));

        let _ = fs::remove_file(path);
    }

    #[test]
    fn local_notes_are_writable_and_claimed_by_the_next_account() {
        let path = temp_db_path();
        let database = Database::new(path.clone());
        database.initialize().expect("db init");

        let mut settings = AppSettings::new("D:/downloads".to_string());
        settings.server_url = "https://notes.example".to_string();
        database.save_settings(&settings).expect("save settings");

        let local_tag = NoteTagRecord {
            id: "local-tag".to_string(),
            name: "Work".to_string(),
            revision: 0,
            base_revision: 0,
            sync_state: "pending".to_string(),
            deleted: false,
            created_at: 1,
            updated_at: 1,
        };
        database.save_note_tag(&local_tag).expect("save local tag");
        database
            .save_note_attachment(&NoteAttachmentRecord {
                id: "local-attachment".to_string(),
                kind: "file".to_string(),
                file_name: "draft.txt".to_string(),
                media_type: "text/plain".to_string(),
                size: 5,
                sha256: "digest".to_string(),
                sync_state: "pending".to_string(),
                deleted: false,
                created_at: 1,
            })
            .expect("save local attachment");
        let mut local_note = NoteRecord::new("local-note".to_string(), 1);
        local_note.title = "Local draft".to_string();
        local_note.tag_ids = vec![local_tag.id.clone()];
        local_note.attachment_ids = vec!["local-attachment".to_string()];
        database.save_note(&local_note).expect("save local note");
        assert_eq!(database.current_notes_scope().unwrap(), LOCAL_ACCOUNT_SCOPE);
        assert_eq!(database.load_notes().unwrap().len(), 1);

        let session = SessionRecord {
            user_id: "user-a".to_string(),
            username: "user-a".to_string(),
            access_token: "token".to_string(),
            refresh_token: "refresh".to_string(),
            access_token_expires_at: i64::MAX,
            access_token_refresh_at: i64::MAX,
        };
        database.save_session(&session).expect("save session");
        let target_scope = account_notes_scope(&settings, &session);
        database
            .save_note_tag(&NoteTagRecord {
                id: "account-tag".to_string(),
                name: "work".to_string(),
                revision: 3,
                base_revision: 3,
                sync_state: "synced".to_string(),
                deleted: false,
                created_at: 1,
                updated_at: 2,
            })
            .expect("save account tag");

        let claimed = database.claim_local_notes(&target_scope).expect("claim local notes");
        assert_eq!(claimed.len(), 1);
        let claimed_note = database.load_note("local-note").unwrap().unwrap();
        assert_eq!(claimed_note.title, "Local draft");
        assert_eq!(claimed_note.tag_ids, vec!["account-tag"]);
        assert_eq!(claimed_note.attachment_ids, vec!["local-attachment"]);
        assert_eq!(claimed_note.revision, 0);
        assert_eq!(claimed_note.sync_state, "pending");

        database
            .transfer_notes_scope(&target_scope, LOCAL_ACCOUNT_SCOPE)
            .expect("release account notes");
        database.clear_session().expect("clear session");
        let released_note = database.load_note("local-note").unwrap().unwrap();
        assert_eq!(released_note.title, "Local draft");
        assert_eq!(released_note.revision, 0);
        assert_eq!(released_note.sync_state, "pending");
        assert_eq!(database.load_note_tags().unwrap().len(), 1);
        assert_eq!(database.load_note_attachments().unwrap().len(), 1);

        settings.server_url = "https://other.example".to_string();
        database.save_settings(&settings).expect("save other server");
        let other_session = SessionRecord {
            user_id: "user-b".to_string(),
            username: "user-b".to_string(),
            access_token: "other-token".to_string(),
            refresh_token: "other-refresh".to_string(),
            access_token_expires_at: i64::MAX,
            access_token_refresh_at: i64::MAX,
        };
        database.save_session(&other_session).expect("save other session");
        let other_scope = account_notes_scope(&settings, &other_session);
        database
            .claim_local_notes(&other_scope)
            .expect("claim notes for other account");
        let reclaimed_note = database.load_note("local-note").unwrap().unwrap();
        assert_eq!(reclaimed_note.title, "Local draft");
        assert_eq!(reclaimed_note.revision, 0);
        assert_eq!(reclaimed_note.sync_state, "pending");

        let _ = fs::remove_file(path);
    }

    #[test]
    fn migration_22_moves_unassigned_notes_to_local_scope() {
        let path = temp_db_path();
        let database = Database::new(path.clone());
        database.initialize().expect("db init");
        database
            .save_note(&NoteRecord::new("legacy-note".to_string(), 1))
            .expect("save local note");

        let connection = Connection::open(&path).expect("open db");
        connection
            .execute(
                "UPDATE notes SET account_scope = '__legacy_unassigned__' WHERE id = 'legacy-note'",
                [],
            )
            .expect("restore legacy scope");
        connection
            .execute(
                "DELETE FROM schema_migrations WHERE version IN (22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34)",
                [],
            )
            .expect("remove v22 marker");
        drop(connection);

        database.initialize().expect("apply v22");
        assert_eq!(database.load_note("legacy-note").unwrap().unwrap().id, "legacy-note");

        let _ = fs::remove_file(path);
    }

    #[test]
    fn migration_23_allows_pending_and_cloud_tags_with_the_same_name() {
        let path = temp_db_path();
        let database = Database::new(path.clone());
        database.initialize().expect("db init");
        database
            .save_note_tag(&NoteTagRecord {
                id: "pending-tag".to_string(),
                name: "Work".to_string(),
                revision: 0,
                base_revision: 0,
                sync_state: "pending".to_string(),
                deleted: false,
                created_at: 1,
                updated_at: 1,
            })
            .expect("seed pending tag");

        let connection = Connection::open(&path).expect("open db");
        connection
            .execute(
                "CREATE UNIQUE INDEX idx_note_tags_name_normalized ON note_tags (account_scope, name_normalized) WHERE deleted = 0",
                [],
            )
            .expect("restore legacy tag index");
        connection
            .execute(
                "DELETE FROM schema_migrations WHERE version IN (23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34)",
                [],
            )
            .expect("remove v23 marker");
        drop(connection);

        database.initialize().expect("apply v23");
        database
            .save_note_tag(&NoteTagRecord {
                id: "cloud-tag".to_string(),
                name: "Work".to_string(),
                revision: 1,
                base_revision: 1,
                sync_state: "synced".to_string(),
                deleted: false,
                created_at: 1,
                updated_at: 1,
            })
            .expect("save same-name cloud tag");
        assert_eq!(database.load_all_note_tag_rows().expect("load tags").len(), 2);

        let connection = Connection::open(&path).expect("reopen db");
        let index_count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = 'idx_note_tags_name_normalized'",
                [],
                |row| row.get(0),
            )
            .expect("check tag index");
        assert_eq!(index_count, 0);
        drop(connection);

        database.initialize().expect("repeat initialization");
        let _ = fs::remove_file(path);
    }

    #[test]
    fn pending_note_deletions_are_hidden_without_leaving_the_sync_queue() {
        let path = temp_db_path();
        let database = Database::new(path.clone());
        database.initialize().expect("db init");

        let mut settings = AppSettings::new("D:/downloads".to_string());
        settings.server_url = "https://notes.example".to_string();
        database.save_settings(&settings).expect("save settings");
        database
            .save_session(&SessionRecord {
                user_id: "user-a".to_string(),
                username: "user-a".to_string(),
                access_token: "token".to_string(),
                refresh_token: "refresh".to_string(),
                access_token_expires_at: i64::MAX,
                access_token_refresh_at: i64::MAX,
            })
            .expect("save session");

        let mut note = NoteRecord::new("note-a".to_string(), 1);
        note.sync_state = NOTE_STATE_PENDING_DELETE.to_string();
        note.revision = 1;
        note.base_revision = 1;
        database.save_note(&note).expect("save note");
        database
            .save_note_tag(&NoteTagRecord {
                id: "tag-a".to_string(),
                name: "Tag".to_string(),
                revision: 1,
                base_revision: 1,
                sync_state: NOTE_STATE_PENDING_DELETE.to_string(),
                deleted: false,
                created_at: 1,
                updated_at: 1,
            })
            .expect("save tag");

        assert!(database.load_notes().expect("load notes").is_empty());
        assert!(database.load_note_tags().expect("load tags").is_empty());
        assert_eq!(database.load_all_note_rows().expect("all notes").len(), 1);
        assert_eq!(database.load_all_note_tag_rows().expect("all tags").len(), 1);

        let _ = fs::remove_file(path);
    }

    #[test]
    fn notes_transaction_rolls_back_resources_and_cursor_together() {
        let path = temp_db_path();
        let database = Database::new(path.clone());
        database.initialize().expect("db init");

        let mut settings = AppSettings::new("D:/downloads".to_string());
        settings.server_url = "https://notes.example".to_string();
        database.save_settings(&settings).expect("save settings");
        database
            .save_session(&SessionRecord {
                user_id: "user-a".to_string(),
                username: "user-a".to_string(),
                access_token: "token".to_string(),
                refresh_token: "refresh".to_string(),
                access_token_expires_at: i64::MAX,
                access_token_refresh_at: i64::MAX,
            })
            .expect("save session");

        let result = database.with_notes_transaction(|store| {
            store.save_note(&NoteRecord::new("note-a".to_string(), 1))?;
            store.save_cursor("cursor-a")?;
            Err::<(), _>(crate::error::AppError::message("abort page"))
        });

        assert!(result.is_err());
        assert!(database.load_note("note-a").expect("load note").is_none());
        assert!(database
            .load_notes_sync_cursor()
            .expect("load cursor")
            .is_none());

        let _ = fs::remove_file(path);
    }

    #[test]
    fn migration_21_preserves_notes_and_clears_all_notes_cursors() {
        let path = temp_db_path();
        let database = Database::new(path.clone());
        database.initialize().expect("db init");

        let connection = Connection::open(&path).expect("open db");
        connection
            .execute(
                "DELETE FROM schema_migrations WHERE version IN (21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34)",
                [],
            )
            .expect("remove v21 marker");
        connection
            .execute(
                "INSERT OR REPLACE INTO kv_store (key, value, updated_at) VALUES ('notes_sync_cursor', 'legacy', 1), ('notes_sync_cursor:scope-a', 'cursor-a', 1)",
                [],
            )
            .expect("seed cursors");
        connection
            .execute(
                "INSERT INTO notes (account_scope, id, title, markdown, tag_ids, attachment_ids, revision, base_revision, sync_state, conflict_kind, conflict_title, conflict_markdown, conflict_tag_ids, conflict_attachment_ids, conflict_revision, ancestor_title, ancestor_markdown, ancestor_tag_ids, ancestor_attachment_ids, ancestor_revision, deleted, created_at, updated_at) VALUES ('scope-a', 'note-a', 'Title', 'Body', '[]', '[]', 1, 1, 'synced', NULL, NULL, NULL, NULL, NULL, NULL, 'Title', 'Body', '[]', '[]', 1, 0, 1, 2)",
                [],
            )
            .expect("seed note");
        drop(connection);

        database.initialize().expect("apply v21");
        let connection = Connection::open(&path).expect("reopen db");
        let note_count: i64 = connection
            .query_row("SELECT COUNT(*) FROM notes WHERE id = 'note-a'", [], |row| row.get(0))
            .expect("count notes");
        let cursor_count: i64 = connection
            .query_row("SELECT COUNT(*) FROM kv_store WHERE key LIKE 'notes_sync_cursor%'", [], |row| row.get(0))
            .expect("count cursors");
        assert_eq!(note_count, 1);
        assert_eq!(cursor_count, 0);
        drop(connection);

        let _ = fs::remove_file(path);
    }

    #[test]
    fn active_transfer_progress_does_not_overwrite_terminal_state() {
        let path = temp_db_path();
        let database = Database::new(path.clone());
        database.initialize().expect("db init");
        let mut transfer = FileTransferRecord {
            file_id: "f1".to_string(),
            device_id: "d1".to_string(),
            direction: "outbound".to_string(),
            file_name: "a.txt".to_string(),
            file_size: 12,
            transferred_bytes: 0,
            total_chunks: 1,
            status: "sending".to_string(),
            checksum: "sha256:test".to_string(),
            route: "lan".to_string(),
            temp_path: None,
            final_path: None,
            error: None,
            protocol: "v3".to_string(),
            item_count: 1,
            file_count: 1,
            dir_count: 0,
            top_level_names: Vec::new(),
            retry_count: 0,
            result_json: None,
            created_at: 1,
            updated_at: 1,
        };
        database.save_transfer(&transfer).expect("save sending transfer");
        assert!(database
            .update_active_transfer_progress("f1", 6, 2)
            .expect("save active progress"));

        transfer.status = "completed".to_string();
        transfer.transferred_bytes = 12;
        transfer.updated_at = 3;
        database.save_transfer(&transfer).expect("save completed transfer");
        assert!(!database
            .update_active_transfer_progress("f1", 11, 4)
            .expect("reject late progress"));

        let saved = database
            .load_transfer("f1")
            .expect("load transfer")
            .expect("saved transfer");
        assert_eq!(saved.status, "completed");
        assert_eq!(saved.transferred_bytes, 12);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn migration_18_discards_legacy_ui_logs() {
        let (_root, database) = super::transfer_counts_tests::fixture(17);
        let path = database.path.clone();
        let connection = Connection::open(&path).expect("open legacy database");
        connection
            .execute_batch(
                "
                CREATE TABLE app_logs (id TEXT PRIMARY KEY, level TEXT NOT NULL, source TEXT NOT NULL, message TEXT NOT NULL, created_at INTEGER NOT NULL);
                INSERT INTO app_logs (id, level, source, message, created_at) VALUES ('legacy', 'info', 'test', 'legacy log', 0);
                ",
            )
            .expect("create legacy logs");
        drop(connection);

        Database::new(path.clone()).initialize().expect("run migration");
        let connection = Connection::open(&path).expect("open migrated database");
        let table_exists: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'app_logs'",
                [],
                |row| row.get(0),
            )
            .expect("check app logs table");
        assert_eq!(table_exists, 0);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn migration_28_upgrades_developer_settings_and_preserves_unknown_fields() {
        let path = temp_db_path();
        seed_pre_developer_settings_migration(
            &path,
            Some(
                r#"{"serverUrl":"https://example.com","autoStart":true,"startMinimized":false,"downloadPath":"D:/downloads","autoAcceptFileOffers":false,"language":"en","futureSetting":{"nested":true}}"#,
            ),
        );

        let database = Database::new(path.clone());
        database.initialize().expect("run v28");

        let raw: String = Connection::open(&path)
            .expect("open migrated db")
            .query_row(
                "SELECT value FROM kv_store WHERE key = 'settings'",
                [],
                |row| row.get(0),
            )
            .expect("load raw settings");
        let value: Value = serde_json::from_str(&raw).expect("parse migrated settings");
        assert_eq!(value, serde_json::json!({
            "serverUrl": "https://example.com",
            "autoStart": true,
            "startMinimized": false,
            "downloadPath": "D:/downloads",
            "autoAcceptFileOffers": false,
            "language": "en",
            "futureSetting": {"nested": true},
            "developerEnabled": cfg!(debug_assertions),
            "recordTraffic": true,
            "cliControlEnabled": true,
            "cliControlAllowBrowser": false,
            "cliControlAllowRemote": false,
        }));

        let settings = database
            .load_settings()
            .expect("load settings")
            .expect("settings");
        assert_eq!(settings.developer_enabled, cfg!(debug_assertions));
        assert!(settings.record_traffic);
        assert_eq!(migration_versions(&path).last(), Some(&34));

        let _ = fs::remove_file(path);
    }

    #[test]
    fn migration_28_preserves_existing_developer_settings_values() {
        let path = temp_db_path();
        seed_pre_developer_settings_migration(
            &path,
            Some(
                r#"{"serverUrl":"https://example.com","autoStart":true,"startMinimized":false,"downloadPath":"D:/downloads","autoAcceptFileOffers":true,"developerEnabled":false,"recordTraffic":false,"includeMessageBodies":true,"language":"en"}"#,
            ),
        );

        let database = Database::new(path.clone());
        database.initialize().expect("run v28");
        let settings = database
            .load_settings()
            .expect("load settings")
            .expect("settings");
        assert!(!settings.developer_enabled);
        assert!(!settings.record_traffic);

        let _ = fs::remove_file(path);
    }

    #[test]
    fn migration_28_applies_incrementally_without_settings() {
        let path = temp_db_path();
        seed_pre_developer_settings_migration(&path, None);
        assert_eq!(migration_versions(&path).last(), Some(&27));

        let database = Database::new(path.clone());
        database.initialize().expect("run v28");
        assert_eq!(migration_versions(&path).last(), Some(&34));
        assert!(database.load_settings().expect("load settings").is_none());

        let _ = fs::remove_file(path);
    }

    #[test]
    fn migration_28_does_not_rerun_after_it_is_applied() {
        let path = temp_db_path();
        seed_pre_developer_settings_migration(
            &path,
            Some(
                r#"{"serverUrl":"https://example.com","autoStart":true,"startMinimized":false,"downloadPath":"D:/downloads","autoAcceptFileOffers":true,"language":"en"}"#,
            ),
        );
        let database = Database::new(path.clone());
        database.initialize().expect("run v28");

        let connection = Connection::open(&path).expect("open migrated db");
        connection
            .execute(
                "UPDATE schema_migrations SET applied_at = 123 WHERE version = 28",
                [],
            )
            .expect("mark migration");
        drop(connection);

        database.initialize().expect("repeat startup");
        let connection = Connection::open(&path).expect("open repeated db");
        let (count, applied_at): (i64, i64) = connection
            .query_row(
                "SELECT COUNT(*), MAX(applied_at) FROM schema_migrations WHERE version = 28",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("load v28 marker");
        assert_eq!(count, 1);
        assert_eq!(applied_at, 123);

        let _ = fs::remove_file(path);
    }

    #[test]
    fn migration_28_rolls_back_on_corrupt_settings_json() {
        let path = temp_db_path();
        seed_pre_developer_settings_migration(&path, Some("{"));

        let database = Database::new(path.clone());
        assert!(database.initialize().is_err());

        let connection = Connection::open(&path).expect("open failed db");
        let migration_count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM schema_migrations WHERE version = 28",
                [],
                |row| row.get(0),
            )
            .expect("count v28 markers");
        let raw: String = connection
            .query_row(
                "SELECT value FROM kv_store WHERE key = 'settings'",
                [],
                |row| row.get(0),
            )
            .expect("load corrupt settings");
        assert_eq!(migration_count, 0);
        assert_eq!(raw, "{");

        let _ = fs::remove_file(path);
    }

    #[test]
    fn migration_28_rolls_back_settings_when_marker_insert_fails() {
        let path = temp_db_path();
        let original = r#"{"serverUrl":"https://example.com","autoStart":true,"startMinimized":false,"downloadPath":"D:/downloads","autoAcceptFileOffers":true,"language":"en"}"#;
        seed_pre_developer_settings_migration(&path, Some(original));
        let connection = Connection::open(&path).expect("open v27 db");
        connection.execute_batch(
            "CREATE TRIGGER reject_v28 BEFORE INSERT ON schema_migrations
             WHEN NEW.version = 28
             BEGIN SELECT RAISE(ABORT, 'forced v28 marker failure'); END;",
        ).expect("reject migration marker");
        drop(connection);

        let database = Database::new(path.clone());
        let error = database.initialize().expect_err("marker insert must fail");
        assert!(error.to_string().contains("forced v28 marker failure"));
        assert_eq!(migration_versions(&path).last(), Some(&27));
        let connection = Connection::open(&path).expect("open rolled back db");
        let (raw, updated_at): (String, i64) = connection.query_row(
            "SELECT value, updated_at FROM kv_store WHERE key = 'settings'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        ).expect("load rolled back settings");
        assert_eq!(raw, original);
        assert_eq!(updated_at, 0);

        connection.execute_batch("DROP TRIGGER reject_v28;").expect("allow retry");
        drop(connection);
        database.initialize().expect("retry v28");
        assert_eq!(migration_versions(&path).last(), Some(&34));
        assert!(database.load_settings().expect("strict settings").is_some());
        let _ = fs::remove_file(path);
    }

    #[test]
    fn migration_30_removes_include_message_bodies_and_preserves_unknown_fields() {
        let path = temp_db_path();
        seed_pre_remove_include_bodies_migration(
            &path,
            Some(
                r#"{"serverUrl":"https://example.com","autoStart":true,"startMinimized":false,"downloadPath":"D:/downloads","autoAcceptFileOffers":true,"developerEnabled":true,"recordTraffic":true,"includeMessageBodies":true,"language":"en","futureSetting":{"nested":true}}"#,
            ),
        );
        assert_eq!(migration_versions(&path).last(), Some(&29));

        let database = Database::new(path.clone());
        database.initialize().expect("run v30");

        let raw: String = Connection::open(&path)
            .expect("open migrated db")
            .query_row(
                "SELECT value FROM kv_store WHERE key = 'settings'",
                [],
                |row| row.get(0),
            )
            .expect("load raw settings");
        let value: Value = serde_json::from_str(&raw).expect("parse migrated settings");
        assert_eq!(
            value,
            serde_json::json!({
                "serverUrl": "https://example.com",
                "autoStart": true,
                "startMinimized": false,
                "downloadPath": "D:/downloads",
                "autoAcceptFileOffers": true,
                "developerEnabled": true,
                "recordTraffic": true,
                "cliControlEnabled": true,
                "cliControlAllowBrowser": false,
                "cliControlAllowRemote": false,
                "language": "en",
                "futureSetting": {"nested": true},
            })
        );
        assert_eq!(migration_versions(&path).last(), Some(&34));

        let connection = Connection::open(&path).expect("open migrated db");
        connection
            .execute("UPDATE schema_migrations SET applied_at = 456 WHERE version = 30", [])
            .expect("mark v30");
        drop(connection);
        database.initialize().expect("repeat startup");
        let applied_at: i64 = Connection::open(&path)
            .expect("open repeated db")
            .query_row(
                "SELECT applied_at FROM schema_migrations WHERE version = 30",
                [],
                |row| row.get(0),
            )
            .expect("load v30 applied_at");
        assert_eq!(applied_at, 456);

        let _ = fs::remove_file(path);
    }

    #[test]
    fn migration_30_rolls_back_when_marker_insert_fails() {
        let path = temp_db_path();
        let original = r#"{"serverUrl":"https://example.com","autoStart":true,"startMinimized":false,"downloadPath":"D:/downloads","autoAcceptFileOffers":true,"developerEnabled":true,"recordTraffic":true,"includeMessageBodies":true,"language":"en"}"#;
        seed_pre_remove_include_bodies_migration(&path, Some(original));
        let connection = Connection::open(&path).expect("open v29 db");
        connection
            .execute_batch(
                "CREATE TRIGGER reject_v30 BEFORE INSERT ON schema_migrations
                 WHEN NEW.version = 30
                 BEGIN SELECT RAISE(ABORT, 'forced v30 marker failure'); END;",
            )
            .expect("reject v30 marker");
        drop(connection);

        let database = Database::new(path.clone());
        let error = database.initialize().expect_err("v30 marker must fail");
        assert!(error.to_string().contains("forced v30 marker failure"));
        assert_eq!(migration_versions(&path).last(), Some(&29));
        let raw: String = Connection::open(&path)
            .expect("open rolled back db")
            .query_row(
                "SELECT value FROM kv_store WHERE key = 'settings'",
                [],
                |row| row.get(0),
            )
            .expect("load rolled back settings");
        assert_eq!(raw, original);

        Connection::open(&path)
            .unwrap()
            .execute_batch("DROP TRIGGER reject_v30;")
            .expect("allow retry");
        database.initialize().expect("retry v30");
        assert_eq!(migration_versions(&path).last(), Some(&34));
        let _ = fs::remove_file(path);
    }

    const PRE_CLI_CONTROL_SETTINGS: &str = r#"{"serverUrl":"https://example.com","autoStart":true,"startMinimized":false,"downloadPath":"D:/downloads","autoAcceptFileOffers":false,"developerEnabled":true,"recordTraffic":false,"language":"ja","futureSetting":{"nested":true}}"#;

    fn raw_settings(path: &std::path::Path) -> String {
        Connection::open(path)
            .expect("open db")
            .query_row(
                "SELECT value FROM kv_store WHERE key = 'settings'",
                [],
                |row| row.get(0),
            )
            .expect("load raw settings")
    }

    #[test]
    fn recent_messages_are_the_newest_filtered_and_oldest_first() {
        let path = temp_db_path();
        let database = Database::new(path.clone());
        database.initialize().expect("init");
        for (index, device) in ["a", "b", "a", "a", "b"].iter().enumerate() {
            database
                .save_message(&TextMessageRecord {
                    message_id: format!("m{index}"),
                    device_id: device.to_string(),
                    direction: "inbound".to_string(),
                    text: format!("text {index}"),
                    route: "lan".to_string(),
                    created_at: 1_000 + index as i64,
                    delivered_at: None,
                })
                .expect("save message");
        }
        let ids = |messages: Vec<TextMessageRecord>| {
            messages.into_iter().map(|message| message.message_id).collect::<Vec<_>>()
        };
        assert_eq!(ids(database.load_recent_messages(None, None, 3).unwrap()), ["m2", "m3", "m4"]);
        assert_eq!(ids(database.load_recent_messages(Some("a"), None, 10).unwrap()), ["m0", "m2", "m3"]);
        assert_eq!(ids(database.load_recent_messages(Some("a"), Some(1_002), 10).unwrap()), ["m3"]);
        assert!(database.load_recent_messages(Some("c"), None, 10).unwrap().is_empty());
        let _ = fs::remove_file(path);
    }

    #[test]
    fn recent_transfers_are_newest_first_and_filtered_by_device() {
        let path = temp_db_path();
        let database = Database::new(path.clone());
        database.initialize().expect("init");
        for (index, device) in ["a", "b", "a"].iter().enumerate() {
            database
                .save_transfer(&FileTransferRecord {
                    file_id: format!("f{index}"),
                    device_id: device.to_string(),
                    direction: "outbound".to_string(),
                    file_name: "a.txt".to_string(),
                    file_size: 12,
                    transferred_bytes: 12,
                    total_chunks: 1,
                    status: "completed".to_string(),
                    checksum: "sha256:test".to_string(),
                    route: "lan".to_string(),
                    temp_path: None,
                    final_path: None,
                    error: None,
                    protocol: "v3".to_string(),
                    item_count: 1,
                    file_count: 1,
                    dir_count: 0,
                    top_level_names: Vec::new(),
                    retry_count: 0,
                    result_json: None,
                    created_at: 1,
                    updated_at: 10 + index as i64,
                })
                .expect("save transfer");
        }
        let ids = |transfers: Vec<FileTransferRecord>| {
            transfers.into_iter().map(|transfer| transfer.file_id).collect::<Vec<_>>()
        };
        assert_eq!(ids(database.load_recent_transfers(None, 2).unwrap()), ["f2", "f1"]);
        assert_eq!(ids(database.load_recent_transfers(Some("a"), 10).unwrap()), ["f2", "f0"]);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn fresh_database_turns_cli_control_on_and_refuses_browsers_and_remote() {
        let path = temp_db_path();
        let database = Database::new(path.clone());
        database.initialize().expect("fresh init");
        assert_eq!(migration_versions(&path).last(), Some(&34));
        let settings = database
            .ensure_settings(AppSettings::new("D:/downloads".to_string()))
            .expect("default settings");
        let stored = database.load_settings().unwrap().unwrap();
        for settings in [settings, stored] {
            assert!(settings.cli_control_enabled);
            assert!(!settings.cli_control_allow_browser);
            assert!(!settings.cli_control_allow_remote);
        }
        let _ = fs::remove_file(path);
    }

    #[test]
    fn migration_34_adds_cli_control_defaults_and_preserves_other_fields() {
        let path = temp_db_path();
        seed_pre_cli_control_migration(&path, Some(PRE_CLI_CONTROL_SETTINGS));
        assert_eq!(migration_versions(&path).last(), Some(&33));

        let database = Database::new(path.clone());
        database.initialize().expect("run v34");

        let value: Value = serde_json::from_str(&raw_settings(&path)).expect("parse migrated settings");
        assert_eq!(
            value,
            serde_json::json!({
                "serverUrl": "https://example.com",
                "autoStart": true,
                "startMinimized": false,
                "downloadPath": "D:/downloads",
                "autoAcceptFileOffers": false,
                "developerEnabled": true,
                "recordTraffic": false,
                "cliControlEnabled": true,
                "cliControlAllowBrowser": false,
                "cliControlAllowRemote": false,
                "language": "ja",
                "futureSetting": {"nested": true},
            })
        );
        assert_eq!(migration_versions(&path).last(), Some(&34));
        let settings = database.load_settings().expect("strict settings").expect("settings");
        assert!(settings.cli_control_enabled);
        assert!(!settings.cli_control_allow_browser);
        assert!(!settings.cli_control_allow_remote);
        assert_eq!(settings.language, "ja");

        Connection::open(&path)
            .expect("open migrated db")
            .execute("UPDATE schema_migrations SET applied_at = 789 WHERE version = 34", [])
            .expect("mark v34");
        database.initialize().expect("repeat startup");
        let applied_at: i64 = Connection::open(&path)
            .expect("open repeated db")
            .query_row(
                "SELECT applied_at FROM schema_migrations WHERE version = 34",
                [],
                |row| row.get(0),
            )
            .expect("load v34 applied_at");
        assert_eq!(applied_at, 789);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn migration_34_keeps_cli_control_values_already_present() {
        let path = temp_db_path();
        let settings = r#"{"serverUrl":"https://example.com","autoStart":true,"startMinimized":false,"downloadPath":"D:/downloads","autoAcceptFileOffers":true,"developerEnabled":false,"recordTraffic":true,"cliControlEnabled":false,"cliControlAllowRemote":true,"language":"en"}"#;
        seed_pre_cli_control_migration(&path, Some(settings));
        let database = Database::new(path.clone());
        database.initialize().expect("run v34");
        let migrated = database.load_settings().expect("strict settings").expect("settings");
        assert!(!migrated.cli_control_enabled);
        assert!(!migrated.cli_control_allow_browser);
        assert!(migrated.cli_control_allow_remote);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn migration_34_applies_incrementally_without_settings() {
        let path = temp_db_path();
        seed_pre_cli_control_migration(&path, None);
        let database = Database::new(path.clone());
        database.initialize().expect("run v34 without settings");
        assert_eq!(migration_versions(&path).last(), Some(&34));
        assert!(database.load_settings().expect("load settings").is_none());
        let _ = fs::remove_file(path);
    }

    #[test]
    fn migration_34_rejects_settings_missing_required_fields() {
        let path = temp_db_path();
        let incomplete = r#"{"serverUrl":"https://example.com","language":"en"}"#;
        seed_pre_cli_control_migration(&path, Some(incomplete));
        let database = Database::new(path.clone());
        database.initialize().expect_err("incomplete settings must fail");
        assert_eq!(migration_versions(&path).last(), Some(&33));
        assert_eq!(raw_settings(&path), incomplete);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn migration_34_rolls_back_when_marker_insert_fails() {
        let path = temp_db_path();
        seed_pre_cli_control_migration(&path, Some(PRE_CLI_CONTROL_SETTINGS));
        Connection::open(&path)
            .expect("open v33 db")
            .execute_batch(
                "CREATE TRIGGER reject_v34 BEFORE INSERT ON schema_migrations
                 WHEN NEW.version = 34
                 BEGIN SELECT RAISE(ABORT, 'forced v34 marker failure'); END;",
            )
            .expect("reject v34 marker");

        let database = Database::new(path.clone());
        let error = database.initialize().expect_err("v34 marker must fail");
        assert!(error.to_string().contains("forced v34 marker failure"));
        assert_eq!(migration_versions(&path).last(), Some(&33));
        assert_eq!(raw_settings(&path), PRE_CLI_CONTROL_SETTINGS);

        Connection::open(&path)
            .unwrap()
            .execute_batch("DROP TRIGGER reject_v34;")
            .expect("allow retry");
        database.initialize().expect("retry v34");
        assert_eq!(migration_versions(&path).last(), Some(&34));
        let _ = fs::remove_file(path);
    }

    fn seed_pre_transport_traffic_migration(path: &std::path::Path) {
        let database = Database::new(path.to_path_buf());
        database.initialize().expect("initialize current schema");
        let connection = Connection::open(path).expect("open seeded db");
        connection
            .execute("DELETE FROM schema_migrations WHERE version >= 29", [])
            .expect("remove v29 marker");
        for (category, route, kind) in [
            ("message", Some("lan"), "message.v1.text"),
            ("message", Some("relay"), "file.v4.offer"),
            ("message", None, "message.v1.text"),
            ("ws", Some("lan"), "lan connect"),
            ("ws", Some("server"), "cloud connect"),
            ("ws", Some("tunnel"), "tunnel node connect"),
            ("rest", Some("server"), "GET /api/v1/devices"),
            ("tunnel", Some("server"), "POST /api/v1/tunnels"),
            ("data", Some("lan"), "GET /transfer/v4/x"),
            ("other", None, "misc"),
        ] {
            connection
                .execute(
                    "INSERT INTO traffic_events (created_at, direction, category, route, kind, size_bytes, status, duration_ms, detail)
                     VALUES (1, 'out', ?1, ?2, ?3, 7, 'ok', 3, '{\"kept\":true}')",
                    params![category, route, kind],
                )
                .expect("seed legacy traffic row");
        }
    }

    fn traffic_categories(path: &std::path::Path) -> Vec<(String, String)> {
        let connection = Connection::open(path).expect("open db");
        let mut statement = connection
            .prepare("SELECT kind, category FROM traffic_events ORDER BY id")
            .expect("prepare categories");
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .expect("query categories")
            .collect::<Result<_, _>>()
            .expect("collect categories")
    }

    #[test]
    fn migration_29_maps_traffic_categories_to_transports_and_keeps_rows() {
        let path = temp_db_path();
        seed_pre_transport_traffic_migration(&path);
        assert_eq!(migration_versions(&path).last(), Some(&28));

        let database = Database::new(path.clone());
        database.initialize().expect("run v29");
        let categories: Vec<String> = traffic_categories(&path).into_iter().map(|(_, category)| category).collect();
        assert_eq!(
            categories,
            ["lan", "cloud", "other", "lan", "cloud", "tunnel", "server", "tunnel", "data", "other"]
        );
        let (count, kept): (i64, i64) = Connection::open(&path)
            .unwrap()
            .query_row(
                "SELECT COUNT(*), SUM(detail = '{\"kept\":true}' AND size_bytes = 7 AND duration_ms = 3) FROM traffic_events",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!((count, kept), (10, 10));
        assert_eq!(migration_versions(&path).last(), Some(&34));

        // Repeated startup does not rerun the mapping.
        Connection::open(&path)
            .unwrap()
            .execute("UPDATE traffic_events SET category = 'message' WHERE kind = 'misc'", [])
            .unwrap();
        database.initialize().expect("repeat startup");
        assert_eq!(traffic_categories(&path).last().unwrap().1, "message");
        let _ = fs::remove_file(path);
    }

    #[test]
    fn migration_29_rolls_back_when_marker_insert_fails() {
        let path = temp_db_path();
        seed_pre_transport_traffic_migration(&path);
        let connection = Connection::open(&path).expect("open v28 db");
        connection
            .execute_batch(
                "CREATE TRIGGER reject_v29 BEFORE INSERT ON schema_migrations
                 WHEN NEW.version = 29
                 BEGIN SELECT RAISE(ABORT, 'forced v29 marker failure'); END;",
            )
            .expect("reject migration marker");
        drop(connection);

        let database = Database::new(path.clone());
        let error = database.initialize().expect_err("marker insert must fail");
        assert!(error.to_string().contains("forced v29 marker failure"));
        assert_eq!(migration_versions(&path).last(), Some(&28));
        assert_eq!(traffic_categories(&path)[0].1, "message");

        Connection::open(&path)
            .unwrap()
            .execute_batch("DROP TRIGGER reject_v29;")
            .expect("allow retry");
        database.initialize().expect("retry v29");
        assert_eq!(traffic_categories(&path)[0].1, "lan");
        let _ = fs::remove_file(path);
    }

    #[test]
    fn save_settings_normalizes_at_storage_boundary() {
        let path = temp_db_path();
        let database = Database::new(path.clone());
        database.initialize().expect("db init");

        database
            .save_settings(&AppSettings {
                server_url: " http://127.0.0.1:8080/ ".to_string(),
                auto_start: true,
                start_minimized: true,
                download_path: " D:/downloads ".to_string(),
                auto_accept_file_offers: true,
                developer_enabled: false,
                record_traffic: true,
                cli_control_enabled: false,
                cli_control_allow_browser: true,
                cli_control_allow_remote: true,
                language: "unknown".to_string(),
            })
            .expect("save settings");

        let settings = database
            .load_settings()
            .expect("load settings")
            .expect("settings");

        assert_eq!(settings.server_url, "http://127.0.0.1:8080");
        assert_eq!(settings.download_path, "D:/downloads");
        assert!(settings.auto_accept_file_offers);
        assert!(!settings.cli_control_enabled);
        assert!(settings.cli_control_allow_browser);
        assert!(settings.cli_control_allow_remote);
        assert_eq!(settings.language, crate::i18n::default_language_code());

        let _ = fs::remove_file(path);
    }

    #[test]
    fn save_music_providers_canonicalizes_at_storage_boundary() {
        let path = temp_db_path();
        let database = Database::new(path.clone());
        database.initialize().expect("db init");

        database
            .save_music_providers(&[
                MusicProviderConfig {
                    id: "unknown".to_string(),
                    enabled: true,
                    priority: 99,
                },
                MusicProviderConfig {
                    id: " ncm ".to_string(),
                    enabled: true,
                    priority: 42,
                },
                MusicProviderConfig {
                    id: "qqmusic".to_string(),
                    enabled: false,
                    priority: 7,
                },
                MusicProviderConfig {
                    id: "ncm".to_string(),
                    enabled: false,
                    priority: 0,
                },
            ])
            .expect("save music providers");

        let providers = database
            .load_music_providers()
            .expect("load music providers");
        assert_eq!(providers.len(), 2);
        assert_eq!(providers[0].id, "ncm");
        assert!(providers[0].enabled);
        assert_eq!(providers[0].priority, 0);
        assert_eq!(providers[1].id, "qqmusic");
        assert!(!providers[1].enabled);
        assert_eq!(providers[1].priority, 1);

        let _ = fs::remove_file(path);
    }

    #[test]
    fn persists_local_only_device_identity() {
        let path = std::env::temp_dir().join(format!("colink-db-{}.sqlite", Uuid::new_v4()));
        let database = Database::new(path.clone());
        database.initialize().expect("db init");

        database
            .save_device_identity(&DeviceIdentity {
                user_id: None,
                device_id: "device-1".to_string(),
                name: "Desktop".to_string(),
                device_type: "windows".to_string(),
                public_key: "pk".to_string(),
                private_key: "sk".to_string(),
                cloud_key_sync_pending: false,
            })
            .expect("save identity");

        let identity = database
            .load_device_identity()
            .expect("load identity")
            .expect("identity");

        assert_eq!(identity.user_id, None);
        assert_eq!(identity.device_id, "device-1");

        let _ = fs::remove_file(path);
    }

    #[test]
    fn migrates_legacy_database_and_preserves_records() {
        let path = temp_db_path();
        create_legacy_database(&path);

        let database = Database::new(path.clone());
        database.initialize().expect("db init");

        let settings = database
            .load_settings()
            .expect("load settings")
            .expect("settings");
        assert_eq!(settings.server_url, "http://127.0.0.1:8080");
        assert_eq!(settings.download_path, "D:/downloads");
        assert_eq!(settings.language, crate::i18n::default_language_code());

        let session = database
            .load_session()
            .expect("load session")
            .expect("session");
        assert_eq!(session.username, "");
        assert_eq!(session.access_token_refresh_at, 63);

        let identity = database
            .load_device_identity()
            .expect("load identity")
            .expect("identity");
        assert_eq!(identity.user_id.as_deref(), Some("user-1"));
        assert_eq!(identity.name, "Desktop");
        assert!(!identity.cloud_key_sync_pending);

        let devices = database.load_cached_devices().expect("load devices");
        assert_eq!(devices.len(), 1);
        assert!(devices[0].cloud_available);
        assert!(!devices[0].lan_available);
        assert_eq!(devices[0].active_route, None);
        assert_eq!(devices[0].device_sources, Vec::<String>::new());
        assert_eq!(devices[0].security_state, "unverified");
        assert_eq!(devices[0].public_key_updated_at, None);

        let messages = database.load_messages(10).expect("load messages");
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].message_id, "m1");

        let music_providers = database
            .load_music_providers()
            .expect("load music providers");
        assert_eq!(music_providers.len(), 2);
        assert_eq!(music_providers[0].id, "qqmusic");
        assert!(music_providers[0].enabled);
        assert_eq!(music_providers[0].priority, 0);
        assert_eq!(music_providers[1].id, "ncm");
        assert!(music_providers[1].enabled);
        assert_eq!(music_providers[1].priority, 1);

        assert_eq!(
            migration_versions(&path),
            vec![
                1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23,
                24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34
            ]
        );

        let _ = fs::remove_file(path);
    }

    #[test]
    fn initialize_is_idempotent_after_migrations() {
        let path = temp_db_path();
        let database = Database::new(path.clone());

        database.initialize().expect("first init");
        database.initialize().expect("second init");

        assert_eq!(
            migration_versions(&path),
            vec![
                1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23,
                24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34
            ]
        );

        let _ = fs::remove_file(path);
    }

    #[test]
    fn applies_music_provider_migration_after_v12() {
        let path = temp_db_path();
        create_legacy_database(&path);
        let database = Database::new(path.clone());
        database.initialize().expect("db init");

        let connection = Connection::open(&path).expect("open db");
        connection
            .execute(
                "DELETE FROM schema_migrations WHERE version IN (13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34)",
                [],
            )
            .expect("remove v13 marker");
        connection
            .execute("DROP TABLE music_providers", [])
            .expect("drop music providers");
        drop(connection);

        let database = Database::new(path.clone());
        database.initialize().expect("rerun db init");

        let providers = database
            .load_music_providers()
            .expect("load music providers");
        assert_eq!(
            providers
                .iter()
                .map(|provider| (provider.id.as_str(), provider.enabled, provider.priority))
                .collect::<Vec<_>>(),
            vec![("qqmusic", true, 0), ("ncm", true, 1)]
        );
        assert_eq!(
            migration_versions(&path),
            vec![
                1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23,
                24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34
            ]
        );

        let _ = fs::remove_file(path);
    }

    #[test]
    fn applies_incremental_migration_after_baseline() {
        let path = temp_db_path();
        create_legacy_database(&path);
        let connection = Connection::open(&path).expect("open legacy db");
        connection
            .execute_batch(
                "
                CREATE TABLE schema_migrations (
                    version INTEGER PRIMARY KEY,
                    name TEXT NOT NULL,
                    applied_at INTEGER NOT NULL
                );
                INSERT INTO schema_migrations (version, name, applied_at)
                VALUES (1, 'baseline', 1);
                ",
            )
            .expect("seed migration");
        drop(connection);

        let database = Database::new(path.clone());
        database.initialize().expect("db init");

        let identity = database
            .load_device_identity()
            .expect("load identity")
            .expect("identity");
        assert!(!identity.cloud_key_sync_pending);
        let settings = database
            .load_settings()
            .expect("load settings")
            .expect("settings");
        assert!(settings.auto_accept_file_offers);
        assert_eq!(
            migration_versions(&path),
            vec![
                1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23,
                24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34
            ]
        );

        let _ = fs::remove_file(path);
    }

    #[test]
    fn applies_public_key_timestamp_migration_after_normalized_records() {
        let path = temp_db_path();
        create_legacy_database(&path);
        let database = Database::new(path.clone());
        database.initialize().expect("db init");

        let connection = Connection::open(&path).expect("open db");
        connection
            .execute(
                "DELETE FROM schema_migrations WHERE version IN (3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34)",
                [],
            )
            .expect("remove v3 marker");
        connection
            .execute(
                "UPDATE kv_store SET value = ?2 WHERE key = ?1",
                params![
                    "device_cache",
                    r#"[{
                        "deviceId": "device-2",
                        "name": "Peer",
                        "type": "windows",
                        "online": true,
                        "lastSeen": null,
                        "publicKey": "peer-pk",
                        "cloudAvailable": true,
                        "lanAvailable": false,
                        "activeRoute": null,
                        "deviceSources": [],
                        "securityState": "unverified"
                    }]"#
                ],
            )
            .expect("seed v2 cache");
        drop(connection);

        let database = Database::new(path.clone());
        database.initialize().expect("rerun db init");

        let devices = database.load_cached_devices().expect("load devices");
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].public_key_updated_at, None);
        assert_eq!(
            migration_versions(&path),
            vec![
                1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23,
                24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34
            ]
        );

        let _ = fs::remove_file(path);
    }

    #[test]
    fn migrates_lan_trust_json_to_table_and_normalizes_seconds() {
        let path = temp_db_path();
        create_legacy_database(&path);
        let connection = Connection::open(&path).expect("open legacy db");
        connection
            .execute(
                "
                INSERT INTO kv_store (key, value, updated_at)
                VALUES (?1, ?2, 1)
                ",
                params![
                    "lan_trust",
                    r#"[
                        {
                            "deviceId": "peer-ms",
                            "name": "Peer Millis",
                            "publicKey": "pk-ms",
                            "trustedAt": 1780077510545
                        },
                        {
                            "deviceId": "peer-sec",
                            "name": "Peer Seconds",
                            "publicKey": "pk-sec",
                            "trustedAt": 1780045153
                        }
                    ]"#
                ],
            )
            .expect("insert legacy lan trust");
        drop(connection);

        let database = Database::new(path.clone());
        database.initialize().expect("db init");

        let trusts = database.load_trusted_peer_keys().expect("load trusts");
        assert_eq!(trusts.len(), 2);
        let millis = trusts
            .iter()
            .find(|record| record.device_id == "peer-ms")
            .expect("millis trust");
        assert_eq!(millis.key_updated_at, 1_780_077_510_545);
        assert!(millis.trusted_by_lan);
        assert!(!millis.trusted_by_cloud);
        let seconds = trusts
            .iter()
            .find(|record| record.device_id == "peer-sec")
            .expect("seconds trust");
        assert_eq!(seconds.key_updated_at, 1_780_045_153_000);
        assert!(seconds.trusted_by_lan);
        assert!(!seconds.trusted_by_cloud);

        let connection = Connection::open(&path).expect("open migrated db");
        let legacy_count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM kv_store WHERE key = ?1",
                params!["lan_trust"],
                |row| row.get(0),
            )
            .expect("count legacy lan trust");
        assert_eq!(legacy_count, 0);
        assert_eq!(
            migration_versions(&path),
            vec![
                1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23,
                24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34
            ]
        );

        let _ = fs::remove_file(path);
    }

    #[test]
    fn migrates_existing_lan_trusts_table_to_trusted_peer_keys() {
        let path = temp_db_path();
        create_legacy_database(&path);
        let database = Database::new(path.clone());
        database.initialize().expect("db init");

        let connection = Connection::open(&path).expect("open db");
        connection
            .execute(
                "DELETE FROM schema_migrations WHERE version IN (5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34)",
                [],
            )
            .expect("remove v5 marker");
        connection
            .execute_batch(
                "
                CREATE TABLE lan_trusts (
                    device_id TEXT PRIMARY KEY,
                    name TEXT NOT NULL,
                    public_key TEXT NOT NULL,
                    trusted_at INTEGER NOT NULL
                );
                INSERT INTO lan_trusts (device_id, name, public_key, trusted_at)
                VALUES ('peer-old-table', 'Old Table Peer', 'pk-old-table', 1780045153);
                ",
            )
            .expect("seed old lan_trusts table");
        drop(connection);

        let database = Database::new(path.clone());
        database.initialize().expect("rerun db init");

        let trusts = database.load_trusted_peer_keys().expect("load trusts");
        let record = trusts
            .iter()
            .find(|record| record.device_id == "peer-old-table")
            .expect("migrated old table trust");
        assert_eq!(record.key_updated_at, 1_780_045_153_000);
        assert!(record.trusted_by_lan);
        assert!(!record.trusted_by_cloud);

        let connection = Connection::open(&path).expect("open migrated db");
        let old_table_exists: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'lan_trusts'",
                [],
                |row| row.get(0),
            )
            .expect("check old table");
        assert_eq!(old_table_exists, 0);
        assert_eq!(
            migration_versions(&path),
            vec![
                1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23,
                24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34
            ]
        );

        let _ = fs::remove_file(path);
    }

    #[test]
    fn migrates_lan_trust_device_source_to_trusted_peer_key() {
        let path = temp_db_path();
        create_legacy_database(&path);
        let database = Database::new(path.clone());
        database.initialize().expect("db init");

        let connection = Connection::open(&path).expect("open db");
        connection
            .execute(
                "DELETE FROM schema_migrations WHERE version IN (6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34)",
                [],
            )
            .expect("remove v6 marker");
        connection
            .execute(
                "UPDATE kv_store SET value = ?2 WHERE key = ?1",
                params![
                    "device_cache",
                    r#"[{
                        "deviceId": "device-2",
                        "name": "Peer",
                        "type": "windows",
                        "online": false,
                        "lastSeen": null,
                        "publicKey": "peer-pk",
                        "publicKeyUpdatedAt": null,
                        "cloudAvailable": false,
                        "lanAvailable": false,
                        "activeRoute": null,
                        "deviceSources": ["lan_trust"],
                        "securityState": "verified"
                    }]"#
                ],
            )
            .expect("seed old source");
        drop(connection);

        let database = Database::new(path.clone());
        database.initialize().expect("rerun db init");

        let devices = database.load_cached_devices().expect("load devices");
        assert_eq!(
            devices[0].device_sources,
            vec!["trusted_peer_key".to_string()]
        );
        assert_eq!(
            migration_versions(&path),
            vec![
                1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23,
                24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34
            ]
        );

        let _ = fs::remove_file(path);
    }

    #[test]
    fn migrates_lan_paired_column_from_trusted_at() {
        let path = temp_db_path();
        let connection = Connection::open(&path).expect("open db");
        connection
            .execute_batch(super::BASELINE_SCHEMA_SQL)
            .expect("create baseline schema");
        connection
            .execute_batch(
                "
                CREATE TABLE schema_migrations (
                    version INTEGER PRIMARY KEY,
                    name TEXT NOT NULL,
                    applied_at INTEGER NOT NULL
                );
                INSERT INTO schema_migrations (version, name, applied_at)
                VALUES
                    (1, 'baseline', 1),
                    (2, 'normalize_kv_records', 1),
                    (3, 'add_device_public_key_updated_at', 1),
                    (4, 'move_trusted_peer_keys_to_table', 1),
                    (5, 'migrate_lan_trusts_table_to_trusted_peer_keys', 1),
                    (6, 'rename_lan_trust_device_source', 1);
                DROP TABLE IF EXISTS trusted_peer_keys;
                CREATE TABLE trusted_peer_keys (
                    device_id TEXT PRIMARY KEY,
                    name TEXT NOT NULL,
                    public_key TEXT NOT NULL,
                    key_updated_at INTEGER NOT NULL,
                    trusted_at INTEGER
                );
                INSERT INTO trusted_peer_keys (device_id, name, public_key, key_updated_at, trusted_at)
                VALUES
                    ('paired', 'Paired', 'pk-paired', 2000, 2000),
                    ('cloud', 'Cloud', 'pk-cloud', 3000, NULL);
                ",
            )
            .expect("seed v6 db");
        drop(connection);

        let database = Database::new(path.clone());
        database.initialize().expect("db init");

        let trusts = database.load_trusted_peer_keys().expect("load trusts");
        let paired = trusts
            .iter()
            .find(|record| record.device_id == "paired")
            .expect("paired record");
        let cloud = trusts
            .iter()
            .find(|record| record.device_id == "cloud")
            .expect("cloud record");
        assert!(paired.trusted_by_lan);
        assert!(!paired.trusted_by_cloud);
        assert!(!cloud.trusted_by_lan);
        assert!(!cloud.trusted_by_cloud);
        assert_eq!(
            migration_versions(&path),
            vec![
                1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23,
                24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34
            ]
        );

        let _ = fs::remove_file(path);
    }

    #[test]
    fn upgrades_v7_settings_without_retaining_clipboard_sync() {
        let path = temp_db_path();
        let connection = Connection::open(&path).expect("open db");
        connection
            .execute_batch(super::BASELINE_SCHEMA_SQL)
            .expect("create baseline schema");
        connection
            .execute_batch(super::TRUSTED_PEER_KEYS_SCHEMA_SQL)
            .expect("create trusted peer schema");
        connection
            .execute_batch(
                "
                CREATE TABLE schema_migrations (
                    version INTEGER PRIMARY KEY,
                    name TEXT NOT NULL,
                    applied_at INTEGER NOT NULL
                );
                INSERT INTO schema_migrations (version, name, applied_at)
                VALUES
                    (1, 'baseline', 1),
                    (2, 'normalize_kv_records', 1),
                    (3, 'add_device_public_key_updated_at', 1),
                    (4, 'move_trusted_peer_keys_to_table', 1),
                    (5, 'migrate_lan_trusts_table_to_trusted_peer_keys', 1),
                    (6, 'rename_lan_trust_device_source', 1),
                    (7, 'add_lan_paired_to_trusted_peer_keys', 1);
                ",
            )
            .expect("seed v7 migrations");
        connection
            .execute(
                "
                INSERT INTO kv_store (key, value, updated_at)
                VALUES (?1, ?2, 1)
                ",
                params![
                    "settings",
                    r#"{
                        "serverUrl": "http://127.0.0.1:8080",
                        "autoStart": true,
                        "startMinimized": true,
                        "lanDiscovery": true,
                        "downloadPath": "D:/downloads",
                        "notifications": true,
                        "language": "en"
                    }"#
                ],
            )
            .expect("seed settings");
        drop(connection);

        let database = Database::new(path.clone());
        database.initialize().expect("db init");

        let settings = database
            .load_settings()
            .expect("load settings")
            .expect("settings");
        assert_eq!(settings.download_path, "D:/downloads");
        let connection = Connection::open(&path).expect("open migrated db");
        let raw: String = connection
            .query_row(
                "SELECT value FROM kv_store WHERE key = ?1",
                params!["settings"],
                |row| row.get(0),
            )
            .expect("load raw settings");
        let value: Value = serde_json::from_str(&raw).expect("parse settings");
        assert!(value.get("clipboardSync").is_none());
        assert_eq!(
            migration_versions(&path),
            vec![
                1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23,
                24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34
            ]
        );

        let _ = fs::remove_file(path);
    }

    #[test]
    fn removes_existing_clipboard_sync_setting() {
        let path = temp_db_path();
        let database = Database::new(path.clone());
        database.initialize().expect("db init");

        let connection = Connection::open(&path).expect("open db");
        connection
            .execute(
                "DELETE FROM schema_migrations WHERE version IN (24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34)",
                [],
            )
            .expect("remove v24 marker");
        connection
            .execute(
                "INSERT INTO kv_store (key, value, updated_at) VALUES (?1, ?2, 1)",
                params![
                    "settings",
                    r#"{
                        "serverUrl": "http://127.0.0.1:8080",
                        "autoStart": true,
                        "startMinimized": true,
                        "downloadPath": "D:/downloads",
                        "clipboardSync": false,
                        "autoAcceptFileOffers": true,
                        "language": "en"
                    }"#
                ],
            )
            .expect("seed v23 settings");
        drop(connection);

        database.initialize().expect("run v24 migration");
        let connection = Connection::open(&path).expect("open migrated db");
        let raw: String = connection
            .query_row(
                "SELECT value FROM kv_store WHERE key = ?1",
                params!["settings"],
                |row| row.get(0),
            )
            .expect("load raw settings");
        let value: Value = serde_json::from_str(&raw).expect("parse settings");
        assert!(value.get("clipboardSync").is_none());
        assert_eq!(
            migration_versions(&path),
            vec![
                1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23,
                24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34
            ]
        );

        let _ = fs::remove_file(path);
    }

    #[test]
    fn adds_delivery_receipts_to_existing_messages() {
        let path = temp_db_path();
        let database = Database::new(path.clone());
        database.initialize().expect("db init");

        let connection = Connection::open(&path).expect("open db");
        connection
            .execute_batch(
                "
                DELETE FROM schema_migrations WHERE version IN (25, 26, 27, 28, 29, 30, 31, 32, 33, 34);
                ALTER TABLE messages RENAME TO messages_with_delivery;
                CREATE TABLE messages (
                    message_id TEXT PRIMARY KEY,
                    device_id TEXT NOT NULL,
                    direction TEXT NOT NULL,
                    text TEXT NOT NULL,
                    route TEXT NOT NULL,
                    created_at INTEGER NOT NULL
                );
                INSERT INTO messages (message_id, device_id, direction, text, route, created_at)
                SELECT message_id, device_id, direction, text, route, created_at
                FROM messages_with_delivery;
                DROP TABLE messages_with_delivery;
                INSERT INTO messages (message_id, device_id, direction, text, route, created_at)
                VALUES ('legacy-message', 'peer-1', 'outbound', 'hello', 'cloud', 1);
                ",
            )
            .expect("seed v24 messages");
        drop(connection);

        database.initialize().expect("run v25 migration");
        let messages = database.load_messages(10).expect("load migrated messages");
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].message_id, "legacy-message");
        assert_eq!(messages[0].delivered_at, None);
        assert_eq!(
            migration_versions(&path),
            vec![
                1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23,
                24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34
            ]
        );

        let _ = fs::remove_file(path);
    }

    #[test]
    fn adds_file_transfer_v4_metadata_to_existing_rows() {
        let path = temp_db_path();
        let database = Database::new(path.clone());
        database.initialize().expect("db init");

        let connection = Connection::open(&path).expect("open db");
        connection
            .execute_batch(
                "
                DELETE FROM schema_migrations WHERE version IN (26, 27, 28, 29, 30, 31, 32, 33, 34);
                ALTER TABLE file_transfers RENAME TO file_transfers_with_v4;
                CREATE TABLE file_transfers (
                    file_id TEXT PRIMARY KEY,
                    device_id TEXT NOT NULL,
                    direction TEXT NOT NULL,
                    file_name TEXT NOT NULL,
                    file_size INTEGER NOT NULL,
                    transferred_bytes INTEGER NOT NULL,
                    total_chunks INTEGER NOT NULL,
                    status TEXT NOT NULL,
                    checksum TEXT NOT NULL,
                    route TEXT NOT NULL,
                    temp_path TEXT,
                    final_path TEXT,
                    error TEXT,
                    created_at INTEGER NOT NULL,
                    updated_at INTEGER NOT NULL
                );
                INSERT INTO file_transfers (
                    file_id, device_id, direction, file_name, file_size,
                    transferred_bytes, total_chunks, status, checksum, route,
                    temp_path, final_path, error, created_at, updated_at
                ) VALUES (
                    'legacy-transfer', 'peer-1', 'inbound', 'legacy.txt', 4,
                    4, 1, 'completed', 'none:', 'lan', NULL,
                    'C:/Downloads/legacy.txt', NULL, 1, 2
                );
                DROP TABLE file_transfers_with_v4;
                ",
            )
            .expect("seed v25 file transfer");
        drop(connection);

        database.initialize().expect("run v26 migration");
        database.initialize().expect("v26 migration is idempotent");
        let transfer = database
            .load_transfer("legacy-transfer")
            .expect("load legacy transfer")
            .expect("legacy transfer exists");
        assert_eq!(transfer.protocol, "legacy");
        assert_eq!(transfer.item_count, 1);
        assert_eq!(transfer.retry_count, 0);
        assert_eq!(transfer.result_json, None);
        assert_eq!(migration_versions(&path).last(), Some(&34));

        let _ = fs::remove_file(path);
    }

    #[test]
    fn migrates_auto_accept_file_offers_setting_from_v16() {
        let path = temp_db_path();
        let database = Database::new(path.clone());
        database.initialize().expect("db init");

        let connection = Connection::open(&path).expect("open db");
        connection
            .execute("DELETE FROM schema_migrations WHERE version IN (17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34)", [])
            .expect("remove v17 and v18 markers");
        connection
            .execute(
                "
                INSERT INTO kv_store (key, value, updated_at)
                VALUES (?1, ?2, 1)
                ON CONFLICT(key) DO UPDATE
                SET value = excluded.value, updated_at = excluded.updated_at
                ",
                params![
                    "settings",
                    r#"{
                        "serverUrl": "http://127.0.0.1:8080",
                        "autoStart": true,
                        "startMinimized": true,
                        "downloadPath": "D:/downloads",
                        "clipboardSync": true,
                        "language": "en"
                    }"#
                ],
            )
            .expect("seed v16 settings");
        drop(connection);

        let database = Database::new(path.clone());
        database.initialize().expect("migrate v17");
        let settings = database
            .load_settings()
            .expect("load settings")
            .expect("settings");
        assert!(settings.auto_accept_file_offers);

        let _ = fs::remove_file(path);
    }

    #[test]
    fn migrates_always_enabled_settings_out_of_settings_json() {
        let path = temp_db_path();
        let database = Database::new(path.clone());
        database.initialize().expect("db init");

        let connection = Connection::open(&path).expect("open db");
        connection
            .execute("DELETE FROM schema_migrations WHERE version IN (15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34)", [])
            .expect("remove v15 marker");
        connection
            .execute(
                "
                INSERT INTO kv_store (key, value, updated_at)
                VALUES (?1, ?2, 1)
                ON CONFLICT(key) DO UPDATE
                SET value = excluded.value, updated_at = excluded.updated_at
                ",
                params![
                    "settings",
                    r#"{
                        "serverUrl": "http://127.0.0.1:8080",
                        "autoStart": true,
                        "startMinimized": true,
                        "lanDiscovery": false,
                        "downloadPath": "D:/downloads",
                        "notifications": false,
                        "clipboardSync": true,
                        "language": "en"
                    }"#
                ],
            )
            .expect("seed old settings");
        drop(connection);

        let database = Database::new(path.clone());
        database.initialize().expect("db init");
        let settings = database
            .load_settings()
            .expect("load settings")
            .expect("settings");
        assert_eq!(settings.download_path, "D:/downloads");

        let connection = Connection::open(&path).expect("open db");
        let raw: String = connection
            .query_row(
                "SELECT value FROM kv_store WHERE key = ?1",
                params!["settings"],
                |row| row.get(0),
            )
            .expect("load raw settings");
        let value: Value = serde_json::from_str(&raw).expect("parse settings");
        assert!(value.get("lanDiscovery").is_none());
        assert!(value.get("notifications").is_none());

        let _ = fs::remove_file(path);
    }

    #[test]
    fn migrates_lan_state_from_lan_available() {
        let path = temp_db_path();
        create_legacy_database(&path);
        let database = Database::new(path.clone());
        database.initialize().expect("db init");

        let connection = Connection::open(&path).expect("open db");
        connection
            .execute(
                "DELETE FROM schema_migrations WHERE version IN (9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34)",
                [],
            )
            .expect("remove v9 marker");
        connection
            .execute(
                "UPDATE kv_store SET value = ?2 WHERE key = ?1",
                params![
                    "device_cache",
                    r#"[{
                        "deviceId": "device-2",
                        "name": "Peer",
                        "type": "windows",
                        "online": true,
                        "lastSeen": null,
                        "publicKey": "peer-pk",
                        "publicKeyUpdatedAt": null,
                        "cloudAvailable": false,
                        "lanAvailable": true,
                        "activeRoute": "lan",
                        "deviceSources": ["trusted_peer_key"],
                        "securityState": "verified"
                    }]"#
                ],
            )
            .expect("seed v8 cache");
        drop(connection);

        let database = Database::new(path.clone());
        database.initialize().expect("rerun db init");

        let devices = database.load_cached_devices().expect("load devices");
        assert_eq!(devices[0].lan_state, "alive");
        assert_eq!(
            migration_versions(&path),
            vec![
                1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23,
                24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34
            ]
        );

        let _ = fs::remove_file(path);
    }

    #[test]
    fn rejects_database_newer_than_application() {
        let path = temp_db_path();
        let connection = Connection::open(&path).expect("open db");
        connection
            .execute_batch(
                "
                CREATE TABLE schema_migrations (
                    version INTEGER PRIMARY KEY,
                    name TEXT NOT NULL,
                    applied_at INTEGER NOT NULL
                );
                INSERT INTO schema_migrations (version, name, applied_at)
                VALUES (99, 'future', 1);
                ",
            )
            .expect("seed future migration");
        drop(connection);

        let database = Database::new(path.clone());
        let error = database.initialize().expect_err("future db rejected");
        assert!(error
            .to_string()
            .contains("newer than this application supports"));

        let _ = fs::remove_file(path);
    }

    #[test]
    fn rolls_back_failed_migration() {
        let path = temp_db_path();
        create_legacy_database(&path);
        let connection = Connection::open(&path).expect("open legacy db");
        connection
            .execute(
                "UPDATE kv_store SET value = ?2 WHERE key = ?1",
                params!["session", r#"{"userId":"user-1"}"#],
            )
            .expect("corrupt session");
        drop(connection);

        let database = Database::new(path.clone());
        assert!(database.initialize().is_err());

        let connection = Connection::open(&path).expect("open failed db");
        let versions = connection
            .prepare("SELECT version FROM schema_migrations ORDER BY version")
            .expect("prepare versions")
            .query_map([], |row| row.get::<_, i64>(0))
            .expect("query versions")
            .collect::<Result<Vec<_>, _>>()
            .expect("collect versions");
        assert_eq!(versions, vec![1]);

        let raw_identity: String = connection
            .query_row(
                "SELECT value FROM kv_store WHERE key = ?1",
                params!["device_identity"],
                |row| row.get(0),
            )
            .expect("identity json");
        assert!(!raw_identity.contains("cloudKeySyncPending"));

        let raw_cache: String = connection
            .query_row(
                "SELECT value FROM kv_store WHERE key = ?1",
                params!["device_cache"],
                |row| row.get(0),
            )
            .expect("device cache json");
        assert!(!raw_cache.contains("publicKeyUpdatedAt"));

        let _ = fs::remove_file(path);
    }

    #[test]
    fn ensure_trusted_peer_keys_preserves_newer_local_pairing() {
        let path = temp_db_path();
        let database = Database::new(path.clone());
        database.initialize().expect("db init");

        database
            .save_trusted_peer_keys(&[TrustedPeerKeyRecord {
                device_id: "peer-1".to_string(),
                name: "old".to_string(),
                public_key: "local-new".to_string(),
                key_updated_at: 2_000_000_000_000,
                trusted_by_lan: true,
                trusted_by_cloud: false,
            }])
            .expect("save trust");

        database
            .ensure_trusted_peer_keys_for_devices(
                &[DeviceInfo {
                    device_id: "peer-1".to_string(),
                    name: "cloud-name".to_string(),
                    device_type: "windows".to_string(),
                    online: true,
                    cloud_available: true,
                    last_seen: None,
                    public_key: "cloud-old".to_string(),
                    public_key_updated_at: Some(1_000_000_000_000),
                    local_ip: None,
                    local_port: None,
                    lan_available: false,
                    lan_state: "unavailable".to_string(),
                    active_route: None,
                    device_sources: vec!["cloud".to_string()],
                    trusted_by_lan: false,
                    trusted_by_cloud: false,
                    security_state: "unverified".to_string(),
                }],
                None,
            )
            .expect("ensure trusts");

        let trusts = database.load_trusted_peer_keys().expect("load trusts");
        assert_eq!(trusts.len(), 1);
        assert_eq!(trusts[0].name, "cloud-name");
        assert_eq!(trusts[0].public_key, "local-new");
        assert_eq!(trusts[0].key_updated_at, 2_000_000_000_000);
        assert!(trusts[0].trusted_by_lan);
        assert!(!trusts[0].trusted_by_cloud);

        let _ = fs::remove_file(path);
    }

    #[test]
    fn clear_device_cloud_trust_preserves_lan_pairing() {
        let path = temp_db_path();
        let database = Database::new(path.clone());
        database.initialize().expect("db init");

        database
            .save_trusted_peer_keys(&[
                TrustedPeerKeyRecord {
                    device_id: "lan-peer".to_string(),
                    name: "LAN peer".to_string(),
                    public_key: "lan-key".to_string(),
                    key_updated_at: 1,
                    trusted_by_lan: true,
                    trusted_by_cloud: true,
                },
                TrustedPeerKeyRecord {
                    device_id: "cloud-peer".to_string(),
                    name: "Cloud peer".to_string(),
                    public_key: "cloud-key".to_string(),
                    key_updated_at: 1,
                    trusted_by_lan: false,
                    trusted_by_cloud: true,
                },
            ])
            .expect("save trusts");

        database
            .clear_device_cloud_trust("lan-peer")
            .expect("clear LAN peer cloud trust");
        database
            .clear_device_cloud_trust("cloud-peer")
            .expect("clear cloud-only trust");

        let trusts = database.load_trusted_peer_keys().expect("load trusts");
        assert_eq!(trusts.len(), 1);
        assert_eq!(trusts[0].device_id, "lan-peer");
        assert!(trusts[0].trusted_by_lan);
        assert!(!trusts[0].trusted_by_cloud);

        let _ = fs::remove_file(path);
    }

    #[test]
    fn ensure_trusted_peer_keys_accepts_newer_cloud_key() {
        let path = temp_db_path();
        let database = Database::new(path.clone());
        database.initialize().expect("db init");

        database
            .save_trusted_peer_keys(&[TrustedPeerKeyRecord {
                device_id: "peer-1".to_string(),
                name: "old".to_string(),
                public_key: "local-old".to_string(),
                key_updated_at: 1_000_000_000_000,
                trusted_by_lan: true,
                trusted_by_cloud: false,
            }])
            .expect("save trust");

        database
            .ensure_trusted_peer_keys_for_devices(
                &[DeviceInfo {
                    device_id: "peer-1".to_string(),
                    name: "cloud-name".to_string(),
                    device_type: "windows".to_string(),
                    online: true,
                    cloud_available: true,
                    last_seen: None,
                    public_key: "cloud-new".to_string(),
                    public_key_updated_at: Some(2_000_000_000_000),
                    local_ip: None,
                    local_port: None,
                    lan_available: false,
                    lan_state: "unavailable".to_string(),
                    active_route: None,
                    device_sources: vec!["cloud".to_string()],
                    trusted_by_lan: false,
                    trusted_by_cloud: false,
                    security_state: "unverified".to_string(),
                }],
                None,
            )
            .expect("ensure trusts");

        let trusts = database.load_trusted_peer_keys().expect("load trusts");
        assert_eq!(trusts.len(), 1);
        assert_eq!(trusts[0].name, "cloud-name");
        assert_eq!(trusts[0].public_key, "cloud-new");
        assert_eq!(trusts[0].key_updated_at, 2_000_000_000_000);
        assert!(!trusts[0].trusted_by_lan);
        assert!(trusts[0].trusted_by_cloud);

        let _ = fs::remove_file(path);
    }

    #[test]
    fn ensure_trusted_peer_keys_skips_key_overwrite_without_timestamp() {
        let path = temp_db_path();
        let database = Database::new(path.clone());
        database.initialize().expect("db init");

        database
            .save_trusted_peer_keys(&[TrustedPeerKeyRecord {
                device_id: "peer-1".to_string(),
                name: "old".to_string(),
                public_key: "local-new".to_string(),
                key_updated_at: 2_000_000_000_000,
                trusted_by_lan: true,
                trusted_by_cloud: false,
            }])
            .expect("save trust");

        database
            .ensure_trusted_peer_keys_for_devices(
                &[DeviceInfo {
                    device_id: "peer-1".to_string(),
                    name: "cloud-name".to_string(),
                    device_type: "windows".to_string(),
                    online: true,
                    cloud_available: true,
                    last_seen: None,
                    public_key: "cloud-unknown".to_string(),
                    public_key_updated_at: None,
                    local_ip: None,
                    local_port: None,
                    lan_available: false,
                    lan_state: "unavailable".to_string(),
                    active_route: None,
                    device_sources: vec!["cloud".to_string()],
                    trusted_by_lan: false,
                    trusted_by_cloud: false,
                    security_state: "unverified".to_string(),
                }],
                None,
            )
            .expect("ensure trusts");

        let trusts = database.load_trusted_peer_keys().expect("load trusts");
        assert_eq!(trusts.len(), 1);
        assert_eq!(trusts[0].name, "cloud-name");
        assert_eq!(trusts[0].public_key, "local-new");
        assert_eq!(trusts[0].key_updated_at, 2_000_000_000_000);
        assert!(trusts[0].trusted_by_lan);
        assert!(!trusts[0].trusted_by_cloud);

        let _ = fs::remove_file(path);
    }

    fn temp_db_path() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("colink-db-{}.sqlite", Uuid::new_v4()))
    }

    fn create_legacy_database(path: &std::path::Path) {
        let connection = Connection::open(path).expect("open legacy db");
        connection
            .execute_batch(super::BASELINE_SCHEMA_SQL)
            .expect("create baseline schema");
        connection
            .execute(
                "
                INSERT INTO kv_store (key, value, updated_at)
                VALUES (?1, ?2, 1)
                ",
                params![
                    "settings",
                    r#"{
                        "serverUrl": " http://127.0.0.1:8080/ ",
                        "autoStart": true,
                        "startMinimized": true,
                        "lanDiscovery": true,
                        "downloadPath": " D:/downloads ",
                        "notifications": true
                    }"#
                ],
            )
            .expect("insert settings");
        connection
            .execute(
                "
                INSERT INTO kv_store (key, value, updated_at)
                VALUES (?1, ?2, 1)
                ",
                params![
                    "session",
                    r#"{
                        "userId": "user-1",
                        "accessToken": "access",
                        "refreshToken": "refresh",
                        "accessTokenExpiresAt": 123
                    }"#
                ],
            )
            .expect("insert session");
        connection
            .execute(
                "
                INSERT INTO kv_store (key, value, updated_at)
                VALUES (?1, ?2, 1)
                ",
                params![
                    "device_identity",
                    r#"{
                        "userId": " user-1 ",
                        "deviceId": "device-1",
                        "deviceSecret": " secret-1 ",
                        "name": " Desktop ",
                        "deviceType": " windows ",
                        "publicKey": " pk ",
                        "privateKey": " sk "
                    }"#
                ],
            )
            .expect("insert identity");
        connection
            .execute(
                "
                INSERT INTO kv_store (key, value, updated_at)
                VALUES (?1, ?2, 1)
                ",
                params![
                    "device_cache",
                    r#"[{
                        "deviceId": "device-2",
                        "name": "Peer",
                        "type": "windows",
                        "online": true,
                        "lastSeen": null,
                        "publicKey": "peer-pk"
                    }]"#
                ],
            )
            .expect("insert device cache");
        connection
            .execute(
                "
                INSERT INTO messages (
                    message_id,
                    device_id,
                    direction,
                    text,
                    route,
                    created_at
                )
                VALUES ('m1', 'device-2', 'inbound', 'hello', 'cloud', 1)
                ",
                [],
            )
            .expect("insert message");
    }

    #[test]
    fn traffic_retention_trims_age_and_row_limit() {
        let path = temp_db_path();
        let database = Database::new(path.clone());
        database.initialize().expect("db init");
        let now = crate::models::unix_now_millis();
        let connection = Connection::open(&path).unwrap();
        let transaction = connection.unchecked_transaction().unwrap();
        for index in 0..50_010 {
            transaction.execute(
                "INSERT INTO traffic_events (created_at, direction, category, kind, size_bytes, status, duration_ms, detail)
                 VALUES (?, 'out', 'message', 'test', 0, 'ok', 0, '{}')",
                [now + index],
            ).unwrap();
        }
        transaction.execute(
            "INSERT INTO traffic_events (created_at, direction, category, kind, size_bytes, status, duration_ms, detail)
             VALUES (?, 'out', 'message', 'old', 0, 'ok', 0, '{}')",
            [now - 8 * 24 * 60 * 60 * 1000],
        ).unwrap();
        transaction.commit().unwrap();
        database.trim_traffic_events(now).unwrap();
        let count: i64 = Connection::open(&path).unwrap().query_row(
            "SELECT COUNT(*) FROM traffic_events", [], |row| row.get(0)
        ).unwrap();
        assert_eq!(count, 50_000);
        let _ = fs::remove_file(path);
    }

    fn seed_pre_developer_settings_migration(
        path: &std::path::Path,
        settings_json: Option<&str>,
    ) {
        let database = Database::new(path.to_path_buf());
        database.initialize().expect("initialize current schema");
        let connection = Connection::open(path).expect("open seeded db");
        connection
            .execute("DELETE FROM schema_migrations WHERE version >= 28", [])
            .expect("remove v28 and later markers");
        if let Some(settings_json) = settings_json {
            connection
                .execute(
                    "INSERT OR REPLACE INTO kv_store (key, value, updated_at) VALUES ('settings', ?1, 0)",
                    params![settings_json],
                )
                .expect("seed pre-v28 settings");
        }
    }

    fn seed_pre_remove_include_bodies_migration(
        path: &std::path::Path,
        settings_json: Option<&str>,
    ) {
        let database = Database::new(path.to_path_buf());
        database.initialize().expect("initialize current schema");
        let connection = Connection::open(path).expect("open seeded db");
        connection
            .execute("DELETE FROM schema_migrations WHERE version >= 30", [])
            .expect("remove v30 and later markers");
        if let Some(settings_json) = settings_json {
            connection
                .execute(
                    "INSERT OR REPLACE INTO kv_store (key, value, updated_at) VALUES ('settings', ?1, 0)",
                    params![settings_json],
                )
                .expect("seed pre-v30 settings");
        }
    }

    fn seed_pre_cli_control_migration(path: &std::path::Path, settings_json: Option<&str>) {
        let database = Database::new(path.to_path_buf());
        database.initialize().expect("initialize current schema");
        let connection = Connection::open(path).expect("open seeded db");
        connection
            .execute("DELETE FROM schema_migrations WHERE version >= 34", [])
            .expect("remove v34 and later markers");
        if let Some(settings_json) = settings_json {
            connection
                .execute(
                    "INSERT OR REPLACE INTO kv_store (key, value, updated_at) VALUES ('settings', ?1, 0)",
                    params![settings_json],
                )
                .expect("seed pre-v34 settings");
        }
    }

    fn migration_versions(path: &std::path::Path) -> Vec<i64> {
        let connection = Connection::open(path).expect("open db");
        let mut statement = connection
            .prepare("SELECT version FROM schema_migrations ORDER BY version")
            .expect("prepare versions");
        statement
            .query_map([], |row| row.get::<_, i64>(0))
            .expect("query versions")
            .collect::<Result<Vec<_>, _>>()
            .expect("collect versions")
    }

    #[test]
    fn open_sets_five_second_busy_timeout() {
        let temp = tempfile::tempdir().expect("tempdir");
        let database = Database::new(temp.path().join("colink.db"));
        database.initialize().expect("initialize");

        let connection = database.open().expect("open");
        let timeout_ms: i64 = connection
            .query_row("PRAGMA busy_timeout", [], |row| row.get(0))
            .expect("query busy_timeout");
        assert_eq!(timeout_ms, 5_000);
    }

    #[test]
    fn writer_waits_for_active_write_transaction_instead_of_returning_busy() {
        let temp = tempfile::tempdir().expect("tempdir");
        let database = Database::new(temp.path().join("colink.db"));
        database.initialize().expect("initialize");

        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let db_holder = database.clone();
        let holder = std::thread::spawn(move || {
            let mut connection = db_holder.open().expect("open holder");
            let transaction = connection
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .expect("begin immediate");
            transaction
                .execute(
                    "INSERT INTO kv_store (key, value, updated_at) VALUES ('a', '1', 0)",
                    [],
                )
                .expect("insert a");
            locked_tx.send(()).expect("signal lock held");
            std::thread::sleep(std::time::Duration::from_millis(300));
            transaction.commit().expect("commit a");
        });

        locked_rx.recv().expect("wait for lock");
        database
            .save_plain_kv("b", "2")
            .expect("second writer must wait instead of failing with SQLITE_BUSY");
        holder.join().expect("holder thread finished");

        assert_eq!(database.load_plain_kv("a").unwrap().as_deref(), Some("1"));
        assert_eq!(database.load_plain_kv("b").unwrap().as_deref(), Some("2"));
    }

    #[test]
    fn initialize_enables_wal_journal_mode() {
        let temp = tempfile::tempdir().expect("tempdir");
        let database = Database::new(temp.path().join("colink.db"));
        database.initialize().expect("initialize");

        let connection = database.open().expect("open");
        let journal_mode: String = connection
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .expect("query journal_mode");
        assert!(journal_mode.eq_ignore_ascii_case("wal"), "got {journal_mode}");
    }

    #[test]
    fn writer_commits_while_reader_transaction_is_open() {
        let temp = tempfile::tempdir().expect("tempdir");
        let database = Database::new(temp.path().join("colink.db"));
        database.initialize().expect("initialize");
        database.save_plain_kv("seed", "0").expect("seed");

        let reader = database.open().expect("open reader");
        reader.execute_batch("BEGIN").expect("begin read tx");
        let initial: String = reader
            .query_row("SELECT value FROM kv_store WHERE key = 'seed'", [], |row| {
                row.get(0)
            })
            .expect("read inside tx");
        assert_eq!(initial, "0");

        let start = std::time::Instant::now();
        let writer = database.open().expect("open writer");
        writer.execute_batch("BEGIN IMMEDIATE").expect("begin write tx");
        writer
            .execute(
                "INSERT INTO kv_store (key, value, updated_at) VALUES ('concurrent', '1', 0)",
                [],
            )
            .expect("insert while reader tx is open");
        writer.execute_batch("COMMIT").expect("commit write tx");
        assert!(
            start.elapsed() < std::time::Duration::from_secs(1),
            "writer blocked for {:?}",
            start.elapsed()
        );

        reader.execute_batch("COMMIT").expect("end read tx");
        assert_eq!(
            database.load_plain_kv("concurrent").unwrap().as_deref(),
            Some("1")
        );
    }
}
