use std::io::Write;

use tauri::{AppHandle, State};

use crate::{developer::{DeveloperSnapshot, FaultSettings, RouteOverrides, TrafficEvent, TrafficFilter}, state::AppState};

#[tauri::command]
pub fn disconnect_developer_transport(state: State<'_, AppState>, transport: String, device_id: Option<String>) -> Result<usize, String> {
    if !state.database.load_settings().map_err(|_| "request failed")?.is_some_and(|s| s.developer_enabled) {
        return Err("request failed".into());
    }
    match transport.as_str() {
        "lan" => Ok(state.runtime.developer_disconnect_lan(device_id.as_deref())),
        "cloud" => state.cloud.disconnect_for_developer().map(|_| 1).map_err(|_| "request failed".into()),
        _ => Err("request failed".into()),
    }
}

#[tauri::command]
pub fn get_developer_snapshot(state: State<'_, AppState>) -> DeveloperSnapshot {
    crate::developer::snapshot(state.inner())
}

#[tauri::command]
pub fn update_developer_routes(
    state: State<'_, AppState>,
    routes: RouteOverrides,
) -> DeveloperSnapshot {
    crate::developer::update_routes(state.inner(), routes)
}

#[tauri::command]
pub fn update_developer_faults(
    state: State<'_, AppState>,
    faults: FaultSettings,
) -> DeveloperSnapshot {
    crate::developer::update_faults(state.inner(), faults)
}

#[tauri::command]
pub fn reset_developer_overrides(state: State<'_, AppState>) -> DeveloperSnapshot {
    crate::developer::reset(state.inner())
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrafficList {
    events: Vec<TrafficEvent>,
    /// Rows matching the filter, across all stored rows.
    matching: i64,
    /// All stored rows.
    total: i64,
    dropped: u64,
}

/// Lists rows matching `filter`, newest first. With `filter.after_id` set the
/// rows are returned oldest first so the caller can append them incrementally.
#[tauri::command]
pub fn list_traffic_events(
    state: State<'_, AppState>,
    filter: TrafficFilter,
    limit: Option<usize>,
) -> Result<TrafficList, String> {
    let failed = |_| "request failed".to_string();
    Ok(TrafficList {
        events: state.database.query_traffic_events(&filter, limit.unwrap_or(200)).map_err(failed)?,
        matching: state.database.count_filtered_traffic(&TrafficFilter { after_id: None, before_id: None, ..filter.clone() }).map_err(failed)?,
        total: state.database.count_traffic_events().map_err(failed)?,
        dropped: crate::developer::dropped_traffic_events(),
    })
}

#[tauri::command]
pub fn clear_traffic_events(state: State<'_, AppState>) -> Result<(), String> {
    state.database.clear_traffic_events().map_err(|_| "request failed".to_string())
}

/// Streams every row matching `filter` to a user-chosen JSONL file. Returns the
/// path, or `None` when the save dialog was cancelled.
#[tauri::command]
pub fn export_traffic_events(state: State<'_, AppState>, filter: TrafficFilter) -> Result<Option<String>, String> {
    let Some(path) = rfd::FileDialog::new()
        .set_file_name(format!("colink-traffic-{}.jsonl", crate::models::unix_now_millis()))
        .add_filter("JSON Lines", &["jsonl"])
        .save_file()
    else {
        return Ok(None);
    };
    let file = std::fs::File::create(&path).map_err(|_| "request failed".to_string())?;
    let mut writer = std::io::BufWriter::new(file);
    let export = TrafficFilter { after_id: None, before_id: None, ..filter };
    state.database.export_filtered_traffic(&export, &mut writer).map_err(|_| "request failed".to_string())?;
    writer.flush().map_err(|_| "request failed".to_string())?;
    Ok(Some(path.display().to_string()))
}

#[tauri::command]
pub fn open_log_folder(app: AppHandle) -> Result<(), String> {
    crate::developer::open_log_folder(&app).map_err(|_| "request failed".to_string())
}
