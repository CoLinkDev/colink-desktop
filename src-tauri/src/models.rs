use serde::{Deserialize, Serialize};

pub const DEFAULT_SERVER_URL: &str = "https://sync.colink.evative7.host";

pub fn normalize_server_url(value: &str) -> crate::error::AppResult<String> {
    let value = value.trim().trim_end_matches('/');
    if !value.contains("://") {
        return Err(crate::error::AppError::message("invalid server URL"));
    }
    let url = url::Url::parse(value)?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err(crate::error::AppError::message("invalid server URL"));
    }
    Ok(url.as_str().trim_end_matches('/').to_string())
}

const LEGACY_ACCESS_TOKEN_TTL_SECONDS: i64 = 15 * 60;
const ACCESS_TOKEN_LONG_REFRESH_BUFFER_SECONDS: i64 = 60 * 60;
const ACCESS_TOKEN_SHORT_REFRESH_PERCENT: i64 = 90;
pub const LAN_PORT: u16 = 27_777;
pub const MAX_TEXT_LENGTH: usize = 10_000;
pub const FILE_CHUNK_SIZE: usize = 512 * 1024;

fn default_developer_enabled() -> bool {
    cfg!(debug_assertions)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    pub server_url: String,
    pub auto_start: bool,
    pub start_minimized: bool,
    pub download_path: String,
    pub auto_accept_file_offers: bool,
    pub developer_enabled: bool,
    pub record_traffic: bool,
    /// Lets the `colink` CLI control this app through the local control service.
    pub cli_control_enabled: bool,
    /// Lets web pages call the control service.
    pub cli_control_allow_browser: bool,
    /// Lets other devices call the control service through this device's network address.
    pub cli_control_allow_remote: bool,
    pub language: String,
}

impl AppSettings {
    pub fn new(download_path: String) -> Self {
        Self {
            server_url: DEFAULT_SERVER_URL.to_string(),
            auto_start: !cfg!(debug_assertions),
            start_minimized: false,
            download_path,
            auto_accept_file_offers: true,
            developer_enabled: default_developer_enabled(),
            record_traffic: true,
            cli_control_enabled: true,
            cli_control_allow_browser: false,
            cli_control_allow_remote: false,
            language: crate::i18n::default_language_code(),
        }
    }

    pub fn normalize(mut self) -> crate::error::AppResult<Self> {
        self.server_url = normalize_server_url(&self.server_url)?;
        self.download_path = self.download_path.trim().to_string();
        self.language = crate::i18n::resolve_language(Some(&self.language)).to_string();
        Ok(self)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionRecord {
    pub user_id: String,
    pub username: String,
    pub access_token: String,
    pub refresh_token: String,
    pub access_token_expires_at: i64,
    pub access_token_refresh_at: i64,
}

impl SessionRecord {
    pub fn is_expiring_soon(&self) -> bool {
        self.access_token_refresh_at <= unix_now()
    }

    pub fn summary(&self) -> SessionSummary {
        SessionSummary {
            user_id: self.user_id.clone(),
            username: self.username.clone(),
        }
    }
}

pub fn access_token_timestamps(expires_in_seconds: Option<i64>) -> (i64, i64) {
    let now = unix_now();
    let expires_in = expires_in_seconds
        .unwrap_or(LEGACY_ACCESS_TOKEN_TTL_SECONDS)
        .max(0);
    let refresh_after = if expires_in <= ACCESS_TOKEN_LONG_REFRESH_BUFFER_SECONDS {
        expires_in * ACCESS_TOKEN_SHORT_REFRESH_PERCENT / 100
    } else {
        expires_in - ACCESS_TOKEN_LONG_REFRESH_BUFFER_SECONDS
    };

    (
        now.saturating_add(expires_in),
        now.saturating_add(refresh_after.max(0)),
    )
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSummary {
    pub user_id: String,
    pub username: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceIdentity {
    pub user_id: Option<String>,
    pub device_id: String,
    pub name: String,
    pub device_type: String,
    pub public_key: String,
    pub private_key: String,
    pub cloud_key_sync_pending: bool,
}

impl DeviceIdentity {
    pub fn normalize(mut self) -> Self {
        self.user_id = normalize_optional_string(self.user_id);
        self.name = self.name.trim().to_string();
        self.device_type = self.device_type.trim().to_string();
        self.public_key = self.public_key.trim().to_string();
        self.private_key = self.private_key.trim().to_string();
        self
    }

    pub fn summary(&self) -> LocalDeviceSummary {
        LocalDeviceSummary {
            device_id: self.device_id.clone(),
            name: self.name.clone(),
            device_type: self.device_type.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalDeviceSummary {
    pub device_id: String,
    pub name: String,
    pub device_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceInfo {
    pub device_id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub device_type: String,
    pub online: bool,
    pub cloud_available: bool,
    pub last_seen: Option<String>,
    pub public_key: String,
    pub public_key_updated_at: Option<i64>,
    pub local_ip: Option<String>,
    pub local_port: Option<u16>,
    pub lan_available: bool,
    pub lan_state: String,
    pub active_route: Option<String>,
    pub device_sources: Vec<String>,
    pub trusted_by_lan: bool,
    pub trusted_by_cloud: bool,
    pub security_state: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrustedPeerKeyRecord {
    pub device_id: String,
    pub name: String,
    pub public_key: String,
    pub key_updated_at: i64,
    pub trusted_by_lan: bool,
    pub trusted_by_cloud: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MusicProviderConfig {
    pub id: String,
    pub enabled: bool,
    pub priority: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MusicProviderMeta {
    pub id: String,
    pub name: String,
    pub implemented: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanPairingCandidate {
    pub device_id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub device_type: String,
    pub ip: String,
    pub port: u16,
    pub state: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanPairingRequest {
    pub request_id: String,
    pub device_id: String,
    pub name: String,
    pub code: String,
    pub reason: String,
    pub public_key: String,
    pub initiated_locally: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanPairingCompleted {
    pub request_id: String,
    pub device_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanPairingFailed {
    pub request_id: String,
    pub device_id: String,
    pub reason: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanPairingDecisionPayload {
    pub request_id: String,
    pub accepted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartLanPairingPayload {
    pub device_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudStatus {
    pub state: String,
    pub connected: bool,
    pub attempt: u32,
    pub last_error: Option<String>,
}

impl CloudStatus {
    pub fn disconnected() -> Self {
        Self {
            state: "disconnected".to_string(),
            connected: false,
            attempt: 0,
            last_error: None,
        }
    }

    pub fn connecting() -> Self {
        Self {
            state: "connecting".to_string(),
            connected: false,
            attempt: 0,
            last_error: None,
        }
    }

    pub fn connected() -> Self {
        Self {
            state: "connected".to_string(),
            connected: true,
            attempt: 0,
            last_error: None,
        }
    }

    pub fn reconnecting(attempt: u32, last_error: Option<String>) -> Self {
        Self {
            state: "reconnecting".to_string(),
            connected: false,
            attempt,
            last_error,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextMessageRecord {
    pub message_id: String,
    pub device_id: String,
    pub direction: String,
    pub text: String,
    pub route: String,
    pub created_at: i64,
    pub delivered_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileTransferRecord {
    pub file_id: String,
    pub device_id: String,
    pub direction: String,
    pub file_name: String,
    pub file_size: i64,
    pub transferred_bytes: i64,
    pub total_chunks: i64,
    pub status: String,
    pub checksum: String,
    pub route: String,
    pub temp_path: Option<String>,
    pub final_path: Option<String>,
    pub error: Option<String>,
    pub protocol: String,
    pub item_count: i64,
    pub file_count: i64,
    pub dir_count: i64,
    pub top_level_names: Vec<String>,
    pub retry_count: i64,
    pub result_json: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileOfferRequest {
    pub session_id: String,
    pub device_id: String,
    pub device_name: String,
    pub file_name: String,
    pub file_size: i64,
    pub purpose: String,
    pub protocol: String,
    pub item_count: i64,
    pub file_count: i64,
    pub dir_count: i64,
    pub top_level_names: Vec<String>,
    pub skipped_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileOfferDecisionPayload {
    pub session_id: String,
    pub accepted: bool,
    pub destination_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BootstrapPayload {
    pub settings: AppSettings,
    pub session: Option<SessionSummary>,
    pub devices: Vec<DeviceInfo>,
    pub device: Option<LocalDeviceSummary>,
    pub cloud: CloudStatus,
    pub messages: Vec<TextMessageRecord>,
    pub transfers: Vec<FileTransferRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppUpdateRelease {
    pub version: String,
    pub release_notes: String,
    pub published_at: String,
    pub assets: Vec<AppUpdateAsset>,
    #[serde(default)]
    pub automatic_install_available: bool,
    /// Versions from the latest release down to the one after the installed version, newest first.
    /// Filled from the top-level `releases` of the update check response.
    #[serde(default)]
    pub releases: Vec<AppReleaseNotes>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppReleaseNotes {
    pub version: String,
    #[serde(default)]
    pub release_notes: String,
    pub published_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppUpdateAsset {
    pub name: String,
    pub size: i64,
    pub download_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginPayload {
    #[serde(skip_serializing)]
    pub server_url: String,
    pub identifier: String,
    pub password: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedLoginCredentials {
    pub identifier: String,
    pub password: Option<String>,
    pub remember_password: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegisterPayload {
    #[serde(skip_serializing)]
    pub server_url: String,
    pub email: String,
    pub username: String,
    pub password: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendTextPayload {
    pub device_id: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceNameUpdatePayload {
    pub device_id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceDeletePayload {
    pub device_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RotateDeviceKeyPayload {
    pub device_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendFilePayload {
    pub device_id: String,
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFilesystemListPayload {
    pub device_id: String,
    pub path: String,
    pub offset: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFilesystemDownloadPayload {
    pub device_id: String,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFilesystemUploadPayload {
    pub device_id: String,
    pub path: String,
    pub source_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFilesystemDownload {
    pub request_id: String,
    pub device_id: String,
    pub remote_path: String,
    pub requested_at: i64,
    pub session_id: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFilesystemUpload {
    pub request_id: String,
    pub device_id: String,
    pub remote_path: String,
    pub requested_at: i64,
    pub session_id: Option<String>,
    pub error: Option<String>,
}

pub fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_secs() as i64)
        .unwrap_or_default()
}

pub fn unix_now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_millis() as i64)
        .unwrap_or_default()
}

fn normalize_optional_string(value: Option<String>) -> Option<String> {
    value
        .map(|item| item.trim().to_string())
        .filter(|item| !item.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_url_normalization_matches_frontend_and_settings() {
        let cases: Vec<(String, Option<String>)> = serde_json::from_str(
            include_str!("../../tests/fixtures/server-urls.json"),
        ).unwrap();
        for (input, expected) in cases {
            assert_eq!(normalize_server_url(&input).ok(), expected, "{input}");
            let mut settings = AppSettings::new("/downloads".into());
            settings.server_url = input.clone();
            assert_eq!(settings.normalize().ok().map(|settings| settings.server_url), expected, "{input}");
        }
    }

    #[test]
    fn developer_settings_fields_are_required() {
        let settings = serde_json::to_value(AppSettings::new("D:/downloads".to_string())).unwrap();
        for field in [
            "developerEnabled",
            "recordTraffic",
        ] {
            let mut missing = settings.clone();
            missing.as_object_mut().unwrap().remove(field);
            assert!(
                serde_json::from_value::<AppSettings>(missing).is_err(),
                "{field} must be required"
            );
        }
    }
}
