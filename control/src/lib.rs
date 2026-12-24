//! Wire contract between the CoLink Desktop local control service and the `colink` CLI.
//!
//! The desktop app listens on `127.0.0.1` only while the "Allow command-line control"
//! setting is on. It publishes the port and a per-start bearer token in a discovery file
//! inside its application data directory, which only the current user can read.
//!
//! Every call is `POST /v1/<method>` with a JSON object of parameters (an empty body means
//! no parameters). Success returns `200` with the method's result as the JSON body. Failure
//! returns the status from [`ErrorCode::http_status`] with an [`ErrorResponse`] body.

use serde::{Deserialize, Serialize};

/// Version of this contract. The CLI refuses to talk to an app with a different version.
pub const API_VERSION: u32 = 1;

/// Discovery file name inside the application data directory.
pub const DISCOVERY_FILE_NAME: &str = "control.json";

/// Application identifier of release builds; it names the application data directory.
pub const RELEASE_IDENTIFIER: &str = "dev.colink.desktop";

/// Application identifier of debug builds; it names the application data directory.
pub const DEBUG_IDENTIFIER: &str = "dev.colink.desktop.debug";

/// Path prefix of every control call.
pub const API_PATH_PREFIX: &str = "/v1/";

/// Largest request body the service accepts.
pub const MAX_REQUEST_BODY_BYTES: usize = 1024 * 1024;

/// Method names, used as the path segment after [`API_PATH_PREFIX`].
pub mod methods {
    /// Params: none. Result: [`crate::StatusResult`].
    pub const STATUS: &str = "status";
    /// Params: [`crate::DevicesListParams`]. Result: `Vec<`[`crate::Device`]`>`.
    pub const DEVICES_LIST: &str = "devices.list";
    /// Params: [`crate::DeviceRenameParams`]. Result: [`crate::Device`] or [`crate::LocalDevice`].
    pub const DEVICES_RENAME: &str = "devices.rename";
    /// Params: [`crate::DeviceParams`]. Result: `{id, notFound}`.
    pub const DEVICES_REMOVE: &str = "devices.remove";
    /// Params: [`crate::DeviceParams`]. Result: `{id, rotated: true}`.
    pub const DEVICES_ROTATE_KEY: &str = "devices.rotateKey";
    /// Params: [`crate::DeviceParams`]. Result: `{id, forgotten: true}`.
    pub const DEVICES_FORGET_LAN: &str = "devices.forgetLan";
    /// Params: none. Result: `Vec<`[`crate::PairingCandidate`]`>`.
    pub const PAIRING_CANDIDATES: &str = "pairing.candidates";
    /// Params: none. Result: `{code}`.
    pub const PAIRING_CODE: &str = "pairing.code";
    /// Params: [`crate::DeviceParams`]. Result: `{deviceId, started: true}`.
    pub const PAIRING_START: &str = "pairing.start";
    /// Params: none. Result: `Vec<`[`crate::PairingRequest`]`>`.
    pub const PAIRING_REQUESTS: &str = "pairing.requests";
    /// Params: [`crate::PairingRespondParams`]. Result: `{requestId, accepted}`.
    pub const PAIRING_RESPOND: &str = "pairing.respond";
    /// Params: [`crate::AccountLoginParams`]. Result: [`crate::StatusResult`]. Loopback only.
    pub const ACCOUNT_LOGIN: &str = "account.login";
    /// Params: [`crate::AccountRegisterParams`]. Result: [`crate::StatusResult`]. Loopback only.
    pub const ACCOUNT_REGISTER: &str = "account.register";
    /// Params: none. Result: `{loggedOut: true}`.
    pub const ACCOUNT_LOGOUT: &str = "account.logout";
    /// Params: none. Result: [`crate::UpdateInfo`].
    pub const UPDATE_CHECK: &str = "update.check";
    /// Params: none. Result: `{version, started: true}`.
    pub const UPDATE_INSTALL: &str = "update.install";
    /// Params: none. Result: [`crate::Settings`].
    pub const SETTINGS_GET: &str = "settings.get";
    /// Params: [`crate::SettingsSetParams`]. Result: [`crate::Settings`].
    pub const SETTINGS_SET: &str = "settings.set";
    /// Params: [`crate::MessagesSendParams`]. Result: [`crate::Message`].
    pub const MESSAGES_SEND: &str = "messages.send";
    /// Params: [`crate::MessagesListParams`]. Result: `Vec<`[`crate::Message`]`>`, oldest first.
    pub const MESSAGES_LIST: &str = "messages.list";
    /// Params: [`crate::TransfersSendParams`]. Result: `Vec<`[`crate::Transfer`]`>`.
    pub const TRANSFERS_SEND: &str = "transfers.send";
    /// Params: [`crate::TransfersListParams`]. Result: `Vec<`[`crate::Transfer`]`>`, newest first.
    pub const TRANSFERS_LIST: &str = "transfers.list";
    /// Params: [`crate::IdParams`]. Result: [`crate::Transfer`].
    pub const TRANSFERS_GET: &str = "transfers.get";
    /// Params: [`crate::IdParams`]. Result: empty object.
    pub const TRANSFERS_CANCEL: &str = "transfers.cancel";
    /// Params: none. Result: `Vec<`[`crate::Offer`]`>`.
    pub const OFFERS_LIST: &str = "offers.list";
    /// Params: [`crate::OffersRespondParams`]. Result: empty object.
    pub const OFFERS_RESPOND: &str = "offers.respond";
    /// Params: [`crate::DeviceParams`]. Result: `Vec<`[`crate::FsRoot`]`>`.
    pub const FS_ROOTS: &str = "fs.roots";
    /// Params: [`crate::FsListParams`]. Result: [`crate::FsListing`].
    pub const FS_LIST: &str = "fs.list";
    /// Params: [`crate::FsDownloadParams`]. Result: [`crate::FsRequest`].
    pub const FS_DOWNLOAD: &str = "fs.download";
    /// Params: [`crate::FsUploadParams`]. Result: [`crate::FsRequest`].
    pub const FS_UPLOAD: &str = "fs.upload";
    /// Params: [`crate::IdParams`]. Result: [`crate::FsRequest`].
    pub const FS_REQUESTS_GET: &str = "fs.requests.get";
    /// Params: [`crate::NotesListParams`]. Result: `Vec<`[`crate::NoteSummary`]`>`, newest updated first.
    pub const NOTES_LIST: &str = "notes.list";
    /// Params: [`crate::IdParams`]. Result: [`crate::Note`].
    pub const NOTES_GET: &str = "notes.get";
    /// Params: [`crate::NotesCreateParams`]. Result: [`crate::Note`].
    pub const NOTES_CREATE: &str = "notes.create";
    /// Params: [`crate::NotesUpdateParams`]. Result: [`crate::Note`].
    pub const NOTES_UPDATE: &str = "notes.update";
    /// Params: [`crate::IdParams`]. Result: `{id, deleted}`.
    pub const NOTES_DELETE: &str = "notes.delete";
    /// Params: none. Result: `Vec<`[`crate::NoteTag`]`>`.
    pub const NOTES_TAGS_LIST: &str = "notes.tags.list";
    /// Params: [`crate::TagNameParams`]. Result: [`crate::NoteTag`].
    pub const NOTES_TAGS_CREATE: &str = "notes.tags.create";
    /// Params: [`crate::TagRenameParams`]. Result: [`crate::NoteTag`].
    pub const NOTES_TAGS_RENAME: &str = "notes.tags.rename";
    /// Params: [`crate::TagNameParams`]. Result: `{name, deleted: true}`.
    pub const NOTES_TAGS_DELETE: &str = "notes.tags.delete";
    /// Params: [`crate::NoteIdParams`]. Result: `Vec<`[`crate::NoteAttachment`]`>`.
    pub const NOTES_ATTACHMENTS_LIST: &str = "notes.attachments.list";
    /// Params: [`crate::NoteAttachmentAddParams`]. Result: [`crate::NoteAttachment`].
    pub const NOTES_ATTACHMENTS_ADD: &str = "notes.attachments.add";
    /// Params: [`crate::IdParams`]. Result: `{id, path}`.
    pub const NOTES_ATTACHMENTS_GET: &str = "notes.attachments.get";
    /// Params: [`crate::NoteAttachmentRemoveParams`]. Result: `{id, removed: true, unsupported}`.
    pub const NOTES_ATTACHMENTS_REMOVE: &str = "notes.attachments.remove";
    /// Params: none. Result: [`crate::NotesSyncOutcome`].
    pub const NOTES_SYNC: &str = "notes.sync";
    /// Params: none. Result: [`crate::NotesStorageInfo`].
    pub const NOTES_STORAGE: &str = "notes.storage";
    /// Params: [`crate::NoteResolveParams`]. Result: [`crate::Note`].
    pub const NOTES_RESOLVE: &str = "notes.resolve";
}

/// Transfer statuses after which a transfer no longer changes.
pub const TERMINAL_TRANSFER_STATUSES: &[&str] =
    &["completed", "partial", "unconfirmed", "rejected", "failed", "cancelled"];

pub fn is_terminal_transfer_status(status: &str) -> bool {
    TERMINAL_TRANSFER_STATUSES.contains(&status)
}

/// Default and largest `limit` of list methods.
pub const DEFAULT_LIST_LIMIT: u32 = 50;
pub const MAX_LIST_LIMIT: u32 = 500;

/// Contents of the discovery file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Discovery {
    pub api_version: u32,
    /// Process id of the app that wrote the file.
    pub pid: u32,
    /// Whether command-line control is turned on. `port` and `token` are set only when it is.
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
}

impl Discovery {
    pub fn enabled(pid: u32, port: u16, token: String) -> Self {
        Self {
            api_version: API_VERSION,
            pid,
            enabled: true,
            port: Some(port),
            token: Some(token),
        }
    }

    pub fn disabled(pid: u32) -> Self {
        Self {
            api_version: API_VERSION,
            pid,
            enabled: false,
            port: None,
            token: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// The bearer token is missing or wrong.
    Unauthorized,
    /// The request came from a browser page or used a host name other than loopback.
    Forbidden,
    UnknownMethod,
    /// The request is malformed or its parameters are invalid, including an ambiguous
    /// device name.
    BadRequest,
    /// The device, transfer, or offer named in the parameters does not exist.
    NotFound,
    /// The app understood the call, but the operation failed.
    Failed,
}

impl ErrorCode {
    pub fn http_status(self) -> u16 {
        match self {
            Self::Unauthorized => 401,
            Self::Forbidden => 403,
            Self::UnknownMethod | Self::NotFound => 404,
            Self::BadRequest => 400,
            Self::Failed => 500,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorBody {
    pub code: ErrorCode,
    /// Human-readable message, localized to the app's language when it comes from the app.
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorResponse {
    pub error: ErrorBody,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BuildVariant {
    Release,
    Debug,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusResult {
    pub app: AppInfo,
    /// Signed-in account, or `None` when signed out.
    pub account: Option<Account>,
    /// This computer as a CoLink device, or `None` before the app has created its identity.
    pub device: Option<LocalDevice>,
    pub cloud: CloudInfo,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub version: String,
    pub variant: BuildVariant,
    pub pid: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub user_id: String,
    pub username: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalDevice {
    pub id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub device_type: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudInfo {
    /// Connection state as the app reports it, such as `connected` or `disconnected`.
    pub state: String,
    pub connected: bool,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DevicesListParams {
    /// Probe the local network and fetch the cloud list before answering, like the app's
    /// refresh button. Without it the app answers from its current view.
    #[serde(default)]
    pub refresh: bool,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AccountLoginParams {
    pub identifier: String,
    pub password: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
}

impl std::fmt::Debug for AccountLoginParams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AccountLoginParams")
            .field("identifier", &self.identifier)
            .field("password", &"[REDACTED]")
            .field("server", &self.server)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AccountRegisterParams {
    pub email: String,
    pub username: String,
    pub password: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
}

impl std::fmt::Debug for AccountRegisterParams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AccountRegisterParams")
            .field("email", &self.email)
            .field("username", &self.username)
            .field("password", &"[REDACTED]")
            .field("server", &self.server)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateAsset {
    pub name: String,
    pub size: i64,
    pub download_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateRelease {
    pub version: String,
    pub published_at: String,
    pub release_notes: String,
    pub automatic_install: bool,
    pub assets: Vec<UpdateAsset>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    pub current_version: String,
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest: Option<UpdateRelease>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub server_url: String,
    pub auto_start: bool,
    pub start_minimized: bool,
    pub download_path: String,
    pub auto_accept_file_offers: bool,
    pub developer_enabled: bool,
    pub record_traffic: bool,
    pub language: String,
    pub cli_control_enabled: bool,
    pub cli_control_allow_browser: bool,
    pub cli_control_allow_remote: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SettingsSetParams {
    pub values: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeviceRenameParams {
    pub device: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PairingRespondParams {
    pub request_id: String,
    pub accept: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingCandidate {
    pub device_id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub device_type: String,
    pub ip: String,
    pub port: u16,
    pub state: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingRequest {
    pub request_id: String,
    pub device_id: String,
    pub name: String,
    pub code: String,
    pub reason: String,
    pub initiated_locally: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    pub id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub device_type: String,
    pub online: bool,
    /// Route the app currently uses to reach the device, such as `lan` or `cloud`.
    pub active_route: Option<String>,
    pub lan_available: bool,
    pub cloud_available: bool,
    pub last_seen: Option<String>,
    /// Whether the device's key has been verified.
    pub verified: bool,
}

/// A device is named by its id or its name. Names are matched exactly, then ignoring case.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MessagesSendParams {
    pub device: String,
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MessagesListParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    /// Only messages created after this time, in Unix milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<i64>,
    /// The newest this many messages. Defaults to [`DEFAULT_LIST_LIMIT`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TransfersSendParams {
    pub device: String,
    /// Absolute paths on the computer that runs CoLink Desktop. Several files, or folders,
    /// go as one transfer when the peer supports it.
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TransfersListParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    /// The most recently updated this many transfers. Defaults to [`DEFAULT_LIST_LIMIT`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IdParams {
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OffersRespondParams {
    pub id: String,
    pub accept: bool,
    /// Folder to save into, on the computer that runs CoLink Desktop. Defaults to the
    /// receive folder in the app's settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub id: String,
    pub device_id: String,
    /// Name of the device, when the app knows it.
    pub device_name: Option<String>,
    /// `inbound` or `outbound`.
    pub direction: String,
    pub text: String,
    pub route: String,
    /// Unix milliseconds.
    pub created_at: i64,
    /// Unix milliseconds at which the peer confirmed receipt, for outbound messages.
    pub delivered_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Transfer {
    pub id: String,
    pub device_id: String,
    pub device_name: Option<String>,
    /// `inbound` or `outbound`.
    pub direction: String,
    /// File name, or the first item's name when several items go together.
    pub name: String,
    /// Total bytes.
    pub size: i64,
    pub transferred_bytes: i64,
    /// See [`TERMINAL_TRANSFER_STATUSES`] for the final ones.
    pub status: String,
    pub route: String,
    pub error: Option<String>,
    /// Where a received transfer was saved.
    pub path: Option<String>,
    pub item_count: i64,
    pub file_count: i64,
    pub dir_count: i64,
    /// Unix milliseconds.
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Offer {
    pub id: String,
    pub device_id: String,
    pub device_name: String,
    pub name: String,
    pub size: i64,
    pub item_count: i64,
    pub file_count: i64,
    pub dir_count: i64,
    /// `transfer` for files sent by the peer, `filesystemDownload` for a download this
    /// device started from the peer's files.
    pub purpose: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeviceParams {
    pub device: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FsListParams {
    pub device: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FsDownloadParams {
    pub device: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FsUploadParams {
    pub device: String,
    /// Absolute path on the computer that runs CoLink Desktop.
    pub source: String,
    /// Full destination path on the remote device (must not exist yet).
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FsRoot {
    pub path: String,
    pub label: Option<String>,
    pub total_bytes: Option<i64>,
    pub free_bytes: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FsEntry {
    pub name: String,
    /// `file`, `directory`, `symlink`, or `other`.
    pub kind: String,
    pub size: Option<i64>,
    /// Unix milliseconds.
    pub modified: Option<i64>,
    /// Unix milliseconds.
    pub created: Option<i64>,
    pub readonly: bool,
    pub hidden: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FsListing {
    pub path: String,
    pub entries: Vec<FsEntry>,
    pub total: i64,
    pub offset: i64,
    pub has_more: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FsRequestKind {
    Download,
    Upload,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FsRequest {
    pub id: String,
    pub kind: FsRequestKind,
    pub device_id: String,
    pub device_name: Option<String>,
    pub remote_path: String,
    /// Unix milliseconds.
    pub requested_at: i64,
    /// Transfer id once the remote device starts sending or accepting the transfer.
    pub transfer_id: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NotesListParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NotesCreateParams {
    pub title: String,
    pub markdown: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NotesUpdateParams {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub markdown: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteSummary {
    pub id: String,
    pub title: String,
    pub tags: Vec<String>,
    pub sync_state: String,
    pub conflict: bool,
    /// Unix milliseconds.
    pub created_at: i64,
    /// Unix milliseconds.
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Note {
    pub id: String,
    pub title: String,
    pub markdown: String,
    pub tags: Vec<String>,
    pub attachment_count: usize,
    pub revision: i64,
    pub sync_state: String,
    pub conflict: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflict_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflict_markdown: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflict_tags: Option<Vec<String>>,
    /// Unix milliseconds.
    pub created_at: i64,
    /// Unix milliseconds.
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TagNameParams {
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TagRenameParams {
    pub name: String,
    pub new_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NoteIdParams {
    pub note_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NoteAttachmentAddParams {
    pub note_id: String,
    /// Absolute path on the computer that runs CoLink Desktop.
    pub path: String,
    /// `image` or `file`. Guessed from the extension when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NoteAttachmentRemoveParams {
    pub note_id: String,
    pub id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NoteConflictResolution {
    Local,
    Remote,
    Merged,
    ConfirmDelete,
    CancelDelete,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NoteResolveParams {
    pub id: String,
    pub keep: NoteConflictResolution,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub markdown: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteAttachment {
    pub id: String,
    pub kind: String,
    pub file_name: String,
    pub media_type: String,
    pub size: i64,
    pub sync_state: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotesSyncOutcome {
    pub status: String,
    pub pushed_notes: u32,
    pub pushed_tags: u32,
    pub pushed_attachments: u32,
    pub pulled_notes: u32,
    pub pulled_tags: u32,
    pub conflicts: u32,
    pub repaired_references: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotesStorageInfo {
    pub used_bytes: i64,
    pub limit_bytes: i64,
    pub remaining_bytes: i64,
    pub attachment_bytes: i64,
    pub markdown_bytes: i64,
    pub max_attachment_bytes: i64,
    pub max_markdown_bytes: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteTag {
    pub id: String,
    pub name: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn disabled_discovery_omits_port_and_token() {
        let value = serde_json::to_value(Discovery::disabled(42)).unwrap();
        assert_eq!(value, json!({"apiVersion": API_VERSION, "pid": 42, "enabled": false}));
        let parsed: Discovery = serde_json::from_value(value).unwrap();
        assert_eq!(parsed, Discovery::disabled(42));
    }

    #[test]
    fn enabled_discovery_round_trips() {
        let discovery = Discovery::enabled(7, 50123, "abc".to_string());
        let value = serde_json::to_value(&discovery).unwrap();
        assert_eq!(
            value,
            json!({"apiVersion": API_VERSION, "pid": 7, "enabled": true, "port": 50123, "token": "abc"})
        );
        assert_eq!(serde_json::from_value::<Discovery>(value).unwrap(), discovery);
    }

    #[test]
    fn error_codes_use_snake_case_and_map_to_http_statuses() {
        let body = ErrorResponse {
            error: ErrorBody { code: ErrorCode::UnknownMethod, message: "x".to_string() },
        };
        assert_eq!(
            serde_json::to_value(&body).unwrap(),
            json!({"error": {"code": "unknown_method", "message": "x"}})
        );
        assert_eq!(ErrorCode::Unauthorized.http_status(), 401);
        assert_eq!(ErrorCode::Forbidden.http_status(), 403);
        assert_eq!(ErrorCode::UnknownMethod.http_status(), 404);
        assert_eq!(ErrorCode::NotFound.http_status(), 404);
        assert_eq!(serde_json::to_value(ErrorCode::NotFound).unwrap(), "not_found");
        assert_eq!(ErrorCode::BadRequest.http_status(), 400);
        assert_eq!(ErrorCode::Failed.http_status(), 500);
    }

    #[test]
    fn devices_list_params_default_and_reject_unknown_fields() {
        assert_eq!(
            serde_json::from_value::<DevicesListParams>(json!({})).unwrap(),
            DevicesListParams { refresh: false }
        );
        assert!(serde_json::from_value::<DevicesListParams>(json!({"refesh": true})).is_err());
    }

    #[test]
    fn device_uses_type_key() {
        let device = Device {
            id: "d1".to_string(),
            name: "MacBook".to_string(),
            device_type: "macos".to_string(),
            online: true,
            active_route: Some("lan".to_string()),
            lan_available: true,
            cloud_available: false,
            last_seen: None,
            verified: true,
        };
        let value = serde_json::to_value(&device).unwrap();
        assert_eq!(value["type"], "macos");
        assert_eq!(value["activeRoute"], "lan");
        assert!(value.get("deviceType").is_none());
    }

    #[test]
    fn list_params_omit_unset_fields_and_reject_unknown_ones() {
        assert_eq!(serde_json::to_value(MessagesListParams::default()).unwrap(), json!({}));
        assert_eq!(
            serde_json::from_value::<MessagesListParams>(json!({"device": "Pad", "since": 5, "limit": 10})).unwrap(),
            MessagesListParams { device: Some("Pad".into()), since: Some(5), limit: Some(10) }
        );
        assert!(serde_json::from_value::<TransfersListParams>(json!({"devices": "Pad"})).is_err());
        assert!(serde_json::from_value::<OffersRespondParams>(json!({"id": "x"})).is_err());
    }

    #[test]
    fn terminal_statuses_are_the_final_ones() {
        for status in ["completed", "partial", "unconfirmed", "rejected", "failed", "cancelled"] {
            assert!(is_terminal_transfer_status(status), "{status}");
        }
        for status in ["offered", "pending", "waiting", "sending", "receiving", "transferring", "serving", "publishing"] {
            assert!(!is_terminal_transfer_status(status), "{status}");
        }
    }

    #[test]
    fn fs_and_notes_params_reject_unknown_fields() {
        assert!(serde_json::from_value::<DeviceParams>(json!({"device": "d1", "extra": 1})).is_err());
        assert!(serde_json::from_value::<FsListParams>(json!({"device": "d1", "path": "/", "limit": 10})).is_err());
        assert!(serde_json::from_value::<FsDownloadParams>(json!({"device": "d1", "path": "/a", "x": true})).is_err());
        assert!(serde_json::from_value::<FsUploadParams>(json!({"device": "d1", "source": "/a", "path": "/b", "x": 1})).is_err());
        assert!(serde_json::from_value::<NotesListParams>(json!({"tag": "work", "q": "hi"})).is_err());
        assert!(serde_json::from_value::<NotesCreateParams>(json!({"title": "t", "markdown": "m", "tagIds": []})).is_err());
        assert!(serde_json::from_value::<NotesUpdateParams>(json!({"id": "n1", "body": "m"})).is_err());
        assert_eq!(serde_json::to_value(NotesListParams::default()).unwrap(), json!({}));
    }

    #[test]
    fn fs_request_and_note_use_camel_case_wire_names() {
        let request = FsRequest {
            id: "r1".into(),
            kind: FsRequestKind::Download,
            device_id: "d1".into(),
            device_name: Some("Pad".into()),
            remote_path: "/tmp/a.txt".into(),
            requested_at: 100,
            transfer_id: Some("t1".into()),
            error: None,
        };
        let value = serde_json::to_value(&request).unwrap();
        assert_eq!(
            value,
            json!({
                "id": "r1",
                "kind": "download",
                "deviceId": "d1",
                "deviceName": "Pad",
                "remotePath": "/tmp/a.txt",
                "requestedAt": 100,
                "transferId": "t1",
                "error": null,
            })
        );
        assert_eq!(serde_json::to_value(FsRequestKind::Upload).unwrap(), "upload");

        let note = Note {
            id: "n1".into(),
            title: "Hello".into(),
            markdown: "Body".into(),
            tags: vec!["work".into()],
            attachment_count: 2,
            revision: 3,
            sync_state: "synced".into(),
            conflict: false,
            conflict_title: None,
            conflict_markdown: None,
            conflict_tags: None,
            created_at: 10,
            updated_at: 20,
        };
        let value = serde_json::to_value(&note).unwrap();
        assert_eq!(
            value,
            json!({
                "id": "n1",
                "title": "Hello",
                "markdown": "Body",
                "tags": ["work"],
                "attachmentCount": 2,
                "revision": 3,
                "syncState": "synced",
                "conflict": false,
                "createdAt": 10,
                "updatedAt": 20,
            })
        );
    }

    #[test]
    fn account_params_reject_unknown_fields_and_redact_password_in_debug() {
        assert!(serde_json::from_value::<AccountLoginParams>(json!({
            "identifier": "alice",
            "password": "fake-secret-value",
            "extra": true
        }))
        .is_err());
        assert!(serde_json::from_value::<AccountRegisterParams>(json!({
            "email": "a@example.com",
            "username": "alice",
            "password": "fake-secret-value",
            "extra": true
        }))
        .is_err());

        let login = AccountLoginParams {
            identifier: "alice".into(),
            password: "fake-secret-value".into(),
            server: None,
        };
        let login_dbg = format!("{login:?}");
        assert!(!login_dbg.contains("fake-secret-value"), "{login_dbg}");
        assert!(login_dbg.contains("[REDACTED]"), "{login_dbg}");

        let register = AccountRegisterParams {
            email: "a@example.com".into(),
            username: "alice".into(),
            password: "another-fake-password".into(),
            server: Some("https://example.com".into()),
        };
        let reg_dbg = format!("{register:?}");
        assert!(!reg_dbg.contains("another-fake-password"), "{reg_dbg}");
        assert!(reg_dbg.contains("[REDACTED]"), "{reg_dbg}");
    }

    #[test]
    fn update_info_uses_camel_case_wire_names() {
        let info = UpdateInfo {
            current_version: "1.0.0".into(),
            available: true,
            latest: Some(UpdateRelease {
                version: "1.1.0".into(),
                published_at: "2026-12-25T00:00:00Z".into(),
                release_notes: "notes".into(),
                automatic_install: false,
                assets: vec![UpdateAsset {
                    name: "setup.exe".into(),
                    size: 100,
                    download_url: "https://example.com/setup.exe".into(),
                    sha256: None,
                }],
            }),
        };
        let value = serde_json::to_value(&info).unwrap();
        assert_eq!(value["currentVersion"], "1.0.0");
        assert_eq!(value["latest"]["publishedAt"], "2026-12-25T00:00:00Z");
        assert_eq!(value["latest"]["releaseNotes"], "notes");
        assert_eq!(value["latest"]["automaticInstall"], false);
        assert_eq!(value["latest"]["assets"][0]["downloadUrl"], "https://example.com/setup.exe");
    }

    #[test]
    fn settings_params_reject_unknown_fields_and_use_camel_case() {
        assert!(serde_json::from_value::<SettingsSetParams>(json!({
            "values": {"language": "en"},
            "extra": true
        }))
        .is_err());
        let settings = Settings {
            server_url: "https://example.com".into(),
            auto_start: false,
            start_minimized: false,
            download_path: "/tmp".into(),
            auto_accept_file_offers: false,
            developer_enabled: false,
            record_traffic: false,
            language: "en".into(),
            cli_control_enabled: true,
            cli_control_allow_browser: false,
            cli_control_allow_remote: false,
        };
        let value = serde_json::to_value(&settings).unwrap();
        assert_eq!(value["serverUrl"], "https://example.com");
        assert_eq!(value["cliControlAllowRemote"], false);
    }

    #[test]
    fn devices_and_pairing_params_reject_unknown_fields_and_use_camel_case() {
        assert!(serde_json::from_value::<DeviceRenameParams>(json!({
            "device": "self",
            "name": "Desk",
            "extra": 1
        }))
        .is_err());
        assert!(serde_json::from_value::<PairingRespondParams>(json!({
            "requestId": "r1",
            "accept": true,
            "extra": 1
        }))
        .is_err());
        let candidate = PairingCandidate {
            device_id: "d1".into(),
            name: "Laptop".into(),
            device_type: "macos".into(),
            ip: "192.168.1.5".into(),
            port: 27777,
            state: "discoverable".into(),
        };
        let value = serde_json::to_value(&candidate).unwrap();
        assert_eq!(value["deviceId"], "d1");
        assert_eq!(value["type"], "macos");
        assert!(value.get("deviceType").is_none());

        let request = PairingRequest {
            request_id: "r1".into(),
            device_id: "d1".into(),
            name: "Laptop".into(),
            code: "123456".into(),
            reason: "new".into(),
            initiated_locally: false,
        };
        let value = serde_json::to_value(&request).unwrap();
        assert_eq!(value["requestId"], "r1");
        assert_eq!(value["initiatedLocally"], false);
    }

    #[test]
    fn notes_completion_params_reject_unknown_fields_and_use_camel_case() {
        assert!(serde_json::from_value::<TagNameParams>(json!({"name": "a", "extra": 1})).is_err());
        assert!(serde_json::from_value::<TagRenameParams>(json!({"name": "a", "newName": "b", "extra": 1})).is_err());
        assert!(serde_json::from_value::<NoteIdParams>(json!({"noteId": "n1", "extra": 1})).is_err());
        assert!(serde_json::from_value::<NoteAttachmentAddParams>(json!({"noteId": "n1", "path": "/a", "extra": 1})).is_err());
        assert!(serde_json::from_value::<NoteAttachmentRemoveParams>(json!({"noteId": "n1", "id": "a1", "extra": 1})).is_err());
        assert!(serde_json::from_value::<NoteResolveParams>(json!({"id": "n1", "keep": "remote", "extra": 1})).is_err());
        assert_eq!(serde_json::to_value(NoteConflictResolution::ConfirmDelete).unwrap(), "confirm-delete");

        let attachment = NoteAttachment {
            id: "a1".into(),
            kind: "image".into(),
            file_name: "p.png".into(),
            media_type: "image/png".into(),
            size: 12,
            sync_state: "pending".into(),
        };
        let value = serde_json::to_value(&attachment).unwrap();
        assert_eq!(value["fileName"], "p.png");
        assert_eq!(value["mediaType"], "image/png");
        assert_eq!(value["syncState"], "pending");
    }
}
