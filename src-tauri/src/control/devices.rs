//! Control methods for device management and LAN pairing.

use colink_control::{
    DeviceParams, DeviceRenameParams, ErrorCode, LocalDevice, PairingCandidate, PairingRequest,
    PairingRespondParams,
};
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter};

use super::{
    account::AUTH_CHANGED_EVENT,
    methods::{device as wire_device, failed, pick_device, resolve_device},
    server::ControlError,
};
use crate::{
    models::{
        DeviceDeletePayload, DeviceIdentity, DeviceInfo, DeviceNameUpdatePayload,
        LanPairingCandidate, LanPairingDecisionPayload, RotateDeviceKeyPayload,
        StartLanPairingPayload,
    },
    service,
    state::AppState,
};

#[derive(Debug, Clone, PartialEq, Eq)]
enum ResolvedTarget {
    Peer(String),
    Local(String),
}

impl ResolvedTarget {
    fn id(&self) -> &str {
        match self {
            Self::Peer(id) | Self::Local(id) => id,
        }
    }
}

pub(super) async fn rename(
    app: &AppHandle,
    state: &AppState,
    params: DeviceRenameParams,
) -> Result<Value, ControlError> {
    let target = resolve_target_with_self(state, &params.device)?;
    let devices = service::update_device_name(
        state,
        DeviceNameUpdatePayload {
            device_id: target.id().to_string(),
            name: params.name,
        },
    )
    .await
    .map_err(failed)?;
    match target {
        ResolvedTarget::Local(local_id) => {
            let identity = state
                .database
                .load_device_identity()
                .map_err(failed)?
                .ok_or_else(|| ControlError::new(ErrorCode::NotFound, "local device identity is missing"))?;
            let _ = app.emit(AUTH_CHANGED_EVENT, ());
            serde_json::to_value(LocalDevice {
                id: local_id,
                name: identity.name,
                device_type: identity.device_type,
            })
            .map_err(|error| ControlError::new(ErrorCode::Failed, error.to_string()))
        }
        ResolvedTarget::Peer(peer_id) => {
            let info = devices
                .into_iter()
                .find(|device| device.device_id == peer_id)
                .ok_or_else(|| ControlError::new(ErrorCode::NotFound, format!("device {peer_id} not found after rename")))?;
            serde_json::to_value(wire_device(info))
                .map_err(|error| ControlError::new(ErrorCode::Failed, error.to_string()))
        }
    }
}

pub(super) async fn remove(state: &AppState, params: DeviceParams) -> Result<Value, ControlError> {
    let local = state.database.load_device_identity().map_err(failed)?;
    if matches_local(&params.device, local.as_ref()) {
        return Err(ControlError::new(
            ErrorCode::BadRequest,
            "cannot remove this device",
        ));
    }
    let device = resolve_device(state, &params.device)?;
    let outcome = service::delete_device(
        state,
        DeviceDeletePayload {
            device_id: device.device_id.clone(),
        },
    )
    .await
    .map_err(failed)?;
    Ok(json!({ "id": device.device_id, "notFound": outcome.not_found }))
}

pub(super) async fn rotate_key(
    state: &AppState,
    params: DeviceParams,
) -> Result<Value, ControlError> {
    let target = resolve_target_with_self(state, &params.device)?;
    let id = target.id().to_string();
    service::rotate_device_key(
        state,
        RotateDeviceKeyPayload {
            device_id: id.clone(),
        },
    )
    .await
    .map_err(failed)?;
    Ok(json!({ "id": id, "rotated": true }))
}

pub(super) fn forget_lan(state: &AppState, params: DeviceParams) -> Result<Value, ControlError> {
    let device = resolve_device(state, &params.device)?;
    state
        .runtime
        .forget_lan_trust(&device.device_id)
        .map_err(failed)?;
    Ok(json!({ "id": device.device_id, "forgotten": true }))
}

pub(super) fn pairing_candidates(state: &AppState) -> Vec<PairingCandidate> {
    state
        .runtime
        .list_lan_pairing_candidates()
        .into_iter()
        .map(|candidate| PairingCandidate {
            device_id: candidate.device_id,
            name: candidate.name,
            device_type: candidate.device_type,
            ip: candidate.ip,
            port: candidate.port,
            state: candidate.state,
        })
        .collect()
}

pub(super) fn pairing_code(state: &AppState) -> Result<Value, ControlError> {
    let code = state.runtime.create_pair_string(false).map_err(failed)?;
    Ok(json!({ "code": code }))
}

pub(super) fn pairing_start(state: &AppState, params: DeviceParams) -> Result<Value, ControlError> {
    let candidates = state.runtime.list_lan_pairing_candidates();
    let candidate = pick_candidate(&candidates, &params.device)?;
    state
        .runtime
        .start_lan_pairing(StartLanPairingPayload {
            device_id: candidate.device_id.clone(),
        })
        .map_err(failed)?;
    Ok(json!({ "deviceId": candidate.device_id, "started": true }))
}

pub(super) fn pairing_requests(state: &AppState) -> Vec<PairingRequest> {
    state
        .runtime
        .list_lan_pairing_requests()
        .into_iter()
        .map(|request| PairingRequest {
            request_id: request.request_id,
            device_id: request.device_id,
            name: request.name,
            code: request.code,
            reason: request.reason,
            initiated_locally: request.initiated_locally,
        })
        .collect()
}

pub(super) fn pairing_respond(
    state: &AppState,
    params: PairingRespondParams,
) -> Result<Value, ControlError> {
    let exists = state
        .runtime
        .list_lan_pairing_requests()
        .iter()
        .any(|request| request.request_id == params.request_id);
    if !exists {
        return Err(ControlError::new(
            ErrorCode::NotFound,
            format!("no pending pairing request with id {}", params.request_id),
        ));
    }
    state
        .runtime
        .respond_lan_pairing(LanPairingDecisionPayload {
            request_id: params.request_id.clone(),
            accepted: params.accept,
        })
        .map_err(failed)?;
    Ok(json!({ "requestId": params.request_id, "accepted": params.accept }))
}

fn resolve_target_with_self(
    state: &AppState,
    query: &str,
) -> Result<ResolvedTarget, ControlError> {
    let local = state.database.load_device_identity().map_err(failed)?;
    let devices = state.database.load_cached_devices().map_err(failed)?;
    resolve_with_self(devices, query, local.as_ref())
}

fn resolve_with_self(
    devices: Vec<DeviceInfo>,
    query: &str,
    local: Option<&DeviceIdentity>,
) -> Result<ResolvedTarget, ControlError> {
    let local_id = local.map(|identity| identity.device_id.as_str());
    match pick_device(devices, query, local_id) {
        Ok(peer) => Ok(ResolvedTarget::Peer(peer.device_id)),
        Err(error) if error.code == ErrorCode::NotFound => {
            if let Some(identity) = local {
                if matches_local(query, Some(identity)) {
                    return Ok(ResolvedTarget::Local(identity.device_id.clone()));
                }
            }
            Err(error)
        }
        Err(error) => Err(error),
    }
}

fn matches_local(query: &str, local: Option<&DeviceIdentity>) -> bool {
    let query = query.trim();
    if query.eq_ignore_ascii_case("self") {
        return true;
    }
    local.is_some_and(|identity| {
        identity.device_id == query
            || identity.name == query
            || identity.name.to_lowercase() == query.to_lowercase()
    })
}

fn pick_candidate<'a>(
    candidates: &'a [LanPairingCandidate],
    query: &str,
) -> Result<&'a LanPairingCandidate, ControlError> {
    let query = query.trim();
    if let Some(candidate) = candidates.iter().find(|item| item.device_id == query) {
        return Ok(candidate);
    }
    let exact: Vec<_> = candidates.iter().filter(|item| item.name == query).collect();
    let matches = if exact.is_empty() {
        candidates
            .iter()
            .filter(|item| item.name.to_lowercase() == query.to_lowercase())
            .collect()
    } else {
        exact
    };
    match matches.as_slice() {
        [candidate] => Ok(*candidate),
        [] => Err(ControlError::new(
            ErrorCode::NotFound,
            format!("no pairing candidate named `{query}`; run `colink pair candidates` to list them"),
        )),
        several => Err(ControlError::new(
            ErrorCode::BadRequest,
            format!(
                "several pairing candidates are named `{query}`; use one of their ids: {}",
                several
                    .iter()
                    .map(|item| item.device_id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local_identity() -> DeviceIdentity {
        DeviceIdentity {
            device_id: "self-id".into(),
            user_id: None,
            name: "Desk".into(),
            device_type: "windows".into(),
            public_key: "pk".into(),
            private_key: "sk".into(),
            cloud_key_sync_pending: false,
        }
    }

    fn peer(id: &str, name: &str) -> DeviceInfo {
        DeviceInfo {
            device_id: id.into(),
            name: name.into(),
            device_type: "macos".into(),
            online: true,
            cloud_available: true,
            last_seen: None,
            public_key: "pk".into(),
            public_key_updated_at: None,
            local_ip: None,
            local_port: None,
            lan_available: true,
            lan_state: "alive".into(),
            active_route: Some("lan".into()),
            device_sources: vec![],
            trusted_by_lan: true,
            trusted_by_cloud: true,
            security_state: "verified".into(),
        }
    }

    #[test]
    fn resolve_with_self_prefers_peers_then_matches_local_or_self() {
        let local = local_identity();
        let devices = vec![peer("self-id", "Desk"), peer("p1", "Laptop"), peer("p2", "Desk")];
        // Peer matching "Desk" wins over local device named "Desk".
        assert_eq!(
            resolve_with_self(devices.clone(), "Desk", Some(&local)).unwrap(),
            ResolvedTarget::Peer("p2".into())
        );
        // "self" and local id still resolve to local device.
        assert_eq!(
            resolve_with_self(devices.clone(), "self", Some(&local)).unwrap(),
            ResolvedTarget::Local("self-id".into())
        );
        assert_eq!(
            resolve_with_self(devices.clone(), "self-id", Some(&local)).unwrap(),
            ResolvedTarget::Local("self-id".into())
        );
        assert_eq!(
            resolve_with_self(vec![], "desk", Some(&local)).unwrap(),
            ResolvedTarget::Local("self-id".into())
        );
        assert_eq!(
            resolve_with_self(devices, "missing", Some(&local)).unwrap_err().code,
            ErrorCode::NotFound
        );
        assert!(matches_local("self", Some(&local)));
        assert!(matches_local("SELF", Some(&local)));
        assert!(!matches_local("Laptop", Some(&local)));
    }

    #[test]
    fn pick_candidate_matches_id_exact_and_case_insensitive() {
        let candidates = vec![
            LanPairingCandidate {
                device_id: "c1".into(),
                name: "Phone".into(),
                device_type: "android".into(),
                ip: "192.168.1.2".into(),
                port: 27777,
                state: "discoverable".into(),
            },
            LanPairingCandidate {
                device_id: "c2".into(),
                name: "Tablet".into(),
                device_type: "android".into(),
                ip: "192.168.1.3".into(),
                port: 27777,
                state: "discoverable".into(),
            },
        ];
        assert_eq!(pick_candidate(&candidates, "c1").unwrap().device_id, "c1");
        assert_eq!(pick_candidate(&candidates, "tablet").unwrap().device_id, "c2");
        assert_eq!(pick_candidate(&candidates, "missing").unwrap_err().code, ErrorCode::NotFound);
    }
}
