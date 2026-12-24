//! Control methods. Each one calls the same service functions as the Tauri commands and
//! maps the result onto the stable wire types in `colink-control`.

use async_trait::async_trait;
use colink_control::{
    methods, Account, AppInfo, BuildVariant, CloudInfo, Device, DevicesListParams, ErrorCode,
    LocalDevice, StatusResult,
};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::Value;
use tauri::{AppHandle, Manager};

use super::server::{ControlError, Dispatch};
use crate::{error::AppError, models::DeviceInfo, service, state::AppState};

pub(crate) struct AppDispatcher {
    app: AppHandle,
}

impl AppDispatcher {
    pub fn new(app: AppHandle) -> Self {
        Self { app }
    }
}

#[async_trait]
impl Dispatch for AppDispatcher {
    async fn call(&self, method: &str, params: Value) -> Result<Value, ControlError> {
        let state = self
            .app
            .try_state::<AppState>()
            .ok_or_else(|| ControlError::new(ErrorCode::Failed, "CoLink Desktop is still starting"))?;
        let state = state.inner();
        match method {
            methods::STATUS => {
                parse_params::<NoParams>(params)?;
                respond(status(&self.app, state))
            }
            methods::DEVICES_LIST => {
                let params = parse_params::<DevicesListParams>(params)?;
                let devices = if params.refresh {
                    service::refresh_devices(state).await
                } else {
                    service::list_devices(state).await
                };
                let local_id = state
                    .database
                    .load_device_identity()
                    .map_err(|error| ControlError::new(ErrorCode::Failed, error.to_string()))?
                    .map(|identity| identity.device_id);
                respond(devices.map(|devices| other_devices(devices, local_id.as_deref())))
            }
            _ => Err(ControlError::new(
                ErrorCode::UnknownMethod,
                format!("unknown method `{method}`"),
            )),
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct NoParams {}

fn parse_params<T: DeserializeOwned>(params: Value) -> Result<T, ControlError> {
    serde_json::from_value(params).map_err(|error| {
        ControlError::new(ErrorCode::BadRequest, format!("invalid parameters: {error}"))
    })
}

fn respond<T: Serialize>(result: Result<T, AppError>) -> Result<Value, ControlError> {
    let value = result.map_err(|error| ControlError::new(ErrorCode::Failed, error.to_string()))?;
    serde_json::to_value(value)
        .map_err(|error| ControlError::new(ErrorCode::Failed, error.to_string()))
}

/// Read-only: unlike the app's bootstrap, it neither creates the device identity nor
/// starts any connection.
fn status(app: &AppHandle, state: &AppState) -> Result<StatusResult, AppError> {
    let session = state.database.load_session()?;
    let identity = state.database.load_device_identity()?;
    let cloud = state.cloud.snapshot();
    Ok(StatusResult {
        app: AppInfo {
            version: app.package_info().version.to_string(),
            variant: if cfg!(debug_assertions) {
                BuildVariant::Debug
            } else {
                BuildVariant::Release
            },
            pid: std::process::id(),
        },
        account: session.map(|session| Account {
            user_id: session.user_id,
            username: session.username,
        }),
        device: identity.map(|identity| LocalDevice {
            id: identity.device_id,
            name: identity.name,
            device_type: identity.device_type,
        }),
        cloud: CloudInfo {
            state: cloud.state,
            connected: cloud.connected,
            last_error: cloud.last_error,
        },
    })
}

/// The app's list also contains this device; the device pages leave it out, and so does
/// the CLI.
fn other_devices(devices: Vec<DeviceInfo>, local_id: Option<&str>) -> Vec<Device> {
    devices
        .into_iter()
        .filter(|info| Some(info.device_id.as_str()) != local_id)
        .map(device)
        .collect()
}

fn device(info: DeviceInfo) -> Device {
    Device {
        verified: info.security_state == "verified",
        id: info.device_id,
        name: info.name,
        device_type: info.device_type,
        online: info.online,
        active_route: info.active_route,
        lan_available: info.lan_available,
        cloud_available: info.cloud_available,
        last_seen: info.last_seen,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn info(security_state: &str) -> DeviceInfo {
        DeviceInfo {
            device_id: "peer-1".to_string(),
            name: "MacBook".to_string(),
            device_type: "macos".to_string(),
            online: true,
            cloud_available: true,
            last_seen: Some("2026-12-24T10:00:00Z".to_string()),
            public_key: "key".to_string(),
            public_key_updated_at: Some(1),
            local_ip: Some("192.168.1.2".to_string()),
            local_port: Some(27777),
            lan_available: true,
            lan_state: "alive".to_string(),
            active_route: Some("lan".to_string()),
            device_sources: vec!["cloud".to_string()],
            trusted_by_lan: true,
            trusted_by_cloud: true,
            security_state: security_state.to_string(),
        }
    }

    #[test]
    fn device_keeps_public_fields_and_maps_verification() {
        let mapped = device(info("verified"));
        assert_eq!(
            serde_json::to_value(&mapped).unwrap(),
            json!({
                "id": "peer-1",
                "name": "MacBook",
                "type": "macos",
                "online": true,
                "activeRoute": "lan",
                "lanAvailable": true,
                "cloudAvailable": true,
                "lastSeen": "2026-12-24T10:00:00Z",
                "verified": true,
            })
        );
        assert!(!device(info("unverified")).verified);
    }

    #[test]
    fn device_list_leaves_out_this_device() {
        let mut local = info("verified");
        local.device_id = "self".to_string();
        let ids = |devices: Vec<Device>| devices.into_iter().map(|d| d.id).collect::<Vec<_>>();
        assert_eq!(ids(other_devices(vec![local.clone(), info("verified")], Some("self"))), ["peer-1"]);
        assert_eq!(ids(other_devices(vec![local, info("verified")], None)), ["self", "peer-1"]);
    }

    #[test]
    fn status_rejects_parameters() {
        assert!(parse_params::<NoParams>(json!({})).is_ok());
        let error = parse_params::<NoParams>(json!({"x": 1})).err().unwrap();
        assert_eq!(error.code, ErrorCode::BadRequest);
    }
}
