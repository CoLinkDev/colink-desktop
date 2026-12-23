//! macOS Now Playing access through the private MediaRemote framework.
//!
//! Since macOS 15.4 MediaRemote only answers Apple-signed processes, so every call runs inside
//! `osascript` (JavaScript for Automation). A long-lived helper streams snapshots while someone
//! is polling and exits after a short idle period; commands use one-shot helpers.

use std::{
    io::{self, BufRead, BufReader},
    process::{Child, Command, Stdio},
    sync::Mutex,
    time::{Duration, Instant},
};

use serde::Deserialize;

use crate::sync::MutexExt;

const PRELUDE: &str = r#"ObjC.import("Foundation");
$.NSBundle.bundleWithPath("/System/Library/PrivateFrameworks/MediaRemote.framework/").load;
"#;

/// Emits one JSON line whenever the Now Playing state changes, and at least once per second.
/// Artwork is only included when its identifier changes.
const MONITOR_SCRIPT: &str = r#"
const R = $.NSClassFromString("MRNowPlayingRequest");
const out = $.NSFileHandle.fileHandleWithStandardOutput;
function present(v) { return v === undefined || v === null || v.isNil() ? null : v; }
function value(info, key) { return present(info.objectForKey("kMRMediaRemoteNowPlayingInfo" + key)); }
function text(info, key) { const v = value(info, key); return v ? ObjC.unwrap(v) : null; }
function snapshot() {
  const item = present(R.localNowPlayingItem);
  const info = item && present(item.nowPlayingInfo);
  if (!info) return null;
  const path = present(R.localNowPlayingPlayerPath);
  const client = path && present(path.client);
  const playing = !!R.localIsPlaying;
  let elapsed = text(info, "ElapsedTime");
  const stamp = value(info, "Timestamp");
  const rate = text(info, "PlaybackRate") || 0;
  if (elapsed !== null && stamp && playing) elapsed += -stamp.timeIntervalSinceNow * rate;
  return {
    bundleId: client ? ObjC.unwrap(client.bundleIdentifier) : null,
    playing: playing,
    title: text(info, "Title"),
    artist: text(info, "Artist"),
    album: text(info, "Album"),
    duration: text(info, "Duration"),
    elapsed: elapsed,
    artworkId: text(info, "ArtworkIdentifier") || text(info, "ContentItemIdentifier"),
    info: info,
  };
}
let lastKey = null, lastArtworkId = null, lastEmit = 0;
while (true) {
  const s = snapshot();
  const key = JSON.stringify(s && [s.bundleId, s.playing, s.title, s.artist, s.album, s.duration, s.artworkId]);
  if (key !== lastKey || Date.now() - lastEmit >= 1000) {
    if (s) {
      if (s.artworkId !== lastArtworkId) {
        const data = value(s.info, "ArtworkData");
        s.artwork = data ? ObjC.unwrap(data.base64EncodedStringWithOptions(0)) : null;
        lastArtworkId = s.artworkId;
      }
      delete s.info;
    }
    const line = $.NSString.stringWithString(JSON.stringify(s) + "\n");
    out.writeData(line.dataUsingEncoding($.NSUTF8StringEncoding));
    lastKey = key;
    lastEmit = Date.now();
  }
  delay(0.25);
}
"#;

const STALE_AFTER: Duration = Duration::from_secs(3);
const IDLE_SHUTDOWN: Duration = Duration::from_secs(15);
const RESTART_BACKOFF: Duration = Duration::from_secs(5);
/// MediaRemote sends commands asynchronously; exiting immediately drops them.
const COMMAND_FLUSH_SECONDS: &str = "0.5";

#[derive(Debug, Clone, PartialEq)]
pub struct NowPlaying {
    pub bundle_id: Option<String>,
    pub playing: bool,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub duration_ms: Option<i64>,
    pub elapsed_ms: Option<i64>,
    pub artwork_base64: Option<String>,
}

impl NowPlaying {
    pub fn is_from(&self, bundle_fragment: &str) -> bool {
        self.bundle_id
            .as_deref()
            .is_some_and(|id| id.to_ascii_lowercase().contains(bundle_fragment))
    }
}

#[derive(Debug, Clone, Copy)]
pub enum MediaCommand {
    Play,
    Pause,
    NextTrack,
    PreviousTrack,
}

impl MediaCommand {
    /// `MRMediaRemoteCommand` values.
    fn code(self) -> u8 {
        match self {
            Self::Play => 0,
            Self::Pause => 1,
            Self::NextTrack => 4,
            Self::PreviousTrack => 5,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawSnapshot {
    bundle_id: Option<String>,
    playing: bool,
    title: Option<String>,
    artist: Option<String>,
    album: Option<String>,
    duration: Option<f64>,
    elapsed: Option<f64>,
    artwork_id: Option<String>,
    /// Present only when the artwork identifier changed; `null` means "no artwork".
    #[serde(default, deserialize_with = "deserialize_present")]
    artwork: Option<Option<String>>,
}

fn deserialize_present<'de, D>(deserializer: D) -> Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<String>::deserialize(deserializer).map(Some)
}

#[derive(Default)]
struct Monitor {
    child: Option<Child>,
    started_at: Option<Instant>,
    last_access: Option<Instant>,
    latest: Option<(Instant, Option<NowPlaying>)>,
    artwork: Option<(Option<String>, Option<String>)>,
}

static MONITOR: Mutex<Monitor> = Mutex::new(Monitor {
    child: None,
    started_at: None,
    last_access: None,
    latest: None,
    artwork: None,
});

/// Latest snapshot without blocking. Starts the helper when needed, so the first calls return
/// `None` until it reports.
pub fn now_playing() -> Option<NowPlaying> {
    let mut monitor = MONITOR.lock_unpoisoned();
    let now = Instant::now();
    monitor.last_access = Some(now);
    let fresh = monitor
        .latest
        .as_ref()
        .is_some_and(|(received_at, _)| now.duration_since(*received_at) < STALE_AFTER);
    if !fresh {
        ensure_running(&mut monitor, now);
        return None;
    }
    monitor.latest.as_ref().and_then(|(received_at, snapshot)| {
        snapshot
            .clone()
            .map(|value| extrapolate(value, now.duration_since(*received_at)))
    })
}

/// Waits up to `timeout` for a fresh snapshot. Returns `Ok(None)` when nothing is playing.
pub fn now_playing_blocking(timeout: Duration) -> io::Result<Option<NowPlaying>> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(snapshot) = now_playing() {
            return Ok(Some(snapshot));
        }
        {
            let monitor = MONITOR.lock_unpoisoned();
            if let Some((received_at, None)) = monitor.latest.as_ref() {
                if received_at.elapsed() < STALE_AFTER {
                    return Ok(None);
                }
            }
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Now Playing helper did not respond",
            ));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

pub fn send_command(command: MediaCommand) -> io::Result<bool> {
    let script = format!(
        "{PRELUDE}ObjC.bindFunction(\"MRMediaRemoteSendCommand\", [\"bool\", [\"int\", \"id\"]]);\n\
         const sent = $.MRMediaRemoteSendCommand({}, $());\ndelay({COMMAND_FLUSH_SECONDS});\nsent ? \"true\" : \"false\";",
        command.code()
    );
    let output = Command::new("/usr/bin/osascript")
        .args(["-l", "JavaScript", "-e", &script])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other(
            "osascript failed to send the media command",
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim() == "true")
}

fn extrapolate(mut snapshot: NowPlaying, age: Duration) -> NowPlaying {
    if snapshot.playing {
        let age_ms = i64::try_from(age.as_millis()).unwrap_or(i64::MAX);
        snapshot.elapsed_ms = snapshot.elapsed_ms.map(|elapsed| {
            let advanced = elapsed.saturating_add(age_ms);
            snapshot
                .duration_ms
                .map_or(advanced, |duration| advanced.min(duration))
        });
    }
    snapshot
}

fn ensure_running(monitor: &mut Monitor, now: Instant) {
    if let Some(child) = monitor.child.as_mut() {
        match child.try_wait() {
            Ok(None) => return,
            _ => monitor.child = None,
        }
    }
    if monitor
        .started_at
        .is_some_and(|started_at| now.duration_since(started_at) < RESTART_BACKOFF)
    {
        return;
    }
    monitor.started_at = Some(now);
    let script = format!("{PRELUDE}{MONITOR_SCRIPT}");
    let spawned = Command::new("/usr/bin/osascript")
        .args(["-l", "JavaScript", "-e", &script])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(error) => {
            tracing::warn!(%error, "failed to start the Now Playing helper");
            return;
        }
    };
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        return;
    };
    let pid = child.id();
    monitor.child = Some(child);
    std::thread::Builder::new()
        .name("now-playing".into())
        .spawn(move || read_snapshots(stdout, pid))
        .map_err(|error| tracing::warn!(%error, "failed to start the Now Playing reader"))
        .ok();
}

fn read_snapshots(stdout: std::process::ChildStdout, pid: u32) {
    for line in BufReader::new(stdout).lines() {
        let Ok(line) = line else { break };
        let parsed = serde_json::from_str::<Option<RawSnapshot>>(&line);
        let mut monitor = MONITOR.lock_unpoisoned();
        if monitor.child.as_ref().map(Child::id) != Some(pid) {
            return;
        }
        match parsed {
            Ok(raw) => {
                let snapshot = raw.map(|raw| apply_snapshot(&mut monitor, raw));
                monitor.latest = Some((Instant::now(), snapshot));
            }
            Err(error) => tracing::debug!(%error, "ignored malformed Now Playing snapshot"),
        }
        let idle = monitor
            .last_access
            .is_none_or(|last_access| last_access.elapsed() > IDLE_SHUTDOWN);
        if idle {
            if let Some(mut child) = monitor.child.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
            monitor.latest = None;
            return;
        }
    }
    let mut monitor = MONITOR.lock_unpoisoned();
    if monitor.child.as_ref().map(Child::id) == Some(pid) {
        if let Some(mut child) = monitor.child.take() {
            let _ = child.wait();
        }
    }
}

fn apply_snapshot(monitor: &mut Monitor, raw: RawSnapshot) -> NowPlaying {
    if let Some(artwork) = raw.artwork {
        monitor.artwork = Some((raw.artwork_id.clone(), artwork));
    }
    let artwork_base64 = monitor
        .artwork
        .as_ref()
        .filter(|(artwork_id, _)| *artwork_id == raw.artwork_id)
        .and_then(|(_, artwork)| artwork.clone());
    NowPlaying {
        bundle_id: raw.bundle_id,
        playing: raw.playing,
        title: non_empty(raw.title),
        artist: non_empty(raw.artist),
        album: non_empty(raw.album),
        duration_ms: raw.duration.and_then(seconds_to_ms),
        elapsed_ms: raw.elapsed.and_then(seconds_to_ms),
        artwork_base64,
    }
}

fn non_empty(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn seconds_to_ms(seconds: f64) -> Option<i64> {
    (seconds.is_finite() && seconds >= 0.0).then(|| (seconds * 1000.0).round() as i64)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{apply_snapshot, extrapolate, Monitor, RawSnapshot};

    fn raw(line: &str) -> RawSnapshot {
        serde_json::from_str::<Option<RawSnapshot>>(line)
            .unwrap()
            .unwrap()
    }

    #[test]
    fn keeps_artwork_until_its_identifier_changes() {
        let mut monitor = Monitor::default();
        let first = apply_snapshot(
            &mut monitor,
            raw(
                r#"{"bundleId":"com.spotify.client","playing":true,"title":" Song ","artist":"A","album":null,"duration":180.5,"elapsed":12.25,"artworkId":"x","artwork":"aGk="}"#,
            ),
        );
        assert_eq!(first.title.as_deref(), Some("Song"));
        assert_eq!(first.duration_ms, Some(180_500));
        assert_eq!(first.elapsed_ms, Some(12_250));
        assert_eq!(first.artwork_base64.as_deref(), Some("aGk="));
        assert!(first.is_from("spotify"));

        let same = apply_snapshot(
            &mut monitor,
            raw(
                r#"{"bundleId":"com.spotify.client","playing":true,"title":"Song","artist":"A","album":null,"duration":180.5,"elapsed":13.0,"artworkId":"x"}"#,
            ),
        );
        assert_eq!(same.artwork_base64.as_deref(), Some("aGk="));

        let next = apply_snapshot(
            &mut monitor,
            raw(
                r#"{"bundleId":"com.spotify.client","playing":true,"title":"Next","artist":"A","album":null,"duration":90,"elapsed":0,"artworkId":"y","artwork":null}"#,
            ),
        );
        assert_eq!(next.artwork_base64, None);
    }

    #[test]
    fn extrapolates_elapsed_time_only_while_playing() {
        let mut monitor = Monitor::default();
        let playing = apply_snapshot(
            &mut monitor,
            raw(
                r#"{"bundleId":"a","playing":true,"title":"t","artist":null,"album":null,"duration":10,"elapsed":9.5,"artworkId":null}"#,
            ),
        );
        assert_eq!(
            extrapolate(playing.clone(), Duration::from_millis(200)).elapsed_ms,
            Some(9_700)
        );
        assert_eq!(
            extrapolate(playing, Duration::from_secs(5)).elapsed_ms,
            Some(10_000)
        );

        let paused = apply_snapshot(
            &mut monitor,
            raw(
                r#"{"bundleId":"a","playing":false,"title":"t","artist":null,"album":null,"duration":10,"elapsed":3,"artworkId":null}"#,
            ),
        );
        assert_eq!(
            extrapolate(paused, Duration::from_secs(5)).elapsed_ms,
            Some(3_000)
        );
    }
}
