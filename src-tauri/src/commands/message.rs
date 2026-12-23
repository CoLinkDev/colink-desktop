use std::{
    path::{Path, PathBuf},
    process::Command,
};

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

use tauri::State;

use crate::{
    error::CommandError,
    models::{
        FileOfferDecisionPayload, FileOfferRequest, FileTransferRecord, SendFilePayload,
        SendTextPayload, TextMessageRecord,
    },
    state::AppState,
};

#[tauri::command]
pub async fn send_text(
    state: State<'_, AppState>,
    payload: SendTextPayload,
) -> Result<TextMessageRecord, CommandError> {
    state
        .runtime
        .send_text(payload)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub fn pick_files(state: State<'_, AppState>, multiple: bool) -> Result<Vec<String>, CommandError> {
    state
        .runtime
        .pick_file_paths(multiple)
        .map_err(CommandError::from)
}

#[tauri::command]
pub fn pick_folders(state: State<'_, AppState>, multiple: bool) -> Result<Vec<String>, CommandError> {
    state
        .runtime
        .pick_folder_paths(multiple)
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn send_files(
    state: State<'_, AppState>,
    payload: SendFilePayload,
) -> Result<Vec<FileTransferRecord>, CommandError> {
    state
        .runtime
        .send_files(payload)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub fn cancel_transfer(state: State<'_, AppState>, file_id: String) -> Result<(), CommandError> {
    state
        .runtime
        .cancel_transfer(&file_id)
        .map_err(CommandError::from)
}

#[tauri::command]
pub fn clear_transfers(state: State<'_, AppState>) -> Result<(), CommandError> {
    state
        .runtime
        .clear_transfers()
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn respond_file_offer(
    state: State<'_, AppState>,
    payload: FileOfferDecisionPayload,
) -> Result<(), CommandError> {
    state
        .runtime
        .respond_file_offer(payload)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub fn pending_file_offers(state: State<'_, AppState>) -> Vec<FileOfferRequest> {
    state.runtime.pending_file_offers()
}

#[tauri::command]
pub fn open_received_file(state: State<'_, AppState>, file_id: String) -> Result<(), String> {
    let path = completed_received_file_path(state.inner(), &file_id)?;
    open_path(&path).map_err(|error| error.to_string())
}

#[tauri::command]
pub fn reveal_received_file(state: State<'_, AppState>, file_id: String) -> Result<(), String> {
    let path = completed_received_file_path(state.inner(), &file_id)?;
    reveal_path(&path).map_err(|error| error.to_string())
}

fn completed_received_file_path(state: &AppState, file_id: &str) -> Result<PathBuf, String> {
    let record = state
        .database
        .load_transfer(file_id)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "transfer record does not exist".to_string())?;
    completed_received_path(&record.direction, &record.status, record.final_path.as_deref())
}

fn completed_received_path(
    direction: &str,
    status: &str,
    final_path: Option<&str>,
) -> Result<PathBuf, String> {
    if direction != "inbound" || status != "completed" {
        return Err("file is not a completed received transfer".to_string());
    }
    let path = final_path
        .filter(|value| !value.trim().is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| "received file path does not exist".to_string())?;
    if !path.exists() {
        return Err("received file does not exist".to_string());
    }
    Ok(path)
}

pub(crate) fn open_path(path: &PathBuf) -> std::io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        Command::new("rundll32")
            .arg("url.dll,FileProtocolHandler")
            .arg(path)
            .spawn()?;
    }

    #[cfg(target_os = "macos")]
    {
        Command::new("open").arg(path).spawn()?;
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        Command::new("xdg-open").arg(path).spawn()?;
    }

    Ok(())
}

fn reveal_path(path: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        Command::new("explorer")
            .raw_arg(windows_reveal_argument(path))
            .spawn()?;
    }

    #[cfg(target_os = "macos")]
    {
        Command::new("open").arg("-R").arg(path).spawn()?;
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let parent = path.parent().unwrap_or(path);
        Command::new("xdg-open").arg(parent).spawn()?;
    }

    Ok(())
}

#[cfg(any(windows, test))]
fn windows_reveal_argument(path: &Path) -> String {
    format!(r#"/select,"{}""#, path.to_string_lossy())
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    #[test]
    fn send_files_preserves_localized_command_errors() {
        fn assert_output(_: impl std::future::Future<Output = Result<Vec<FileTransferRecord>, CommandError>>) {}
        let _check_signature = |state, payload| assert_output(send_files(state, payload));
        for language in ["en", "zh-CN", "ja", "ko", "zh-TW", "de", "es", "ru"] {
            let message = crate::i18n::text(language, crate::i18n::TextKey::TransferUnsupportedSelection);
            let error = CommandError::from(crate::error::AppError::localized(message));
            assert_eq!(serde_json::to_value(error).unwrap(), serde_json::json!({
                "kind": "localized", "code": null, "status": null, "message": message,
            }));
        }
    }

    #[test]
    fn completed_received_path_accepts_directory() {
        let directory = tempdir().unwrap();
        assert_eq!(
            completed_received_path("inbound", "completed", directory.path().to_str()).unwrap(),
            directory.path()
        );
        assert!(completed_received_path("outbound", "completed", directory.path().to_str())
            .is_err());
        assert!(completed_received_path("inbound", "failed", directory.path().to_str()).is_err());
    }

    #[test]
    fn windows_reveal_argument_quotes_path_after_select_prefix() {
        assert_eq!(
            windows_reveal_argument(Path::new(r"C:\Users\Example\Downloads\apks (1)")),
            r#"/select,"C:\Users\Example\Downloads\apks (1)""#
        );
    }
}
