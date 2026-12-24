//! Control methods for account sign-in, registration, and sign-out.

use colink_control::{AccountLoginParams, AccountRegisterParams, ErrorCode, StatusResult};
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter};

use super::{
    methods::{failed, status},
    server::{CallContext, ControlError},
};
use crate::{
    models::{LoginPayload, RegisterPayload},
    service,
    state::AppState,
};

pub(crate) const AUTH_CHANGED_EVENT: &str = "auth-changed";
const MSG_LOOPBACK_ONLY: &str = "sign-in is only accepted from this computer";

pub(super) async fn login(
    app: &AppHandle,
    state: &AppState,
    ctx: CallContext,
    params: AccountLoginParams,
) -> Result<StatusResult, ControlError> {
    require_loopback(ctx)?;
    let server_url = resolve_server(state, params.server)?;
    service::login(
        state,
        LoginPayload {
            server_url,
            identifier: params.identifier,
            password: params.password,
        },
    )
    .await
    .map_err(failed)?;
    let _ = app.emit(AUTH_CHANGED_EVENT, ());
    status(app, state).map_err(failed)
}

pub(super) async fn register(
    app: &AppHandle,
    state: &AppState,
    ctx: CallContext,
    params: AccountRegisterParams,
) -> Result<StatusResult, ControlError> {
    require_loopback(ctx)?;
    let server_url = resolve_server(state, params.server)?;
    service::register_account(
        state,
        RegisterPayload {
            server_url,
            email: params.email,
            username: params.username,
            password: params.password,
        },
    )
    .await
    .map_err(failed)?;
    let _ = app.emit(AUTH_CHANGED_EVENT, ());
    status(app, state).map_err(failed)
}

pub(super) async fn logout(app: &AppHandle, state: &AppState) -> Result<Value, ControlError> {
    service::logout(state).await.map_err(failed)?;
    let _ = app.emit(AUTH_CHANGED_EVENT, ());
    Ok(json!({ "loggedOut": true }))
}

fn require_loopback(ctx: CallContext) -> Result<(), ControlError> {
    if !ctx.peer_loopback {
        return Err(ControlError::new(ErrorCode::Forbidden, MSG_LOOPBACK_ONLY));
    }
    Ok(())
}

fn resolve_server(state: &AppState, server: Option<String>) -> Result<String, ControlError> {
    if let Some(server) = server {
        return Ok(server);
    }
    Ok(service::get_settings(state).map_err(failed)?.server_url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn require_loopback_allows_local_and_rejects_remote() {
        assert!(require_loopback(CallContext { peer_loopback: true }).is_ok());
        let error = require_loopback(CallContext { peer_loopback: false }).unwrap_err();
        assert_eq!(error.code, ErrorCode::Forbidden);
        assert_eq!(error.message, MSG_LOOPBACK_ONLY);
    }
}
