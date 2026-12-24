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

use super::{
    account, devices, filesystem, messaging, notes,
    server::{CallContext, ControlError, Dispatch},
    settings, update,
};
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
    async fn call(&self, method: &str, params: Value, ctx: CallContext) -> Result<Value, ControlError> {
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
                let local_id = local_device_id(state)?;
                respond(devices.map(|devices| other_devices(devices, local_id.as_deref())))
            }
            methods::DEVICES_RENAME => {
                to_json(devices::rename(&self.app, state, parse_params(params)?).await)
            }
            methods::DEVICES_REMOVE => {
                to_json(devices::remove(state, parse_params(params)?).await)
            }
            methods::DEVICES_ROTATE_KEY => {
                to_json(devices::rotate_key(state, parse_params(params)?).await)
            }
            methods::DEVICES_FORGET_LAN => {
                to_json(devices::forget_lan(state, parse_params(params)?))
            }
            methods::PAIRING_CANDIDATES => {
                parse_params::<NoParams>(params)?;
                to_json(Ok(devices::pairing_candidates(state)))
            }
            methods::PAIRING_CODE => {
                parse_params::<NoParams>(params)?;
                to_json(devices::pairing_code(state))
            }
            methods::PAIRING_START => {
                to_json(devices::pairing_start(state, parse_params(params)?))
            }
            methods::PAIRING_REQUESTS => {
                parse_params::<NoParams>(params)?;
                to_json(Ok(devices::pairing_requests(state)))
            }
            methods::PAIRING_RESPOND => {
                to_json(devices::pairing_respond(state, parse_params(params)?))
            }
            methods::ACCOUNT_LOGIN => {
                to_json(account::login(&self.app, state, ctx, parse_params(params)?).await)
            }
            methods::ACCOUNT_REGISTER => {
                to_json(account::register(&self.app, state, ctx, parse_params(params)?).await)
            }
            methods::ACCOUNT_LOGOUT => to_json(account::logout(&self.app, state).await),
            methods::UPDATE_CHECK => to_json(update::check(&self.app, state).await),
            methods::UPDATE_INSTALL => to_json(update::install(&self.app, state).await),
            methods::SETTINGS_GET => {
                parse_params::<NoParams>(params)?;
                to_json(settings::get(state))
            }
            methods::SETTINGS_SET => {
                to_json(settings::set(&self.app, state, parse_params(params)?))
            }
            methods::MESSAGES_SEND => {
                to_json(messaging::send_message(state, parse_params(params)?).await)
            }
            methods::MESSAGES_LIST => to_json(messaging::list_messages(state, parse_params(params)?)),
            methods::TRANSFERS_SEND => {
                to_json(messaging::send_transfer(state, parse_params(params)?).await)
            }
            methods::TRANSFERS_LIST => {
                to_json(messaging::list_transfers(state, parse_params(params)?))
            }
            methods::TRANSFERS_GET => to_json(messaging::get_transfer(state, parse_params(params)?)),
            methods::TRANSFERS_CANCEL => {
                messaging::cancel_transfer(state, parse_params(params)?)?;
                Ok(empty())
            }
            methods::OFFERS_LIST => {
                parse_params::<NoParams>(params)?;
                to_json(Ok(messaging::list_offers(state)))
            }
            methods::OFFERS_RESPOND => {
                messaging::respond_offer(state, parse_params(params)?).await?;
                Ok(empty())
            }
            methods::FS_ROOTS => to_json(filesystem::roots(state, parse_params(params)?).await),
            methods::FS_LIST => to_json(filesystem::list(state, parse_params(params)?).await),
            methods::FS_DOWNLOAD => {
                to_json(filesystem::download(state, parse_params(params)?).await)
            }
            methods::FS_UPLOAD => to_json(filesystem::upload(state, parse_params(params)?)),
            methods::FS_REQUESTS_GET => {
                to_json(filesystem::get_request(state, parse_params(params)?))
            }
            methods::NOTES_LIST => to_json(notes::list(state, parse_params(params)?)),
            methods::NOTES_GET => to_json(notes::get(state, parse_params(params)?)),
            methods::NOTES_CREATE => to_json(notes::create(state, parse_params(params)?)),
            methods::NOTES_UPDATE => to_json(notes::update(state, parse_params(params)?)),
            methods::NOTES_DELETE => to_json(notes::delete(state, parse_params(params)?)),
            methods::NOTES_TAGS_LIST => {
                parse_params::<NoParams>(params)?;
                to_json(notes::list_tags(state))
            }
            methods::NOTES_TAGS_CREATE => {
                to_json(notes::create_tag(state, parse_params(params)?))
            }
            methods::NOTES_TAGS_RENAME => {
                to_json(notes::rename_tag(state, parse_params(params)?))
            }
            methods::NOTES_TAGS_DELETE => {
                to_json(notes::delete_tag(state, parse_params(params)?))
            }
            methods::NOTES_ATTACHMENTS_LIST => {
                to_json(notes::list_attachments(state, parse_params(params)?))
            }
            methods::NOTES_ATTACHMENTS_ADD => {
                to_json(notes::add_attachment(state, parse_params(params)?))
            }
            methods::NOTES_ATTACHMENTS_GET => {
                to_json(notes::get_attachment(state, parse_params(params)?).await)
            }
            methods::NOTES_ATTACHMENTS_REMOVE => {
                to_json(notes::remove_attachment(state, parse_params(params)?).await)
            }
            methods::NOTES_SYNC => {
                parse_params::<NoParams>(params)?;
                to_json(Ok(notes::sync_notes(state).await))
            }
            methods::NOTES_STORAGE => {
                parse_params::<NoParams>(params)?;
                to_json(notes::storage(state).await)
            }
            methods::NOTES_RESOLVE => {
                to_json(notes::resolve(state, parse_params(params)?).await)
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
    to_json(result.map_err(failed))
}

fn to_json<T: Serialize>(result: Result<T, ControlError>) -> Result<Value, ControlError> {
    serde_json::to_value(result?)
        .map_err(|error| ControlError::new(ErrorCode::Failed, error.to_string()))
}

fn empty() -> Value {
    Value::Object(Default::default())
}

/// An app error becomes `failed` with the app's message, localized to its language.
pub(super) fn failed(error: AppError) -> ControlError {
    ControlError::new(ErrorCode::Failed, error.to_string())
}

fn local_device_id(state: &AppState) -> Result<Option<String>, ControlError> {
    Ok(state
        .database
        .load_device_identity()
        .map_err(failed)?
        .map(|identity| identity.device_id))
}

/// Finds another device of the account by id or name, without contacting the network.
pub(super) fn resolve_device(state: &AppState, query: &str) -> Result<DeviceInfo, ControlError> {
    let local_id = local_device_id(state)?;
    let devices = state.database.load_cached_devices().map_err(failed)?;
    pick_device(devices, query, local_id.as_deref())
}

/// Matches the id, then the exact name, then the name ignoring case. A name that several
/// devices share is an error that lists their ids.
pub(super) fn pick_device(
    devices: Vec<DeviceInfo>,
    query: &str,
    local_id: Option<&str>,
) -> Result<DeviceInfo, ControlError> {
    let query = query.trim();
    let devices: Vec<_> = devices
        .into_iter()
        .filter(|device| Some(device.device_id.as_str()) != local_id)
        .collect();
    if let Some(device) = devices.iter().find(|device| device.device_id == query) {
        return Ok(device.clone());
    }
    let exact: Vec<_> = devices.iter().filter(|device| device.name == query).collect();
    let matches = if exact.is_empty() {
        devices
            .iter()
            .filter(|device| device.name.to_lowercase() == query.to_lowercase())
            .collect()
    } else {
        exact
    };
    match matches.as_slice() {
        [device] => Ok((*device).clone()),
        [] => Err(ControlError::new(
            ErrorCode::NotFound,
            format!("no device named `{query}`; run `colink devices` to see the names"),
        )),
        several => Err(ControlError::new(
            ErrorCode::BadRequest,
            format!(
                "several devices are named `{query}`; use one of their ids: {}",
                several
                    .iter()
                    .map(|device| device.device_id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        )),
    }
}

/// Read-only: unlike the app's bootstrap, it neither creates the device identity nor
/// starts any connection.
pub(super) fn status(app: &AppHandle, state: &AppState) -> Result<StatusResult, AppError> {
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

pub(super) fn device(info: DeviceInfo) -> Device {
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

    fn named(id: &str, name: &str) -> DeviceInfo {
        let mut device = info("verified");
        device.device_id = id.to_string();
        device.name = name.to_string();
        device
    }

    #[test]
    fn pick_device_matches_id_then_exact_name_then_any_case() {
        let devices = || {
            vec![
                named("self", "Desk"),
                named("a", "MacBook"),
                named("b", "macbook"),
                named("c", "Pad"),
                named("d", "Phone"),
                named("e", "Phone"),
            ]
        };
        let pick = |query| pick_device(devices(), query, Some("self"));
        assert_eq!(pick("c").unwrap().device_id, "c");
        assert_eq!(pick("MacBook").unwrap().device_id, "a");
        assert_eq!(pick("macbook").unwrap().device_id, "b");
        assert_eq!(pick(" PAD ").unwrap().device_id, "c");
        let ambiguous = pick("Phone").unwrap_err();
        assert_eq!(ambiguous.code, ErrorCode::BadRequest);
        assert!(ambiguous.message.contains("d, e"), "{}", ambiguous.message);
        assert_eq!(pick("Desk").unwrap_err().code, ErrorCode::NotFound);
        assert_eq!(pick("self").unwrap_err().code, ErrorCode::NotFound);
        assert_eq!(pick("Nothing").unwrap_err().code, ErrorCode::NotFound);
    }

    #[test]
    fn status_rejects_parameters() {
        assert!(parse_params::<NoParams>(json!({})).is_ok());
        let error = parse_params::<NoParams>(json!({"x": 1})).err().unwrap();
        assert_eq!(error.code, ErrorCode::BadRequest);
    }
}
