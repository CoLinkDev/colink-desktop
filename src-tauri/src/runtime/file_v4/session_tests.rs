#![allow(unused_must_use)]

use std::{
    future::Future,
    net::SocketAddr,
    path::PathBuf,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use async_trait::async_trait;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde_json::{json, Value};
use tempfile::{tempdir, TempDir};
use tokio::sync::oneshot;

use super::*;
use crate::{
    models::{AppSettings, DeviceIdentity},
    network::tunnel::{
        AllocateTunnelRequest, TunnelAllocation, TunnelError, TunnelStream, TunnelTicket,
    },
    protocol::{
        FileV4OfferSummary, FileV4ProgressPayload, FileV4ResultCounts, FileV4TopLevelSummary,
        FILE_V4_ACCEPT_TYPE, FILE_V4_CANCEL_TYPE, FILE_V4_OFFER_TYPE, FILE_V4_PROGRESS_TYPE,
        FILE_V4_READY_TYPE, FILE_V4_RECEIPT_TYPE,
        FILE_V4_REJECT_TYPE, FILE_V4_RESULT_TYPE, FILE_V4_ROUTE_FAILED_TYPE, FILE_V4_ROUTE_TYPE,
    },
    runtime::file_v4::{
        backend::{
            Clock, ControlTransport, FileV4Dependencies, LanView, RuntimeEvents, TunnelProvider,
        },
        engine::{Lane, TOMBSTONE_RETENTION_MS},
        manifest::ManifestEntry,
        TopLevelSummary,
    },
};

#[derive(Clone)]
struct SentControl {
    peer: String,
    message: BusinessEnvelope,
    envelope_id: Option<String>,
}

#[derive(Default)]
struct TestInfrastructure {
    now: AtomicI64,
    wall_now: AtomicI64,
    lan_available: AtomicBool,
    lan_service_stopped: AtomicBool,
    lan_endpoint: Mutex<Option<SocketAddr>>,
    tunnel_available: AtomicBool,
    tunnel_never_pairs: AtomicBool,
    tunnel_allocations: AtomicUsize,
    tunnel_connections: AtomicUsize,
    tunnel_cancellations: AtomicUsize,
    tunnel_cancel_blocked: AtomicBool,
    tunnel_error: Mutex<Option<TunnelError>>,
    tunnel_connect_error: Mutex<Option<TunnelError>>,
    lan_after_tunnel_error: AtomicBool,
    quota_failures_remaining: AtomicUsize,
    exchange_expires_in_millis: AtomicI64,
    sent: Mutex<Vec<SentControl>>,
    sleepers: Mutex<Vec<(i64, oneshot::Sender<()>)>>,
    offer_requests: AtomicUsize,
    transfer_updates: AtomicUsize,
    offer_ends: AtomicUsize,
    receive_starts: AtomicUsize,
    unregisters: AtomicUsize,
    registration_fails: AtomicBool,
    progress_events: Mutex<Vec<(FileTransferRecord, f64)>>,
    finished_events: Mutex<Vec<FileTransferRecord>>,
}

impl TestInfrastructure {
    fn set_now(&self, now: i64) {
        self.now.store(now, Ordering::SeqCst);
        self.wall_now.store(now, Ordering::SeqCst);
    }

    fn set_wall_now(&self, now: i64) {
        self.wall_now.store(now, Ordering::SeqCst);
    }

    fn advance(&self, millis: i64) {
        let now = self.now.fetch_add(millis, Ordering::SeqCst) + millis;
        let sleepers = std::mem::take(&mut *self.sleepers.lock().unwrap());
        let mut pending = Vec::new();
        for (deadline, sender) in sleepers {
            if deadline <= now {
                let _ = sender.send(());
            } else {
                pending.push((deadline, sender));
            }
        }
        *self.sleepers.lock().unwrap() = pending;
    }

    fn sent(&self, message_type: &str) -> Vec<SentControl> {
        self.sent
            .lock()
            .unwrap()
            .iter()
            .filter(|sent| sent.message.message_type == message_type)
            .cloned()
            .collect()
    }
}

#[async_trait]
impl LanView for TestInfrastructure {
    fn is_service_running(&self) -> bool {
        !self.lan_service_stopped.load(Ordering::SeqCst)
    }

    fn is_available(&self, _device_id: &str) -> bool {
        self.lan_available.load(Ordering::SeqCst)
    }

    fn peer_endpoint(&self, _device_id: &str) -> Option<SocketAddr> {
        *self.lan_endpoint.lock().unwrap()
    }

    fn register_data_plane(
        &self,
        _session_id: &str,
        _token: &str,
        _source: ManifestSource,
        _on_activity: Arc<dyn Fn(i64) + Send + Sync>,
    ) -> AppResult<String> {
        if self.registration_fails.load(Ordering::SeqCst) {
            return Err(AppError::message("injected TLS generation failure"));
        }
        Ok(format!("sha256:{}", "0".repeat(64)))
    }

    fn unregister_data_plane(&self, _session_id: &str) {
        self.unregisters.fetch_add(1, Ordering::SeqCst);
    }

    async fn serve_tunnel(&self, _stream: TunnelStream) -> AppResult<()> {
        Err(AppError::message("test tunnel is unavailable"))
    }
}

#[async_trait]
impl TunnelProvider for TestInfrastructure {
    async fn available(&self) -> bool {
        self.tunnel_available.load(Ordering::SeqCst)
    }

    async fn allocate(&self, _request: &AllocateTunnelRequest) -> AppResult<TunnelAllocation> {
        self.tunnel_allocations.fetch_add(1, Ordering::SeqCst);
        if let Some(error) = self.tunnel_error.lock().unwrap().take() {
            if self.lan_after_tunnel_error.load(Ordering::SeqCst) {
                self.lan_available.store(true, Ordering::SeqCst);
            }
            return Err(AppError::from(error));
        }
        if self.quota_failures_remaining.load(Ordering::SeqCst) > 0 {
            self.quota_failures_remaining.fetch_sub(1, Ordering::SeqCst);
            return Err(AppError::from(TunnelError::TunnelQuotaExceeded));
        }
        if !self.tunnel_available.load(Ordering::SeqCst) {
            return Err(AppError::message("test tunnel allocation is unavailable"));
        }
        let exchange_expires_in_millis =
            match self.exchange_expires_in_millis.load(Ordering::SeqCst) {
                0 => 120_000,
                value => value,
            };
        Ok(TunnelAllocation {
            tunnel_id: Uuid::new_v4(),
            node_url: "ws://127.0.0.1:1/tunnel/v1".to_string(),
            allow_plain_ws: true,
            ticket: "test-ticket".to_string(),
            ticket_expires_in: Duration::from_secs(60),
            exchange_expires_in: Duration::from_millis(exchange_expires_in_millis as u64),
        })
    }

    async fn ticket(&self, _tunnel_id: Uuid) -> AppResult<TunnelTicket> {
        Err(AppError::message("test tunnel ticket is unavailable"))
    }

    async fn cancel(&self, _tunnel_id: Uuid) -> AppResult<()> {
        self.tunnel_cancellations.fetch_add(1, Ordering::SeqCst);
        if self.tunnel_cancel_blocked.load(Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
        Ok(())
    }

    async fn connect(
        &self,
        _node_url: &str,
        _ticket: &str,
        _allow_plain_ws: bool,
    ) -> AppResult<TunnelStream> {
        self.tunnel_connections.fetch_add(1, Ordering::SeqCst);
        if let Some(error) = self.tunnel_connect_error.lock().unwrap().take() {
            return Err(AppError::from(error));
        }
        if self.tunnel_never_pairs.load(Ordering::SeqCst) {
            return std::future::pending().await;
        }
        Err(AppError::message("test tunnel connection failed"))
    }
}

#[async_trait]
impl ControlTransport for TestInfrastructure {
    async fn send(
        &self,
        peer: &str,
        message: BusinessEnvelope,
        envelope_id: Option<String>,
        _correlation_id: Option<String>,
    ) -> AppResult<()> {
        self.sent.lock().unwrap().push(SentControl {
            peer: peer.to_string(),
            message,
            envelope_id,
        });
        Ok(())
    }
}

impl Clock for TestInfrastructure {
    fn now_millis(&self) -> i64 {
        self.wall_now.load(Ordering::SeqCst)
    }

    fn monotonic_millis(&self) -> i64 {
        self.now.load(Ordering::SeqCst)
    }

    fn sleep(&self, duration: Duration) -> Pin<Box<dyn Future<Output = ()> + Send + 'static>> {
        let deadline = self
            .monotonic_millis()
            .saturating_add(duration.as_millis() as i64);
        let (sender, receiver) = oneshot::channel();
        self.sleepers.lock().unwrap().push((deadline, sender));
        Box::pin(async move {
            let _ = receiver.await;
        })
    }
}

impl RuntimeEvents for TestInfrastructure {
    fn device_name(&self, _device_id: &str) -> String {
        "Peer Device".to_string()
    }

    fn offer_requested(&self, _request: FileOfferRequest) {
        self.offer_requests.fetch_add(1, Ordering::SeqCst);
    }

    fn offer_ended(&self, _session_id: Uuid) {
        self.offer_ends.fetch_add(1, Ordering::SeqCst);
    }
    fn receive_started(&self, _record: &FileTransferRecord) {
        self.receive_starts.fetch_add(1, Ordering::SeqCst);
    }
    fn receive_finished(&self, record: &FileTransferRecord) {
        self.finished_events.lock().unwrap().push(record.clone());
    }
    fn progress(&self, record: &FileTransferRecord, bytes_per_second: f64) {
        self.progress_events
            .lock()
            .unwrap()
            .push((record.clone(), bytes_per_second));
    }
    fn transfers_updated(&self, _transfers: Vec<FileTransferRecord>) {
        self.transfer_updates.fetch_add(1, Ordering::SeqCst);
    }
}

struct RuntimeFixture {
    _root: TempDir,
    database: Database,
    developer: crate::developer::DeveloperState,
    runtime: FileV4Runtime,
    infrastructure: Arc<TestInfrastructure>,
    peer: String,
    source_path: PathBuf,
}

impl RuntimeFixture {
    fn new() -> Self {
        let root = tempdir().unwrap();
        let database = Database::new(root.path().join("file-v4-session.sqlite3"));
        database.initialize().unwrap();
        let mut settings =
            AppSettings::new(root.path().join("downloads").to_string_lossy().to_string());
        settings.auto_accept_file_offers = false;
        database.save_settings(&settings).unwrap();
        database
            .save_device_identity(&DeviceIdentity {
                user_id: None,
                device_id: Uuid::new_v4().to_string(),
                name: "Test Device".to_string(),
                device_type: "desktop".to_string(),
                public_key: "public".to_string(),
                private_key: "private".to_string(),
                cloud_key_sync_pending: false,
            })
            .unwrap();
        let infrastructure = Arc::new(TestInfrastructure::default());
        let dependencies = FileV4Dependencies {
            lan: infrastructure.clone(),
            tunnel: infrastructure.clone(),
            control: infrastructure.clone(),
            clock: infrastructure.clone(),
            events: infrastructure.clone(),
        };
        let developer = crate::developer::DeveloperState::default();
        let runtime = FileV4Runtime::new_for_test_with_developer(
            database.clone(),
            dependencies,
            developer.clone(),
        );
        let source_path = root.path().join("source.txt");
        std::fs::write(&source_path, b"source").unwrap();
        Self {
            _root: root,
            database,
            developer,
            runtime,
            infrastructure,
            peer: Uuid::new_v4().to_string(),
            source_path,
        }
    }

    async fn outbound(&self) -> Uuid {
        let session_id = Uuid::new_v4();
        self.runtime
            .offer_for_test(session_id, &self.peer, vec![self.source_path.clone()], None)
            .await
            .unwrap();
        session_id
    }

    fn record(&self, session_id: Uuid) -> FileTransferRecord {
        self.database
            .load_transfers(200)
            .unwrap()
            .into_iter()
            .find(|record| record.file_id == session_id.to_string())
            .unwrap()
    }
}

#[tokio::test]
async fn records_preserve_summary_counts_and_names_on_both_sides() {
    let sender = RuntimeFixture::new();
    let receiver = RuntimeFixture::new();
    let folder = sender._root.path().join("folder");
    std::fs::create_dir_all(folder.join("empty-child")).unwrap();
    std::fs::write(folder.join("a.txt"), b"a").unwrap();
    std::fs::write(folder.join("b.txt"), b"b").unwrap();
    let many_paths = (0..35).rev().map(|index| {
        let path = sender._root.path().join(format!("item-{index:02}.txt"));
        std::fs::write(&path, b"x").unwrap();
        path
    }).collect::<Vec<_>>();
    for (paths, expected) in [
        (vec![sender.source_path.clone()], (1, 1, 0)),
        (vec![folder.clone()], (1, 2, 2)),
        (vec![folder.clone(), sender.source_path.clone()], (2, 3, 2)),
        (many_paths, (35, 35, 0)),
    ] {
        let session_id = Uuid::new_v4();
        let source = build_manifest(&paths).unwrap();
        let expected_names = source.manifest.entries.iter()
            .filter(|entry| !entry.path.contains('/'))
            .take(32).map(|entry| entry.path.clone()).collect::<Vec<_>>();
        assert_eq!(expected_names.len(), (expected.0 as usize).min(32));
        sender.runtime.offer_for_test(session_id, &sender.peer, paths, None).await.unwrap();
        receiver.runtime.handle(&receiver.peer, None, None, None, BusinessEnvelope::from_payload(
            FILE_V4_OFFER_TYPE,
            FileV4OfferPayload {
                session_id: session_id.to_string(),
                message_id: Uuid::new_v4().to_string(),
                summary: protocol_summary(&source.summary),
            },
        ).unwrap()).await.unwrap();
        for record in [sender.record(session_id), receiver.record(session_id)] {
            assert_eq!((record.item_count, record.file_count, record.dir_count), expected);
            assert_eq!(record.top_level_names, expected_names);
        }
        let pending = receiver.runtime.pending_offers();
        let request = pending.iter().find(|request| request.session_id == session_id.to_string()).unwrap();
        assert_eq!(request.top_level_names, expected_names);
    }
}

fn offer(session_id: Uuid, message_id: Uuid) -> BusinessEnvelope {
    offer_with_size(session_id, message_id, 1)
}

fn offer_with_size(session_id: Uuid, message_id: Uuid, size: i64) -> BusinessEnvelope {
    BusinessEnvelope::from_payload(
        FILE_V4_OFFER_TYPE,
        FileV4OfferPayload {
            session_id: session_id.to_string(),
            message_id: message_id.to_string(),
            summary: FileV4OfferSummary {
                top_level_count: 1,
                top_level: vec![FileV4TopLevelSummary {
                    name: "file.txt".to_string(),
                    kind: "file".to_string(),
                    size,
                }],
                file_count: 1,
                dir_count: 0,
                total_bytes: size,
                skipped_count: 0,
            },
        },
    )
    .unwrap()
}

fn progress(session_id: Uuid, received_bytes: i64) -> BusinessEnvelope {
    BusinessEnvelope::from_payload(
        FILE_V4_PROGRESS_TYPE,
        FileV4ProgressPayload {
            session_id: session_id.to_string(),
            received_bytes,
        },
    )
    .unwrap()
}

fn cancel(session_id: Uuid, message_id: Uuid) -> BusinessEnvelope {
    BusinessEnvelope::from_payload(
        FILE_V4_CANCEL_TYPE,
        FileV4ReasonPayload {
            session_id: session_id.to_string(),
            message_id: message_id.to_string(),
            reason: REASON_USER_CANCELLED.to_string(),
            message: "cancelled".to_string(),
            details: None,
        },
    )
    .unwrap()
}

async fn incoming(fixture: &RuntimeFixture, session_id: Uuid) {
    fixture
        .runtime
        .handle(
            &fixture.peer,
            None,
            None,
            None,
            offer(session_id, Uuid::new_v4()),
        )
        .await;
}

async fn start_download(
    fixture: &RuntimeFixture,
    session_id: Uuid,
    routes: Vec<String>,
) {
    incoming(fixture, session_id).await;
    fixture
        .runtime
        .respond(&session_id.to_string(), true, fixture._root.path().to_str())
        .await
        .unwrap();
    fixture
        .runtime
        .handle(
            &fixture.peer,
            None,
            None,
            None,
            BusinessEnvelope::from_payload(
                FILE_V4_READY_TYPE,
                FileV4ReadyPayload {
                    session_id: session_id.to_string(),
                    message_id: Uuid::new_v4().to_string(),
                    cert_fingerprint: format!("sha256:{}", "0".repeat(64)),
                    routes,
                },
            )
            .unwrap(),
        )
        .await;
}

async fn start_tunnel_download(fixture: &RuntimeFixture, session_id: Uuid) {
    fixture
        .infrastructure
        .tunnel_available
        .store(true, Ordering::SeqCst);
    start_download(fixture, session_id, vec!["tunnel".to_string()]).await;
}

async fn yield_until(mut predicate: impl FnMut() -> bool) {
    for _ in 0..100 {
        if predicate() {
            return;
        }
        tokio::task::yield_now().await;
    }
    assert!(predicate(), "condition did not become true");
}

#[test]
fn generated_tokens_are_base64url_and_at_least_256_bits() {
    let token = transfer_token();
    assert!(!token.contains('='));
    assert_eq!(URL_SAFE_NO_PAD.decode(&token).unwrap().len(), 32);
    assert!(validate_transfer_token(&token).is_ok());
}

#[test]
fn reliable_payload_uses_generated_stable_message_id() {
    let session_id = Uuid::new_v4();
    let message = reliable_payload(
        FILE_V4_CANCEL_TYPE,
        session_id,
        json!({"sessionId": "", "messageId": "", "reason": "x", "message": "x"}),
        Some("correlation".to_string()),
    )
    .unwrap();
    assert_eq!(message.payload["sessionId"], session_id.to_string());
    assert_eq!(message.payload["messageId"], message.message_id.to_string());
    assert_eq!(message.correlation_id.as_deref(), Some("correlation"));
}

#[test]
fn validates_authoritative_result_shape() {
    let summary = OfferSummary {
        top_level_count: 1,
        top_level: vec![TopLevelSummary {
            name: "file.txt".to_string(),
            kind: EntryKind::File,
            size: 1,
        }],
        file_count: 1,
        dir_count: 0,
        total_bytes: 1,
        skipped_count: 0,
    };
    let manifest = Manifest {
        entries: vec![ManifestEntry::file("file.txt".to_string(), 1, 1)],
    };
    let success = FileV4ResultPayload {
        session_id: Uuid::new_v4().to_string(),
        message_id: Uuid::new_v4().to_string(),
        outcome: "success".to_string(),
        reason: None,
        message: None,
        counts: FileV4ResultCounts {
            files: 1,
            dirs: 0,
            succeeded_files: 1,
            failed_files: 0,
            failed_dirs: 0,
        },
        failures: Vec::new(),
        failures_truncated: false,
    };
    assert!(validate_result(&success, &summary, Some(&manifest)));

    let mut invalid = success.clone();
    invalid.counts.files = 2;
    assert!(!validate_result(&invalid, &summary, Some(&manifest)));
    let mut invalid = success;
    invalid.outcome = "failed".to_string();
    invalid.reason = Some(REASON_GENERIC.to_string());
    assert!(!validate_result(&invalid, &summary, Some(&manifest)));
}

#[test]
fn rejects_inconsistent_negative_and_oversized_offer_summaries() {
    let inconsistent = FileV4OfferSummary {
        top_level_count: 2,
        top_level: vec![],
        file_count: 1,
        dir_count: 0,
        total_bytes: 1,
        skipped_count: 0,
    };
    assert!(manifest_summary(&inconsistent).is_err());

    for negative in [
        FileV4OfferSummary {
            top_level_count: -1,
            ..inconsistent.clone()
        },
        FileV4OfferSummary {
            file_count: -1,
            ..inconsistent.clone()
        },
        FileV4OfferSummary {
            dir_count: -1,
            ..inconsistent.clone()
        },
        FileV4OfferSummary {
            total_bytes: -1,
            ..inconsistent.clone()
        },
        FileV4OfferSummary {
            skipped_count: -1,
            ..inconsistent.clone()
        },
    ] {
        assert!(manifest_summary(&negative).is_err());
    }

    let oversized = FileV4OfferSummary {
        top_level_count: (MAX_MANIFEST_ENTRIES + 1) as i64,
        top_level: vec![],
        file_count: (MAX_MANIFEST_ENTRIES + 1) as i64,
        dir_count: 0,
        total_bytes: 0,
        skipped_count: 0,
    };
    assert!(manifest_summary(&oversized).is_err());
}

#[tokio::test]
async fn duplicate_offer_is_rereceipted_without_reprocessing() {
    let fixture = RuntimeFixture::new();
    let session_id = Uuid::new_v4();
    let message_id = Uuid::new_v4();
    let offer = offer(session_id, message_id);
    fixture
        .runtime
        .handle(&fixture.peer, None, None, None, offer.clone())
        .await;
    fixture
        .runtime
        .handle(&fixture.peer, None, None, None, offer)
        .await;

    assert_eq!(fixture.runtime.pending_offers().len(), 1);
    assert_eq!(
        fixture.infrastructure.offer_requests.load(Ordering::SeqCst),
        1
    );
    let receipts = fixture.infrastructure.sent(FILE_V4_RECEIPT_TYPE);
    assert_eq!(receipts.len(), 2);
    assert!(receipts.iter().all(|sent| {
        sent.peer == fixture.peer
            && sent.message.payload["messageId"].as_str() == Some(message_id.to_string().as_str())
            && !sent.message.payload["unknownSession"]
                .as_bool()
                .unwrap_or(false)
    }));
}

#[tokio::test]
async fn incoming_offer_uses_event_device_name_and_respects_auto_accept() {
    let fixture = RuntimeFixture::new();
    let manual_id = Uuid::new_v4();
    incoming(&fixture, manual_id).await;
    let manual = fixture
        .runtime
        .pending_offers()
        .into_iter()
        .find(|request| request.session_id == manual_id.to_string())
        .unwrap();
    assert_eq!(manual.device_name, "Peer Device");

    let mut settings = fixture.database.load_settings().unwrap().unwrap();
    settings.auto_accept_file_offers = true;
    fixture.database.save_settings(&settings).unwrap();
    let automatic_id = Uuid::new_v4();
    incoming(&fixture, automatic_id).await;
    assert_eq!(fixture.record(automatic_id).status, "waiting");
    assert!(fixture
        .runtime
        .pending_offers()
        .into_iter()
        .all(|request| request.session_id != automatic_id.to_string()));
}

#[tokio::test]
async fn filesystem_offer_is_auto_accepted_and_missing_session_is_nonfatal() {
    let fixture = RuntimeFixture::new();
    let session_id = Uuid::new_v4();
    fixture
        .runtime
        .handle(
            &fixture.peer,
            None,
            None,
            Some("filesystemDownload".to_string()),
            offer(session_id, Uuid::new_v4()),
        )
        .await;
    assert_eq!(fixture.record(session_id).status, "waiting");
    assert!(!fixture
        .runtime
        .respond(&Uuid::new_v4().to_string(), true, None)
        .await
        .unwrap());
}

#[tokio::test]
async fn setting_auto_accept_failure_falls_back_to_prompt() {
    let fixture = RuntimeFixture::new();
    let mut settings = fixture.database.load_settings().unwrap().unwrap();
    settings.auto_accept_file_offers = true;
    settings.download_path = "relative-path".to_string();
    fixture.database.save_settings(&settings).unwrap();

    let session_id = Uuid::new_v4();
    fixture
        .runtime
        .handle(
            &fixture.peer,
            None,
            None,
            None,
            offer(session_id, Uuid::new_v4()),
        )
        .await
        .unwrap();
    assert_eq!(fixture.record(session_id).status, "pending");
    assert_eq!(
        fixture.infrastructure.offer_requests.load(Ordering::SeqCst),
        1
    );
}

#[tokio::test]
async fn filesystem_auto_accept_failure_rejects_and_returns_error() {
    let fixture = RuntimeFixture::new();
    let mut settings = fixture.database.load_settings().unwrap().unwrap();
    settings.download_path = "relative-path".to_string();
    fixture.database.save_settings(&settings).unwrap();

    let session_id = Uuid::new_v4();
    let result = fixture
        .runtime
        .handle(
            &fixture.peer,
            Some("request-1".to_string()),
            None,
            Some("filesystemDownload".to_string()),
            offer(session_id, Uuid::new_v4()),
        )
        .await;
    assert!(result.is_err());
    assert_eq!(fixture.record(session_id).status, "failed");
    let sessions = fixture.runtime.inner.sessions.lock().unwrap();
    let session = sessions.get(&session_id).unwrap();
    assert_eq!(session.engine.phase, Phase::Terminal);
    assert_eq!(
        session
            .engine
            .pending_message(Lane::Ordered)
            .unwrap()
            .message_type,
        FILE_V4_REJECT_TYPE
    );
}

#[tokio::test]
async fn filesystem_upload_authorization_checks_kind_and_top_level_count() {
    use crate::protocol::FsUploadKind;
    for (authorized, offered, count, accepted) in [
        (FsUploadKind::File, "file", 1, true),
        (FsUploadKind::Directory, "dir", 1, true),
        (FsUploadKind::Directory, "file", 1, false),
        (FsUploadKind::File, "dir", 1, false),
        (FsUploadKind::File, "file", 2, false),
    ] {
        let fixture = RuntimeFixture::new();
        let session_id = Uuid::new_v4();
        let mut message = offer(session_id, Uuid::new_v4());
        let summary = &mut message.payload["summary"];
        summary["topLevelCount"] = count.into();
        summary["topLevel"] = json!((0..count).map(|i| json!({"name": format!("item{i}"), "kind": offered, "size": if offered == "file" { 1 } else { 0 }})).collect::<Vec<_>>());
        summary["fileCount"] = if offered == "file" { count } else { 0 }.into();
        summary["dirCount"] = if offered == "dir" { count } else { 0 }.into();
        summary["totalBytes"] = if offered == "file" { count } else { 0 }.into();
        fixture.runtime.handle(&fixture.peer, None, Some(crate::runtime::filesystem::FilesystemUploadDestination {
            parent: fixture._root.path().to_path_buf(),
            target: fixture._root.path().join("target"), kind: authorized,
        }), None, message).await.unwrap();
        fixture.runtime.tick().await;
        if accepted {
            assert_eq!(fixture.infrastructure.sent(FILE_V4_ACCEPT_TYPE).len(), 1);
        } else {
            assert_eq!(fixture.infrastructure.sent(FILE_V4_REJECT_TYPE)[0].message.payload["reason"], REASON_GENERIC);
        }
    }
}

#[tokio::test]
async fn filesystem_upload_target_failure_terminalizes_the_offer() {
    let fixture = RuntimeFixture::new();
    let session_id = Uuid::new_v4();
    let result = fixture
        .runtime
        .handle(
            &fixture.peer,
            Some("request-2".to_string()),
            Some(crate::runtime::filesystem::FilesystemUploadDestination {
                parent: PathBuf::from("/"), target: PathBuf::from("/"), kind: crate::protocol::FsUploadKind::File,
            }),
            Some("filesystemDownload".to_string()),
            offer(session_id, Uuid::new_v4()),
        )
        .await;

    assert!(result.is_err());
    assert_eq!(fixture.record(session_id).status, "failed");
    assert!(fixture.runtime.is_terminal_for_test(session_id));
}

#[tokio::test]
async fn receiver_progress_is_throttled_and_reports_speed() {
    let fixture = RuntimeFixture::new();
    let session_id = Uuid::new_v4();
    incoming(&fixture, session_id).await;
    fixture.runtime.update_progress(session_id, 0);
    assert!(fixture
        .infrastructure
        .progress_events
        .lock()
        .unwrap()
        .is_empty());

    fixture
        .infrastructure
        .advance(crate::runtime::TRANSFER_PROGRESS_INTERVAL_MS);
    fixture.runtime.update_progress(session_id, 1);
    let progress = fixture.infrastructure.progress_events.lock().unwrap();
    assert_eq!(progress.len(), 1);
    assert_eq!(progress[0].0.transferred_bytes, 1);
    assert_eq!(progress[0].1, 2.0);
}

#[tokio::test]
async fn receiver_progress_reports_best_effort_only_on_change_once_per_second() {
    let fixture = RuntimeFixture::new();
    let session_id = Uuid::new_v4();
    fixture
        .runtime
        .handle(
            &fixture.peer,
            None,
            None,
            None,
            offer_with_size(session_id, Uuid::new_v4(), 100),
        )
        .await
        .unwrap();
    fixture
        .runtime
        .respond(&session_id.to_string(), true, None)
        .await
        .unwrap();
    assert!(fixture
        .runtime
        .inner
        .sessions
        .lock()
        .unwrap()
        .get(&session_id)
        .unwrap()
        .engine
        .has_pending());
    fixture.infrastructure.sent.lock().unwrap().clear();

    fixture.runtime.update_progress(session_id, 10);
    assert!(fixture.infrastructure.sent(FILE_V4_PROGRESS_TYPE).is_empty());
    fixture.infrastructure.advance(PROGRESS_REPORT_INTERVAL_MS);
    fixture.runtime.update_progress(session_id, 20);
    yield_until(|| !fixture.infrastructure.sent(FILE_V4_PROGRESS_TYPE).is_empty()).await;
    let sent = fixture.infrastructure.sent(FILE_V4_PROGRESS_TYPE);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].peer, fixture.peer);
    assert_eq!(sent[0].envelope_id, None);
    assert_eq!(sent[0].message.payload["receivedBytes"], 20);
    assert!(sent[0].message.payload.get("messageId").is_none());
    assert!(fixture.infrastructure.sent(FILE_V4_RECEIPT_TYPE).is_empty());

    fixture.runtime.update_progress(session_id, 20);
    fixture.runtime.update_progress(session_id, 30);
    tokio::task::yield_now().await;
    assert_eq!(fixture.infrastructure.sent(FILE_V4_PROGRESS_TYPE).len(), 1);
    fixture.infrastructure.advance(PROGRESS_REPORT_INTERVAL_MS);
    fixture.runtime.tick().await;
    yield_until(|| fixture.infrastructure.sent(FILE_V4_PROGRESS_TYPE).len() == 2).await;
    assert_eq!(
        fixture.infrastructure.sent(FILE_V4_PROGRESS_TYPE)[1].message.payload["receivedBytes"],
        30
    );
    fixture.runtime.update_progress(session_id, 40);
    tokio::task::yield_now().await;
    assert_eq!(fixture.infrastructure.sent(FILE_V4_PROGRESS_TYPE).len(), 2);
}

#[tokio::test]
async fn sender_progress_is_monotonic_capped_unreceipted_and_keeps_serving_phase() {
    let fixture = RuntimeFixture::new();
    let session_id = fixture.outbound().await;
    fixture
        .runtime
        .process_control(
            &fixture.peer,
            session_id,
            FILE_V4_ACCEPT_TYPE,
            serde_json::to_value(FileV4AcceptPayload {
                session_id: session_id.to_string(),
                message_id: Uuid::new_v4().to_string(),
                transfer_token: transfer_token(),
            })
            .unwrap(),
            None,
        )
        .await
        .unwrap();
    fixture.infrastructure.sent.lock().unwrap().clear();
    fixture.infrastructure.progress_events.lock().unwrap().clear();
    fixture
        .runtime
        .handle(&fixture.peer, None, None, None, progress(session_id, 1))
        .await
        .unwrap();
    assert_eq!(
        fixture
            .runtime
            .inner
            .sessions
            .lock()
            .unwrap()
            .get(&session_id)
            .unwrap()
            .record
            .transferred_bytes,
        1
    );
    assert_eq!(
        fixture
            .runtime
            .inner
            .sessions
            .lock()
            .unwrap()
            .get(&session_id)
            .unwrap()
            .record
            .status,
        "transferring"
    );
    {
        let sender_events = fixture.infrastructure.progress_events.lock().unwrap();
        assert_eq!(sender_events.len(), 1);
        assert_eq!(sender_events[0].0.transferred_bytes, 1);
        assert_eq!(sender_events[0].1, 1_000.0);
    }
    assert_eq!(fixture.record(session_id).transferred_bytes, 1);
    assert_eq!(
        fixture
            .runtime
            .inner
            .sessions
            .lock()
            .unwrap()
            .get(&session_id)
            .unwrap()
            .engine
            .phase,
        Phase::Serving
    );
    fixture
        .runtime
        .handle(&fixture.peer, None, None, None, progress(session_id, 0))
        .await
        .unwrap();
    fixture.infrastructure.advance(100);
    fixture
        .runtime
        .handle(&fixture.peer, None, None, None, progress(session_id, 3))
        .await
        .unwrap();
    let sender_events = fixture.infrastructure.progress_events.lock().unwrap();
    assert_eq!(sender_events.len(), 2);
    assert_eq!(sender_events[1].0.transferred_bytes, 3);
    assert_eq!(sender_events[1].1, 20.0);
    drop(sender_events);
    fixture
        .runtime
        .handle(&fixture.peer, None, None, None, progress(session_id, 2))
        .await
        .unwrap();
    fixture.infrastructure.advance(100);
    fixture
        .runtime
        .handle(&fixture.peer, None, None, None, progress(session_id, 5))
        .await
        .unwrap();
    assert_eq!(fixture.record(session_id).transferred_bytes, 5);
    assert_eq!(fixture.infrastructure.progress_events.lock().unwrap().len(), 3);
    fixture
        .runtime
        .handle(&fixture.peer, None, None, None, progress(session_id, 999))
        .await
        .unwrap();
    assert_eq!(fixture.record(session_id).transferred_bytes, 6);
    let sender_events = fixture.infrastructure.progress_events.lock().unwrap();
    assert_eq!(sender_events.len(), 4);
    assert_eq!(sender_events[3].0.transferred_bytes, 6);
    assert_eq!(sender_events[3].1, 1_000.0);
    drop(sender_events);
    assert!(fixture.infrastructure.sent(FILE_V4_RECEIPT_TYPE).is_empty());
}

#[tokio::test]
async fn sender_progress_ignores_wrong_peer_and_unknown_session_but_counts_activity() {
    let fixture = RuntimeFixture::new();
    let session_id = fixture.outbound().await;
    fixture
        .runtime
        .process_control(
            &fixture.peer,
            session_id,
            FILE_V4_ACCEPT_TYPE,
            serde_json::to_value(FileV4AcceptPayload {
                session_id: session_id.to_string(),
                message_id: Uuid::new_v4().to_string(),
                transfer_token: transfer_token(),
            })
            .unwrap(),
            None,
        )
        .await
        .unwrap();
    let before = fixture
        .runtime
        .inner
        .sessions
        .lock()
        .unwrap()
        .get(&session_id)
        .unwrap()
        .last_activity_at;
    fixture.infrastructure.advance(1_000);
    fixture
        .runtime
        .handle(
            &Uuid::new_v4().to_string(),
            None,
            None,
            None,
            progress(session_id, 1),
        )
        .await
        .unwrap();
    assert_eq!(fixture.record(session_id).transferred_bytes, 0);
    fixture
        .runtime
        .handle(
            &fixture.peer,
            None,
            None,
            None,
            progress(Uuid::new_v4(), 1),
        )
        .await
        .unwrap();
    fixture
        .runtime
        .handle(&fixture.peer, None, None, None, progress(session_id, 0))
        .await
        .unwrap();
    let after = fixture
        .runtime
        .inner
        .sessions
        .lock()
        .unwrap()
        .get(&session_id)
        .unwrap()
        .last_activity_at;
    assert!(after > before);
    assert!(fixture.infrastructure.sent(FILE_V4_RECEIPT_TYPE).is_empty());

    {
        let mut sessions = fixture.runtime.inner.sessions.lock().unwrap();
        sessions.get_mut(&session_id).unwrap().last_activity_at = fixture
            .infrastructure
            .monotonic_millis()
            .saturating_sub(SENDER_IDLE_TIMEOUT_MS - 1);
    }
    fixture.runtime.tick().await;
    assert_ne!(fixture.record(session_id).status, "failed");
    fixture.infrastructure.advance(1);
    fixture.runtime.tick().await;
    assert_eq!(fixture.record(session_id).status, "failed");
    let receipt_count = fixture.infrastructure.sent(FILE_V4_RECEIPT_TYPE).len();
    fixture
        .runtime
        .handle(&fixture.peer, None, None, None, progress(session_id, 6))
        .await
        .unwrap();
    assert_eq!(fixture.record(session_id).status, "failed");
    assert_eq!(fixture.record(session_id).transferred_bytes, 0);
    assert_eq!(
        fixture.infrastructure.sent(FILE_V4_RECEIPT_TYPE).len(),
        receipt_count
    );
}

#[tokio::test]
async fn sender_activity_keeps_serving_phase_and_idle_timeout_unregisters_data_plane() {
    let fixture = RuntimeFixture::new();
    let session_id = fixture.outbound().await;
    fixture
        .runtime
        .process_control(
            &fixture.peer,
            session_id,
            FILE_V4_ACCEPT_TYPE,
            serde_json::to_value(FileV4AcceptPayload {
                session_id: session_id.to_string(),
                message_id: Uuid::new_v4().to_string(),
                transfer_token: transfer_token(),
            })
            .unwrap(),
            None,
        )
        .await
        .unwrap();
    fixture.runtime.update_sender_activity(session_id);
    assert_eq!(
        fixture
            .runtime
            .inner
            .sessions
            .lock()
            .unwrap()
            .get(&session_id)
            .unwrap()
            .engine
            .phase,
        Phase::Serving
    );

    fixture.infrastructure.advance(SENDER_IDLE_TIMEOUT_MS);
    fixture.runtime.tick().await;
    assert_eq!(fixture.record(session_id).status, "failed");
    assert!(fixture.infrastructure.unregisters.load(Ordering::SeqCst) >= 1);
}

#[tokio::test]
async fn unknown_session_messages_and_receipts_follow_terminal_rules() {
    let fixture = RuntimeFixture::new();
    let unknown_session = Uuid::new_v4();
    for message_type in [
        FILE_V4_ACCEPT_TYPE,
        FILE_V4_REJECT_TYPE,
        FILE_V4_READY_TYPE,
        FILE_V4_ROUTE_TYPE,
        FILE_V4_ROUTE_FAILED_TYPE,
        FILE_V4_CANCEL_TYPE,
        FILE_V4_RESULT_TYPE,
    ] {
        fixture
            .runtime
            .handle(
                &fixture.peer,
                None,
                None,
                None,
                BusinessEnvelope {
                    message_type: message_type.to_string(),
                    payload: json!({
                        "sessionId": unknown_session,
                        "messageId": Uuid::new_v4(),
                    }),
                },
            )
            .await;
    }
    let receipts = fixture.infrastructure.sent(FILE_V4_RECEIPT_TYPE);
    assert_eq!(receipts.len(), 7);
    assert!(receipts
        .iter()
        .all(|receipt| receipt.message.payload["unknownSession"] == true));
    assert!(!fixture
        .runtime
        .inner
        .sessions
        .lock()
        .unwrap()
        .contains_key(&unknown_session));

    let incoming_session = Uuid::new_v4();
    incoming(&fixture, incoming_session).await;
    assert!(fixture
        .runtime
        .inner
        .sessions
        .lock()
        .unwrap()
        .contains_key(&incoming_session));

    let outgoing_session = fixture.outbound().await;
    assert!(!fixture.runtime.is_terminal_for_test(outgoing_session));
    let offered_message_id = fixture
        .runtime
        .inner
        .sessions
        .lock()
        .unwrap()
        .get(&outgoing_session)
        .unwrap()
        .engine
        .pending_message(Lane::Ordered)
        .unwrap()
        .message_id;
    let receipt = BusinessEnvelope::from_payload(
        FILE_V4_RECEIPT_TYPE,
        FileV4ReceiptPayload {
            session_id: outgoing_session.to_string(),
            message_id: offered_message_id.to_string(),
            unknown_session: true,
        },
    )
    .unwrap();
    fixture
        .runtime
        .handle(&fixture.peer, None, None, None, receipt)
        .await;
    assert!(fixture.runtime.is_terminal_for_test(outgoing_session));
    assert_eq!(fixture.record(outgoing_session).status, "failed");
    assert_eq!(
        fixture.record(outgoing_session).error.as_deref(),
        Some(REASON_INTERRUPTED)
    );
}

#[tokio::test]
async fn unknown_session_after_sender_idle_timeout_preserves_terminal_record_without_side_effects() {
    let fixture = RuntimeFixture::new();
    let session_id = fixture.outbound().await;
    fixture.runtime.tick().await;
    let offers = fixture.infrastructure.sent(FILE_V4_OFFER_TYPE);
    fixture.runtime.handle(&fixture.peer, None, None, None, BusinessEnvelope::from_payload(
        FILE_V4_RECEIPT_TYPE,
        FileV4ReceiptPayload {
            session_id: session_id.to_string(),
            message_id: offers[0].message.payload["messageId"].as_str().unwrap().into(),
            unknown_session: false,
        },
    ).unwrap()).await.unwrap();
    {
        let mut sessions = fixture.runtime.inner.sessions.lock().unwrap();
        let session = sessions.get_mut(&session_id).unwrap();
        session.engine.set_phase(Phase::Serving);
        session.last_activity_at = 0;
    }
    fixture.infrastructure.set_now(SENDER_IDLE_TIMEOUT_MS - 1);
    fixture.runtime.tick().await;
    assert!(!fixture.runtime.is_terminal_for_test(session_id));
    fixture.infrastructure.set_now(SENDER_IDLE_TIMEOUT_MS);
    fixture.runtime.tick().await;
    fixture.runtime.tick().await;
    assert!(fixture.runtime.is_terminal_for_test(session_id));
    let before = fixture.record(session_id);
    assert_eq!(before.status, "failed");
    assert_eq!(before.error.as_deref(), Some(REASON_PEER_UNREACHABLE));
    let cancels = fixture.infrastructure.sent(FILE_V4_CANCEL_TYPE);
    assert_eq!(cancels.len(), 1);
    assert_eq!(cancels[0].message.payload["reason"], REASON_PEER_UNREACHABLE);
    let side_effects = || {
        let infrastructure = &fixture.infrastructure;
        (
            infrastructure.sent.lock().unwrap().len(),
            infrastructure.transfer_updates.load(Ordering::SeqCst),
            infrastructure.offer_requests.load(Ordering::SeqCst),
            infrastructure.offer_ends.load(Ordering::SeqCst),
            infrastructure.receive_starts.load(Ordering::SeqCst),
            infrastructure.progress_events.lock().unwrap().len(),
            infrastructure.finished_events.lock().unwrap().len(),
            infrastructure.unregisters.load(Ordering::SeqCst),
            infrastructure.tunnel_cancellations.load(Ordering::SeqCst),
        )
    };
    let effects_before = side_effects();
    fixture.infrastructure.set_now(SENDER_IDLE_TIMEOUT_MS + 1);
    fixture.runtime.handle(&fixture.peer, None, None, None, BusinessEnvelope::from_payload(
        FILE_V4_RECEIPT_TYPE,
        FileV4ReceiptPayload {
            session_id: session_id.to_string(),
            message_id: cancels[0].message.payload["messageId"].as_str().unwrap().into(),
            unknown_session: true,
        },
    ).unwrap()).await.unwrap();
    fixture.runtime.tick().await;
    assert_eq!(serde_json::to_value(fixture.record(session_id)).unwrap(), serde_json::to_value(&before).unwrap());
    let sessions = fixture.runtime.inner.sessions.lock().unwrap();
    let session = sessions.get(&session_id).unwrap();
    assert_eq!(session.engine.phase, Phase::Terminal);
    assert_eq!(serde_json::to_value(&session.record).unwrap(), serde_json::to_value(before).unwrap());
    assert!(session.engine.pending_message(Lane::Cancel).is_none());
    assert_eq!(side_effects(), effects_before);
}

#[tokio::test]
async fn cancel_is_processed_in_active_states_and_ignored_while_publishing_or_finalizing() {
    let fixture = RuntimeFixture::new();
    for phase in [
        Phase::Offered,
        Phase::Pending,
        Phase::Waiting,
        Phase::ConnectingLan,
        Phase::ConnectingTunnel,
        Phase::Transferring,
        Phase::Serving,
    ] {
        let session_id = Uuid::new_v4();
        incoming(&fixture, session_id).await;
        fixture
            .runtime
            .inner
            .sessions
            .lock()
            .unwrap()
            .get_mut(&session_id)
            .unwrap()
            .engine
            .set_phase(phase);
        fixture
            .runtime
            .handle(
                &fixture.peer,
                None,
                None,
                None,
                cancel(session_id, Uuid::new_v4()),
            )
            .await;
        assert!(
            fixture.runtime.is_terminal_for_test(session_id),
            "{phase:?}"
        );
    }

    for phase in [Phase::Publishing, Phase::Finalizing] {
        let session_id = Uuid::new_v4();
        incoming(&fixture, session_id).await;
        fixture
            .runtime
            .inner
            .sessions
            .lock()
            .unwrap()
            .get_mut(&session_id)
            .unwrap()
            .engine
            .set_phase(phase);
        fixture
            .runtime
            .handle(
                &fixture.peer,
                None,
                None,
                None,
                cancel(session_id, Uuid::new_v4()),
            )
            .await;
        assert!(
            !fixture.runtime.is_terminal_for_test(session_id),
            "{phase:?}"
        );
    }
}

async fn local_write_failure_over_lan(write_fault: Option<std::io::ErrorKind>) {
    let fixture = RuntimeFixture::new();
    let session_id = Uuid::new_v4();
    let source_dir = fixture._root.path().join("source-dir");
    std::fs::create_dir(&source_dir).unwrap();
    std::fs::write(source_dir.join("large"), vec![b'x'; 2 * 1024 * 1024]).unwrap();
    let source = build_manifest(&[source_dir, fixture.source_path.clone()]).unwrap();
    let destination = fixture._root.path().join("received");
    std::fs::create_dir(&destination).unwrap();
    let mut staging = StagingArea::create(&destination, session_id, source.manifest.clone()).unwrap();
    staging.prepare_entries();
    if let Some(kind) = write_fault {
        staging.write_fault = Some((1, 1, kind));
    } else {
        // Force an open error after a valid manifest has created its parent directory.
        std::fs::remove_dir(staging.root().join("source-dir")).unwrap();
    }
    let (event_tx, _event_rx) = tokio::sync::mpsc::unbounded_channel();
    let lan = LanManager::new(fixture.database.clone(), event_tx);
    let token = URL_SAFE_NO_PAD.encode([7_u8; 32]);
    let fingerprint = lan.register_file_v4_transfer(&session_id.to_string(), &token, source.clone(), Arc::new(|_| {})).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    *fixture.infrastructure.lan_endpoint.lock().unwrap() = Some(listener.local_addr().unwrap());
    fixture.infrastructure.lan_available.store(true, Ordering::SeqCst);
    fixture.infrastructure.tunnel_available.store(true, Ordering::SeqCst);
    let connections = Arc::new(AtomicUsize::new(0));
    let accepted = connections.clone();
    let server = tokio::spawn(async move {
        let mut tasks = tokio::task::JoinSet::new();
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            accepted.fetch_add(1, Ordering::SeqCst);
            let lan = lan.clone();
            tasks.spawn(async move { let _ = lan.serve_file_v4_tunnel(stream).await; });
        }
    });
    fixture.runtime.handle(&fixture.peer, None, None, None, BusinessEnvelope::from_payload(
        FILE_V4_OFFER_TYPE, FileV4OfferPayload {
            session_id: session_id.to_string(), message_id: Uuid::new_v4().to_string(),
            summary: protocol_summary(&source.summary),
        },
    ).unwrap()).await.unwrap();
    {
        let mut sessions = fixture.runtime.inner.sessions.lock().unwrap();
        let session = sessions.get_mut(&session_id).unwrap();
        session.destination = Some(destination.clone());
        session.transfer_token = Some(token);
        session.certificate_fingerprint = Some(fingerprint);
        session.advertised_routes = vec!["lan".into(), "tunnel".into()];
        session.staging = Some(staging);
        session.route_selector = Some(RouteSelector::new(RouteAvailability { lan: true, tunnel: true }, 0));
    }
    let downloaded = tokio::time::timeout(Duration::from_secs(10), fixture.runtime.download_session(session_id)).await;
    server.abort();
    let _ = server.await;
    downloaded.expect("local write failure entered route recovery or drained the body");
    fixture.runtime.tick().await;
    let record = fixture.record(session_id);
    assert_eq!(record.route, "lan");
    let result: FileV4ResultPayload = serde_json::from_str(record.result_json.as_deref().unwrap()).unwrap();
    assert_eq!(fixture.infrastructure.tunnel_allocations.load(Ordering::SeqCst), 0);
    assert!(fixture.infrastructure.sent(FILE_V4_ROUTE_FAILED_TYPE).is_empty());
    assert!(fixture.infrastructure.sent(FILE_V4_ROUTE_TYPE).is_empty());
    let sessions = fixture.runtime.inner.sessions.lock().unwrap();
    let session = &sessions[&session_id];
    let selector = session.route_selector.as_ref().unwrap();
    assert_eq!(selector.attempts(), 1, "only the initial LAN selection counts as a route attempt");
    assert_eq!(selector.last_failed(), None);
    if write_fault.is_some() {
        assert!(session.record.transferred_bytes > 0 || session.received_bytes.total() > 0);
    }
    if write_fault == Some(std::io::ErrorKind::StorageFull) {
        assert_eq!(connections.load(Ordering::SeqCst), 1);
        assert_eq!(result.reason.as_deref(), Some(REASON_STORAGE_FULL));
        assert!(!destination.join("source.txt").exists());
    } else {
        assert_eq!(connections.load(Ordering::SeqCst), 2);
        assert_eq!(record.status, "partial");
        assert!(result.failures.iter().any(|failure| failure.index == 1 && failure.reason == REASON_WRITE_FAILED));
        assert_eq!(std::fs::read(destination.join("source.txt")).unwrap(), b"source");
    }
}

#[tokio::test]
async fn local_open_failure_reconnects_lan_without_a_route_attempt() {
    local_write_failure_over_lan(None).await;
}

#[tokio::test]
async fn local_mid_write_failure_reconnects_lan_without_a_route_attempt() {
    local_write_failure_over_lan(Some(std::io::ErrorKind::PermissionDenied)).await;
}

#[tokio::test]
async fn local_storage_full_remains_fatal_without_reconnecting() {
    local_write_failure_over_lan(Some(std::io::ErrorKind::StorageFull)).await;
}

#[tokio::test]
async fn data_plane_registration_failure_cancels_with_no_route() {
    let fixture = RuntimeFixture::new();
    let session_id = fixture.outbound().await;
    fixture.infrastructure.registration_fails.store(true, Ordering::SeqCst);
    fixture.runtime.handle(
        &fixture.peer, None, None, None,
        BusinessEnvelope::from_payload(FILE_V4_ACCEPT_TYPE, FileV4AcceptPayload {
            session_id: session_id.to_string(),
            message_id: Uuid::new_v4().to_string(),
            transfer_token: URL_SAFE_NO_PAD.encode([7_u8; 32]),
        }).unwrap(),
    ).await.unwrap();
    fixture.runtime.tick().await;
    assert_eq!(fixture.record(session_id).status, "failed");
    assert_eq!(fixture.record(session_id).error.as_deref(), Some(REASON_NO_ROUTE));
    assert_eq!(fixture.infrastructure.sent(FILE_V4_CANCEL_TYPE)[0].message.payload["reason"], REASON_NO_ROUTE);
    assert!(fixture.infrastructure.sent(FILE_V4_READY_TYPE).is_empty());
    assert_eq!(fixture.runtime.inner.sessions.lock().unwrap()[&session_id].engine.phase, Phase::Terminal);
}

#[tokio::test]
async fn accept_generates_ready_and_receiver_rejection_is_terminal() {
    let sender = RuntimeFixture::new();
    let outbound = sender.outbound().await;
    let offer_message_id = sender
        .runtime
        .inner
        .sessions
        .lock()
        .unwrap()
        .get(&outbound)
        .unwrap()
        .engine
        .pending_message(Lane::Ordered)
        .unwrap()
        .message_id;
    sender
        .runtime
        .handle(
            &sender.peer,
            None,
            None,
            None,
            BusinessEnvelope::from_payload(
                FILE_V4_RECEIPT_TYPE,
                FileV4ReceiptPayload {
                    session_id: outbound.to_string(),
                    message_id: offer_message_id.to_string(),
                    unknown_session: false,
                },
            )
            .unwrap(),
        )
        .await;
    sender
        .runtime
        .handle(
            &sender.peer,
            None,
            None,
            None,
            BusinessEnvelope::from_payload(
                FILE_V4_ACCEPT_TYPE,
                FileV4AcceptPayload {
                    session_id: outbound.to_string(),
                    message_id: Uuid::new_v4().to_string(),
                    transfer_token: URL_SAFE_NO_PAD.encode([7_u8; 32]),
                },
            )
            .unwrap(),
        )
        .await;
    sender.runtime.tick().await;
    let ready = sender.infrastructure.sent(FILE_V4_READY_TYPE);
    assert_eq!(ready.len(), 1);
    assert_eq!(ready[0].message.payload["sessionId"], outbound.to_string());
    assert_eq!(sender.record(outbound).status, "serving");

    let receiver = RuntimeFixture::new();
    let inbound = Uuid::new_v4();
    incoming(&receiver, inbound).await;
    assert!(receiver
        .runtime
        .respond(&inbound.to_string(), false, None)
        .await
        .unwrap());
    receiver.runtime.tick().await;
    assert_eq!(receiver.infrastructure.sent(FILE_V4_REJECT_TYPE).len(), 1);
    assert_eq!(receiver.record(inbound).status, "rejected");
}

#[tokio::test]
async fn sender_advertises_only_routes_allowed_by_override() {
    let fixture = RuntimeFixture::new();
    fixture.infrastructure.tunnel_available.store(true, Ordering::SeqCst);
    fixture.developer.update_routes(crate::developer::RouteOverrides {
        file_global: crate::developer::FileRouteOverride::TunnelOnly,
        ..crate::developer::RouteOverrides::default()
    });
    let session_id = fixture.outbound().await;
    let offer_message_id = fixture
        .runtime
        .inner
        .sessions
        .lock()
        .unwrap()
        .get(&session_id)
        .unwrap()
        .engine
        .pending_message(Lane::Ordered)
        .unwrap()
        .message_id;
    fixture.runtime.handle(
        &fixture.peer,
        None,
        None,
        None,
        BusinessEnvelope::from_payload(
            FILE_V4_RECEIPT_TYPE,
            FileV4ReceiptPayload {
                session_id: session_id.to_string(),
                message_id: offer_message_id.to_string(),
                unknown_session: false,
            },
        ).unwrap(),
    ).await.unwrap();
    fixture.runtime.handle(
        &fixture.peer,
        None,
        None,
        None,
        BusinessEnvelope::from_payload(
            FILE_V4_ACCEPT_TYPE,
            FileV4AcceptPayload {
                session_id: session_id.to_string(),
                message_id: Uuid::new_v4().to_string(),
                transfer_token: URL_SAFE_NO_PAD.encode([8_u8; 32]),
            },
        ).unwrap(),
    ).await.unwrap();
    fixture.runtime.tick().await;

    let ready = fixture.infrastructure.sent(FILE_V4_READY_TYPE);
    assert_eq!(ready.len(), 1);
    assert_eq!(ready[0].message.payload["routes"], json!(["tunnel"]));
}

#[tokio::test]
async fn receiver_route_override_filters_selection_and_preserves_no_route_mapping() {
    let tunnel_only = RuntimeFixture::new();
    tunnel_only.infrastructure.lan_available.store(true, Ordering::SeqCst);
    tunnel_only.infrastructure.tunnel_available.store(true, Ordering::SeqCst);
    tunnel_only.developer.update_routes(crate::developer::RouteOverrides {
        file_global: crate::developer::FileRouteOverride::TunnelOnly,
        ..crate::developer::RouteOverrides::default()
    });
    let tunnel_session = Uuid::new_v4();
    start_download(
        &tunnel_only,
        tunnel_session,
        vec!["lan".into(), "tunnel".into()],
    )
    .await;
    tokio::task::yield_now().await;
    assert_eq!(tunnel_only.record(tunnel_session).route, "tunnel");

    let lan_only = RuntimeFixture::new();
    lan_only.infrastructure.tunnel_available.store(true, Ordering::SeqCst);
    lan_only.developer.update_routes(crate::developer::RouteOverrides {
        file_global: crate::developer::FileRouteOverride::LanOnly,
        ..crate::developer::RouteOverrides::default()
    });
    let no_route_session = Uuid::new_v4();
    start_download(
        &lan_only,
        no_route_session,
        vec!["lan".into(), "tunnel".into()],
    )
    .await;
    tokio::task::yield_now().await;
    let record = lan_only.record(no_route_session);
    assert_eq!(record.status, "failed");
    assert_eq!(record.error.as_deref(), Some(REASON_NO_ROUTE));
}

#[tokio::test]
async fn result_is_authoritative_only_from_the_bound_peer_and_persists_counts() {
    let fixture = RuntimeFixture::new();
    let session_id = fixture.outbound().await;
    let result = BusinessEnvelope::from_payload(
        FILE_V4_RESULT_TYPE,
        FileV4ResultPayload {
            session_id: session_id.to_string(),
            message_id: Uuid::new_v4().to_string(),
            outcome: "success".to_string(),
            reason: None,
            message: None,
            counts: FileV4ResultCounts {
                files: 1,
                dirs: 0,
                succeeded_files: 1,
                failed_files: 0,
                failed_dirs: 0,
            },
            failures: Vec::new(),
            failures_truncated: false,
        },
    )
    .unwrap();

    fixture
        .runtime
        .handle(
            &Uuid::new_v4().to_string(),
            None,
            None,
            None,
            result.clone(),
        )
        .await;
    assert_eq!(fixture.record(session_id).status, "offered");
    fixture
        .runtime
        .handle(&fixture.peer, None, None, None, result)
        .await;
    let record = fixture.record(session_id);
    assert_eq!(record.status, "completed");
    let persisted: FileV4ResultPayload =
        serde_json::from_str(record.result_json.as_deref().unwrap()).unwrap();
    assert_eq!(persisted.counts.files, 1);
    assert_eq!(persisted.counts.succeeded_files, 1);
}

#[tokio::test]
async fn finalizing_result_outcome_survives_expiry_and_unknown_session() {
    use crate::runtime::file_v4::staging::PublishedItem;
    for unknown_session in [false, true] {
        for status in ["completed", "partial", "failed"] {
            let fixture = RuntimeFixture::new();
            let session_id = Uuid::new_v4();
            incoming(&fixture, session_id).await;
            let manifest = Manifest { entries: vec![ManifestEntry::file("file.txt".into(), 1, 0)] };
            if status == "failed" {
                fixture.runtime.complete_failed(session_id, REASON_WRITE_FAILED, "write failed");
            } else {
                fixture.runtime.queue_publication_result(session_id, &manifest, PublicationResult {
                    published: vec![PublishedItem { source_name: "file.txt".into(), published_name: "file.txt".into(), path: fixture._root.path().join("file.txt") }],
                    failures: vec![],
                }, if status == "partial" { Some(REASON_ROUTE_FAILED) } else { None });
            }
            fixture.runtime.tick().await;
            let result = fixture.infrastructure.sent(FILE_V4_RESULT_TYPE);
            assert_eq!(result.len(), 1);
            let before = fixture.record(session_id);
            assert_eq!(before.status, status);
            assert_eq!(fixture.runtime.inner.sessions.lock().unwrap().get(&session_id).unwrap().engine.phase, Phase::Finalizing);
            assert_eq!(fixture.infrastructure.finished_events.lock().unwrap().len(), 1);
            if unknown_session {
                fixture.runtime.handle(&fixture.peer, None, None, None,
                    BusinessEnvelope::from_payload(FILE_V4_RECEIPT_TYPE, FileV4ReceiptPayload {
                        session_id: session_id.to_string(),
                        message_id: result[0].message.payload["messageId"].as_str().unwrap().into(),
                        unknown_session: true,
                    }).unwrap(),
                ).await.unwrap();
            } else {
                fixture.infrastructure.set_now(120_000);
                fixture.runtime.tick().await;
            }
            let after = fixture.record(session_id);
            assert_eq!(after.status, before.status);
            assert_eq!(after.error, before.error);
            assert_eq!(after.result_json, before.result_json);
            assert_eq!(after.updated_at, before.updated_at);
            assert_eq!(fixture.infrastructure.finished_events.lock().unwrap().len(), 1);
            assert!(fixture.infrastructure.sent(FILE_V4_CANCEL_TYPE).is_empty());
            assert!(fixture.runtime.is_terminal_for_test(session_id));
            fixture.infrastructure.set_now(121_000);
            fixture.runtime.tick().await;
            assert_eq!(fixture.infrastructure.sent(FILE_V4_RESULT_TYPE).len(), 1);
            assert!(fixture.infrastructure.sent(FILE_V4_CANCEL_TYPE).is_empty());
        }
    }
}

#[tokio::test]
async fn queued_result_is_final_even_if_the_preceding_accept_delivery_fails() {
    for unknown_session in [false, true] {
        let fixture = RuntimeFixture::new();
        let session_id = Uuid::new_v4();
        incoming(&fixture, session_id).await;
        fixture.runtime.respond(&session_id.to_string(), true, None).await.unwrap();
        fixture.runtime.complete_failed(session_id, REASON_WRITE_FAILED, "write failed");
        fixture.runtime.tick().await;
        assert!(fixture.infrastructure.sent(FILE_V4_RESULT_TYPE).is_empty());
        let before = fixture.record(session_id);
        if unknown_session {
            let accept = fixture.infrastructure.sent(FILE_V4_ACCEPT_TYPE);
            fixture.runtime.handle(&fixture.peer, None, None, None, BusinessEnvelope::from_payload(
                FILE_V4_RECEIPT_TYPE, FileV4ReceiptPayload {
                    session_id: session_id.to_string(),
                    message_id: accept[0].message.payload["messageId"].as_str().unwrap().into(), unknown_session: true,
                },
            ).unwrap()).await.unwrap();
        } else {
            fixture.infrastructure.set_now(120_000);
            fixture.runtime.tick().await;
        }
        assert!(fixture.runtime.is_terminal_for_test(session_id));
        let after = fixture.record(session_id);
        assert_eq!(after.status, before.status);
        assert_eq!(after.error, before.error);
        assert_eq!(after.result_json, before.result_json);
        assert_eq!(fixture.infrastructure.finished_events.lock().unwrap().len(), 1);
        assert!(fixture.infrastructure.sent(FILE_V4_CANCEL_TYPE).is_empty());
    }
}

#[tokio::test]
async fn delivery_deadline_sends_one_unretransmitted_peer_unreachable_cancel() {
    let fixture = RuntimeFixture::new();
    let session_id = fixture.outbound().await;
    fixture.runtime.tick().await;
    assert_eq!(fixture.infrastructure.sent(FILE_V4_OFFER_TYPE).len(), 1);

    fixture.infrastructure.set_now(120_000);
    fixture.runtime.tick().await;
    let cancels = fixture.infrastructure.sent(FILE_V4_CANCEL_TYPE);
    assert_eq!(cancels.len(), 1);
    assert!(cancels[0].envelope_id.is_none());
    assert_eq!(
        cancels[0].message.payload["reason"],
        REASON_PEER_UNREACHABLE
    );
    assert_eq!(
        fixture.record(session_id).error.as_deref(),
        Some(REASON_PEER_UNREACHABLE)
    );

    fixture.infrastructure.set_now(500_000);
    fixture.runtime.tick().await;
    assert_eq!(fixture.infrastructure.sent(FILE_V4_CANCEL_TYPE).len(), 1);
}

#[tokio::test]
async fn terminal_tombstones_are_removed_after_retention() {
    let fixture = RuntimeFixture::new();
    let session_id = fixture.outbound().await;
    fixture
        .runtime
        .finish(session_id, "failed", Some(REASON_INTERRUPTED), None);
    assert!(fixture
        .runtime
        .inner
        .sessions
        .lock()
        .unwrap()
        .contains_key(&session_id));
    fixture.infrastructure.set_now(TOMBSTONE_RETENTION_MS);
    fixture.runtime.tick().await;
    assert!(!fixture
        .runtime
        .inner
        .sessions
        .lock()
        .unwrap()
        .contains_key(&session_id));
}

#[tokio::test]
async fn offer_expiry_and_sender_idle_timeout_use_the_injected_clock() {
    let expiry_fixture = RuntimeFixture::new();
    let expired = expiry_fixture.outbound().await;
    tokio::task::yield_now().await;
    expiry_fixture.infrastructure.advance(60_000);
    for _ in 0..4 {
        tokio::task::yield_now().await;
    }
    assert_eq!(expiry_fixture.record(expired).status, "cancelled");
    assert_eq!(
        expiry_fixture.record(expired).error.as_deref(),
        Some(REASON_OFFER_EXPIRED)
    );

    let idle_fixture = RuntimeFixture::new();
    let idle = idle_fixture.outbound().await;
    {
        let mut sessions = idle_fixture.runtime.inner.sessions.lock().unwrap();
        let session = sessions.get_mut(&idle).unwrap();
        session.engine.set_phase(Phase::Serving);
        session.last_activity_at = 0;
    }
    idle_fixture.infrastructure.set_now(SENDER_IDLE_TIMEOUT_MS);
    idle_fixture.runtime.tick().await;
    assert_eq!(idle_fixture.record(idle).status, "failed");
    assert_eq!(
        idle_fixture.record(idle).error.as_deref(),
        Some(REASON_PEER_UNREACHABLE)
    );
}

#[tokio::test]
async fn node_protocol_failure_retries_with_a_new_tunnel() {
    let fixture = RuntimeFixture::new();
    *fixture.infrastructure.tunnel_connect_error.lock().unwrap() = Some(
        TunnelError::NodeProtocol("unexpected frame".to_string()),
    );
    let session_id = Uuid::new_v4();
    start_tunnel_download(&fixture, session_id).await;
    yield_until(|| {
        fixture
            .infrastructure
            .sleepers
            .lock()
            .unwrap()
            .iter()
            .any(|(deadline, _)| *deadline == 250)
    })
    .await;
    assert_eq!(
        fixture
            .infrastructure
            .tunnel_allocations
            .load(Ordering::SeqCst),
        1
    );
    fixture.infrastructure.advance(250);
    yield_until(|| {
        fixture
            .infrastructure
            .tunnel_allocations
            .load(Ordering::SeqCst)
            == 2
    })
    .await;
    fixture.runtime.cancel(&session_id.to_string()).unwrap();
}

#[tokio::test]
async fn non_retryable_tunnel_failure_reselects_lan_when_it_becomes_available() {
    let fixture = RuntimeFixture::new();
    fixture
        .infrastructure
        .tunnel_available
        .store(true, Ordering::SeqCst);
    fixture
        .infrastructure
        .lan_after_tunnel_error
        .store(true, Ordering::SeqCst);
    *fixture.infrastructure.tunnel_error.lock().unwrap() = Some(TunnelError::InvalidResponse(
        "invalid nodeUrl".to_string(),
    ));
    let session_id = Uuid::new_v4();
    start_download(
        &fixture,
        session_id,
        vec!["lan".to_string(), "tunnel".to_string()],
    )
    .await;
    yield_until(|| fixture.record(session_id).route == "lan").await;
    assert_eq!(
        fixture
            .infrastructure
            .tunnel_allocations
            .load(Ordering::SeqCst),
        1
    );
    fixture.runtime.cancel(&session_id.to_string()).unwrap();
}

#[tokio::test]
async fn non_retryable_tunnel_failure_disables_tunnel_for_only_that_session() {
    let fixture = RuntimeFixture::new();
    *fixture.infrastructure.tunnel_error.lock().unwrap() = Some(TunnelError::InvalidResponse(
        "invalid nodeUrl".to_string(),
    ));
    let failed_session = Uuid::new_v4();
    start_tunnel_download(&fixture, failed_session).await;
    yield_until(|| fixture.record(failed_session).status == "failed").await;
    assert_eq!(
        fixture
            .infrastructure
            .tunnel_allocations
            .load(Ordering::SeqCst),
        1
    );
    assert_eq!(
        fixture.record(failed_session).error.as_deref(),
        Some(REASON_ROUTE_FAILED)
    );

    let fresh_session = Uuid::new_v4();
    start_tunnel_download(&fixture, fresh_session).await;
    yield_until(|| {
        fixture
            .infrastructure
            .tunnel_allocations
            .load(Ordering::SeqCst)
            == 2
    })
    .await;
    fixture.runtime.cancel(&fresh_session.to_string()).unwrap();
}

#[tokio::test]
async fn retryable_tunnel_failure_uses_backoff() {
    let fixture = RuntimeFixture::new();
    *fixture.infrastructure.tunnel_error.lock().unwrap() = Some(TunnelError::TunnelUnavailable);
    let session_id = Uuid::new_v4();
    start_tunnel_download(&fixture, session_id).await;
    yield_until(|| {
        fixture
            .infrastructure
            .sleepers
            .lock()
            .unwrap()
            .iter()
            .any(|(deadline, _)| *deadline == 250)
    })
    .await;
    assert_eq!(
        fixture
            .infrastructure
            .tunnel_allocations
            .load(Ordering::SeqCst),
        1
    );
    fixture.infrastructure.advance(250);
    yield_until(|| {
        fixture
            .infrastructure
            .tunnel_allocations
            .load(Ordering::SeqCst)
            == 2
    })
    .await;
    fixture.runtime.cancel(&session_id.to_string()).unwrap();
}

#[tokio::test]
async fn request_id_conflict_is_not_retried() {
    let fixture = RuntimeFixture::new();
    *fixture.infrastructure.tunnel_error.lock().unwrap() = Some(TunnelError::RequestIdConflict);
    let session_id = Uuid::new_v4();
    start_tunnel_download(&fixture, session_id).await;
    yield_until(|| fixture.record(session_id).status == "failed").await;
    assert_eq!(
        fixture
            .infrastructure
            .tunnel_allocations
            .load(Ordering::SeqCst),
        1
    );
    assert!(!fixture
        .infrastructure
        .sleepers
        .lock()
        .unwrap()
        .iter()
        .any(|(deadline, _)| *deadline == 250));
}

#[tokio::test]
async fn immediate_tunnel_failures_back_off_before_allocating_again() {
    let fixture = RuntimeFixture::new();
    let session_id = Uuid::new_v4();
    start_tunnel_download(&fixture, session_id).await;
    yield_until(|| {
        fixture
            .infrastructure
            .sleepers
            .lock()
            .unwrap()
            .iter()
            .any(|(deadline, _)| *deadline == 250)
    })
    .await;
    assert_eq!(
        fixture
            .infrastructure
            .tunnel_allocations
            .load(Ordering::SeqCst),
        1
    );

    fixture.infrastructure.advance(249);
    tokio::task::yield_now().await;
    assert_eq!(
        fixture
            .infrastructure
            .tunnel_allocations
            .load(Ordering::SeqCst),
        1
    );

    fixture.infrastructure.advance(1);
    yield_until(|| {
        fixture
            .infrastructure
            .tunnel_allocations
            .load(Ordering::SeqCst)
            == 2
    })
    .await;
    yield_until(|| {
        fixture
            .infrastructure
            .sleepers
            .lock()
            .unwrap()
            .iter()
            .any(|(deadline, _)| *deadline == 750)
    })
    .await;

    fixture.infrastructure.advance(499);
    tokio::task::yield_now().await;
    assert_eq!(
        fixture
            .infrastructure
            .tunnel_allocations
            .load(Ordering::SeqCst),
        2
    );
    fixture.infrastructure.advance(1);
    yield_until(|| {
        fixture
            .infrastructure
            .tunnel_allocations
            .load(Ordering::SeqCst)
            == 3
    })
    .await;
    assert_ne!(fixture.record(session_id).status, "failed");
}

#[tokio::test]
async fn active_tunnel_does_not_switch_when_lan_becomes_available() {
    let fixture = RuntimeFixture::new();
    fixture
        .infrastructure
        .tunnel_available
        .store(true, Ordering::SeqCst);
    fixture
        .infrastructure
        .tunnel_never_pairs
        .store(true, Ordering::SeqCst);
    let session_id = Uuid::new_v4();
    start_download(
        &fixture,
        session_id,
        vec!["lan".to_string(), "tunnel".to_string()],
    )
    .await;
    yield_until(|| {
        fixture
            .infrastructure
            .tunnel_connections
            .load(Ordering::SeqCst)
            == 1
    })
    .await;

    fixture
        .infrastructure
        .lan_available
        .store(true, Ordering::SeqCst);
    tokio::task::yield_now().await;
    assert_eq!(fixture.record(session_id).status, "connectingTunnel");
    assert_eq!(fixture.record(session_id).route, "tunnel");
    fixture.runtime.cancel(&session_id.to_string()).unwrap();
}

#[tokio::test]
async fn failed_pairing_retires_old_route_before_retrying() {
    let fixture = RuntimeFixture::new();
    fixture
        .infrastructure
        .exchange_expires_in_millis
        .store(120_000, Ordering::SeqCst);
    let session_id = Uuid::new_v4();
    start_tunnel_download(&fixture, session_id).await;
    yield_until(|| {
        fixture
            .infrastructure
            .sleepers
            .lock()
            .unwrap()
            .iter()
            .any(|(deadline, _)| *deadline == 250)
    })
    .await;

    fixture
        .infrastructure
        .tunnel_never_pairs
        .store(true, Ordering::SeqCst);
    fixture.infrastructure.advance(250);
    yield_until(|| {
        fixture
            .infrastructure
            .tunnel_allocations
            .load(Ordering::SeqCst)
            == 2
    })
    .await;

    let accept_message_id = {
        let sessions = fixture.runtime.inner.sessions.lock().unwrap();
        let session = sessions.get(&session_id).unwrap();
        let pending = session.engine.pending_message(Lane::Ordered).unwrap();
        assert_eq!(pending.message_type, FILE_V4_ACCEPT_TYPE);
        pending.message_id
    };
    fixture
        .runtime
        .handle(
            &fixture.peer,
            None,
            None,
            None,
            BusinessEnvelope::from_payload(
                FILE_V4_RECEIPT_TYPE,
                FileV4ReceiptPayload {
                    session_id: session_id.to_string(),
                    message_id: accept_message_id.to_string(),
                    unknown_session: false,
                },
            )
            .unwrap(),
        )
        .await;

    let (active_route, pending_route) = {
        let sessions = fixture.runtime.inner.sessions.lock().unwrap();
        let session = sessions.get(&session_id).unwrap();
        (
            session.active_route_message_id,
            session
                .engine
                .pending_message(Lane::Ordered)
                .map(|message| message.message_id),
        )
    };
    assert_eq!(pending_route, active_route);

    fixture.runtime.tick().await;
    let routes = fixture.infrastructure.sent(FILE_V4_ROUTE_TYPE);
    assert_eq!(routes.len(), 1);
    assert_eq!(routes[0].message.payload["attempt"], 2);
}

#[tokio::test]
async fn tunnel_that_never_pairs_uses_the_full_no_progress_budget() {
    let fixture = RuntimeFixture::new();
    fixture
        .infrastructure
        .tunnel_never_pairs
        .store(true, Ordering::SeqCst);
    let session_id = Uuid::new_v4();
    start_tunnel_download(&fixture, session_id).await;
    yield_until(|| {
        fixture
            .infrastructure
            .tunnel_connections
            .load(Ordering::SeqCst)
            == 1
    })
    .await;

    fixture.infrastructure.advance(59_999);
    tokio::task::yield_now().await;
    assert!(!fixture.runtime.is_terminal_for_test(session_id));
    assert_eq!(fixture.record(session_id).status, "connectingTunnel");

    fixture.infrastructure.advance(1);
    yield_until(|| fixture.record(session_id).status == "failed").await;
    let record = fixture.record(session_id);
    assert_eq!(record.status, "failed");
    assert_eq!(record.error.as_deref(), Some(REASON_ROUTE_FAILED));
    assert_eq!(
        fixture
            .infrastructure
            .tunnel_allocations
            .load(Ordering::SeqCst),
        1
    );
}

#[tokio::test]
async fn route_failed_only_cancels_the_current_tunnel() {
    let fixture = RuntimeFixture::new();
    let session_id = fixture.outbound().await;
    let current = Uuid::new_v4();
    let current_cancel = CancellationToken::new();
    {
        let mut sessions = fixture.runtime.inner.sessions.lock().unwrap();
        let session = sessions.get_mut(&session_id).unwrap();
        session.active_tunnel_id = Some(current);
        session.active_tunnel_cancel = Some(current_cancel.clone());
    }

    let abandoned = Uuid::new_v4();
    fixture
        .runtime
        .process_control(
            &fixture.peer,
            session_id,
            FILE_V4_ROUTE_FAILED_TYPE,
            serde_json::to_value(FileV4RouteFailedPayload {
                session_id: session_id.to_string(),
                message_id: Uuid::new_v4().to_string(),
                tunnel_id: Some(abandoned.to_string()),
                reason: REASON_ROUTE_FAILED.to_string(),
                message: "abandoned".to_string(),
            })
            .unwrap(),
            None,
        )
        .await
        .unwrap();
    assert!(!current_cancel.is_cancelled());

    fixture
        .runtime
        .process_control(
            &fixture.peer,
            session_id,
            FILE_V4_ROUTE_FAILED_TYPE,
            serde_json::to_value(FileV4RouteFailedPayload {
                session_id: session_id.to_string(),
                message_id: Uuid::new_v4().to_string(),
                tunnel_id: Some(current.to_string()),
                reason: REASON_ROUTE_FAILED.to_string(),
                message: "current".to_string(),
            })
            .unwrap(),
            None,
        )
        .await
        .unwrap();
    assert!(current_cancel.is_cancelled());
    assert!(fixture
        .runtime
        .inner
        .sessions
        .lock()
        .unwrap()
        .get(&session_id)
        .unwrap()
        .active_tunnel_cancel
        .is_none());
}

#[tokio::test]
async fn new_route_receipt_does_not_wait_for_blocked_tunnel_cancellation() {
    let fixture = RuntimeFixture::new();
    let session_id = fixture.outbound().await;
    fixture.infrastructure.tunnel_cancel_blocked.store(true, Ordering::SeqCst);
    {
        let mut sessions = fixture.runtime.inner.sessions.lock().unwrap();
        let session = sessions.get_mut(&session_id).unwrap();
        session.engine.set_phase(Phase::Serving);
        session.active_tunnel_id = Some(Uuid::new_v4());
    }
    let message_id = Uuid::new_v4();
    tokio::time::timeout(Duration::from_millis(250), fixture.runtime.handle(
        &fixture.peer, None, None, None,
        BusinessEnvelope::from_payload(FILE_V4_ROUTE_TYPE, FileV4RoutePayload {
            session_id: session_id.to_string(), message_id: message_id.to_string(),
            kind: "tunnel".into(), tunnel_id: Some(Uuid::new_v4().to_string()), attempt: 1,
        }).unwrap(),
    )).await.expect("route handling waited for cancellation").unwrap();
    assert!(fixture.infrastructure.sent(FILE_V4_RECEIPT_TYPE).iter()
        .any(|receipt| receipt.message.payload["messageId"] == message_id.to_string()));
    yield_until(|| fixture.infrastructure.tunnel_cancellations.load(Ordering::SeqCst) == 1).await;
}

#[tokio::test]
async fn tunnel_failure_only_queues_for_the_active_nonterminal_route() {
    let fixture = RuntimeFixture::new();
    let session_id = fixture.outbound().await;
    let current = Uuid::new_v4();
    {
        let mut sessions = fixture.runtime.inner.sessions.lock().unwrap();
        let session = sessions.get_mut(&session_id).unwrap();
        let offer_id = session.engine.pending_message(Lane::Ordered).unwrap().message_id;
        session.engine.receive_receipt(offer_id, false, 0);
        session.engine.set_phase(Phase::Serving);
        session.active_tunnel_id = Some(current);
    }
    fixture.runtime.queue_route_failed(session_id, Some(Uuid::new_v4()), REASON_ROUTE_FAILED, "old route").unwrap();
    fixture.runtime.tick().await;
    assert!(fixture.infrastructure.sent(FILE_V4_ROUTE_FAILED_TYPE).is_empty());
    fixture.runtime.queue_route_failed(session_id, Some(current), REASON_ROUTE_FAILED, "current route").unwrap();
    fixture.runtime.tick().await;
    assert_eq!(fixture.infrastructure.sent(FILE_V4_ROUTE_FAILED_TYPE).len(), 1);
    fixture.runtime.finish(session_id, "failed", Some(REASON_ROUTE_FAILED), None);
    fixture.runtime.queue_route_failed(session_id, Some(current), REASON_ROUTE_FAILED, "terminal route").unwrap();
    fixture.runtime.queue_route_failed(Uuid::new_v4(), Some(current), REASON_ROUTE_FAILED, "missing session").unwrap();
    assert!(!fixture.runtime.inner.sessions.lock().unwrap()[&session_id].engine.has_pending());
    fixture.runtime.tick().await;
    assert_eq!(fixture.infrastructure.sent(FILE_V4_ROUTE_FAILED_TYPE).len(), 1);
}

#[tokio::test]
async fn a_new_sender_route_abandons_the_previous_tunnel() {
    let fixture = RuntimeFixture::new();
    let session_id = fixture.outbound().await;
    let previous = Uuid::new_v4();
    let previous_cancel = CancellationToken::new();
    {
        let mut sessions = fixture.runtime.inner.sessions.lock().unwrap();
        let session = sessions.get_mut(&session_id).unwrap();
        session.active_tunnel_id = Some(previous);
        session.active_tunnel_cancel = Some(previous_cancel.clone());
    }
    let replacement = Uuid::new_v4();
    fixture
        .runtime
        .process_control(
            &fixture.peer,
            session_id,
            FILE_V4_ROUTE_TYPE,
            serde_json::to_value(FileV4RoutePayload {
                session_id: session_id.to_string(),
                message_id: Uuid::new_v4().to_string(),
                kind: "tunnel".to_string(),
                tunnel_id: Some(replacement.to_string()),
                attempt: 1,
            })
            .unwrap(),
            None,
        )
        .await
        .unwrap();
    assert!(previous_cancel.is_cancelled());
    assert_eq!(
        fixture
            .runtime
            .inner
            .sessions
            .lock()
            .unwrap()
            .get(&session_id)
            .unwrap()
            .active_tunnel_id,
        Some(replacement)
    );
}

#[tokio::test]
async fn route_attempts_ignore_older_and_equal_routes_and_receipt_invalid_messages() {
    let fixture = RuntimeFixture::new();
    let session_id = fixture.outbound().await;
    let newest = Uuid::new_v4();
    fixture
        .runtime
        .process_control(
            &fixture.peer,
            session_id,
            FILE_V4_ROUTE_TYPE,
            json!({
                "sessionId": session_id,
                "messageId": Uuid::new_v4(),
                "kind": "tunnel",
                "tunnelId": newest,
                "attempt": 2,
            }),
            None,
        )
        .await
        .unwrap();

    for attempt in [1, 2] {
        fixture
            .runtime
            .process_control(
                &fixture.peer,
                session_id,
                FILE_V4_ROUTE_TYPE,
                json!({
                    "sessionId": session_id,
                    "messageId": Uuid::new_v4(),
                    "kind": "tunnel",
                    "tunnelId": Uuid::new_v4(),
                    "attempt": attempt,
                }),
                None,
            )
            .await
            .unwrap();
    }
    assert_eq!(
        fixture
            .runtime
            .inner
            .sessions
            .lock()
            .unwrap()
            .get(&session_id)
            .unwrap()
            .active_tunnel_id,
        Some(newest)
    );

    for invalid_attempt in [json!(0), json!(-1), json!(1.5), Value::Null] {
        let message_id = Uuid::new_v4();
        let mut payload = json!({
            "sessionId": session_id,
            "messageId": message_id,
            "kind": "tunnel",
            "tunnelId": Uuid::new_v4(),
        });
        if !invalid_attempt.is_null() {
            payload["attempt"] = invalid_attempt;
        }
        let result = fixture
            .runtime
            .handle(
                &fixture.peer,
                None,
                None,
                None,
                BusinessEnvelope {
                    message_type: FILE_V4_ROUTE_TYPE.to_string(),
                    payload,
                },
            )
            .await;
        assert!(result.is_err());
        assert!(fixture
            .infrastructure
            .sent(FILE_V4_RECEIPT_TYPE)
            .iter()
            .any(|receipt| receipt.message.payload["messageId"] == message_id.to_string()));
    }
}

#[tokio::test]
async fn superseded_route_uses_monotonic_exchange_deadline_across_wall_clock_jumps() {
    let fixture = RuntimeFixture::new();
    fixture
        .infrastructure
        .tunnel_never_pairs
        .store(true, Ordering::SeqCst);
    fixture
        .infrastructure
        .exchange_expires_in_millis
        .store(10_000, Ordering::SeqCst);
    let session_id = Uuid::new_v4();
    start_tunnel_download(&fixture, session_id).await;
    yield_until(|| {
        fixture
            .infrastructure
            .tunnel_connections
            .load(Ordering::SeqCst)
            == 1
    })
    .await;

    fixture.infrastructure.set_wall_now(86_400_000);
    fixture.infrastructure.advance(9_999);
    tokio::task::yield_now().await;
    assert_eq!(
        fixture
            .infrastructure
            .tunnel_cancellations
            .load(Ordering::SeqCst),
        0
    );
    fixture.infrastructure.set_wall_now(-86_400_000);
    fixture.infrastructure.advance(1);
    yield_until(|| {
        fixture
            .infrastructure
            .tunnel_cancellations
            .load(Ordering::SeqCst)
            == 1
    })
    .await;

    let (route_message_cleared, attempts) = {
        let sessions = fixture.runtime.inner.sessions.lock().unwrap();
        let session = sessions.get(&session_id).unwrap();
        (
            session.active_route_message_id.is_none(),
            session.route_selector.as_ref().unwrap().attempts(),
        )
    };
    assert!(route_message_cleared);
    assert_eq!(attempts, 1);
    assert!(!fixture.runtime.is_terminal_for_test(session_id));
}

#[tokio::test]
async fn quota_wait_does_not_consume_attempts_or_no_progress_time() {
    let fixture = RuntimeFixture::new();
    fixture
        .infrastructure
        .quota_failures_remaining
        .store(2, Ordering::SeqCst);
    fixture
        .infrastructure
        .tunnel_never_pairs
        .store(true, Ordering::SeqCst);
    let session_id = Uuid::new_v4();
    start_tunnel_download(&fixture, session_id).await;
    yield_until(|| {
        fixture
            .infrastructure
            .sleepers
            .lock()
            .unwrap()
            .iter()
            .any(|(deadline, _)| *deadline >= 2_000)
    })
    .await;
    fixture.infrastructure.advance(2_000);
    yield_until(|| {
        fixture
            .infrastructure
            .tunnel_allocations
            .load(Ordering::SeqCst)
            == 2
    })
    .await;
    fixture.infrastructure.advance(4_000);
    yield_until(|| {
        fixture
            .infrastructure
            .tunnel_connections
            .load(Ordering::SeqCst)
            == 1
    })
    .await;

    let sessions = fixture.runtime.inner.sessions.lock().unwrap();
    let selector = sessions
        .get(&session_id)
        .unwrap()
        .route_selector
        .as_ref()
        .unwrap();
    assert_eq!(selector.attempts(), 1);
    assert_eq!(
        selector.no_progress_remaining(65_999),
        Duration::from_millis(1)
    );
}

#[tokio::test]
async fn quota_wait_limit_fails_the_session_without_route_attempts() {
    let fixture = RuntimeFixture::new();
    fixture
        .infrastructure
        .quota_failures_remaining
        .store(100, Ordering::SeqCst);
    let session_id = Uuid::new_v4();
    start_tunnel_download(&fixture, session_id).await;
    {
        let mut sessions = fixture.runtime.inner.sessions.lock().unwrap();
        let session = sessions.get_mut(&session_id).unwrap();
        let accept_id = session
            .engine
            .pending_message(Lane::Ordered)
            .unwrap()
            .message_id;
        assert_eq!(
            session.engine.receive_receipt(accept_id, false, 0),
            ReceiptOutcome::Matched
        );
        assert!(!session.engine.has_pending());
    }

    yield_until(|| {
        fixture
            .infrastructure
            .tunnel_allocations
            .load(Ordering::SeqCst)
            == 1
    })
    .await;
    for _ in 0..20 {
        if fixture.record(session_id).error.as_deref() == Some(REASON_ROUTE_FAILED) {
            break;
        }
        fixture.infrastructure.advance(30_000);
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
    }
    assert_eq!(
        fixture.record(session_id).error.as_deref(),
        Some(REASON_ROUTE_FAILED)
    );
    let sessions = fixture.runtime.inner.sessions.lock().unwrap();
    assert_eq!(
        sessions
            .get(&session_id)
            .unwrap()
            .route_selector
            .as_ref()
            .unwrap()
            .attempts(),
        0
    );
}

#[tokio::test]
async fn sender_omits_lan_route_when_lan_service_is_stopped() {
    let fixture = RuntimeFixture::new();
    fixture
        .infrastructure
        .lan_service_stopped
        .store(true, Ordering::SeqCst);
    fixture
        .infrastructure
        .tunnel_available
        .store(true, Ordering::SeqCst);
    let session_id = fixture.outbound().await;
    let accept = serde_json::to_value(FileV4AcceptPayload {
        session_id: session_id.to_string(),
        message_id: Uuid::new_v4().to_string(),
        transfer_token: URL_SAFE_NO_PAD.encode([7_u8; 32]),
    })
    .unwrap();
    fixture
        .runtime
        .process_control(&fixture.peer, session_id, FILE_V4_ACCEPT_TYPE, accept, None)
        .await
        .unwrap();
    let ready = {
        let sessions = fixture.runtime.inner.sessions.lock().unwrap();
        sessions.get(&session_id).unwrap().advertised_routes.clone()
    };
    assert_eq!(ready, vec!["tunnel".to_string()]);
}
