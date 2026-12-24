//! Local control service used by the `colink` CLI.
//!
//! While the "Allow command-line control" setting is on, the app listens on a random port
//! and writes the port and a fresh bearer token to the discovery file in its application
//! data directory. It listens on loopback only, unless access from other addresses is
//! allowed. While control is off, nothing listens and the discovery file only says that
//! control is off. The file is removed when the app exits. The wire contract lives in the
//! `colink-control` crate.

mod confirm;
mod filesystem;
mod messaging;
mod methods;
mod notes;
mod server;

use std::{
    fs,
    io::Write,
    net::{Ipv4Addr, TcpListener},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use colink_control::{Discovery, DISCOVERY_FILE_NAME};
use rand::RngCore;
use tauri::AppHandle;
use tokio_util::sync::CancellationToken;

use crate::{error::AppResult, models::AppSettings, state::AppState, sync::MutexExt};

#[tauri::command]
pub fn control_confirm_respond(
    state: tauri::State<'_, AppState>,
    id: String,
    accept: bool,
) -> Result<(), String> {
    state.control.confirm_respond(&id, accept);
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlConfig {
    pub enabled: bool,
    pub allow_browser: bool,
    pub allow_remote: bool,
}

impl From<&AppSettings> for ControlConfig {
    fn from(settings: &AppSettings) -> Self {
        Self {
            enabled: settings.cli_control_enabled,
            allow_browser: settings.cli_control_allow_browser,
            allow_remote: settings.cli_control_allow_remote,
        }
    }
}

struct Running {
    config: ControlConfig,
    cancel: CancellationToken,
}

pub struct ControlService {
    discovery_path: PathBuf,
    running: Mutex<Option<Running>>,
    confirm: Arc<confirm::ConfirmBroker>,
}

impl ControlService {
    pub fn new(app_dir: &Path) -> Self {
        Self {
            discovery_path: app_dir.join(DISCOVERY_FILE_NAME),
            running: Mutex::new(None),
            confirm: Arc::new(confirm::ConfirmBroker::new()),
        }
    }

    pub fn confirm_respond(&self, id: &str, accept: bool) {
        self.confirm.respond(id, accept);
    }

    /// Starts, restarts, or stops the service to match `config` and rewrites the discovery
    /// file. An unchanged config keeps the current port and token.
    pub fn apply(&self, app: &AppHandle, config: ControlConfig) -> AppResult<()> {
        let mut running = self.running.lock_unpoisoned();
        if config.enabled && running.as_ref().is_some_and(|running| running.config == config) {
            return Ok(());
        }
        if let Some(previous) = running.take() {
            previous.cancel.cancel();
        }
        let pid = std::process::id();
        if !config.enabled {
            tracing::info!("command-line control is off");
            return write_discovery(&self.discovery_path, &Discovery::disabled(pid));
        }

        let address = if config.allow_remote {
            Ipv4Addr::UNSPECIFIED
        } else {
            Ipv4Addr::LOCALHOST
        };
        let listener = TcpListener::bind((address, 0))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let token = generate_token();
        let cancel = CancellationToken::new();
        let context = Arc::new(server::Context {
            token: token.clone(),
            port,
            allow_browser: config.allow_browser,
            allow_remote: config.allow_remote,
            dispatcher: Arc::new(methods::AppDispatcher::new(app.clone(), self.confirm.clone())),
        });
        server::spawn(listener, context, cancel.clone());
        if let Err(error) = write_discovery(&self.discovery_path, &Discovery::enabled(pid, port, token)) {
            cancel.cancel();
            return Err(error);
        }
        tracing::info!(
            port,
            allow_browser = config.allow_browser,
            allow_remote = config.allow_remote,
            "command-line control is on"
        );
        *running = Some(Running { config, cancel });
        Ok(())
    }

    /// Stops the service and removes the discovery file. Called when the app exits.
    pub fn shutdown(&self) {
        if let Some(running) = self.running.lock_unpoisoned().take() {
            running.cancel.cancel();
        }
        if let Err(error) = fs::remove_file(&self.discovery_path) {
            if error.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!(%error, "failed to remove the control discovery file");
            }
        }
    }
}

fn generate_token() -> String {
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Writes the file through a temporary sibling and a rename, so a reader never sees a
/// half-written file. On Unix the file is readable by the owner only; on Windows the
/// application data directory is already private to the user.
fn write_discovery(path: &Path, discovery: &Discovery) -> AppResult<()> {
    let json = serde_json::to_vec_pretty(discovery)?;
    let temporary = path.with_extension("json.tmp");
    {
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary)?;
        file.write_all(&json)?;
        file.sync_all()?;
    }
    fs::rename(&temporary, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(path: &Path) -> Discovery {
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    }

    #[test]
    fn discovery_file_is_replaced_in_place() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(DISCOVERY_FILE_NAME);

        write_discovery(&path, &Discovery::enabled(1, 50000, "a".repeat(64))).unwrap();
        assert_eq!(read(&path), Discovery::enabled(1, 50000, "a".repeat(64)));

        write_discovery(&path, &Discovery::disabled(1)).unwrap();
        assert_eq!(read(&path), Discovery::disabled(1));
        let names: Vec<_> = fs::read_dir(directory.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from(DISCOVERY_FILE_NAME)]);
    }

    #[cfg(unix)]
    #[test]
    fn discovery_file_is_private_on_unix() {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(DISCOVERY_FILE_NAME);
        write_discovery(&path, &Discovery::enabled(1, 50000, "t".to_string())).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    }

    #[test]
    fn tokens_are_random_hex() {
        let first = generate_token();
        let second = generate_token();
        assert_eq!(first.len(), 64);
        assert!(first.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(first, second);
    }
}
