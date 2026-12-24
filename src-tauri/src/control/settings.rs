//! Control methods for reading and updating application settings.

use colink_control::{ErrorCode, Settings, SettingsSetParams};
use serde_json::{Map, Value};
use tauri::{AppHandle, Emitter};

use super::{methods::failed, server::ControlError};
use crate::{
    i18n,
    models::{normalize_server_url, AppSettings},
    service,
    state::AppState,
};

pub(crate) const SETTINGS_UPDATED_EVENT: &str = "settings-updated";
const MSG_READONLY: &str = "change command-line control settings in CoLink Desktop";

const WRITABLE_KEYS: &[&str] = &[
    "serverUrl",
    "autoStart",
    "startMinimized",
    "downloadPath",
    "autoAcceptFileOffers",
    "developerEnabled",
    "recordTraffic",
    "language",
];

const READONLY_KEYS: &[&str] = &[
    "cliControlEnabled",
    "cliControlAllowBrowser",
    "cliControlAllowRemote",
];

pub(super) fn get(state: &AppState) -> Result<Settings, ControlError> {
    let settings = service::get_settings(state).map_err(failed)?;
    Ok(to_wire(settings))
}

pub(super) fn set(
    app: &AppHandle,
    state: &AppState,
    params: SettingsSetParams,
) -> Result<Settings, ControlError> {
    let current = service::get_settings(state).map_err(failed)?;
    let next = merge_settings(current, params.values)?;
    let saved = service::update_settings(state, next).map_err(failed)?;
    let wire = to_wire(saved);
    let _ = app.emit(SETTINGS_UPDATED_EVENT, &wire);
    Ok(wire)
}

fn to_wire(settings: AppSettings) -> Settings {
    Settings {
        server_url: settings.server_url,
        auto_start: settings.auto_start,
        start_minimized: settings.start_minimized,
        download_path: settings.download_path,
        auto_accept_file_offers: settings.auto_accept_file_offers,
        developer_enabled: settings.developer_enabled,
        record_traffic: settings.record_traffic,
        language: settings.language,
        cli_control_enabled: settings.cli_control_enabled,
        cli_control_allow_browser: settings.cli_control_allow_browser,
        cli_control_allow_remote: settings.cli_control_allow_remote,
    }
}

fn merge_settings(
    mut current: AppSettings,
    values: Map<String, Value>,
) -> Result<AppSettings, ControlError> {
    if values.is_empty() {
        return Err(ControlError::new(
            ErrorCode::BadRequest,
            "values must contain at least one setting",
        ));
    }
    for (key, value) in values {
        if READONLY_KEYS.contains(&key.as_str()) {
            return Err(ControlError::new(ErrorCode::Forbidden, MSG_READONLY));
        }
        match key.as_str() {
            "serverUrl" => {
                let raw = expect_string(&key, &value)?;
                current.server_url = normalize_server_url(&raw).map_err(|_| {
                    ControlError::new(ErrorCode::BadRequest, "invalid serverUrl (must be http:// or https://)")
                })?;
            }
            "autoStart" => current.auto_start = expect_bool(&key, &value)?,
            "startMinimized" => current.start_minimized = expect_bool(&key, &value)?,
            "downloadPath" => {
                let raw = expect_string(&key, &value)?;
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    return Err(ControlError::new(
                        ErrorCode::BadRequest,
                        "downloadPath must not be empty",
                    ));
                }
                current.download_path = trimmed.to_string();
            }
            "autoAcceptFileOffers" => current.auto_accept_file_offers = expect_bool(&key, &value)?,
            "developerEnabled" => current.developer_enabled = expect_bool(&key, &value)?,
            "recordTraffic" => current.record_traffic = expect_bool(&key, &value)?,
            "language" => {
                let raw = expect_string(&key, &value)?;
                let Some(canonical) = i18n::normalize_locale(&raw) else {
                    return Err(ControlError::new(
                        ErrorCode::BadRequest,
                        format!("unsupported language `{raw}`"),
                    ));
                };
                current.language = canonical.to_string();
            }
            other => {
                return Err(ControlError::new(
                    ErrorCode::BadRequest,
                    format!(
                        "unknown setting `{other}`; writable keys are: {}",
                        WRITABLE_KEYS.join(", ")
                    ),
                ));
            }
        }
    }
    Ok(current)
}

fn expect_bool(key: &str, value: &Value) -> Result<bool, ControlError> {
    value.as_bool().ok_or_else(|| {
        ControlError::new(ErrorCode::BadRequest, format!("setting `{key}` must be a boolean"))
    })
}

fn expect_string(key: &str, value: &Value) -> Result<String, ControlError> {
    value.as_str().map(str::to_string).ok_or_else(|| {
        ControlError::new(ErrorCode::BadRequest, format!("setting `{key}` must be a string"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> AppSettings {
        AppSettings::new("C:\\Downloads".into())
    }

    fn map(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn merges_valid_settings_and_normalizes_language_and_url() {
        let updated = merge_settings(
            sample(),
            map(json!({
                "serverUrl": "https://example.com/",
                "recordTraffic": true,
                "language": "zh_cn"
            })),
        )
        .unwrap();
        assert_eq!(updated.server_url, "https://example.com");
        assert!(updated.record_traffic);
        assert_eq!(updated.language, "zh-CN");
    }

    #[test]
    fn rejects_readonly_unknown_empty_bad_type_and_bad_language() {
        for key in READONLY_KEYS {
            let err = merge_settings(sample(), map(json!({ (*key): true }))).unwrap_err();
            assert_eq!(err.code, ErrorCode::Forbidden);
            assert_eq!(err.message, MSG_READONLY);
        }
        let empty = merge_settings(sample(), map(json!({}))).unwrap_err();
        assert_eq!(empty.code, ErrorCode::BadRequest);

        let unknown = merge_settings(sample(), map(json!({"foo": 1}))).unwrap_err();
        assert_eq!(unknown.code, ErrorCode::BadRequest);
        assert!(unknown.message.contains("language"), "{}", unknown.message);

        let bad_type = merge_settings(sample(), map(json!({"autoStart": "yes"}))).unwrap_err();
        assert_eq!(bad_type.code, ErrorCode::BadRequest);

        let bad_lang = merge_settings(sample(), map(json!({"language": "xx-ZZ"}))).unwrap_err();
        assert_eq!(bad_lang.code, ErrorCode::BadRequest);
    }
}
