//! Control methods for checking and installing application updates.

use colink_control::{ErrorCode, UpdateAsset, UpdateInfo, UpdateRelease};
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

use super::{methods::failed, server::ControlError};
use crate::{models::AppUpdateRelease, service, state::AppState};

const MAIN_WINDOW_LABEL: &str = "main";

pub(super) async fn check(app: &AppHandle, state: &AppState) -> Result<UpdateInfo, ControlError> {
    let current_version = app.package_info().version.to_string();
    let release = service::check_update(state, app).await.map_err(failed)?;
    Ok(update_info(current_version, release))
}

pub(super) async fn install(app: &AppHandle, state: &AppState) -> Result<Value, ControlError> {
    let release = service::check_update(state, app).await.map_err(failed)?;
    let version = validate_install_release(release.as_ref(), cfg!(target_os = "windows"))?;
    let window = app
        .get_webview_window(MAIN_WINDOW_LABEL)
        .ok_or_else(|| ControlError::new(ErrorCode::Failed, "main window is not available"))?;
    let app_handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = app_handle.state::<AppState>();
        if let Err(error) = service::install_tauri_update(state.inner(), &app_handle, &window).await {
            tracing::warn!(%error, "background update installation failed");
        }
    });
    Ok(json!({ "version": version, "started": true }))
}

fn update_info(current_version: String, release: Option<AppUpdateRelease>) -> UpdateInfo {
    match release {
        Some(release) => UpdateInfo {
            current_version,
            available: true,
            latest: Some(UpdateRelease {
                version: release.version,
                published_at: release.published_at,
                release_notes: release.release_notes,
                automatic_install: release.automatic_install_available,
                assets: release
                    .assets
                    .into_iter()
                    .map(|asset| UpdateAsset {
                        name: asset.name,
                        size: asset.size,
                        download_url: asset.download_url,
                        sha256: asset.sha256,
                    })
                    .collect(),
            }),
        },
        None => UpdateInfo {
            current_version,
            available: false,
            latest: None,
        },
    }
}

fn validate_install_release(
    release: Option<&AppUpdateRelease>,
    windows: bool,
) -> Result<String, ControlError> {
    if !windows {
        return Err(ControlError::new(
            ErrorCode::Failed,
            "automatic updates are only supported on Windows",
        ));
    }
    let Some(release) = release else {
        return Err(ControlError::new(ErrorCode::Failed, "no update is available"));
    };
    if !release.automatic_install_available {
        let message = match release.assets.first() {
            Some(asset) => format!(
                "update {} must be installed manually: {}",
                release.version, asset.download_url
            ),
            None => format!("update {} must be installed manually", release.version),
        };
        return Err(ControlError::new(ErrorCode::Failed, message));
    }
    Ok(release.version.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::AppUpdateAsset;

    fn sample_release(automatic: bool) -> AppUpdateRelease {
        AppUpdateRelease {
            version: "2.0.0".into(),
            release_notes: "changes".into(),
            published_at: "2026-12-25T00:00:00Z".into(),
            assets: vec![AppUpdateAsset {
                name: "setup.exe".into(),
                size: 100,
                download_url: "https://example.com/setup.exe".into(),
                sha256: None,
            }],
            automatic_install_available: automatic,
            releases: Vec::new(),
        }
    }

    #[test]
    fn validates_install_availability_and_platform() {
        assert_eq!(
            validate_install_release(None, true).unwrap_err().message,
            "no update is available"
        );
        let manual = validate_install_release(Some(&sample_release(false)), true).unwrap_err();
        assert_eq!(manual.code, ErrorCode::Failed);
        assert!(manual.message.contains("https://example.com/setup.exe"), "{}", manual.message);

        let non_win = validate_install_release(Some(&sample_release(true)), false).unwrap_err();
        assert_eq!(non_win.code, ErrorCode::Failed);
        assert!(non_win.message.contains("Windows"), "{}", non_win.message);

        assert_eq!(validate_install_release(Some(&sample_release(true)), true).unwrap(), "2.0.0");
    }
}
