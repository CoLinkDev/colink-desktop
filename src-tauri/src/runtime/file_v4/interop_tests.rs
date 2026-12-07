#![allow(unused_must_use)]

use std::{
    collections::HashSet,
    env, fs,
    future::Future,
    io::{self, Read, Write},
    net::SocketAddr,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use filetime::{set_file_mtime, FileTime};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::{
    net::TcpListener,
    time::{sleep, timeout, Instant},
};
use uuid::Uuid;

use crate::{
    error::{AppError, AppResult},
    models::{DeviceIdentity, FileOfferRequest, FileTransferRecord},
    network::{
        lan::LanManager,
        tunnel::{
            AllocateTunnelRequest, NodeConnector, TunnelAllocation, TunnelStream, TunnelTicket,
        },
    },
    protocol::{BusinessEnvelope, FILE_V4_PROGRESS_TYPE, FILE_V4_RECEIPT_TYPE},
    store::db::Database,
};

use super::{
    backend::{
        Clock, ControlTransport, FileV4Dependencies, LanView, RuntimeEvents, TunnelProvider,
    },
    manifest::ManifestSource,
    session::FileV4Runtime,
};

const INTEROP_TIMEOUT: Duration = Duration::from_secs(120);
const POLL_INTERVAL: Duration = Duration::from_millis(20);
const CUT_AFTER_BYTES: usize = 8 * 1024 * 1024;
const STANDARD_MTIME_SECONDS: i64 = 1_763_800_000;
const STANDARD_FILE_COUNT: usize = 303;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    Sender,
    Receiver,
}

impl Role {
    fn parse(value: &str) -> AppResult<Self> {
        match value {
            "sender" => Ok(Self::Sender),
            "receiver" => Ok(Self::Receiver),
            _ => Err(AppError::message(
                "COLINK_FILE_V4_INTEROP_ROLE must be sender or receiver",
            )),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Sender => "sender",
            Self::Receiver => "receiver",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scenario {
    Lan,
    Tunnel,
    LanFail,
}

impl Scenario {
    fn parse(value: &str) -> AppResult<Self> {
        match value {
            "lan" => Ok(Self::Lan),
            "tunnel" => Ok(Self::Tunnel),
            "lan-fail" => Ok(Self::LanFail),
            _ => Err(AppError::message(
                "COLINK_FILE_V4_INTEROP_SCENARIO must be lan, tunnel, or lan-fail",
            )),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Lan => "lan",
            Self::Tunnel => "tunnel",
            Self::LanFail => "lan-fail",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Faults {
    None,
    Lossy,
    CutOnce,
}

impl Faults {
    fn parse(value: &str) -> AppResult<Self> {
        match value {
            "none" => Ok(Self::None),
            "lossy" => Ok(Self::Lossy),
            "cut-once" => Ok(Self::CutOnce),
            _ => Err(AppError::message(
                "COLINK_FILE_V4_INTEROP_FAULTS must be none, lossy, or cut-once",
            )),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Lossy => "lossy",
            Self::CutOnce => "cut-once",
        }
    }
}

struct Config {
    role: Role,
    device_id: Uuid,
    peer_id: Uuid,
    bus: PathBuf,
    work: PathBuf,
    scenario: Scenario,
    faults: Faults,
    tunnel_fixture: Option<PathBuf>,
}

impl Config {
    fn from_env() -> AppResult<Option<Self>> {
        let Some(role) = env::var_os("COLINK_FILE_V4_INTEROP_ROLE") else {
            return Ok(None);
        };
        let required = |name: &str| {
            env::var(name).map_err(|_| AppError::message(format!("{name} is required")))
        };
        let role = Role::parse(&role.to_string_lossy())?;
        let device_id = Uuid::parse_str(&required("COLINK_FILE_V4_INTEROP_DEVICE")?)
            .map_err(|_| AppError::message("COLINK_FILE_V4_INTEROP_DEVICE must be a UUID"))?;
        let peer_id = Uuid::parse_str(&required("COLINK_FILE_V4_INTEROP_PEER")?)
            .map_err(|_| AppError::message("COLINK_FILE_V4_INTEROP_PEER must be a UUID"))?;
        let scenario = Scenario::parse(&required("COLINK_FILE_V4_INTEROP_SCENARIO")?)?;
        let faults = Faults::parse(
            &env::var("COLINK_FILE_V4_INTEROP_FAULTS").unwrap_or_else(|_| "none".to_string()),
        )?;
        let tunnel_fixture =
            env::var_os("COLINK_FILE_V4_INTEROP_TUNNEL_FIXTURE").map(PathBuf::from);
        if matches!(scenario, Scenario::Tunnel | Scenario::LanFail) && tunnel_fixture.is_none() {
            return Err(AppError::message(
                "COLINK_FILE_V4_INTEROP_TUNNEL_FIXTURE is required for this scenario",
            ));
        }
        Ok(Some(Self {
            role,
            device_id,
            peer_id,
            bus: PathBuf::from(required("COLINK_FILE_V4_INTEROP_BUS")?),
            work: PathBuf::from(required("COLINK_FILE_V4_INTEROP_WORK")?),
            scenario,
            faults,
            tunnel_fixture,
        }))
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TunnelFixture {
    node_url: String,
    tunnel_id: Uuid,
    requester_device_id: Uuid,
    peer_device_id: Uuid,
    devices: std::collections::HashMap<String, FixtureDevice>,
}

#[derive(Debug, Deserialize)]
struct FixtureDevice {
    side: String,
    #[serde(rename = "tlsRole")]
    tls_role: String,
    ticket: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LanEndpoint {
    host: String,
    port: u16,
}

struct InteropHooks {
    config: Arc<Config>,
    lan: LanManager,
    dropped: Mutex<HashSet<String>>,
    last_bus_nanos: Mutex<u128>,
    registered: Mutex<HashSet<String>>,
    lan_observed: AtomicBool,
    tunnel_observed: AtomicBool,
    started_at: Instant,
}

impl InteropHooks {
    async fn new(config: Arc<Config>, database: Database) -> AppResult<Arc<Self>> {
        let (event_tx, _event_rx) = tokio::sync::mpsc::unbounded_channel();
        let lan = LanManager::new(database, event_tx);
        lan.initialize_file_v4_interop_tls()?;
        let hooks = Arc::new(Self {
            config,
            lan,
            dropped: Mutex::new(HashSet::new()),
            last_bus_nanos: Mutex::new(0),
            registered: Mutex::new(HashSet::new()),
            lan_observed: AtomicBool::new(false),
            tunnel_observed: AtomicBool::new(false),
            started_at: Instant::now(),
        });
        if hooks.config.role == Role::Sender {
            hooks.clone().start_lan_server().await?;
        }
        Ok(hooks)
    }

    async fn start_lan_server(self: Arc<Self>) -> AppResult<()> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let endpoint = listener.local_addr()?;
        write_json_atomic(
            &self.config.bus.join("lan-endpoint.json"),
            &json!({"host": "127.0.0.1", "port": endpoint.port()}),
        )?;
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                self.lan_observed.store(true, Ordering::SeqCst);
                let hooks = self.clone();
                tokio::spawn(async move {
                    if let Err(error) = hooks.lan.serve_file_v4_tunnel(stream).await {
                        tracing::debug!(%error, "file.v4 interop LAN connection ended");
                    }
                });
            }
        });
        Ok(())
    }

    fn fixture(&self) -> AppResult<TunnelFixture> {
        let path = self
            .config
            .tunnel_fixture
            .as_ref()
            .ok_or_else(|| AppError::message("tunnel fixture is unavailable"))?;
        serde_json::from_slice(&fs::read(path)?)
            .map_err(|error| AppError::message(error.to_string()))
    }

    fn fixture_ticket(&self, fixture: &TunnelFixture, device_id: Uuid) -> AppResult<String> {
        let device = fixture
            .devices
            .get(&device_id.to_string())
            .ok_or_else(|| AppError::message("device is missing from the tunnel fixture"))?;
        let expected_side = if device_id == fixture.requester_device_id {
            "requester"
        } else if device_id == fixture.peer_device_id {
            "peer"
        } else {
            return Err(AppError::message(
                "fixture device is not a tunnel participant",
            ));
        };
        let expected_tls_role = if expected_side == "requester" {
            "client"
        } else {
            "server"
        };
        if device.side != expected_side || device.tls_role != expected_tls_role {
            return Err(AppError::message(
                "tunnel fixture side or tlsRole is invalid",
            ));
        }
        Ok(device.ticket.clone())
    }

    fn registered_is_empty(&self) -> bool {
        self.registered.lock().unwrap().is_empty()
    }

    fn observed_routes(&self) -> AppResult<String> {
        let mut routes = Vec::new();
        if self.lan_observed.load(Ordering::SeqCst) {
            routes.push("lan");
        }
        if self.tunnel_observed.load(Ordering::SeqCst) {
            routes.push("tunnel");
        }
        if routes.is_empty() {
            return Err(AppError::message("interop did not observe a data route"));
        }
        Ok(routes.join(","))
    }
}

#[async_trait]
impl LanView for InteropHooks {
    fn is_available(&self, _device_id: &str) -> bool {
        self.config.role == Role::Receiver && self.config.scenario != Scenario::Tunnel
    }

    fn peer_endpoint(&self, _device_id: &str) -> Option<SocketAddr> {
        self.lan_observed.store(true, Ordering::SeqCst);
        if self.config.scenario == Scenario::LanFail {
            return Some(([127, 0, 0, 1], 1).into());
        }
        let endpoint: LanEndpoint =
            serde_json::from_slice(&fs::read(self.config.bus.join("lan-endpoint.json")).ok()?)
                .ok()?;
        format!("{}:{}", endpoint.host, endpoint.port).parse().ok()
    }

    fn register_data_plane(
        &self,
        session_id: &str,
        token: &str,
        source: ManifestSource,
        on_activity: Arc<dyn Fn(i64) + Send + Sync>,
    ) -> AppResult<String> {
        if self.config.faults == Faults::CutOnce {
            if let Some(index) = source
                .manifest
                .entries
                .iter()
                .position(|entry| entry.path == "big.bin")
            {
                self.lan.configure_file_v4_interop_cut(
                    session_id.to_string(),
                    index,
                    CUT_AFTER_BYTES,
                );
            }
        }
        let fingerprint =
            self.lan
                .register_file_v4_transfer(session_id, token, source, on_activity)?;
        self.registered
            .lock()
            .unwrap()
            .insert(session_id.to_string());
        Ok(fingerprint)
    }

    fn unregister_data_plane(&self, session_id: &str) {
        self.lan.unregister_file_v4_transfer(session_id);
        self.registered.lock().unwrap().remove(session_id);
    }

    async fn serve_tunnel(&self, stream: TunnelStream) -> AppResult<()> {
        self.tunnel_observed.store(true, Ordering::SeqCst);
        self.lan.serve_file_v4_tunnel(stream).await
    }
}

#[async_trait]
impl TunnelProvider for InteropHooks {
    async fn available(&self) -> bool {
        self.config.scenario != Scenario::Lan
            || (self.config.faults == Faults::CutOnce && self.config.tunnel_fixture.is_some())
    }

    async fn allocate(&self, request: &AllocateTunnelRequest) -> AppResult<TunnelAllocation> {
        let fixture = self.fixture()?;
        if request.peer_device_id != fixture.peer_device_id {
            return Err(AppError::message(
                "tunnel allocation does not match the fixture",
            ));
        }
        let ticket = self.fixture_ticket(&fixture, self.config.device_id)?;
        self.tunnel_observed.store(true, Ordering::SeqCst);
        Ok(TunnelAllocation {
            tunnel_id: fixture.tunnel_id,
            node_url: fixture.node_url,
            allow_plain_ws: true,
            ticket,
            ticket_expires_in: Duration::from_secs(30),
            exchange_expires_in: Duration::from_secs(120),
        })
    }

    async fn ticket(&self, tunnel_id: Uuid) -> AppResult<TunnelTicket> {
        let local_device_id = self.config.device_id;
        let fixture = self.fixture()?;
        if tunnel_id != fixture.tunnel_id {
            return Err(AppError::message("tunnel id does not match the fixture"));
        }
        let ticket = self.fixture_ticket(&fixture, local_device_id)?;
        Ok(TunnelTicket {
            tunnel_id,
            node_url: fixture.node_url,
            allow_plain_ws: true,
            ticket,
            ticket_expires_in: Duration::from_secs(30),
            exchange_expires_in: Duration::from_secs(120),
        })
    }

    async fn cancel(&self, _tunnel_id: Uuid) -> AppResult<()> {
        Ok(())
    }

    async fn connect(
        &self,
        node_url: &str,
        ticket: &str,
        allow_plain_ws: bool,
    ) -> AppResult<TunnelStream> {
        NodeConnector::new()
            .connect(node_url, ticket, allow_plain_ws)
            .await
            .map_err(|error| AppError::message(error.to_string()))
    }
}

#[async_trait]
impl ControlTransport for InteropHooks {
    async fn send(
        &self,
        _peer: &str,
        message: BusinessEnvelope,
        _envelope_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppResult<()> {
        let message_id = message
            .payload
            .get("messageId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if self.config.faults == Faults::Lossy
            && message.message_type != FILE_V4_RECEIPT_TYPE
            && message.message_type != FILE_V4_PROGRESS_TYPE
            && self.dropped.lock().unwrap().insert(message_id)
        {
            return Ok(());
        }
        let copies = if self.config.faults == Faults::Lossy {
            2
        } else {
            1
        };
        let body = json!({
            "type": message.message_type,
            "payload": message.payload,
            "correlationId": correlation_id,
        });
        let inbox = self.config.bus.join(self.config.peer_id.to_string());
        fs::create_dir_all(&inbox)?;
        for _ in 0..copies {
            let observed = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let nanos = {
                let mut previous = self.last_bus_nanos.lock().unwrap();
                let next = observed.max(previous.saturating_add(1));
                *previous = next;
                next
            };
            write_json_atomic(
                &inbox.join(format!("{nanos:020}-{}.json", Uuid::new_v4())),
                &body,
            )?;
        }
        Ok(())
    }
}

impl Clock for InteropHooks {
    fn now_millis(&self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64
    }

    fn monotonic_millis(&self) -> i64 {
        i64::try_from(self.started_at.elapsed().as_millis()).unwrap_or(i64::MAX)
    }

    fn sleep(&self, duration: Duration) -> Pin<Box<dyn Future<Output = ()> + Send + 'static>> {
        Box::pin(tokio::time::sleep(duration))
    }
}

impl RuntimeEvents for InteropHooks {
    fn device_name(&self, device_id: &str) -> String {
        device_id.to_string()
    }
    fn offer_requested(&self, _request: FileOfferRequest) {}
    fn offer_ended(&self, _session_id: Uuid) {}
    fn receive_started(&self, _record: &FileTransferRecord) {}
    fn receive_finished(&self, _record: &FileTransferRecord) {}
    fn progress(&self, _record: &FileTransferRecord, _bytes_per_second: f64) {}
    fn transfers_updated(&self, _transfers: Vec<FileTransferRecord>) {}
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn production_session_engine_interop() {
    let config = match Config::from_env() {
        Ok(Some(config)) => Arc::new(config),
        Ok(None) => return,
        Err(error) => panic!("FILEV4 INTEROP FAIL role=unknown error=config:{error}"),
    };
    let role = config.role.as_str();
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("error")),
        )
        .with_test_writer()
        .try_init();
    match timeout(INTEROP_TIMEOUT, run(config.clone())).await {
        Ok(Ok((files, bytes, route))) => println!(
            "FILEV4 INTEROP OK role={} scenario={} faults={} route={} files={} bytes={}",
            role,
            config.scenario.as_str(),
            config.faults.as_str(),
            route,
            files,
            bytes
        ),
        Ok(Err(error)) => {
            println!("FILEV4 INTEROP FAIL role={role} error=runtime:{error}");
            panic!("file.v4 interop failed: {error}");
        }
        Err(_) => {
            println!("FILEV4 INTEROP FAIL role={role} error=timeout");
            panic!("file.v4 interop timed out");
        }
    }
}

async fn run(config: Arc<Config>) -> AppResult<(usize, u64, String)> {
    fs::create_dir_all(config.bus.join(config.device_id.to_string()))?;
    fs::create_dir_all(&config.work)?;
    let database_path = config.work.join("interop.sqlite3");
    if database_path.exists() {
        fs::remove_file(&database_path)?;
    }
    let database = Database::new(database_path);
    database.initialize()?;
    database.save_device_identity(&DeviceIdentity {
        user_id: None,
        device_id: config.device_id.to_string(),
        name: format!("interop-{}", config.role.as_str()),
        device_type: "desktop".to_string(),
        public_key: "interop".to_string(),
        private_key: "interop".to_string(),
        cloud_key_sync_pending: false,
    })?;

    let hooks = InteropHooks::new(config.clone(), database.clone()).await?;
    let dependencies = FileV4Dependencies {
        lan: hooks.clone(),
        tunnel: hooks.clone(),
        control: hooks.clone(),
        clock: hooks.clone(),
        events: hooks.clone(),
    };
    let runtime = FileV4Runtime::new_for_test(database.clone(), dependencies);
    tokio::spawn(pump_bus(runtime.clone(), config.clone()));

    let (session_id, expected_bytes) = match config.role {
        Role::Sender => {
            let source_root = config.work.join("src");
            let bytes = build_standard_tree(&source_root)?;
            let session_id = Uuid::new_v4();
            runtime
                .offer_for_test(
                    session_id,
                    &config.peer_id.to_string(),
                    vec![source_root.join("Tree"), source_root.join("big.bin")],
                    None,
                )
                .await?;
            (session_id, bytes)
        }
        Role::Receiver => {
            let destination = config.work.join("dst");
            if destination.exists() {
                fs::remove_dir_all(&destination)?;
            }
            fs::create_dir_all(&destination)?;
            let offer = wait_for_offer(&runtime).await?;
            let session_id = Uuid::parse_str(&offer.session_id)
                .map_err(|_| AppError::message("received session id is invalid"))?;
            runtime
                .respond(&offer.session_id, true, destination.to_str())
                .await?;
            (session_id, standard_total_bytes())
        }
    };

    let record = wait_for_success(&database, session_id).await?;
    wait_until(|| runtime.is_terminal_for_test(session_id)).await?;
    if record.protocol != "v4" || record.item_count != 2 {
        return Err(AppError::message("terminal transfer metadata is invalid"));
    }
    match config.role {
        Role::Sender => {
            wait_until(|| hooks.registered_is_empty()).await?;
        }
        Role::Receiver => {
            verify_standard_tree(&config.work.join("dst"))?;
            if config.scenario != Scenario::Tunnel && !hooks.lan_observed.load(Ordering::SeqCst) {
                return Err(AppError::message(
                    "the expected LAN route was not attempted",
                ));
            }
            if matches!(config.scenario, Scenario::Tunnel | Scenario::LanFail)
                && !hooks.tunnel_observed.load(Ordering::SeqCst)
            {
                return Err(AppError::message(
                    "the expected tunnel route was not allocated",
                ));
            }
        }
    }
    if config.faults == Faults::CutOnce && config.role == Role::Sender {
        let (cut_used, resumed_with_validator) = hooks
            .lan
            .file_v4_interop_cut_state()
            .ok_or_else(|| AppError::message("the cut-once fault was not configured"))?;
        if !cut_used {
            return Err(AppError::message("the cut-once fault was not exercised"));
        }
        if !resumed_with_validator {
            return Err(AppError::message(
                "cut-once recovery did not use Range and If-Range",
            ));
        }
    }
    Ok((
        STANDARD_FILE_COUNT,
        expected_bytes,
        hooks.observed_routes()?,
    ))
}

async fn pump_bus(runtime: FileV4Runtime, config: Arc<Config>) {
    let inbox = config.bus.join(config.device_id.to_string());
    loop {
        let mut paths = match fs::read_dir(&inbox) {
            Ok(entries) => entries
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
                .collect::<Vec<_>>(),
            Err(_) => Vec::new(),
        };
        paths.sort();
        for path in paths {
            let Ok(value) = fs::read(&path).and_then(|bytes| {
                serde_json::from_slice::<Value>(&bytes)
                    .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
            }) else {
                continue;
            };
            let Some(message_type) = value.get("type").and_then(Value::as_str) else {
                continue;
            };
            let Some(payload) = value.get("payload").cloned() else {
                continue;
            };
            let correlation_id = value
                .get("correlationId")
                .and_then(Value::as_str)
                .map(str::to_string);
            runtime
                .handle(
                    &config.peer_id.to_string(),
                    correlation_id,
                    None,
                    None,
                    BusinessEnvelope {
                        message_type: message_type.to_string(),
                        payload,
                    },
                )
                .await;
            let _ = fs::remove_file(path);
        }
        sleep(POLL_INTERVAL).await;
    }
}

async fn wait_for_offer(runtime: &FileV4Runtime) -> AppResult<crate::models::FileOfferRequest> {
    wait_for(|| runtime.pending_offers().into_iter().next()).await
}

async fn wait_for_success(database: &Database, session_id: Uuid) -> AppResult<FileTransferRecord> {
    wait_for(|| {
        let record = database
            .load_transfer(&session_id.to_string())
            .ok()
            .flatten()?;
        match record.status.as_str() {
            "completed" => Some(Ok(record)),
            "failed" | "partial" | "cancelled" | "rejected" => Some(Err(AppError::message(
                record.error.unwrap_or_else(|| record.status.clone()),
            ))),
            _ => None,
        }
    })
    .await?
}

async fn wait_for<T>(mut operation: impl FnMut() -> Option<T>) -> AppResult<T> {
    let deadline = Instant::now() + INTEROP_TIMEOUT;
    loop {
        if let Some(value) = operation() {
            return Ok(value);
        }
        if Instant::now() >= deadline {
            return Err(AppError::message("interop wait timed out"));
        }
        sleep(POLL_INTERVAL).await;
    }
}

async fn wait_until(mut predicate: impl FnMut() -> bool) -> AppResult<()> {
    wait_for(|| predicate().then_some(())).await
}

fn write_json_atomic(path: &Path, value: &Value) -> AppResult<()> {
    let parent = path
        .parent()
        .ok_or_else(|| AppError::message("interop path has no parent"))?;
    fs::create_dir_all(parent)?;
    let temporary = parent.join(format!(".{}.tmp", Uuid::new_v4()));
    {
        let mut output = fs::File::create(&temporary)?;
        serde_json::to_writer(&mut output, value)
            .map_err(|error| AppError::message(error.to_string()))?;
        output.sync_all()?;
    }
    fs::rename(temporary, path)?;
    Ok(())
}

fn build_standard_tree(root: &Path) -> AppResult<u64> {
    if root.exists() {
        fs::remove_dir_all(root)?;
    }
    fs::create_dir_all(root.join("Tree/empty"))?;
    fs::create_dir_all(root.join("Tree/small"))?;
    fs::create_dir_all(root.join("Tree/deep/a/b/c/d/e"))?;
    fs::create_dir_all(root.join("Tree/unicode"))?;
    let mut total = 0_u64;
    for index in 0..300_usize {
        let size = (index * 977) % 20_000;
        let bytes = (0..size)
            .map(|offset| ((index + offset) % 251) as u8)
            .collect::<Vec<_>>();
        fs::write(root.join(format!("Tree/small/f{index:04}.bin")), &bytes)?;
        total += size as u64;
    }
    fs::write(root.join("Tree/deep/a/b/c/d/e/leaf.txt"), b"leaf\n")?;
    fs::write(
        root.join("Tree/unicode/日本語 ファイル.txt"),
        "unicode\n".as_bytes(),
    )?;
    total += 5 + 8;
    let big_path = root.join("big.bin");
    let mut big = fs::File::create(&big_path)?;
    let big_size = 48 * 1024 * 1024_usize;
    let mut offset = 0_usize;
    let mut buffer = vec![0_u8; 1024 * 1024];
    while offset < big_size {
        let length = buffer.len().min(big_size - offset);
        for (index, byte) in buffer[..length].iter_mut().enumerate() {
            *byte = ((offset + index) % 241) as u8;
        }
        big.write_all(&buffer[..length])?;
        offset += length;
    }
    total += big_size as u64;
    set_standard_mtimes(root)?;
    Ok(total)
}

fn set_standard_mtimes(root: &Path) -> AppResult<()> {
    let timestamp = FileTime::from_unix_time(STANDARD_MTIME_SECONDS, 0);
    let mut paths = collect_paths(root)?;
    paths.sort_by_key(|path| std::cmp::Reverse(path.components().count()));
    for path in paths {
        set_file_mtime(path, timestamp)?;
    }
    Ok(())
}

fn verify_standard_tree(destination: &Path) -> AppResult<()> {
    let source_shape = expected_shape();
    let actual_shape = relative_shape(destination)?;
    if source_shape != actual_shape {
        return Err(AppError::message(
            "published tree shape does not match the standard tree",
        ));
    }
    for index in 0..300_usize {
        let path = destination.join(format!("Tree/small/f{index:04}.bin"));
        let bytes = fs::read(&path)?;
        let expected_size = (index * 977) % 20_000;
        if bytes.len() != expected_size
            || bytes
                .iter()
                .enumerate()
                .any(|(offset, byte)| *byte != ((index + offset) % 251) as u8)
        {
            return Err(AppError::message(format!(
                "published standard file is invalid: {}",
                path.display()
            )));
        }
    }
    if fs::read(destination.join("Tree/deep/a/b/c/d/e/leaf.txt"))? != b"leaf\n"
        || fs::read(destination.join("Tree/unicode/日本語 ファイル.txt"))? != b"unicode\n"
    {
        return Err(AppError::message("published text fixtures are invalid"));
    }
    let mut big = fs::File::open(destination.join("big.bin"))?;
    let mut buffer = vec![0_u8; 1024 * 1024];
    let mut offset = 0_usize;
    loop {
        let read = big.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        if buffer[..read]
            .iter()
            .enumerate()
            .any(|(index, byte)| *byte != ((offset + index) % 241) as u8)
        {
            return Err(AppError::message("published big.bin content is invalid"));
        }
        offset += read;
    }
    if offset != 48 * 1024 * 1024 {
        return Err(AppError::message("published big.bin size is invalid"));
    }
    for path in collect_paths(destination)? {
        if !path.is_file() {
            continue;
        }
        let modified = fs::metadata(&path)?
            .modified()?
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        if (modified - STANDARD_MTIME_SECONDS).abs() > 2 {
            return Err(AppError::message(format!(
                "published mtime is invalid: {}",
                path.display()
            )));
        }
    }
    Ok(())
}

fn collect_paths(root: &Path) -> AppResult<Vec<PathBuf>> {
    fn visit(path: &Path, output: &mut Vec<PathBuf>) -> io::Result<()> {
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            let path = entry.path();
            output.push(path.clone());
            if entry.file_type()?.is_dir() {
                visit(&path, output)?;
            }
        }
        Ok(())
    }
    let mut paths = Vec::new();
    visit(root, &mut paths)?;
    Ok(paths)
}

fn relative_shape(root: &Path) -> AppResult<HashSet<(PathBuf, bool)>> {
    Ok(collect_paths(root)?
        .into_iter()
        .map(|path| {
            let relative = path.strip_prefix(root).unwrap().to_path_buf();
            let directory = path.is_dir();
            (relative, directory)
        })
        .collect())
}

fn expected_shape() -> HashSet<(PathBuf, bool)> {
    let mut shape = HashSet::new();
    for directory in [
        "Tree",
        "Tree/empty",
        "Tree/small",
        "Tree/deep",
        "Tree/deep/a",
        "Tree/deep/a/b",
        "Tree/deep/a/b/c",
        "Tree/deep/a/b/c/d",
        "Tree/deep/a/b/c/d/e",
        "Tree/unicode",
    ] {
        shape.insert((PathBuf::from(directory), true));
    }
    for index in 0..300_usize {
        shape.insert((PathBuf::from(format!("Tree/small/f{index:04}.bin")), false));
    }
    shape.insert((PathBuf::from("Tree/deep/a/b/c/d/e/leaf.txt"), false));
    shape.insert((PathBuf::from("Tree/unicode/日本語 ファイル.txt"), false));
    shape.insert((PathBuf::from("big.bin"), false));
    shape
}

fn standard_total_bytes() -> u64 {
    let small = (0..300_usize)
        .map(|index| ((index * 977) % 20_000) as u64)
        .sum::<u64>();
    small + 5 + 8 + 48 * 1024 * 1024
}
