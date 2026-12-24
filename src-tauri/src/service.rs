use std::{
    fs,
    path::{Path, PathBuf},
};

use hostname::get;
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use tokio::time::{timeout, Duration};
use tracing::warn;
use url::{form_urlencoded, Url};

#[cfg(target_os = "windows")]
use sha2::{Digest, Sha256};
#[cfg(target_os = "windows")]
use tauri::Emitter;
#[cfg(target_os = "windows")]
use tauri_plugin_updater::UpdaterExt;

use crate::{
    api::{DeviceListResponse, DEVICES_PATH},
    auth,
    crypto::keys::generate_key_pair,
    error::{AppError, AppResult},
    i18n::{self, TextKey},
    models::{
        access_token_timestamps, AppReleaseNotes, AppSettings, AppUpdateRelease, BootstrapPayload,
        DeviceDeletePayload, DeviceIdentity, DeviceInfo, DeviceNameUpdatePayload, LoginPayload,
        MusicProviderConfig, MusicProviderMeta, RegisterPayload, RotateDeviceKeyPayload,
        SessionRecord,
    },
    music::provider::KNOWN_PROVIDERS,
    shell,
    state::AppState,
};

const AUTH_LOGIN_PATH: &str = "/api/v1/auth/login";
const AUTH_LOGOUT_PATH: &str = "/api/v1/auth/logout";
const AUTH_REGISTER_PATH: &str = "/api/v1/auth/register";
const ME_PATH: &str = "/api/v1/me";
const UPDATE_CHECK_PATH: &str = "/api/v1/update/check";

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionExchangeResponse {
    user_id: String,
    token: String,
    refresh_token: String,
    expires_in: Option<i64>,
    refresh_expires_in: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MeResponse {
    user_id: String,
    username: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeviceRegisterResponse {
    device_id: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct LogoutRequest<'a> {
    refresh_token: &'a str,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DeviceRegisterRequest<'a> {
    device_id: &'a str,
    name: &'a str,
    #[serde(rename = "type")]
    device_type: &'a str,
    public_key: &'a str,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AppUpdateCheckResponse {
    has_update: bool,
    latest: Option<AppUpdateRelease>,
    /// Missing on servers that predate the field.
    #[serde(default)]
    releases: Option<Vec<AppReleaseNotes>>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceDeleteOutcome {
    pub devices: Vec<DeviceInfo>,
    pub not_found: bool,
}

pub async fn bootstrap(state: &AppState) -> AppResult<BootstrapPayload> {
    let settings = load_settings(state)?;
    let identity = ensure_local_device_identity(state)?;
    state.runtime.activate()?;

    let session = state.database.load_session()?;
    if session.is_some() {
        state.runtime.reset_cached_device_presence()?;
    }
    let session_summary = session.map(|session| {
        state.cloud.start();
        let _ = shell::refresh_tray(&state.app);
        session.summary()
    });
    let devices = if session_summary.is_some() {
        state.runtime.reconcile_device_routes()?
    } else {
        state.cloud.stop_quiet();
        publish_offline_devices(state)?
    };

    let mut transfers = state.database.load_transfers(200)?;
    state.runtime.format_transfer_records(&mut transfers);

    Ok(BootstrapPayload {
        settings,
        session: session_summary,
        devices,
        device: Some(identity.summary()),
        cloud: state.cloud.snapshot(),
        messages: state.database.load_messages(200)?,
        transfers,
    })
}

pub async fn login(state: &AppState, payload: LoginPayload) -> AppResult<BootstrapPayload> {
    let (settings, session, identity, devices) = prepare_authentication(
        &state.database, &state.http, &payload.server_url, AUTH_LOGIN_PATH, &payload,
    ).await?;
    save_session_and_bootstrap(state, settings, session, identity, devices).await
}

pub async fn register_account(
    state: &AppState,
    payload: RegisterPayload,
) -> AppResult<BootstrapPayload> {
    let (settings, session, identity, devices) = prepare_authentication(
        &state.database, &state.http, &payload.server_url, AUTH_REGISTER_PATH, &payload,
    ).await?;
    save_session_and_bootstrap(state, settings, session, identity, devices).await
}

pub async fn logout(state: &AppState) -> AppResult<()> {
    let settings = load_settings(state)?;
    let session = state.database.load_session()?;

    clear_auth_state(state)?;

    if let Some(session) = session {
        let request = LogoutRequest {
            refresh_token: &session.refresh_token,
        };

        let _ = timeout(
            Duration::from_secs(3),
            state.http.post_empty(
                &settings.server_url,
                AUTH_LOGOUT_PATH,
                &request,
                Some(&session.access_token),
            ),
        )
        .await;
    }

    Ok(())
}

pub async fn list_devices(state: &AppState) -> AppResult<Vec<DeviceInfo>> {
    if !state.cloud.is_connected() {
        return reconcile_or_list_devices(state);
    }

    let Some(session) = current_session_or_clear(state).await? else {
        return reconcile_or_list_devices(state);
    };
    let devices = match fetch_devices(state, &session).await {
        Ok(devices) => state.runtime.replace_cached_devices(devices, true)?,
        Err(error) => {
            warn!(%error, "failed to fetch cloud devices");
            state.runtime.reconcile_device_routes()?
        }
    };
    shell::refresh_tray(&state.app)?;
    Ok(devices)
}

pub async fn refresh_devices(state: &AppState) -> AppResult<Vec<DeviceInfo>> {
    let (lan_result, devices_result) = tokio::join!(
        state.runtime.refresh_lan_for_device_list(),
        list_devices(state),
    );
    if let Err(error) = lan_result {
        warn!(%error, "failed to refresh lan devices");
    }
    devices_result
}

pub async fn update_device_name(
    state: &AppState,
    payload: DeviceNameUpdatePayload,
) -> AppResult<Vec<DeviceInfo>> {
    let name = payload.name.trim().to_string();
    if name.is_empty() {
        return Err(AppError::localized(user_text(
            state,
            TextKey::DeviceNameEmpty,
        )));
    }

    if let Some(mut identity) = state.database.load_device_identity()? {
        if identity.device_id == payload.device_id {
            identity.name = name;
            state.database.save_device_identity(&identity)?;
            state.runtime.activate()?;
            if let Some(session) = current_session_if_available(state).await? {
                if identity.user_id.as_deref() == Some(session.user_id.as_str()) {
                    if let Err(error) = sync_cloud_device_name(state, &session, &identity).await {
                        warn!(%error, "failed to sync local device name to cloud");
                    }
                }
            }
            return reconcile_or_list_devices(state);
        }
    }

    let session = current_session(state).await?;
    let settings = load_settings(state)?;
    let path = format!("{DEVICES_PATH}/{}", payload.device_id);
    let request = serde_json::json!({ "name": name });
    state
        .http
        .put_empty(
            &settings.server_url,
            &path,
            &request,
            Some(&session.access_token),
        )
        .await?;

    let devices = fetch_devices(state, &session).await?;
    let devices = state.runtime.replace_cached_devices(devices, true)?;
    shell::refresh_tray(&state.app)?;
    Ok(devices)
}

pub async fn delete_device(
    state: &AppState,
    payload: DeviceDeletePayload,
) -> AppResult<DeviceDeleteOutcome> {
    if let Some(identity) = state.database.load_device_identity()? {
        if identity.device_id == payload.device_id {
            return Err(AppError::localized(user_text(
                state,
                TextKey::CannotDeleteLocalDevice,
            )));
        }
    }

    let session = current_session(state).await?;
    let settings = load_settings(state)?;
    let path = format!("{DEVICES_PATH}/{}", payload.device_id);
    let delete_result = state
        .http
        .delete_empty(&settings.server_url, &path, Some(&session.access_token))
        .await;

    let not_found = match delete_result {
        Ok(()) => false,
        Err(error) if error.is_http_status(StatusCode::NOT_FOUND) => true,
        Err(error) => return Err(error),
    };

    let devices = state.runtime.remove_cached_device(&payload.device_id)?;
    Ok(DeviceDeleteOutcome { devices, not_found })
}

pub async fn rotate_device_key(
    state: &AppState,
    payload: RotateDeviceKeyPayload,
) -> AppResult<Vec<DeviceInfo>> {
    let generated = generate_key_pair()?;

    if let Some(mut identity) = state.database.load_device_identity()? {
        if identity.device_id == payload.device_id {
            identity.public_key = generated.public_key.clone();
            identity.private_key = generated.private_key;
            identity.cloud_key_sync_pending = true;
            state.database.save_device_identity(&identity)?;
            state.runtime.restart_lan_after_key_rotation()?;
            if state.cloud.is_connected() {
                if let Some(session) = current_session_if_available(state).await? {
                    if identity.user_id.as_deref() == Some(session.user_id.as_str()) {
                        sync_cloud_device_key_if_pending(state, &session, &identity).await;
                    }
                }
            }
            return reconcile_or_list_devices(state);
        }
    }

    let session = current_session(state).await?;
    let settings = load_settings(state)?;
    let path = format!("{DEVICES_PATH}/{}/key", payload.device_id);
    let request = serde_json::json!({ "publicKey": generated.public_key });
    state
        .http
        .put_empty(
            &settings.server_url,
            &path,
            &request,
            Some(&session.access_token),
        )
        .await?;

    let devices = fetch_devices(state, &session).await?;
    let devices = state.runtime.replace_cached_devices(devices, true)?;
    shell::refresh_tray(&state.app)?;
    Ok(devices)
}

pub fn get_settings(state: &AppState) -> AppResult<AppSettings> {
    load_settings(state)
}

pub fn update_settings(state: &AppState, settings: AppSettings) -> AppResult<AppSettings> {
    let current = load_settings(state)?;
    let normalized = settings.normalize()?;

    if normalized.download_path.is_empty() {
        return Err(AppError::localized(user_text(
            state,
            TextKey::DownloadPathEmpty,
        )));
    }
    if !Path::new(&normalized.download_path).is_absolute() {
        return Err(AppError::localized(user_text(
            state,
            TextKey::DownloadPathMustBeAbsolute,
        )));
    }

    Url::parse(&normalized.server_url)?;
    validate_receive_directory(&normalized.download_path, &normalized.language)?;

    if server_change_requires_logout(&state.database, &current, &normalized)? {
        clear_auth_state(state)?;
    }
    state.database.save_settings(&normalized)?;
    crate::developer::configure_traffic(
        normalized.developer_enabled && normalized.record_traffic,
    );
    if current.developer_enabled && !normalized.developer_enabled {
        state.developer.reset();
    }
    shell::apply_auto_start(normalized.auto_start)?;
    if let Err(error) = state
        .control
        .apply(&state.app, crate::control::ControlConfig::from(&normalized))
    {
        warn!(%error, "failed to apply the command-line control setting");
    }
    if current.language != normalized.language {
        shell::refresh_tray_menu_labels(&state.app, &normalized.language)?;
        if shell::context_menu_status().unwrap_or(false) {
            let _ = shell::apply_context_menu(true, &normalized.language);
        }
    }

    if state.database.load_session()?.is_some() {
        state.cloud.restart();
    } else {
        state.cloud.stop_quiet();
    }
    state.runtime.activate()?;
    shell::refresh_tray(&state.app)?;

    Ok(normalized)
}

pub(crate) fn validate_receive_directory(path: &str, language: &str) -> AppResult<PathBuf> {
    let error = |key| AppError::localized(crate::i18n::text(language, key));
    let directory = PathBuf::from(path.trim());
    if directory.as_os_str().is_empty() {
        return Err(error(TextKey::DownloadPathEmpty));
    }
    if !directory.is_absolute() {
        return Err(error(TextKey::DownloadPathMustBeAbsolute));
    }

    fs::create_dir_all(&directory).map_err(|_| error(TextKey::DownloadPathNotWritable))?;
    if !fs::metadata(&directory)
        .map_err(|_| error(TextKey::DownloadPathNotWritable))?
        .is_dir()
    {
        return Err(error(TextKey::DownloadPathNotDirectory));
    }

    let probe = directory.join(format!(
        ".colink-write-check-{}-{}",
        std::process::id(),
        crate::models::unix_now_millis(),
    ));
    fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&probe)
        .map_err(|_| error(TextKey::DownloadPathNotWritable))?;
    let _ = fs::remove_file(probe);
    Ok(directory)
}

pub fn get_music_providers(state: &AppState) -> AppResult<Vec<MusicProviderConfig>> {
    state.database.load_music_providers()
}

pub fn update_music_providers(
    state: &AppState,
    providers: Vec<MusicProviderConfig>,
) -> AppResult<()> {
    state.database.save_music_providers(&providers)?;
    state.runtime.reload_music_config();
    Ok(())
}

pub fn list_available_music_providers() -> Vec<MusicProviderMeta> {
    KNOWN_PROVIDERS
        .iter()
        .map(|provider| MusicProviderMeta {
            id: provider.id.to_string(),
            name: provider.name.to_string(),
            implemented: provider.implemented,
        })
        .collect()
}

pub async fn check_update(
    state: &AppState,
    app: &tauri::AppHandle,
) -> AppResult<Option<AppUpdateRelease>> {
    let settings = load_settings(state)?;
    let architecture = update_architecture()?;
    let query = form_urlencoded::Serializer::new(String::new())
        .append_pair("platform", update_platform())
        .append_pair("arch", architecture)
        .append_pair("version", env!("CARGO_PKG_VERSION"))
        .finish();
    let path = format!("{UPDATE_CHECK_PATH}?{query}");
    let response: AppUpdateCheckResponse =
        state.http.get(&settings.server_url, &path, None).await?;
    if !response.has_update {
        return Ok(None);
    }

    let mut release = response
        .latest
        .ok_or_else(|| AppError::message("update response missing latest release"))?;
    for asset in &mut release.assets {
        asset.download_url = absolute_url(&settings.server_url, &asset.download_url)?;
    }
    release.releases = update_release_notes(&release, response.releases);
    release.automatic_install_available = automatic_update_available(&settings, app).await;
    Ok(Some(release))
}

fn update_release_notes(
    latest: &AppUpdateRelease,
    releases: Option<Vec<AppReleaseNotes>>,
) -> Vec<AppReleaseNotes> {
    match releases {
        Some(releases) if !releases.is_empty() => releases,
        _ => vec![AppReleaseNotes {
            version: latest.version.clone(),
            release_notes: latest.release_notes.clone(),
            published_at: latest.published_at.clone(),
        }],
    }
}

pub async fn install_tauri_update(
    state: &AppState,
    app: &tauri::AppHandle,
    window: &tauri::WebviewWindow,
) -> AppResult<()> {
    #[cfg(target_os = "windows")]
    {
        let settings = load_settings(state)?;
        let update = check_tauri_update(&settings, app)
            .await?
            .ok_or_else(|| AppError::message("no automatic update is available"))?;

        let _ = window.emit("update-progress", 0_u8);
        let progress_window = window.clone();
        let installing_window = window.clone();
        let mut downloaded = 0_u64;
        let bytes = update
            .download(
                move |chunk_length, content_length| {
                    downloaded = downloaded.saturating_add(chunk_length as u64);
                    if let Some(total) = content_length.filter(|total| *total > 0) {
                        let percent = (downloaded.saturating_mul(100) / total).min(100) as u8;
                        let _ = progress_window.emit("update-progress", percent);
                    }
                },
                move || {
                    let _ = installing_window.emit("update-installing", ());
                },
            )
            .await
            .map_err(|error| AppError::message(format!("download updater: {error}")))?;
        verify_tauri_update_sha256(&update, &bytes)?;
        update
            .install(bytes)
            .map_err(|error| AppError::message(format!("install updater: {error}")))?;

        app.restart();
    }

    #[cfg(not(target_os = "windows"))]
    {
        let _ = (state, app, window);
        Err(AppError::message(
            "automatic updates are only supported on Windows",
        ))
    }
}

fn update_platform() -> &'static str {
    if cfg!(target_os = "linux") {
        "linux"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "windows"
    }
}

fn update_architecture() -> AppResult<&'static str> {
    update_architecture_for(std::env::consts::ARCH)
}

fn update_architecture_for(arch: &str) -> AppResult<&'static str> {
    match arch {
        "x86_64" => Ok("x64"),
        "aarch64" => Ok("arm64"),
        architecture => Err(AppError::message(format!(
            "unsupported update architecture: {architecture}"
        ))),
    }
}

#[cfg(any(target_os = "windows", test))]
fn tauri_update_path_for(arch: &str) -> Option<&'static str> {
    match arch {
        "x86_64" => Some("/api/v1/update/tauri/windows/x86_64"),
        "aarch64" => Some("/api/v1/update/tauri/windows/aarch64"),
        _ => None,
    }
}

#[cfg(target_os = "windows")]
async fn automatic_update_available(settings: &AppSettings, app: &tauri::AppHandle) -> bool {
    match check_tauri_update(settings, app).await {
        Ok(Some(_)) => true,
        Ok(None) => false,
        Err(error) => {
            warn!(error = %error, "check automatic update");
            false
        }
    }
}

#[cfg(not(target_os = "windows"))]
async fn automatic_update_available(_settings: &AppSettings, _app: &tauri::AppHandle) -> bool {
    false
}

#[cfg(target_os = "windows")]
async fn check_tauri_update(
    settings: &AppSettings,
    app: &tauri::AppHandle,
) -> AppResult<Option<tauri_plugin_updater::Update>> {
    let arch = std::env::consts::ARCH;
    let path = tauri_update_path_for(arch).ok_or_else(|| {
        AppError::message(format!("unsupported automatic update architecture: {arch}"))
    })?;
    let endpoint = Url::parse(&format!(
        "{}{path}/{}",
        settings.server_url,
        env!("CARGO_PKG_VERSION"),
    ))?;
    let updater = app
        .updater_builder()
        .endpoints(vec![endpoint])
        .map_err(|error| AppError::message(format!("build updater endpoint: {error}")))?
        .build()
        .map_err(|error| AppError::message(format!("build updater: {error}")))?;
    updater
        .check()
        .await
        .map_err(|error| AppError::message(format!("check updater: {error}")))
}

#[cfg(target_os = "windows")]
fn verify_tauri_update_sha256(
    update: &tauri_plugin_updater::Update,
    bytes: &[u8],
) -> AppResult<()> {
    let Some(expected) = update
        .raw_json
        .get("sha256")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return Ok(());
    };

    let actual = format!("{:x}", Sha256::digest(bytes));
    if actual.eq_ignore_ascii_case(expected) {
        Ok(())
    } else {
        Err(AppError::message("update SHA-256 mismatch"))
    }
}

pub fn open_update_download_url(url: &str) -> AppResult<()> {
    let parsed = Url::parse(url)?;
    match parsed.scheme() {
        "http" | "https" => shell::open_external_url(url),
        _ => Err(AppError::message("unsupported update download url")),
    }
}

fn load_settings(state: &AppState) -> AppResult<AppSettings> {
    state.database.load_settings()?.ok_or_else(|| {
        AppError::message(i18n::text(
            &i18n::default_language_code(),
            TextKey::SettingsNotInitialized,
        ))
    })
}

fn absolute_url(base_url: &str, value: &str) -> AppResult<String> {
    let parsed = Url::parse(value);
    if let Ok(url) = parsed {
        return Ok(url.to_string());
    }

    let base = Url::parse(base_url)?;
    Ok(base.join(value)?.to_string())
}

fn server_change_requires_logout(
    database: &crate::store::db::Database,
    current: &AppSettings,
    target: &AppSettings,
) -> AppResult<bool> {
    Ok(current.server_url != target.server_url && database.load_session()?.is_some())
}

fn clear_auth_records(
    database: &crate::store::db::Database,
    stop_cloud: impl FnOnce(),
    release_notes: impl FnOnce() -> AppResult<()>,
) -> AppResult<()> {
    stop_cloud();
    release_notes()?;
    database.clear_session()?;
    database.clear_cached_devices()?;
    database.clear_cloud_trust()?;
    Ok(())
}

fn clear_auth_state(state: &AppState) -> AppResult<()> {
    clear_auth_records(
        &state.database,
        || state.cloud.stop_quiet(),
        || crate::notes::service::release_current_account_data(&state.app, &state.database),
    )?;
    let _ = publish_offline_devices(state);
    shell::refresh_tray(&state.app)?;
    Ok(())
}

async fn prepare_authentication<T: Serialize>(
    database: &crate::store::db::Database,
    http: &crate::network::http::HttpClient,
    server_url: &str,
    path: &str,
    payload: &T,
) -> AppResult<(AppSettings, SessionRecord, DeviceIdentity, Vec<DeviceInfo>)> {
    let server_url = crate::models::normalize_server_url(server_url)?;
    let mut settings = database.load_settings()?.ok_or_else(|| AppError::message("settings missing"))?;
    settings.server_url = server_url;
    let response: SessionExchangeResponse = http.post(&settings.server_url, path, payload, None).await?;
    let _ = response.refresh_expires_in;
    let (access_token_expires_at, access_token_refresh_at) =
        access_token_timestamps(response.expires_in);
    let session = SessionRecord {
        user_id: response.user_id,
        username: String::new(),
        access_token: response.token,
        refresh_token: response.refresh_token,
        access_token_expires_at,
        access_token_refresh_at,
    };
    let session = session_with_profile(http, &settings, &session).await?;
    let identity = ensure_cloud_device_identity(database, http, &settings, &session).await?;
    let devices = fetch_devices_from(http, &settings, &session).await?;
    Ok((settings, session, identity, devices))
}

async fn save_session_and_bootstrap(
    state: &AppState,
    settings: AppSettings,
    session: SessionRecord,
    identity: DeviceIdentity,
    devices: Vec<DeviceInfo>,
) -> AppResult<BootstrapPayload> {
    state.database.save_settings(&settings)?;
    state.database.save_device_identity(&identity)?;
    state.database.save_session(&session)?;
    let notes_scope = crate::store::notes::account_notes_scope(&settings, &session);
    crate::notes::service::claim_local_data(state, &notes_scope)?;
    let devices = state.runtime.replace_cached_devices(devices, true)?;
    sync_cloud_device_identity(state, &session, &identity).await;
    state.cloud.start();
    let _ = state.runtime.activate();
    let _ = shell::refresh_tray(&state.app);

    let mut transfers = state.database.load_transfers(200)?;
    state.runtime.format_transfer_records(&mut transfers);

    Ok(BootstrapPayload {
        settings,
        session: Some(session.summary()),
        devices,
        device: Some(identity.summary()),
        cloud: state.cloud.snapshot(),
        messages: state.database.load_messages(200)?,
        transfers,
    })
}

async fn current_session(state: &AppState) -> AppResult<SessionRecord> {
    let session = state
        .database
        .load_session()?
        .ok_or_else(|| AppError::localized(user_text(state, TextKey::NotLoggedIn)))?;
    let settings = load_settings(state)?;

    auth::refresh_session_if_needed(&state.database, &state.http, &settings, session).await
}

async fn session_with_profile(
    http: &crate::network::http::HttpClient,
    settings: &AppSettings,
    session: &SessionRecord,
) -> AppResult<SessionRecord> {
    let profile: MeResponse = http
        .get(&settings.server_url, ME_PATH, Some(&session.access_token))
        .await?;

    let mut next = session.clone();
    next.user_id = profile.user_id;
    next.username = profile.username.trim().to_string();
    Ok(next)
}

async fn current_session_or_clear(state: &AppState) -> AppResult<Option<SessionRecord>> {
    if state.database.load_session()?.is_none() {
        return Ok(None);
    }

    match current_session(state).await {
        Ok(session) => Ok(Some(session)),
        Err(error) if is_auth_error(&error) => {
            warn!(%error, "clearing invalid cloud session");
            clear_auth_state(state)?;
            Ok(None)
        }
        Err(error) => {
            warn!(%error, "cloud session unavailable");
            Ok(None)
        }
    }
}

async fn current_session_if_available(state: &AppState) -> AppResult<Option<SessionRecord>> {
    if state.database.load_session()?.is_none() {
        return Ok(None);
    }

    match current_session(state).await {
        Ok(session) => Ok(Some(session)),
        Err(error) if is_auth_error(&error) => {
            warn!(%error, "clearing invalid cloud session");
            clear_auth_state(state)?;
            Ok(None)
        }
        Err(error) => {
            warn!(%error, "cloud session unavailable");
            Ok(None)
        }
    }
}

fn ensure_local_device_identity(state: &AppState) -> AppResult<DeviceIdentity> {
    local_device_identity(&state.database)
}

fn local_device_identity(database: &crate::store::db::Database) -> AppResult<DeviceIdentity> {
    if let Some(identity) = database.load_device_identity()? {
        return Ok(identity);
    }

    let generated = generate_key_pair()?;
    let identity = DeviceIdentity {
        user_id: None,
        device_id: uuid::Uuid::new_v4().to_string(),
        name: detect_device_name(),
        device_type: detect_device_type(),
        public_key: generated.public_key,
        private_key: generated.private_key,
        cloud_key_sync_pending: false,
    };
    database.save_device_identity(&identity)?;
    Ok(identity)
}

async fn ensure_cloud_device_identity(
    database: &crate::store::db::Database,
    http: &crate::network::http::HttpClient,
    settings: &AppSettings,
    session: &SessionRecord,
) -> AppResult<DeviceIdentity> {
    let mut identity = local_device_identity(database)?;
    let request = DeviceRegisterRequest {
        device_id: &identity.device_id,
        name: &identity.name,
        device_type: &identity.device_type,
        public_key: &identity.public_key,
    };

    let response: DeviceRegisterResponse = http
        .post(
            &settings.server_url,
            DEVICES_PATH,
            &request,
            Some(&session.access_token),
        )
        .await?;

    identity.user_id = Some(session.user_id.clone());
    identity.device_id = response.device_id;
    Ok(identity)
}

async fn sync_cloud_device_identity(
    state: &AppState,
    session: &SessionRecord,
    identity: &DeviceIdentity,
) {
    if let Err(error) = sync_cloud_device_name(state, session, identity).await {
        warn!(%error, "failed to sync local device name to cloud");
    }
    sync_cloud_device_key_if_pending(state, session, identity).await;
}

async fn sync_cloud_device_name(
    state: &AppState,
    session: &SessionRecord,
    identity: &DeviceIdentity,
) -> AppResult<()> {
    let settings = load_settings(state)?;
    let path = format!("{DEVICES_PATH}/{}", identity.device_id);
    let request = serde_json::json!({ "name": identity.name });
    state
        .http
        .put_empty(
            &settings.server_url,
            &path,
            &request,
            Some(&session.access_token),
        )
        .await
}

async fn sync_cloud_device_key(
    state: &AppState,
    session: &SessionRecord,
    identity: &DeviceIdentity,
) -> AppResult<()> {
    let settings = load_settings(state)?;
    let path = format!("{DEVICES_PATH}/{}/key", identity.device_id);
    let request = serde_json::json!({ "publicKey": identity.public_key });
    state
        .http
        .put_empty(
            &settings.server_url,
            &path,
            &request,
            Some(&session.access_token),
        )
        .await
}

fn reconcile_or_list_devices(state: &AppState) -> AppResult<Vec<DeviceInfo>> {
    match state.database.load_session()? {
        Some(_) => state.runtime.reconcile_device_routes(),
        None => publish_offline_devices(state),
    }
}

async fn sync_cloud_device_key_if_pending(
    state: &AppState,
    session: &SessionRecord,
    identity: &DeviceIdentity,
) {
    if !identity.cloud_key_sync_pending {
        return;
    }

    if let Err(error) = sync_cloud_device_key(state, session, identity).await {
        warn!(%error, "failed to sync local device key to cloud");
        return;
    }

    match state.database.load_device_identity() {
        Ok(Some(mut latest))
            if latest.device_id == identity.device_id
                && latest.public_key == identity.public_key =>
        {
            latest.cloud_key_sync_pending = false;
            if let Err(error) = state.database.save_device_identity(&latest) {
                warn!(%error, "failed to clear pending device key sync");
            }
        }
        Ok(_) => {}
        Err(error) => warn!(%error, "failed to reload device identity after key sync"),
    }
}

fn publish_offline_devices(state: &AppState) -> AppResult<Vec<DeviceInfo>> {
    let identity = ensure_local_device_identity(state)?;
    state
        .runtime
        .replace_cached_devices(vec![local_device_info(&identity)], false)
}

fn local_device_info(identity: &DeviceIdentity) -> DeviceInfo {
    DeviceInfo {
        device_id: identity.device_id.clone(),
        name: identity.name.clone(),
        device_type: identity.device_type.clone(),
        online: true,
        cloud_available: false,
        last_seen: None,
        public_key: identity.public_key.clone(),
        public_key_updated_at: None,
        local_ip: None,
        local_port: None,
        lan_available: false,
        lan_state: "unavailable".to_string(),
        active_route: None,
        device_sources: vec!["local".to_string()],
        trusted_by_lan: false,
        trusted_by_cloud: false,
        security_state: "verified".to_string(),
    }
}

async fn fetch_devices(state: &AppState, session: &SessionRecord) -> AppResult<Vec<DeviceInfo>> {
    let settings = load_settings(state)?;
    fetch_devices_from(&state.http, &settings, session).await
}

async fn fetch_devices_from(
    http: &crate::network::http::HttpClient,
    settings: &AppSettings,
    session: &SessionRecord,
) -> AppResult<Vec<DeviceInfo>> {
    let response: DeviceListResponse = http
        .get(
            &settings.server_url,
            DEVICES_PATH,
            Some(&session.access_token),
        )
        .await?;

    Ok(response.into_devices())
}

pub(crate) fn is_auth_error(error: &AppError) -> bool {
    match error {
        AppError::Network(network) => network.status() == Some(StatusCode::UNAUTHORIZED),
        AppError::HttpStatus { status } => *status == StatusCode::UNAUTHORIZED,
        AppError::Protocol { code, .. } => AppError::is_auth_protocol_code(*code),
        AppError::Message(message) => {
            message.eq_ignore_ascii_case("unauthorized")
                || message.eq_ignore_ascii_case("invalid refresh token")
                || message.eq_ignore_ascii_case("token revoked")
        }
        _ => false,
    }
}

fn detect_device_name() -> String {
    detect_device_name_from(system_device_name().as_deref(), cfg!(debug_assertions))
}

/// macOS hostnames carry a `.local` suffix; the user-facing computer name is the one shown in
/// System Settings > General > Sharing.
#[cfg(target_os = "macos")]
fn system_device_name() -> Option<String> {
    let computer_name = std::process::Command::new("scutil")
        .args(["--get", "ComputerName"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    computer_name.or_else(|| {
        get().ok().and_then(|value| value.into_string().ok()).map(|value| {
            value.strip_suffix(".local").unwrap_or(&value).to_string()
        })
    })
}

#[cfg(not(target_os = "macos"))]
fn system_device_name() -> Option<String> {
    get().ok().and_then(|value| value.into_string().ok())
}

fn detect_device_type() -> String {
    match std::env::consts::OS {
        "windows" => "windows",
        "macos" => "macos",
        "linux" => "linux",
        "android" => "android",
        "ios" => "ios",
        _ => "windows",
    }
    .to_string()
}

fn settings_language(state: &AppState) -> String {
    state
        .database
        .load_settings()
        .ok()
        .flatten()
        .map(|settings| settings.language)
        .unwrap_or_else(i18n::default_language_code)
}

fn user_text(state: &AppState, key: TextKey) -> String {
    let language = settings_language(state);
    i18n::text(&language, key).to_string()
}

#[cfg(test)]
mod auth_tests;

#[cfg(test)]
mod tests {
    use super::{
        detect_device_name_from, tauri_update_path_for, update_architecture, update_architecture_for,
        validate_receive_directory,
    };

    #[test]
    fn selects_windows_updater_path_by_rust_architecture() {
        assert_eq!(
            tauri_update_path_for("x86_64"),
            Some("/api/v1/update/tauri/windows/x86_64")
        );
        assert_eq!(
            tauri_update_path_for("aarch64"),
            Some("/api/v1/update/tauri/windows/aarch64")
        );
    }

    #[test]
    fn maps_rust_architectures_to_update_api_names() {
        assert_eq!(update_architecture_for("x86_64").unwrap(), "x64");
        assert_eq!(update_architecture_for("aarch64").unwrap(), "arm64");
    }

    #[test]
    fn rejects_unsupported_update_architectures() {
        for arch in ["x86", "arm", "riscv64", "x64", "arm64", ""] {
            assert_eq!(tauri_update_path_for(arch), None);
            assert_eq!(
                update_architecture_for(arch).unwrap_err().to_string(),
                format!("unsupported update architecture: {arch}")
            );
        }
    }

    #[test]
    fn uses_compiled_architecture_for_update_checks() {
        assert_eq!(
            update_architecture().map_err(|error| error.to_string()),
            update_architecture_for(std::env::consts::ARCH).map_err(|error| error.to_string())
        );
    }

    #[test]
    fn appends_debug_suffix_in_debug_builds() {
        let name = detect_device_name_from(Some("CoLink"), true);
        assert_eq!(name, "CoLinkDebug");
    }

    #[test]
    fn falls_back_to_default_name_and_applies_suffix() {
        let name = detect_device_name_from(None, true);
        assert_eq!(name, "CoLink DesktopDebug");
    }

    #[test]
    fn rejects_relative_receive_directory() {
        assert!(validate_receive_directory("1321123321", "en").is_err());
    }
}

fn detect_device_name_from(system_name: Option<&str>, debug_build: bool) -> String {
    let base_name = system_name
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("CoLink Desktop");

    if debug_build {
        format!("{base_name}Debug")
    } else {
        base_name.to_string()
    }
}
