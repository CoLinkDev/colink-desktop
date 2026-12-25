# CoLink Desktop Agent Notes

## Protocol Versions

- `.colink/protocol/version.yml` records the existing Business and P2P protocol versions with which this project is currently aligned.
- When the implementation changes to align with a different published protocol version, update the corresponding value in this file in the same change.

## Build Variants

| Configuration | Release Variant | Debug Variant |
| :--- | :--- | :--- |
| **Build Mode** | Release build | Development or debug build (`debug_assertions`) |
| **Application Identifier** | `dev.colink.desktop` | `dev.colink.desktop.debug` |
| **Application Name** | `CoLink Desktop` | `CoLink Desktop` |
| **Application Data Directory (Windows)** | `%APPDATA%\dev.colink.desktop` | `%APPDATA%\dev.colink.desktop.debug` |
| **Application Data Directory (macOS)** | `~/Library/Application Support/dev.colink.desktop` | `~/Library/Application Support/dev.colink.desktop.debug` |
| **Database** | `%APPDATA%\dev.colink.desktop\colink.db` | `%APPDATA%\dev.colink.desktop.debug\colink.db` |
| **Logs** | `%APPDATA%\dev.colink.desktop\logs` | `%APPDATA%\dev.colink.desktop.debug\logs` |

## Database Migrations

- Every persistent database change must add an explicit migration and bump the migration version.
- Database changes include SQLite tables, indexes, constraints, and persisted JSON fields, meaning, or format inside `kv_store`.
- Migrations must be registered in the migration list in `src-tauri/src/store/db.rs` and run through the startup initialization flow.
- Do not perform implicit migrations in business read/write paths or use `serde(default)`, read-after-load writeback, runtime fallbacks, or similar mechanisms to support old persisted formats or fields.
- Handle old formats only inside explicit migration code. When migrating JSON, prefer editing known fields with `serde_json::Value` while preserving unknown fields instead of deserializing into the current model and rewriting the whole record. After migration, validate the data with the latest strict runtime model; corrupt data or missing required fields must make startup fail.
- Run each migration in a single SQLite transaction so that the migration logic and the `schema_migrations` insert commit together.
- If the database version is newer than the application supports, startup must fail. Do not continue and write to the database.

### Required Tests

- When adding or changing migrations, tests must cover:
  - Fresh database initialization.
  - Upgrading an old database while preserving data.
  - Incremental upgrade, for example v1 already applied and v2 not yet applied.
  - Repeated startup without rerunning applied migrations.
  - Rejecting a database version newer than the application supports.
  - Transaction rollback when a migration fails.
  - Save entry points still normalize data before writing.

## Tauri Commands

- Every command registered in `tauri::generate_handler![...]` in `src-tauri/src/main.rs` must also be listed in the `commands.allow` of a permission under `src-tauri/permissions/` (main window: `main.toml`). Otherwise the frontend `invoke` fails at runtime with `<command> not allowed. Command not found`.
- `command_permission_tests` in `main.rs` enforces this. Keep it passing; do not add commands to the handler list without updating the permission file.

## Storage Boundaries

- The storage layer is responsible for ensuring that written data is in canonical format.
- Save entry points such as `save_settings()` and `save_device_identity()` should normalize before writing to the database.
- Business code may normalize earlier for validation or response consistency, but it must not be the only line of defense.
- Keep cloud API DTOs separate from local persisted models. Tolerance for missing external API fields must not leak into local cache models.

## Commit Messages

Write commit messages, both subject and body, in English and follow Conventional Commits (`type(scope): summary`).

## Release Tags

Release tags MUST be annotated tags (`git tag -a v1.25.0 -m "Release v1.25.0"`), not lightweight tags.

## Version Management

Git tag is the version source of truth. CI rewrites version fields in `src-tauri/tauri.conf.json` and `src-tauri/Cargo.toml` from the tag during release builds. Do not manually update these for releases.

# Error Prompts & Fallback Specifications

- **No raw error leakage**: Do not expose raw backend English messages, HTTP status codes (e.g. 404/500), or raw system network errors to end users. All user-facing errors must be localized via `i18n.ts`. For uncovered unknown errors, use a friendly generic message (e.g. "Request failed. Please try again later.") as the fallback.
- **Unified prompt style**: For regular operation failures, select the prompt type based on the corresponding UI logic. Toast notifications in the lower-right corner are commonly used.

# UI Copy

- **Tone**: Formal, concise, neutral written language. Prefer plain statements. No colloquialisms, interjections, exclamation marks, or emoji.
- **Brevity**: Keep copy short. Say each thing once; cut words, clauses, and explanations that add no information.
- **Address**: zh-CN and zh-TW copy does not address the user (no 你, 您, 我们). Other languages use one register consistently: German uses *Sie*, Spanish uses *usted*, Japanese uses です/ます.
- **Actions**: Buttons and menu items use a verb or verb + object (e.g. 保存, 发送文件, 选择显示器).
- **Errors and empty states**: Say what happened and, where possible, what to do next. See *Error Prompts & Fallback Specifications* for localization and fallback rules.
- **Terminology**: One concept uses one term per language. Reuse terms already in `src/i18n.ts` before introducing new ones. Device: 设备 / 裝置 / デバイス / 기기 / device / dispositivo / Gerät / устройство.
- **Languages**: Add every new or changed string to all 8 languages in `src/i18n.ts` in the same change. Do not hard-code user-facing text in components.
