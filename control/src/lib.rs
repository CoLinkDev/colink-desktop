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
}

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
    /// The request is malformed or its parameters are invalid.
    BadRequest,
    /// The app understood the call, but the operation failed.
    Failed,
}

impl ErrorCode {
    pub fn http_status(self) -> u16 {
        match self {
            Self::Unauthorized => 401,
            Self::Forbidden => 403,
            Self::UnknownMethod => 404,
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
}
