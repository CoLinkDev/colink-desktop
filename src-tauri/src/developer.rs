use std::{
    collections::HashMap,
    fs,
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{sync_channel, Receiver, SyncSender, TrySendError},
        Arc, Mutex, OnceLock,
    },
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use tauri::AppHandle;

use crate::{
    error::AppResult,
    network::tunnel::TunnelError,
    state::{app_data_dir, AppState},
};

mod faults;
#[cfg(test)]
mod fault_tests;
mod io;
pub use io::FaultIo;
pub use faults::*;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrafficEvent {
    pub id: Option<i64>,
    pub created_at: i64,
    pub direction: String,
    pub category: String,
    pub peer_device_id: Option<String>,
    pub peer_name: Option<String>,
    pub route: Option<String>,
    pub kind: String,
    pub size_bytes: i64,
    pub status: String,
    pub duration_ms: i64,
    pub attempt: Option<i64>,
    pub correlation_id: Option<String>,
    pub session_id: Option<String>,
    pub detail: String,
    pub body: Option<String>,
    pub is_error: bool,
    pub feature: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TrafficFilter {
    pub category: Option<String>,
    pub feature: Option<String>,
    pub direction: Option<String>,
    pub peer_device_id: Option<String>,
    pub errors_only: bool,
    pub search: String,
    pub after_id: Option<i64>,
    pub before_id: Option<i64>,
}

struct TrafficRecorder {
    enabled: AtomicBool,
    dropped: AtomicU64,
    sender: SyncSender<TrafficEvent>,
}

static TRAFFIC_RECORDER: OnceLock<TrafficRecorder> = OnceLock::new();

pub fn initialize_traffic(
    database: crate::store::db::Database,
    enabled: bool,
) {
    let (sender, receiver) = sync_channel(2_048);
    let recorder = TrafficRecorder {
        enabled: AtomicBool::new(enabled),
        dropped: AtomicU64::new(0),
        sender,
    };
    if TRAFFIC_RECORDER.set(recorder).is_ok() {
        std::thread::Builder::new()
            .name("traffic-monitor".to_string())
            .spawn(move || traffic_worker(database, receiver))
            .expect("traffic monitor worker should start");
    }
}

pub fn configure_traffic(enabled: bool) {
    if let Some(recorder) = TRAFFIC_RECORDER.get() {
        recorder.enabled.store(enabled, Ordering::Relaxed);
    }
}

pub fn traffic_enabled() -> bool {
    TRAFFIC_RECORDER
        .get()
        .is_some_and(|recorder| recorder.enabled.load(Ordering::Relaxed))
}

pub fn record_traffic(event: TrafficEvent) {
    let Some(recorder) = TRAFFIC_RECORDER.get() else {
        return;
    };
    if !recorder.enabled.load(Ordering::Relaxed) {
        return;
    }
    if let Err(TrySendError::Full(_)) = recorder.sender.try_send(event) {
        recorder.dropped.fetch_add(1, Ordering::Relaxed);
    }
}

pub fn dropped_traffic_events() -> u64 {
    TRAFFIC_RECORDER
        .get()
        .map(|recorder| recorder.dropped.load(Ordering::Relaxed))
        .unwrap_or(0)
}

fn traffic_worker(database: crate::store::db::Database, receiver: Receiver<TrafficEvent>) {
    let mut batch = Vec::with_capacity(100);
    let mut last_trim = Instant::now() - Duration::from_secs(600);
    loop {
        match receiver.recv_timeout(Duration::from_millis(250)) {
            Ok(event) => batch.push(event),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
        }
        while batch.len() < 100 {
            match receiver.try_recv() {
                Ok(event) => batch.push(event),
                Err(_) => break,
            }
        }
        if !batch.is_empty() {
            for event in &mut batch {
                event.detail = redact_json_text(&event.detail, 64 * 1024);
                event.body = event
                    .body
                    .as_deref()
                    .map(|body| redact_json_text(body, 64 * 1024));
            }
            let _ = database.insert_traffic_events(&batch);
            batch.clear();
        }
        if last_trim.elapsed() >= Duration::from_secs(600) {
            let _ = database.trim_traffic_events(crate::models::unix_now_millis());
            last_trim = Instant::now();
        }
    }
}

fn redact_json_text(input: &str, limit: usize) -> String {
    let redacted = match serde_json::from_str::<serde_json::Value>(input) {
        Ok(mut value) => {
            redact_value(&mut value, None);
            serde_json::to_string(&value).unwrap_or_default()
        }
        Err(_) => strip_url_queries(input),
    };
    let mut end = redacted.len().min(limit);
    while !redacted.is_char_boundary(end) {
        end -= 1;
    }
    redacted[..end].to_string()
}

fn redact_value(value: &mut serde_json::Value, parent_key: Option<&str>) {
    match value {
        serde_json::Value::Object(object) => {
            for (key, value) in object {
                if is_secret_key(key, parent_key) {
                    *value = serde_json::Value::String("[redacted]".to_string());
                } else {
                    redact_value(value, Some(key));
                }
            }
        }
        serde_json::Value::Array(values) => {
            for value in values {
                redact_value(value, parent_key);
            }
        }
        serde_json::Value::String(text) => *text = strip_url_queries(text),
        _ => {}
    }
}

fn is_secret_key(key: &str, parent_key: Option<&str>) -> bool {
    let normalized = key.to_ascii_lowercase();
    [
        "token",
        "secret",
        "password",
        "passphrase",
        "ticket",
        "signature",
        "privatekey",
        "otp",
        "authorization",
        "cookie",
        "credential",
    ]
    .iter()
    .any(|fragment| normalized.contains(&fragment.to_ascii_lowercase()))
        || normalized.ends_with("key")
        || normalized == "nonce"
        || (normalized == "code"
            && parent_key.is_some_and(|parent| {
                let parent = parent.to_ascii_lowercase();
                parent.contains("auth") || parent.contains("login") || parent.contains("verify")
            }))
}

fn strip_url_queries(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut rest = input;
    loop {
        let start = [rest.find("http://"), rest.find("https://")]
            .into_iter()
            .flatten()
            .min();
        let Some(start) = start else { break };
        output.push_str(&rest[..start]);
        let candidate = &rest[start..];
        let end = candidate
            .find(char::is_whitespace)
            .unwrap_or(candidate.len());
        let (url_text, suffix) = candidate.split_at(end);
        let trailing = url_text
            .find([')', ']', '}', ',', ';'])
            .unwrap_or(url_text.len());
        let (url_text, punctuation) = url_text.split_at(trailing);
        if let Ok(mut url) = url::Url::parse(url_text) {
            url.set_query(None);
            url.set_fragment(None);
            output.push_str(url.as_str());
            output.push_str(punctuation);
        } else {
            output.push_str(url_text);
            output.push_str(punctuation);
        }
        rest = suffix;
    }
    output.push_str(rest);
    output
}

pub fn redact_path(path: &str) -> String {
    let joined = if path.starts_with('/') {
        path.to_string()
    } else {
        format!("/{path}")
    };
    let Ok(mut url) = url::Url::parse(&format!("http://localhost{joined}")) else {
        return path.to_string();
    };
    let pairs = url
        .query_pairs()
        .filter(|(key, _)| !is_secret_key(key, None))
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect::<Vec<_>>();
    url.set_query(None);
    if !pairs.is_empty() {
        url.query_pairs_mut().extend_pairs(pairs);
    }
    format!(
        "{}{}",
        url.path(),
        url.query()
            .map(|query| format!("?{query}"))
            .unwrap_or_default()
    )
}

pub fn headers_to_json<'a, I>(headers: I) -> serde_json::Value
where
    I: IntoIterator<Item = (&'a str, &'a [u8])>,
{
    let mut map = serde_json::Map::new();
    for (name, value_bytes) in headers {
        let value = String::from_utf8_lossy(value_bytes).into_owned();
        let key = name.to_ascii_lowercase();
        match map.get_mut(&key) {
            Some(serde_json::Value::String(existing)) => {
                existing.push_str(", ");
                existing.push_str(&value);
            }
            _ => {
                map.insert(key, serde_json::Value::String(value));
            }
        }
    }
    serde_json::Value::Object(map)
}

pub fn is_binary_content_type(content_type: Option<&str>) -> bool {
    let Some(raw) = content_type else {
        return false;
    };
    let mime = raw
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if mime.is_empty() {
        return false;
    }
    if mime.starts_with("text/")
        || mime == "application/json"
        || mime.ends_with("+json")
        || mime == "application/x-www-form-urlencoded"
        || mime == "application/xml"
        || mime.ends_with("+xml")
    {
        return false;
    }
    mime.starts_with("image/")
        || mime.starts_with("audio/")
        || mime.starts_with("video/")
        || mime.starts_with("font/")
        || mime == "application/octet-stream"
        || mime == "application/x-tar"
        || mime == "application/zip"
        || mime == "application/gzip"
        || mime == "application/pdf"
        || mime == "application/vnd.android.package-archive"
        || mime.starts_with("multipart/")
}

pub fn parse_text_body(bytes: &[u8], content_type: Option<&str>) -> Option<serde_json::Value> {
    if bytes.is_empty() || is_binary_content_type(content_type) {
        return None;
    }
    const MAX_CAPTURE_BYTES: usize = 256 * 1024;
    let slice = if bytes.len() > MAX_CAPTURE_BYTES {
        &bytes[..MAX_CAPTURE_BYTES]
    } else {
        bytes
    };
    let text = match std::str::from_utf8(slice) {
        Ok(text) => text,
        Err(error) if bytes.len() > MAX_CAPTURE_BYTES && error.valid_up_to() > 0 => {
            std::str::from_utf8(&slice[..error.valid_up_to()]).ok()?
        }
        Err(_) => return None,
    };
    if text.trim().is_empty() {
        return None;
    }
    if bytes.len() <= MAX_CAPTURE_BYTES {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(text) {
            return Some(value);
        }
    }
    Some(serde_json::Value::String(text.to_string()))
}

pub fn http_detail_json(
    request_headers: Option<serde_json::Value>,
    response_headers: Option<serde_json::Value>,
    extra: Option<serde_json::Value>,
) -> String {
    let mut map = match extra {
        Some(serde_json::Value::Object(map)) => map,
        _ => serde_json::Map::new(),
    };
    if let Some(headers) = request_headers {
        map.insert("requestHeaders".to_string(), headers);
    }
    if let Some(headers) = response_headers {
        map.insert("responseHeaders".to_string(), headers);
    }
    serde_json::Value::Object(map).to_string()
}

pub fn http_body_json(
    request_body: Option<serde_json::Value>,
    response_body: Option<serde_json::Value>,
) -> Option<String> {
    let mut map = serde_json::Map::new();
    if let Some(body) = request_body {
        map.insert("requestBody".to_string(), body);
    }
    if let Some(body) = response_body {
        map.insert("responseBody".to_string(), body);
    }
    if map.is_empty() {
        None
    } else {
        Some(serde_json::Value::Object(map).to_string())
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MessageRouteOverride {
    #[default]
    Auto,
    LanOnly,
    RelayOnly,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FileRouteOverride {
    #[default]
    Auto,
    LanOnly,
    TunnelOnly,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteOverrides {
    pub message_global: MessageRouteOverride,
    pub message_devices: HashMap<String, MessageRouteOverride>,
    pub file_global: FileRouteOverride,
    pub file_devices: HashMap<String, FileRouteOverride>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CutRepeat {
    Once,
    EveryAttempt,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TunnelRestOperation {
    Availability,
    Allocate,
    Ticket,
    Cancel,
    Any,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TunnelRestFaultError {
    Code7001,
    Code7003,
    Code7005,
    Code7006,
    Code7007,
    Code7008,
    Code2020,
    Code2021,
    Code2022,
    Http503,
    Bare404,
    InvalidResponse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataRouteKind {
    Lan,
    Tunnel,
}

#[derive(Debug, Clone, Default)]
struct DeveloperConfig {
    routes: RouteOverrides,
    faults: FaultSettings,
    fault_generation: u64,
}

#[derive(Debug, Clone, Default, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeveloperSnapshot {
    pub routes: RouteOverrides,
    pub faults: FaultSettings,
    pub active_items: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct DeveloperState {
    inner: Arc<Mutex<DeveloperConfig>>,
    changed: Arc<tokio::sync::Notify>,
    faults_active: Arc<AtomicBool>,
}

impl DeveloperState {
    pub fn snapshot(&self) -> DeveloperSnapshot {
        let config = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        DeveloperSnapshot {
            active_items: active_items(&config),
            routes: config.routes,
            faults: config.faults,
        }
    }

    pub fn update_routes(&self, routes: RouteOverrides) -> DeveloperSnapshot {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .routes = routes;
        self.snapshot()
    }

    pub fn update_faults(&self, faults: FaultSettings) -> DeveloperSnapshot {
        self.faults_active.store(faults != FaultSettings::default(), Ordering::Relaxed);
        let mut config = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        config.fault_generation = config.fault_generation.wrapping_add(1);
        config.faults = faults;
        self.changed.notify_waiters();
        drop(config);
        self.snapshot()
    }

    pub fn message_route(&self, device_id: &str) -> MessageRouteOverride {
        let config = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        config
            .routes
            .message_devices
            .get(device_id)
            .copied()
            .unwrap_or(config.routes.message_global)
    }

    pub fn file_route(&self, device_id: &str) -> FileRouteOverride {
        let config = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        config
            .routes
            .file_devices
            .get(device_id)
            .copied()
            .unwrap_or(config.routes.file_global)
    }

    pub fn disabled_controller(&self, route: DataRouteKind) -> DataPlaneController {
        Self::default().data_controller(route)
    }

    pub fn data_controller(&self, route: DataRouteKind) -> DataPlaneController {
        let config = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let (cut, bandwidth) = match route {
            DataRouteKind::Lan => (config.faults.lan.stream.clone(), config.faults.lan.bandwidth_kbps),
            DataRouteKind::Tunnel => (config.faults.tunnel.stream.clone(), config.faults.tunnel.bandwidth_kbps),
        };
        DataPlaneController {
            state: self.clone(),
            generation: config.fault_generation,
            route,
            cut,
            started: Instant::now(),
            consumed: Arc::new(Mutex::new(0)),
            fired: Arc::new(Mutex::new(false)),
            limiter: BandwidthLimiter::new(bandwidth),
        }
    }

    pub fn faults_active(&self) -> bool {
        self.faults_active.load(Ordering::Relaxed)
    }

    pub fn consume_send_fault(&self, lan: bool, kind: &str) -> bool {
        if !self.faults_active() { return false; }
        let mut config = self.inner.lock().unwrap();
        let fault = if lan { &mut config.faults.lan.send } else { &mut config.faults.cloud.send };
        let Some(fault) = fault else { return false };
        if fault.remaining == 0 || !kind.starts_with(&fault.prefix) { return false; }
        fault.remaining -= 1;
        fault.fired += 1;
        tracing::warn!(transport = if lan { "lan" } else { "cloud" }, fault = "send", "developer fault fired");
        true
    }

    pub fn consume_node_fault(&self, paired: bool) -> Option<Option<u16>> {
        if !self.faults_active() { return None; }
        let mut config = self.inner.lock().unwrap();
        let fault = config.faults.tunnel.node.as_mut()?;
        if fault.remaining == 0 || paired != fault.close_code.is_some() { return None; }
        fault.remaining -= 1;
        fault.fired += 1;
        tracing::warn!(transport = "tunnel", fault = "node", "developer fault fired");
        Some(fault.close_code)
    }

    pub fn consume_server_fault(&self, path: &str) -> Option<ServerFaultError> {
        if !self.faults_active() || path.starts_with("/api/v1/tunnels") { return None; }
        let mut config = self.inner.lock().unwrap();
        let fault = config.faults.server.as_mut()?;
        if fault.remaining == 0 || !path.starts_with(&fault.path_prefix) { return None; }
        fault.remaining -= 1;
        fault.fired += 1;
        tracing::warn!(transport = "server", fault = ?fault.error, "developer fault fired");
        Some(fault.error.clone())
    }

    pub fn consume_tunnel_fault(&self, operation: TunnelRestOperation) -> Option<TunnelError> {
        if !self.faults_active() { return None; }
        let mut config = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let fault = config.faults.tunnel.rest.as_mut()?;
        if fault.remaining == 0 || (fault.operation != TunnelRestOperation::Any && fault.operation != operation) {
            return None;
        }
        let error = tunnel_fault_error(fault.error);
        fault.remaining -= 1;
        fault.fired += 1;
        tracing::warn!(transport = "tunnel", ?operation, fault = ?fault.error, "developer fault fired");
        Some(error)
    }

    fn fault_generation(&self) -> u64 {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .fault_generation
    }

    fn fire_stream(&self, route: DataRouteKind, generation: u64) -> bool {
        let mut config = self.inner.lock().unwrap();
        if config.fault_generation != generation { return false; }
        let fault = match route {
            DataRouteKind::Lan => &mut config.faults.lan.stream,
            DataRouteKind::Tunnel => &mut config.faults.tunnel.stream,
        };
        let Some(fault) = fault else { return false };
        if fault.repeat == CutRepeat::Once && fault.fired > 0 { return false; }
        fault.fired += 1;
        true
    }

    pub fn reset(&self) {
        self.faults_active.store(false, Ordering::Relaxed);
        self.changed.notify_waiters();
        let mut config = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let generation = config.fault_generation.wrapping_add(1);
        *config = DeveloperConfig {
            fault_generation: generation,
            ..DeveloperConfig::default()
        };
    }
}

#[derive(Clone)]
pub struct DataPlaneController {
    state: DeveloperState,
    generation: u64,
    route: DataRouteKind,
    cut: Option<StreamFault>,
    started: Instant,
    consumed: Arc<Mutex<u64>>,
    fired: Arc<Mutex<bool>>,
    limiter: BandwidthLimiter,
}

impl DataPlaneController {
    pub fn active(&self) -> bool { self.state.faults_active() }

    pub fn route_name(&self) -> &'static str {
        match self.route {
            DataRouteKind::Lan => "lan",
            DataRouteKind::Tunnel => "tunnel",
        }
    }

    pub fn consume(
        &self,
        bytes: usize,
    ) -> Pin<Box<dyn Future<Output = Result<(), std::io::Error>> + Send + '_>> {
        Box::pin(async move {
            if !self.state.faults_active() || self.state.fault_generation() != self.generation {
                return Ok(());
            }
            let changed = self.state.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if self.state.fault_generation() != self.generation { return Ok(()); }
            tokio::select! {
                () = self.limiter.consume(bytes) => {},
                () = changed => return Ok(()),
            }
            if self.state.fault_generation() != self.generation {
                return Ok(());
            }
            let mut consumed = self.consumed.lock().unwrap();
            *consumed = consumed.saturating_add(bytes as u64);
            let Some(cut) = self.cut.as_ref() else {
                return Ok(());
            };
            let bytes_reached = cut.after_bytes.is_some_and(|limit| *consumed >= limit);
            let time_reached = cut
                .after_seconds
                .is_some_and(|seconds| self.started.elapsed() >= Duration::from_secs(seconds));
            drop(consumed);
            if !bytes_reached && !time_reached {
                return Ok(());
            }
            let mut fired = self.fired.lock().unwrap();
            if *fired {
                return Ok(());
            }
            *fired = true;
            if !self.state.fire_stream(self.route, self.generation) { return Ok(()); }
            tracing::warn!(transport = ?self.route, fault = "stream cut", "developer fault fired");
            Err(std::io::Error::new(
                std::io::ErrorKind::ConnectionReset,
                "developer data route cut",
            ))
        })
    }
}

#[derive(Clone)]
pub struct BandwidthLimiter {
    bytes_per_second: u64,
    next: Arc<tokio::sync::Mutex<Instant>>,
}

impl BandwidthLimiter {
    pub fn new(kbps: u64) -> Self {
        Self {
            bytes_per_second: kbps.saturating_mul(1024),
            next: Arc::new(tokio::sync::Mutex::new(Instant::now())),
        }
    }

    pub async fn consume(&self, bytes: usize) {
        if self.bytes_per_second == 0 || bytes == 0 {
            return;
        }
        let duration = Duration::from_secs_f64(bytes as f64 / self.bytes_per_second as f64);
        let mut next = self.next.lock().await;
        let now = Instant::now();
        if *next > now {
            tokio::time::sleep(*next - now).await;
        }
        *next = (*next).max(Instant::now()) + duration;
    }
}

fn tunnel_fault_error(error: TunnelRestFaultError) -> TunnelError {
    match error {
        TunnelRestFaultError::Code7001 => TunnelError::TunnelUnavailable,
        TunnelRestFaultError::Code7003 => TunnelError::InvalidPeer,
        TunnelRestFaultError::Code7005 => TunnelError::TicketExchangeClosed,
        TunnelRestFaultError::Code7006 => TunnelError::TunnelNodeUnavailable,
        TunnelRestFaultError::Code7007 => TunnelError::TunnelQuotaExceeded,
        TunnelRestFaultError::Code7008 => TunnelError::RequestIdConflict,
        TunnelRestFaultError::Code2020 => TunnelError::InvalidDeviceSignature,
        TunnelRestFaultError::Code2021 => TunnelError::DeviceKeyOutOfSync,
        TunnelRestFaultError::Code2022 => TunnelError::RequestTimestampOutOfRange {
            server_time_ms: crate::models::unix_now_millis(),
        },
        TunnelRestFaultError::Http503 => TunnelError::HttpStatus(503),
        TunnelRestFaultError::Bare404 => TunnelError::Unsupported,
        TunnelRestFaultError::InvalidResponse => {
            TunnelError::InvalidResponse("developer injected invalid response".to_string())
        }
    }
}

fn active_items(config: &DeveloperConfig) -> Vec<String> {
    let mut items = Vec::new();
    let routes = &config.routes;
    if routes.message_global != MessageRouteOverride::Auto {
        items.push(format!("message:*:{:?}", routes.message_global));
    }
    for (device, value) in &routes.message_devices {
        items.push(format!("message:{device}:{value:?}"));
    }
    if routes.file_global != FileRouteOverride::Auto {
        items.push(format!("file:*:{:?}", routes.file_global));
    }
    for (device, value) in &routes.file_devices {
        items.push(format!("file:{device}:{value:?}"));
    }
    for (name, send, stream, bandwidth) in [
        ("lan", &config.faults.lan.send, &config.faults.lan.stream, config.faults.lan.bandwidth_kbps),
        ("tunnel", &None, &config.faults.tunnel.stream, config.faults.tunnel.bandwidth_kbps),
        ("cloud", &config.faults.cloud.send, &None, 0),
    ] {
        if send.as_ref().is_some_and(|f| f.remaining > 0) { items.push(format!("fault:{name}:send")); }
        if stream.as_ref().is_some_and(|f| f.repeat == CutRepeat::EveryAttempt || f.fired == 0) { items.push(format!("fault:{name}:stream")); }
        if bandwidth > 0 { items.push(format!("fault:{name}:bandwidth")); }
    }
    if config.faults.tunnel.rest.as_ref().is_some_and(|f| f.remaining > 0) { items.push("fault:tunnel:rest".into()); }
    if config.faults.tunnel.node.as_ref().is_some_and(|f| f.remaining > 0) { items.push("fault:tunnel:node".into()); }
    if config.faults.server.as_ref().is_some_and(|f| f.remaining > 0) { items.push("fault:server:rest".into()); }
    items.sort();
    items
}

pub fn snapshot(state: &AppState) -> DeveloperSnapshot {
    state.developer.snapshot()
}

pub fn update_routes(state: &AppState, routes: RouteOverrides) -> DeveloperSnapshot {
    state.developer.update_routes(routes)
}

pub fn update_faults(state: &AppState, faults: FaultSettings) -> DeveloperSnapshot {
    state.developer.update_faults(faults)
}

pub fn reset(state: &AppState) -> DeveloperSnapshot {
    state.developer.reset();
    state.developer.snapshot()
}

pub fn open_log_folder(app: &AppHandle) -> AppResult<()> {
    let path = app_data_dir(app)?.join("logs");
    fs::create_dir_all(&path)?;
    crate::commands::open_path(&path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn per_device_routes_override_global_and_reset_restores_auto() {
        let state = DeveloperState::default();
        let mut routes = RouteOverrides {
            message_global: MessageRouteOverride::RelayOnly,
            file_global: FileRouteOverride::TunnelOnly,
            ..RouteOverrides::default()
        };
        routes
            .message_devices
            .insert("phone".into(), MessageRouteOverride::LanOnly);
        routes
            .file_devices
            .insert("phone".into(), FileRouteOverride::LanOnly);
        state.update_routes(routes);

        assert_eq!(state.message_route("phone"), MessageRouteOverride::LanOnly);
        assert_eq!(
            state.message_route("tablet"),
            MessageRouteOverride::RelayOnly
        );
        assert_eq!(state.file_route("phone"), FileRouteOverride::LanOnly);
        assert_eq!(state.file_route("tablet"), FileRouteOverride::TunnelOnly);

        state.reset();
        assert_eq!(state.message_route("phone"), MessageRouteOverride::Auto);
        assert_eq!(state.file_route("phone"), FileRouteOverride::Auto);
    }

    #[test]
    fn explicit_auto_overrides_global_until_removed() {
        let state = DeveloperState::default();
        let mut routes = RouteOverrides {
            message_global: MessageRouteOverride::RelayOnly,
            file_global: FileRouteOverride::TunnelOnly,
            ..RouteOverrides::default()
        };
        routes.message_devices.insert("phone".into(), MessageRouteOverride::Auto);
        routes.file_devices.insert("phone".into(), FileRouteOverride::Auto);
        state.update_routes(routes.clone());
        assert_eq!(state.message_route("phone"), MessageRouteOverride::Auto);
        assert_eq!(state.file_route("phone"), FileRouteOverride::Auto);
        routes.message_devices.clear();
        routes.file_devices.clear();
        state.update_routes(routes);
        assert_eq!(state.message_route("phone"), MessageRouteOverride::RelayOnly);
        assert_eq!(state.file_route("phone"), FileRouteOverride::TunnelOnly);
        state.reset();
        assert_eq!(state.message_route("phone"), MessageRouteOverride::Auto);
        assert_eq!(state.file_route("phone"), FileRouteOverride::Auto);
    }

    #[test]
    fn redaction_removes_nested_secrets_and_secret_queries() {
        let redacted = redact_json_text(
            r#"{"type":"file.v4.offer","transferToken":"file-secret","apiKey":"api-secret","nested":{"accessToken":"one","refreshToken":"two","devicePrivateKey":"three","name":"ok"},"auth":{"code":"four"}}"#,
            64 * 1024,
        );
        for secret in ["file-secret", "api-secret", "one", "two", "three", "four"] {
            assert!(!redacted.contains(secret));
        }
        assert!(redacted.contains("ok"));
        assert_eq!(
            redact_path("/path?ticket=secret&visible=yes"),
            "/path?visible=yes"
        );
    }

    #[test]
    fn redaction_strips_queries_from_error_text() {
        let redacted = redact_json_text(
            "request failed for https://node.example/connect?ticket=top-secret&device=phone: connection reset",
            64 * 1024,
        );
        assert!(!redacted.contains("top-secret"));
        assert!(!redacted.contains("ticket="));
        assert!(redacted.contains("https://node.example/connect"));
    }

    #[test]
    fn http_headers_and_text_bodies_serialize_and_redact_sensitive_entries() {
        let req_headers = headers_to_json([
            ("Authorization", b"Bearer super-secret".as_slice()),
            ("Content-Type", b"application/json".as_slice()),
            ("X-Device-Id", b"dev-1".as_slice()),
        ]);
        let resp_headers = headers_to_json([
            ("Set-Cookie", b"sid=secret-cookie".as_slice()),
            ("Content-Type", b"application/json".as_slice()),
        ]);
        let detail = redact_json_text(
            &http_detail_json(Some(req_headers), Some(resp_headers), None),
            64 * 1024,
        );
        let detail_json: serde_json::Value = serde_json::from_str(&detail).unwrap();
        assert_eq!(detail_json["requestHeaders"]["authorization"], "[redacted]");
        assert_eq!(detail_json["requestHeaders"]["content-type"], "application/json");
        assert_eq!(detail_json["requestHeaders"]["x-device-id"], "dev-1");
        assert_eq!(detail_json["responseHeaders"]["set-cookie"], "[redacted]");

        let req_body = parse_text_body(br#"{"refreshToken":"r1","deviceName":"pc"}"#, Some("application/json"));
        let resp_body = parse_text_body(br#"{"code":0,"data":{"accessToken":"a1","ok":true}}"#, Some("application/json"));
        let body = redact_json_text(&http_body_json(req_body, resp_body).unwrap(), 64 * 1024);
        let body_json: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(body_json["requestBody"]["refreshToken"], "[redacted]");
        assert_eq!(body_json["requestBody"]["deviceName"], "pc");
        assert_eq!(body_json["responseBody"]["data"]["accessToken"], "[redacted]");
        assert_eq!(body_json["responseBody"]["data"]["ok"], true);

        assert!(parse_text_body(b"\x00\x01\x02", Some("application/octet-stream")).is_none());
        assert!(parse_text_body(b"binary-tar", Some("application/x-tar")).is_none());
    }

    #[test]
    fn tunnel_fault_count_decrements_and_disarms_with_real_classification() {
        let state = DeveloperState::default();
        state.update_faults(FaultSettings {
            tunnel: TunnelFaults { rest: Some(TunnelRestFault {
                operation: TunnelRestOperation::Allocate,
                error: TunnelRestFaultError::Code7001,
                remaining: 2, fired: 0,
            }), ..TunnelFaults::default() },
            ..FaultSettings::default()
        });
        assert!(state
            .consume_tunnel_fault(TunnelRestOperation::Allocate)
            .unwrap()
            .is_retryable());
        assert_eq!(state.snapshot().faults.tunnel.rest.unwrap().remaining, 1);
        assert!(state
            .consume_tunnel_fault(TunnelRestOperation::Allocate)
            .unwrap()
            .is_retryable());
        assert_eq!(state.snapshot().faults.tunnel.rest.as_ref().unwrap().remaining, 0);
        assert_eq!(state.snapshot().faults.tunnel.rest.unwrap().fired, 2);

        state.update_faults(FaultSettings {
            tunnel: TunnelFaults { rest: Some(TunnelRestFault {
                operation: TunnelRestOperation::Allocate,
                error: TunnelRestFaultError::Code7008,
                remaining: 1, fired: 0,
            }), ..TunnelFaults::default() },
            ..FaultSettings::default()
        });
        assert!(!state
            .consume_tunnel_fault(TunnelRestOperation::Allocate)
            .unwrap()
            .is_retryable());
    }

    #[tokio::test]
    async fn lan_cut_once_allows_retry_and_every_attempt_repeats() {
        let state = DeveloperState::default();
        let cut = |repeat| FaultSettings {
            lan: LanFaults { stream: Some(StreamFault {
                fired: 0,
                after_bytes: Some(1),
                after_seconds: None,
                repeat,
            }), ..LanFaults::default() },
            ..FaultSettings::default()
        };

        state.update_faults(cut(CutRepeat::Once));
        assert!(state
            .data_controller(DataRouteKind::Lan)
            .consume(1)
            .await
            .is_err());
        assert!(state
            .data_controller(DataRouteKind::Lan)
            .consume(1)
            .await
            .is_ok());

        state.update_faults(cut(CutRepeat::EveryAttempt));
        assert!(state
            .data_controller(DataRouteKind::Lan)
            .consume(1)
            .await
            .is_err());
        assert!(state
            .data_controller(DataRouteKind::Lan)
            .consume(1)
            .await
            .is_err());
    }

    #[tokio::test]
    async fn reset_disarms_existing_and_future_fault_controllers() {
        let state = DeveloperState::default();
        state.update_faults(FaultSettings {
            lan: LanFaults { stream: Some(StreamFault {
                fired: 0,
                after_bytes: Some(1),
                after_seconds: None,
                repeat: CutRepeat::EveryAttempt,
            }), bandwidth_kbps: 1, ..LanFaults::default() },
            tunnel: TunnelFaults { rest: Some(TunnelRestFault {
                operation: TunnelRestOperation::Any,
                error: TunnelRestFaultError::Code7001,
                remaining: 3, fired: 0,
            }), ..TunnelFaults::default() },
            ..FaultSettings::default()
        });
        let stale = state.data_controller(DataRouteKind::Lan);

        state.reset();

        let started = Instant::now();
        assert!(stale.consume(1024).await.is_ok());
        assert!(started.elapsed() < Duration::from_millis(100));
        assert!(state
            .data_controller(DataRouteKind::Lan)
            .consume(1)
            .await
            .is_ok());
        assert!(state
            .consume_tunnel_fault(TunnelRestOperation::Allocate)
            .is_none());
        assert_eq!(state.snapshot().faults, FaultSettings::default());
    }

    #[tokio::test]
    async fn bandwidth_limiter_bounds_throughput() {
        let limiter = BandwidthLimiter::new(10);
        let started = Instant::now();
        limiter.consume(1024).await;
        limiter.consume(1024).await;
        assert!(started.elapsed() >= Duration::from_millis(90));
    }
}
