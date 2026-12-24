//! Local control service used by the `colink` CLI.
//!
//! While the "Allow command-line control" setting is on, the app listens on a random
//! loopback port and writes the port and a fresh bearer token to the discovery file in its
//! application data directory. While it is off, nothing listens and the discovery file
//! only says that control is off. The file is removed when the app exits. The wire
//! contract lives in the `colink-control` crate.

mod methods;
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

use crate::{error::AppResult, sync::MutexExt};

pub struct ControlService {
    discovery_path: PathBuf,
    running: Mutex<Option<CancellationToken>>,
}

impl ControlService {
    pub fn new(app_dir: &Path) -> Self {
        Self {
            discovery_path: app_dir.join(DISCOVERY_FILE_NAME),
            running: Mutex::new(None),
        }
    }

    /// Starts or stops the service to match the setting and rewrites the discovery file.
    /// Turning it on while it already runs keeps the current port and token.
    pub fn apply(&self, app: &AppHandle, enabled: bool) -> AppResult<()> {
        let mut running = self.running.lock_unpoisoned();
        let pid = std::process::id();
        if !enabled {
            if let Some(cancel) = running.take() {
                cancel.cancel();
                tracing::info!("command-line control turned off");
            }
            return write_discovery(&self.discovery_path, &Discovery::disabled(pid));
        }
        if running.is_some() {
            return Ok(());
        }

        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let token = generate_token();
        let cancel = CancellationToken::new();
        let context = Arc::new(server::Context {
            token: token.clone(),
            port,
            dispatcher: Arc::new(methods::AppDispatcher::new(app.clone())),
        });
        server::spawn(listener, context, cancel.clone());
        if let Err(error) = write_discovery(&self.discovery_path, &Discovery::enabled(pid, port, token)) {
            cancel.cancel();
            return Err(error);
        }
        *running = Some(cancel);
        tracing::info!(port, "command-line control turned on");
        Ok(())
    }

    /// Stops the service and removes the discovery file. Called when the app exits.
    pub fn shutdown(&self) {
        if let Some(cancel) = self.running.lock_unpoisoned().take() {
            cancel.cancel();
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
