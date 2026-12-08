use tauri::State;

use crate::{
    error::CommandError,
    models::{BootstrapPayload, LoginPayload, RegisterPayload, SavedLoginCredentials},
    service,
    state::AppState,
};

#[tauri::command]
pub async fn login(
    state: State<'_, AppState>,
    payload: LoginPayload,
) -> Result<BootstrapPayload, CommandError> {
    service::login(state.inner(), payload)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn register_account(
    state: State<'_, AppState>,
    payload: RegisterPayload,
) -> Result<BootstrapPayload, CommandError> {
    service::register_account(state.inner(), payload)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn logout(state: State<'_, AppState>) -> Result<(), String> {
    service::logout(state.inner())
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn get_saved_login(
    state: State<'_, AppState>,
    server_url: String,
) -> Result<Option<SavedLoginCredentials>, CommandError> {
    state.database.get_saved_login(&server_url).map_err(CommandError::from)
}

#[tauri::command]
pub fn save_saved_login(
    state: State<'_, AppState>,
    server_url: String,
    payload: SavedLoginCredentials,
) -> Result<(), CommandError> {
    state.database.save_saved_login(&server_url, &payload).map_err(CommandError::from)
}

#[tauri::command]
pub fn clear_saved_login(state: State<'_, AppState>, server_url: String) -> Result<(), CommandError> {
    state.database.clear_saved_login(&server_url).map_err(CommandError::from)
}
