use std::{
    collections::{HashMap, HashSet},
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use rand::{rngs::OsRng, RngCore};
use serde_json::{json, Value};
use tauri::AppHandle;
use tokio_util::sync::CancellationToken;
use uuid::{Uuid, Version};

use crate::{
    error::{AppError, AppResult},
    models::{FileOfferRequest, FileTransferRecord},
    network::{
        cloud::CloudConnectionManager,
        lan::LanManager,
        transport::TransportManager,
        tunnel::{AllocateTunnelRequest, TunnelAllocation, TunnelStream, TunnelTicket},
    },
    protocol::{
        BusinessEnvelope, FileV4AcceptPayload, FileV4OfferPayload, FileV4OfferSummary,
        FileV4ProgressPayload, FileV4ReadyPayload, FileV4ReasonPayload, FileV4ReceiptPayload, FileV4ResultPayload,
        FileV4RouteFailedPayload, FileV4RoutePayload, FileV4TopLevelSummary, FILE_V4_ACCEPT_TYPE,
        FILE_V4_CANCEL_TYPE, FILE_V4_OFFER_TYPE, FILE_V4_PROGRESS_TYPE, FILE_V4_READY_TYPE,
        FILE_V4_RECEIPT_TYPE,
        FILE_V4_REJECT_TYPE, FILE_V4_RESULT_TYPE, FILE_V4_ROUTE_FAILED_TYPE, FILE_V4_ROUTE_TYPE,
    },
    store::db::Database,
};

use super::backend::FileV4Dependencies;
use super::manifest::{validate_protocol_path, Manifest, ManifestError, MAX_MANIFEST_ENTRIES};
use super::{
    build_manifest, download_lan, download_tunnel_stream, unknown_session_disposition, DataRoute,
    DeliveryAction, DeliveryEngine, EntryKind, InboundDisposition, ManifestSource, OfferSummary,
    Phase, PublicationResult, ReceiptOutcome, ReceivedBytes, ReliableMessage, RouteAvailability, RouteFailure,
    RouteSelector, Side, StagingArea,
};
use crate::runtime::progress::calculate_bytes_per_second;

const OFFER_EXPIRY: Duration = Duration::from_secs(60);
const SENDER_IDLE_TIMEOUT_MS: i64 = 5 * 60 * 1000;
const SCHEDULER_INTERVAL: Duration = Duration::from_millis(200);
const PROGRESS_REPORT_INTERVAL_MS: i64 = 1_000;
const QUOTA_RETRY_DELAYS: [Duration; 5] = [
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(16),
    Duration::from_secs(30),
];
const MAX_QUOTA_WAIT: Duration = Duration::from_secs(5 * 60);
const REASON_CHECKSUM_MISMATCH: &str = "colink:transfer.checksum_mismatch.v1";
const REASON_DESTINATION_EXISTS: &str = "colink:transfer.destination_exists.v1";
const REASON_GENERIC: &str = "colink:transfer.generic.v1";
const REASON_INTERRUPTED: &str = "colink:transfer.interrupted.v1";
const REASON_MANIFEST_INVALID: &str = "colink:transfer.manifest_invalid.v1";
const REASON_NAME_CONFLICT: &str = "colink:transfer.name_conflict.v1";
const REASON_NO_ROUTE: &str = "colink:transfer.no_route.v1";
const REASON_OFFER_EXPIRED: &str = "colink:transfer.offer_expired.v1";
const REASON_PEER_UNREACHABLE: &str = "colink:transfer.peer_unreachable.v1";
const REASON_ROUTE_FAILED: &str = "colink:transfer.route_failed.v1";
const REASON_ROUTE_UNSUPPORTED: &str = "colink:transfer.route_unsupported.v1";
const REASON_SOURCE_CHANGED: &str = "colink:transfer.source_changed.v1";
const REASON_STORAGE_FULL: &str = "colink:transfer.storage_full.v1";
const REASON_USER_CANCELLED: &str = "colink:transfer.user_cancelled.v1";
const REASON_USER_REJECTED: &str = "colink:transfer.user_rejected.v1";
const REASON_WRITE_FAILED: &str = "colink:transfer.write_failed.v1";

#[derive(Clone)]
pub struct FileV4Runtime {
    inner: Arc<FileV4Inner>,
}

struct FileV4Inner {
    database: Database,
    dependencies: FileV4Dependencies,
    developer: crate::developer::DeveloperState,
    sessions: Mutex<HashMap<Uuid, Session>>,
}

struct Session {
    engine: DeliveryEngine,
    role: Side,
    summary: OfferSummary,
    record: FileTransferRecord,
    source: Option<ManifestSource>,
    transfer_token: Option<String>,
    certificate_fingerprint: Option<String>,
    advertised_routes: Vec<String>,
    destination: Option<PathBuf>,
    authorized_target: Option<PathBuf>,
    authorized_kind: Option<crate::protocol::FsUploadKind>,
    staging: Option<StagingArea>,
    route_selector: Option<RouteSelector>,
    active_tunnel_id: Option<Uuid>,
    active_tunnel_cancel: Option<CancellationToken>,
    paired_tunnel_id: Option<Uuid>,
    active_route_message_id: Option<Uuid>,
    next_route_attempt: u64,
    highest_route_attempt: u64,
    quota_wait: Duration,
    cancel: CancellationToken,
    last_activity_at: i64,
    publishing: bool,
    purpose: String,
    receive_started: bool,
    last_progress_at: i64,
    last_progress_bytes: i64,
    received_bytes: ReceivedBytes,
    last_reported_progress_at: i64,
    last_reported_progress_bytes: i64,
}

impl FileV4Runtime {
    pub fn new(
        app: AppHandle,
        database: Database,
        lan: LanManager,
        cloud: CloudConnectionManager,
        http: crate::network::http::HttpClient,
        transport: TransportManager,
        developer: crate::developer::DeveloperState,
    ) -> Self {
        let dependencies =
            FileV4Dependencies::production(app, database.clone(), lan, cloud, http, transport, developer.clone());
        Self::with_dependencies(database, dependencies, developer)
    }

    fn with_dependencies(
        database: Database,
        dependencies: FileV4Dependencies,
        developer: crate::developer::DeveloperState,
    ) -> Self {
        let runtime = Self {
            inner: Arc::new(FileV4Inner {
                database,
                dependencies,
                developer,
                sessions: Mutex::new(HashMap::new()),
            }),
        };
        runtime.start_scheduler();
        runtime
    }

    #[cfg(test)]
    pub(crate) fn new_for_test(database: Database, dependencies: FileV4Dependencies) -> Self {
        Self::with_dependencies(
            database,
            dependencies,
            crate::developer::DeveloperState::default(),
        )
    }

    #[cfg(test)]
    pub(crate) fn new_for_test_with_developer(
        database: Database,
        dependencies: FileV4Dependencies,
        developer: crate::developer::DeveloperState,
    ) -> Self {
        Self::with_dependencies(database, dependencies, developer)
    }

    pub async fn route_available(&self, device_id: &str) -> bool {
        let mode = self.inner.developer.file_route(device_id);
        (mode != crate::developer::FileRouteOverride::TunnelOnly && self.lan_available(device_id))
            || (mode != crate::developer::FileRouteOverride::LanOnly
                && self.tunnel_available().await)
    }

    pub async fn offer(
        &self,
        device_id: &str,
        selected: Vec<PathBuf>,
        correlation_id: Option<String>,
    ) -> AppResult<FileTransferRecord> {
        self.offer_with_session_id(Uuid::new_v4(), device_id, selected, correlation_id)
            .await
    }

    #[cfg(test)]
    pub(crate) async fn offer_for_test(
        &self,
        session_id: Uuid,
        device_id: &str,
        selected: Vec<PathBuf>,
        correlation_id: Option<String>,
    ) -> AppResult<FileTransferRecord> {
        self.offer_with_session_id(session_id, device_id, selected, correlation_id)
            .await
    }

    async fn offer_with_session_id(
        &self,
        session_id: Uuid,
        device_id: &str,
        selected: Vec<PathBuf>,
        correlation_id: Option<String>,
    ) -> AppResult<FileTransferRecord> {
        let source = tokio::task::spawn_blocking(move || build_manifest(&selected))
            .await
            .map_err(|_| {
                AppError::localized(
                    self.user_text(crate::i18n::TextKey::TransferSelectionUnreadable),
                )
            })?
            .map_err(|error| AppError::message(self.manifest_error_text(&error)))?;
        let now = self.now_millis();
        let monotonic_now = self.monotonic_millis();
        let display_name = display_name(&source.summary);
        let mut record = FileTransferRecord {
            file_id: session_id.to_string(),
            device_id: device_id.to_string(),
            direction: "outbound".to_string(),
            file_name: display_name,
            file_size: source.summary.total_bytes,
            transferred_bytes: 0,
            total_chunks: 0,
            status: "offered".to_string(),
            checksum: "none:none".to_string(),
            route: "pending".to_string(),
            temp_path: None,
            final_path: None,
            error: None,
            protocol: "v4".to_string(),
            item_count: source.summary.top_level_count as i64,
            file_count: source.summary.file_count as i64,
            dir_count: source.summary.dir_count as i64,
            top_level_names: source.summary.top_level.iter().take(32).map(|item| item.name.clone()).collect(),
            retry_count: 0,
            result_json: None,
            created_at: now,
            updated_at: now,
        };
        let mut engine = DeliveryEngine::new(session_id, device_id, Side::Sender, Phase::Offered);
        let offer = reliable_payload(
            FILE_V4_OFFER_TYPE,
            session_id,
            serde_json::to_value(FileV4OfferPayload {
                session_id: session_id.to_string(),
                message_id: String::new(),
                summary: protocol_summary(&source.summary),
            })?,
            correlation_id,
        )?;
        engine
            .queue(offer, monotonic_now)
            .map_err(AppError::message)?;
        record.retry_count = engine.retry_count() as i64;
        self.inner.database.save_transfer(&record)?;
        self.inner.sessions.lock().unwrap().insert(
            session_id,
            Session {
                engine,
                role: Side::Sender,
                summary: source.summary.clone(),
                record: record.clone(),
                source: Some(source),
                transfer_token: None,
                certificate_fingerprint: None,
                advertised_routes: Vec::new(),
                destination: None,
                authorized_target: None,
                authorized_kind: None,
                staging: None,
                route_selector: None,
                active_tunnel_id: None,
                active_tunnel_cancel: None,
                paired_tunnel_id: None,
                active_route_message_id: None,
                next_route_attempt: 1,
                highest_route_attempt: 0,
                quota_wait: Duration::ZERO,
                cancel: CancellationToken::new(),
                last_activity_at: monotonic_now,
                publishing: false,
                purpose: "transfer".to_string(),
                receive_started: false,
                last_progress_at: monotonic_now,
                last_progress_bytes: 0,
                received_bytes: ReceivedBytes::default(),
                last_reported_progress_at: monotonic_now,
                last_reported_progress_bytes: 0,
            },
        );
        self.emit_transfers();
        self.expire_offer(session_id);
        Ok(record)
    }

    pub async fn handle(
        &self,
        from: &str,
        correlation_id: Option<String>,
        authorized_upload: Option<crate::runtime::filesystem::FilesystemUploadDestination>,
        purpose: Option<String>,
        message: BusinessEnvelope,
    ) -> AppResult<()> {
        if message.message_type == FILE_V4_PROGRESS_TYPE {
            self.handle_progress(from, message.payload);
            return Ok(());
        }
        if message.message_type == FILE_V4_RECEIPT_TYPE {
            self.handle_receipt(from, message.payload).await;
            return Ok(());
        }
        let Some((session_id, message_id)) = message_ids(&message.payload) else {
            tracing::warn!(%from, message_type = %message.message_type, "ignored malformed file.v4 control message");
            return Ok(());
        };
        let known = self
            .inner
            .sessions
            .lock()
            .unwrap()
            .contains_key(&session_id);
        if unknown_session_disposition(known, &message.message_type)
            == InboundDisposition::UnknownSession
        {
            self.send_receipt(from, session_id, message_id, true).await;
            return Ok(());
        }
        if !known {
            if let Err(error) =
                self.create_incoming_offer(from, authorized_upload, purpose, &message.payload)
            {
                tracing::warn!(%from, %error, "ignored invalid file.v4 offer");
                return Ok(());
            }
        }
        let disposition = {
            let mut sessions = self.inner.sessions.lock().unwrap();
            let Some(session) = sessions.get_mut(&session_id) else {
                return Ok(());
            };
            session.last_activity_at = self.monotonic_millis();
            session.engine.receive_reliable(from, message_id)
        };
        match disposition {
            InboundDisposition::WrongPeer => return Ok(()),
            InboundDisposition::Duplicate => {
                self.send_receipt(from, session_id, message_id, false).await;
                return Ok(());
            }
            InboundDisposition::UnknownSession => {
                self.send_receipt(from, session_id, message_id, true).await;
                return Ok(());
            }
            InboundDisposition::Process => {}
        }

        if let Err(error) = self
            .process_control(
                from,
                session_id,
                &message.message_type,
                message.payload,
                correlation_id,
            )
            .await
        {
            tracing::warn!(%from, %session_id, %error, "file.v4 control processing failed");
            self.send_receipt(from, session_id, message_id, false).await;
            return Err(error);
        }
        self.send_receipt(from, session_id, message_id, false).await;
        Ok(())
    }

    fn handle_progress(&self, from: &str, payload: Value) {
        let Ok(progress) = serde_json::from_value::<FileV4ProgressPayload>(payload) else {
            return;
        };
        let Ok(session_id) = parse_v4_uuid(&progress.session_id) else {
            return;
        };
        if progress.received_bytes < 0 {
            return;
        }
        let mut sessions = self.inner.sessions.lock().unwrap();
        let Some(session) = sessions.get_mut(&session_id) else {
            return;
        };
        if session.role != Side::Sender
            || session.engine.peer_device_id != from
            || session.engine.phase != Phase::Serving
        {
            return;
        }
        let now = self.monotonic_millis();
        session.last_activity_at = now;
        let bytes = progress.received_bytes.min(session.summary.total_bytes.max(0));
        if bytes <= session.record.transferred_bytes {
            return;
        }
        session.record.transferred_bytes = bytes;
        session.record.status = "transferring".to_string();
        let bytes_per_second = calculate_bytes_per_second(
            bytes.saturating_sub(session.last_progress_bytes),
            now.saturating_sub(session.last_progress_at),
        );
        session.last_progress_at = now;
        session.last_progress_bytes = bytes;
        session.record.updated_at = self.now_millis();
        let record = session.record.clone();
        let _ = self.inner.database.save_transfer(&record);
        drop(sessions);
        self.emit_progress(&record, bytes_per_second);
    }

    pub fn pending_offers(&self) -> Vec<FileOfferRequest> {
        self.inner
            .sessions
            .lock()
            .unwrap()
            .values()
            .filter(|session| {
                session.role == Side::Receiver && session.engine.phase == Phase::Pending
            })
            .map(|session| FileOfferRequest {
                session_id: session.engine.session_id.to_string(),
                device_id: session.engine.peer_device_id.clone(),
                device_name: self
                    .inner
                    .dependencies
                    .events
                    .device_name(&session.engine.peer_device_id),
                file_name: session.record.file_name.clone(),
                file_size: session.summary.total_bytes,
                purpose: session.purpose.clone(),
                protocol: "v4".to_string(),
                item_count: session.summary.top_level_count as i64,
                file_count: session.summary.file_count as i64,
                dir_count: session.summary.dir_count as i64,
                top_level_names: session.record.top_level_names.clone(),
                skipped_count: session.summary.skipped_count as i64,
            })
            .collect()
    }

    fn reject_offer(
        &self,
        session_id: Uuid,
        status: &str,
        reason: &str,
        message: &str,
    ) -> AppResult<()> {
        self.queue_reason(session_id, FILE_V4_REJECT_TYPE, reason, message)?;
        self.finish_preserving(
            session_id,
            status,
            Some(reason),
            None,
            FILE_V4_REJECT_TYPE,
        );
        self.emit_offer_ended(session_id);
        self.emit_transfers();
        Ok(())
    }

    pub async fn respond(
        &self,
        session_id: &str,
        accepted: bool,
        destination: Option<&str>,
    ) -> AppResult<bool> {
        let Ok(session_id) = Uuid::parse_str(session_id) else {
            return Ok(false);
        };
        let (peer, summary, is_pending) = {
            let sessions = self.inner.sessions.lock().unwrap();
            let Some(session) = sessions.get(&session_id) else {
                return Ok(false);
            };
            (
                session.engine.peer_device_id.clone(),
                session.summary.clone(),
                session.role == Side::Receiver && session.engine.phase == Phase::Pending,
            )
        };
        if !is_pending {
            return Ok(true);
        }
        if !accepted {
            self.reject_offer(
                session_id,
                "rejected",
                REASON_USER_REJECTED,
                "User rejected the transfer",
            )?;
            return Ok(true);
        }
        let settings = self.inner.database.load_settings()?.ok_or_else(|| {
            AppError::localized(self.user_text(crate::i18n::TextKey::SettingsNotInitialized))
        })?;
        let destination = match destination {
            Some(path) => crate::service::validate_receive_directory(path, &settings.language)?,
            None => crate::service::validate_receive_directory(
                &settings.download_path,
                &settings.language,
            )?,
        };
        let available = fs2::available_space(&destination).unwrap_or_default();
        if available < summary.total_bytes.max(0) as u64 {
            self.queue_reason(
                session_id,
                FILE_V4_REJECT_TYPE,
                REASON_STORAGE_FULL,
                "Not enough storage for the transfer",
            )?;
            self.finish_preserving(
                session_id,
                "failed",
                Some(REASON_STORAGE_FULL),
                None,
                FILE_V4_REJECT_TYPE,
            );
            self.emit_offer_ended(session_id);
            return Ok(true);
        }
        let token = transfer_token();
        let payload = serde_json::to_value(FileV4AcceptPayload {
            session_id: session_id.to_string(),
            message_id: String::new(),
            transfer_token: token.clone(),
        })?;
        let receive_started = {
            let mut sessions = self.inner.sessions.lock().unwrap();
            let Some(session) = sessions.get_mut(&session_id) else {
                return Ok(false);
            };
            session.transfer_token = Some(token);
            session.destination = Some(destination);
            session.engine.set_phase(Phase::Waiting);
            session.record.status = "waiting".to_string();
            session.record.updated_at = self.now_millis();
            queue(
                session,
                FILE_V4_ACCEPT_TYPE,
                payload,
                None,
                self.monotonic_millis(),
            )?;
            self.inner.database.save_transfer(&session.record)?;
            if !session.receive_started {
                session.receive_started = true;
                Some(session.record.clone())
            } else {
                None
            }
        };
        if let Some(record) = receive_started {
            self.inner.dependencies.events.receive_started(&record);
        }
        self.emit_offer_ended(session_id);
        tracing::info!(%peer, %session_id, "file.v4 offer accepted");
        self.emit_transfers();
        Ok(true)
    }

    #[cfg(test)]
    pub(crate) fn is_terminal_for_test(&self, session_id: Uuid) -> bool {
        self.inner
            .sessions
            .lock()
            .unwrap()
            .get(&session_id)
            .is_some_and(|session| session.engine.phase == Phase::Terminal)
    }

    pub fn cancel(&self, session_id: &str) -> AppResult<bool> {
        let Ok(session_id) = Uuid::parse_str(session_id) else {
            return Ok(false);
        };
        let cancel_ignored = self
            .inner
            .sessions
            .lock()
            .unwrap()
            .get(&session_id)
            .is_some_and(cancel_is_ignored);
        if cancel_ignored {
            return Ok(true);
        }
        if !self
            .inner
            .sessions
            .lock()
            .unwrap()
            .contains_key(&session_id)
        {
            return Ok(false);
        }
        self.queue_reason(
            session_id,
            FILE_V4_CANCEL_TYPE,
            REASON_USER_CANCELLED,
            "User cancelled the transfer",
        )?;
        self.finish_preserving(
            session_id,
            "cancelled",
            Some(REASON_USER_CANCELLED),
            None,
            FILE_V4_CANCEL_TYPE,
        );
        Ok(true)
    }

    async fn process_control(
        &self,
        from: &str,
        session_id: Uuid,
        message_type: &str,
        payload: Value,
        _correlation_id: Option<String>,
    ) -> AppResult<()> {
        match message_type {
            FILE_V4_OFFER_TYPE => {
                let _ = serde_json::from_value::<FileV4OfferPayload>(payload)?;
                let authorized_target = self
                    .inner
                    .sessions
                    .lock()
                    .unwrap()
                    .get(&session_id)
                    .and_then(|session| session.authorized_target.clone());
                if let Some(target) = authorized_target {
                    let matches_kind = {
                        let sessions = self.inner.sessions.lock().unwrap();
                        let session = &sessions[&session_id];
                        let expected = match session.authorized_kind {
                            Some(crate::protocol::FsUploadKind::Directory) => EntryKind::Dir,
                            _ => EntryKind::File,
                        };
                        session.summary.top_level_count == 1
                            && session.summary.top_level.len() == 1
                            && session.summary.top_level[0].kind == expected
                    };
                    if !matches_kind {
                        self.reject_offer(session_id, "rejected", REASON_GENERIC, "Upload kind does not match authorization")?;
                        return Ok(());
                    }
                    let Some(parent) = target.parent() else {
                        self.reject_offer(
                            session_id,
                            "failed",
                            REASON_WRITE_FAILED,
                            "The destination is not writable",
                        )?;
                        return Err(AppError::message("authorized upload path has no parent"));
                    };
                    if let Err(error) = self
                        .respond(session_id.to_string().as_str(), true, parent.to_str())
                        .await
                    {
                        self.reject_offer(
                            session_id,
                            "failed",
                            REASON_WRITE_FAILED,
                            "The destination is not writable",
                        )?;
                        return Err(error);
                    }
                } else {
                    let filesystem_download = self
                        .inner
                        .sessions
                        .lock()
                        .unwrap()
                        .get(&session_id)
                        .is_some_and(|session| session.purpose == "filesystemDownload");
                    let setting_auto_accept = self
                        .inner
                        .database
                        .load_settings()?
                        .is_some_and(|settings| settings.auto_accept_file_offers);
                    if filesystem_download {
                        if let Err(error) = self.respond(&session_id.to_string(), true, None).await
                        {
                            self.reject_offer(
                                session_id,
                                "failed",
                                REASON_WRITE_FAILED,
                                "The destination is not writable",
                            )?;
                            return Err(error);
                        }
                        return Ok(());
                    }
                    if setting_auto_accept
                        && self
                            .respond(&session_id.to_string(), true, None)
                            .await
                            .is_ok()
                    {
                        return Ok(());
                    }
                    let request = self
                        .pending_offers()
                        .into_iter()
                        .find(|request| request.session_id == session_id.to_string());
                    if let Some(request) = request {
                        self.emit_offer_requested(request);
                    }
                }
            }
            FILE_V4_ACCEPT_TYPE => {
                let accept = serde_json::from_value::<FileV4AcceptPayload>(payload)?;
                validate_transfer_token(&accept.transfer_token)?;
                let tunnel_available = self.tunnel_available().await;
                let lan_running = self.inner.dependencies.lan.is_service_running();
                let (source, routes) = {
                    let sessions = self.inner.sessions.lock().unwrap();
                    let Some(session) = sessions.get(&session_id) else {
                        return Ok(());
                    };
                    if session.role != Side::Sender || session.engine.phase != Phase::Offered {
                        return Ok(());
                    }
                    let Some(source) = session.source.clone() else {
                        return Ok(());
                    };
                    let mode = self
                        .inner
                        .developer
                        .file_route(&session.engine.peer_device_id);
                    let mut routes = Vec::new();
                    if mode != crate::developer::FileRouteOverride::TunnelOnly && lan_running {
                        routes.push("lan".to_string());
                    }
                    if mode != crate::developer::FileRouteOverride::LanOnly && tunnel_available {
                        routes.push("tunnel".to_string());
                    }
                    (source, routes)
                };
                let activity_runtime = self.clone();
                let fingerprint = match self.register_data_plane(
                    &session_id.to_string(),
                    &accept.transfer_token,
                    source,
                    Arc::new(move |_| activity_runtime.update_sender_activity(session_id)),
                ) {
                    Ok(fingerprint) => fingerprint,
                    Err(_) => {
                        self.queue_reason(
                            session_id,
                            FILE_V4_CANCEL_TYPE,
                            REASON_NO_ROUTE,
                            "Data plane TLS is unavailable",
                        )?;
                        self.finish_preserving(
                            session_id,
                            "failed",
                            Some(REASON_NO_ROUTE),
                            None,
                            FILE_V4_CANCEL_TYPE,
                        );
                        return Ok(());
                    }
                };
                let ready = serde_json::to_value(FileV4ReadyPayload {
                    session_id: session_id.to_string(),
                    message_id: String::new(),
                    cert_fingerprint: fingerprint.clone(),
                    routes: routes.clone(),
                })?;
                let mut sessions = self.inner.sessions.lock().unwrap();
                let Some(session) = sessions.get_mut(&session_id) else {
                    return Ok(());
                };
                session.transfer_token = Some(accept.transfer_token);
                session.certificate_fingerprint = Some(fingerprint);
                session.advertised_routes = routes;
                session.engine.set_phase(Phase::Serving);
                session.record.status = "serving".to_string();
                session.record.updated_at = self.now_millis();
                queue(
                    session,
                    FILE_V4_READY_TYPE,
                    ready,
                    None,
                    self.monotonic_millis(),
                )?;
                self.inner.database.save_transfer(&session.record)?;
                self.emit_transfers();
            }
            FILE_V4_REJECT_TYPE => {
                let reject = serde_json::from_value::<FileV4ReasonPayload>(payload)?;
                let reason = normalize_reason(&reject.reason);
                self.finish(session_id, "rejected", Some(reason), Some(&reject.message));
            }
            FILE_V4_READY_TYPE => {
                let ready = serde_json::from_value::<FileV4ReadyPayload>(payload)?;
                crate::network::tls::CertificateFingerprint::parse_sha256(&ready.cert_fingerprint)
                    .map_err(|_| AppError::message("invalid file.v4 certificate fingerprint"))?;
                let tunnel_available = self.tunnel_available().await;
                let lan_available = self.lan_available(from);
                {
                    let mut sessions = self.inner.sessions.lock().unwrap();
                    let Some(session) = sessions.get_mut(&session_id) else {
                        return Ok(());
                    };
                    if session.role != Side::Receiver || session.engine.phase != Phase::Waiting {
                        return Ok(());
                    }
                    session.certificate_fingerprint = Some(ready.cert_fingerprint);
                    session.advertised_routes = ready.routes;
                    let mode = self.inner.developer.file_route(from);
                    session.route_selector = Some(RouteSelector::new(
                        RouteAvailability {
                            lan: mode != crate::developer::FileRouteOverride::TunnelOnly
                                && session.advertised_routes.iter().any(|route| route == "lan")
                                && lan_available,
                            tunnel: mode != crate::developer::FileRouteOverride::LanOnly
                                && tunnel_available
                                && session
                                    .advertised_routes
                                    .iter()
                                    .any(|route| route == "tunnel"),
                        },
                        self.monotonic_millis(),
                    ));
                }
                let runtime = self.clone();
                tokio::spawn(async move { runtime.download_session(session_id).await });
            }
            FILE_V4_ROUTE_TYPE => {
                let route = serde_json::from_value::<FileV4RoutePayload>(payload)?;
                if route.attempt == 0 {
                    return Err(AppError::message("file.v4 route attempt must be positive"));
                }
                let should_process = {
                    let mut sessions = self.inner.sessions.lock().unwrap();
                    let Some(session) = sessions.get_mut(&session_id) else {
                        return Ok(());
                    };
                    if route.attempt <= session.highest_route_attempt {
                        false
                    } else {
                        session.highest_route_attempt = route.attempt;
                        true
                    }
                };
                if !should_process {
                    return Ok(());
                }
                if route.kind != "tunnel" {
                    self.queue_route_failed(
                        session_id,
                        None,
                        REASON_ROUTE_UNSUPPORTED,
                        "Unsupported data route",
                    )?;
                    return Ok(());
                }
                let tunnel_id = route
                    .tunnel_id
                    .as_deref()
                    .map(parse_v4_uuid)
                    .transpose()?
                    .ok_or_else(|| AppError::message("invalid tunnel route"))?;
                let (route_cancel, session_cancel, abandoned) = {
                    let mut sessions = self.inner.sessions.lock().unwrap();
                    let Some(session) = sessions.get_mut(&session_id) else {
                        return Ok(());
                    };
                    if let Some(cancel) = session.active_tunnel_cancel.take() {
                        cancel.cancel();
                    }
                    let abandoned = session.active_tunnel_id.filter(|previous| {
                        *previous != tunnel_id && session.paired_tunnel_id != Some(*previous)
                    });
                    let route_cancel = CancellationToken::new();
                    session.active_tunnel_id = Some(tunnel_id);
                    session.paired_tunnel_id = None;
                    session.active_tunnel_cancel = Some(route_cancel.clone());
                    (route_cancel, session.cancel.clone(), abandoned)
                };
                if let Some(abandoned) = abandoned {
                    let runtime = self.clone();
                    tokio::spawn(async move { runtime.cancel_tunnel_best_effort(abandoned).await });
                }
                let runtime = self.clone();
                tokio::spawn(async move {
                    if let Err(error) = runtime
                        .serve_tunnel(session_id, tunnel_id, route_cancel, session_cancel)
                        .await
                    {
                        tracing::warn!(%session_id, %tunnel_id, %error, "file.v4 tunnel server failed");
                        let _ = runtime.queue_route_failed(
                            session_id,
                            Some(tunnel_id),
                            REASON_ROUTE_FAILED,
                            "Tunnel route failed",
                        );
                    }
                });
            }
            FILE_V4_ROUTE_FAILED_TYPE => {
                let failed = serde_json::from_value::<FileV4RouteFailedPayload>(payload)?;
                let failed_id = failed
                    .tunnel_id
                    .as_deref()
                    .and_then(|value| Uuid::parse_str(value).ok());
                let current_failed = {
                    let mut sessions = self.inner.sessions.lock().unwrap();
                    let Some(session) = sessions.get_mut(&session_id) else {
                        return Ok(());
                    };
                    if session.active_tunnel_id.is_some() && session.active_tunnel_id == failed_id {
                        if let Some(cancel) = session.active_tunnel_cancel.take() {
                            cancel.cancel();
                        }
                        true
                    } else {
                        false
                    }
                };
                if current_failed {
                    tracing::warn!(%session_id, reason = %failed.reason, "current file.v4 tunnel failed at sender");
                }
            }
            FILE_V4_CANCEL_TYPE => {
                let cancel = serde_json::from_value::<FileV4ReasonPayload>(payload)?;
                let cancel_ignored = self
                    .inner
                    .sessions
                    .lock()
                    .unwrap()
                    .get(&session_id)
                    .is_some_and(cancel_is_ignored);
                if !cancel_ignored {
                    let reason = normalize_reason(&cancel.reason);
                    self.finish(session_id, "cancelled", Some(reason), Some(&cancel.message));
                }
            }
            FILE_V4_RESULT_TYPE => {
                let mut result = serde_json::from_value::<FileV4ResultPayload>(payload)?;
                if let Some(reason) = result.reason.as_mut() {
                    *reason = normalize_reason(reason).to_string();
                }
                for failure in &mut result.failures {
                    failure.reason = normalize_reason(&failure.reason).to_string();
                }
                let valid = {
                    let sessions = self.inner.sessions.lock().unwrap();
                    let Some(session) = sessions.get(&session_id) else {
                        return Ok(());
                    };
                    validate_result(
                        &result,
                        &session.summary,
                        session.source.as_ref().map(|source| &source.manifest),
                    )
                };
                if !valid {
                    self.finish(
                        session_id,
                        "failed",
                        Some(REASON_GENERIC),
                        Some("The peer returned an invalid transfer result"),
                    );
                    return Ok(());
                }
                let status = match result.outcome.as_str() {
                    "success" => "completed",
                    "partial" => "partial",
                    _ => "failed",
                };
                self.finish(
                    session_id,
                    status,
                    result.reason.as_deref(),
                    result.message.as_deref(),
                );
                if let Some(session) = self.inner.sessions.lock().unwrap().get_mut(&session_id) {
                    session.record.result_json = serde_json::to_string(&result).ok();
                    let _ = self.inner.database.save_transfer(&session.record);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn create_incoming_offer(
        &self,
        from: &str,
        authorized_upload: Option<crate::runtime::filesystem::FilesystemUploadDestination>,
        purpose: Option<String>,
        payload: &Value,
    ) -> AppResult<()> {
        let offer = serde_json::from_value::<FileV4OfferPayload>(payload.clone())?;
        let session_id = parse_v4_uuid(&offer.session_id)?;
        parse_v4_uuid(&offer.message_id)?;
        let summary = manifest_summary(&offer.summary)?;
        let now = self.now_millis();
        let monotonic_now = self.monotonic_millis();
        let record = FileTransferRecord {
            file_id: session_id.to_string(),
            device_id: from.to_string(),
            direction: "inbound".to_string(),
            file_name: display_name(&summary),
            file_size: summary.total_bytes,
            transferred_bytes: 0,
            total_chunks: 0,
            status: "pending".to_string(),
            checksum: "none:none".to_string(),
            route: "pending".to_string(),
            temp_path: None,
            final_path: None,
            error: None,
            protocol: "v4".to_string(),
            item_count: summary.top_level_count as i64,
            file_count: summary.file_count as i64,
            dir_count: summary.dir_count as i64,
            top_level_names: summary.top_level.iter().take(32).map(|item| item.name.clone()).collect(),
            retry_count: 0,
            result_json: None,
            created_at: now,
            updated_at: now,
        };
        self.inner.database.save_transfer(&record)?;
        self.inner.sessions.lock().unwrap().insert(
            session_id,
            Session {
                engine: DeliveryEngine::new(session_id, from, Side::Receiver, Phase::Pending),
                role: Side::Receiver,
                summary,
                record,
                source: None,
                transfer_token: None,
                certificate_fingerprint: None,
                advertised_routes: Vec::new(),
                destination: None,
                authorized_kind: authorized_upload.as_ref().map(|upload| upload.kind),
                authorized_target: authorized_upload.map(|upload| upload.target),
                staging: None,
                route_selector: None,
                active_tunnel_id: None,
                active_tunnel_cancel: None,
                paired_tunnel_id: None,
                active_route_message_id: None,
                next_route_attempt: 1,
                highest_route_attempt: 0,
                quota_wait: Duration::ZERO,
                cancel: CancellationToken::new(),
                last_activity_at: monotonic_now,
                publishing: false,
                purpose: purpose.unwrap_or_else(|| "transfer".to_string()),
                receive_started: false,
                last_progress_at: monotonic_now,
                last_progress_bytes: 0,
                received_bytes: ReceivedBytes::default(),
                last_reported_progress_at: monotonic_now,
                last_reported_progress_bytes: 0,
            },
        );
        self.emit_transfers();
        self.expire_offer(session_id);
        Ok(())
    }

    async fn handle_receipt(&self, from: &str, payload: Value) {
        let Ok(receipt) = serde_json::from_value::<FileV4ReceiptPayload>(payload) else {
            return;
        };
        let (Ok(session_id), Ok(message_id)) = (
            parse_v4_uuid(&receipt.session_id),
            parse_v4_uuid(&receipt.message_id),
        ) else {
            return;
        };
        let (outcome, finalized) = {
            let mut sessions = self.inner.sessions.lock().unwrap();
            let Some(session) = sessions.get_mut(&session_id) else {
                return;
            };
            if session.engine.peer_device_id != from {
                return;
            }
            let terminal_receipt =
                session.engine.pending_message_type(message_id) == Some(FILE_V4_RESULT_TYPE);
            let outcome = session.engine.receive_receipt(
                message_id,
                receipt.unknown_session,
                self.monotonic_millis(),
            );
            if outcome == ReceiptOutcome::UnknownSession && session.engine.phase == Phase::Terminal {
                return;
            }
            let finalized = outcome == ReceiptOutcome::Matched
                && session.engine.phase == Phase::Finalizing
                && terminal_receipt;
            if finalized {
                session.engine.make_terminal(self.monotonic_millis());
            }
            (outcome, finalized)
        };
        if finalized {
            self.emit_transfers();
        }
        if outcome == ReceiptOutcome::UnknownSession && !self.finalize_receiver_result(session_id) {
            self.finish(session_id, "failed", Some(REASON_INTERRUPTED), None);
        }
    }

    fn finalize_receiver_result(&self, session_id: Uuid) -> bool {
        let mut sessions = self.inner.sessions.lock().unwrap();
        let Some(session) = sessions.get_mut(&session_id) else {
            return false;
        };
        if session.role != Side::Receiver
            || !matches!(session.engine.phase, Phase::Finalizing | Phase::Terminal)
            || session.record.result_json.is_none()
        {
            return false;
        }
        if session.engine.phase != Phase::Terminal {
            session.engine.make_terminal(self.monotonic_millis());
        }
        // Publication already persisted the outcome and sent receive_finished.
        true
    }

    async fn send_receipt(
        &self,
        peer: &str,
        session_id: Uuid,
        message_id: Uuid,
        unknown_session: bool,
    ) {
        let Ok(receipt) = BusinessEnvelope::from_payload(
            FILE_V4_RECEIPT_TYPE,
            FileV4ReceiptPayload {
                session_id: session_id.to_string(),
                message_id: message_id.to_string(),
                unknown_session,
            },
        ) else {
            return;
        };
        if let Err(error) = self.send_control(peer, receipt, None, None).await {
            tracing::debug!(%peer, %error, "file.v4 receipt send failed");
        }
    }

    async fn download_session(&self, session_id: Uuid) {
        let route_context = self
            .inner
            .sessions
            .lock()
            .unwrap()
            .get(&session_id)
            .map(|session| {
                (
                    session.engine.peer_device_id.clone(),
                    session.advertised_routes.clone(),
                )
            });
        let Some((peer, advertised_routes)) = route_context else {
            return;
        };
        let availability = self
            .route_availability(&peer, &advertised_routes)
            .await;
        let mut next_route = {
            let mut sessions = self.inner.sessions.lock().unwrap();
            let Some(session) = sessions.get_mut(&session_id) else {
                return;
            };
            match session.route_selector.as_mut().and_then(|selector| {
                selector.update_availability(availability);
                selector.select(self.monotonic_millis()).ok()
            })
            {
                Some(route) => route,
                None => {
                    drop(sessions);
                    self.complete_failed(session_id, REASON_NO_ROUTE, "No data route is available");
                    return;
                }
            }
        };
        loop {
            let (
                peer,
                summary,
                destination,
                authorized_target,
                token,
                fingerprint,
                staging,
                received_bytes,
                cancel,
            ) = {
                let mut sessions = self.inner.sessions.lock().unwrap();
                let Some(session) = sessions.get_mut(&session_id) else {
                    return;
                };
                session.engine.set_phase(match next_route {
                    DataRoute::Lan => Phase::ConnectingLan,
                    DataRoute::Tunnel => Phase::ConnectingTunnel,
                });
                session.record.status = match next_route {
                    DataRoute::Lan => "connectingLan".to_string(),
                    DataRoute::Tunnel => "connectingTunnel".to_string(),
                };
                session.record.route = match next_route {
                    DataRoute::Lan => "lan".to_string(),
                    DataRoute::Tunnel => "tunnel".to_string(),
                };
                session.record.updated_at = self.now_millis();
                let _ = self.inner.database.save_transfer(&session.record);
                let (Some(destination), Some(token), Some(fingerprint)) = (
                    session.destination.clone(),
                    session.transfer_token.clone(),
                    session.certificate_fingerprint.clone(),
                ) else {
                    return;
                };
                (
                    session.engine.peer_device_id.clone(),
                    session.summary.clone(),
                    destination,
                    session.authorized_target.clone(),
                    token,
                    fingerprint,
                    session.staging.take(),
                    session.received_bytes.clone(),
                    session.cancel.clone(),
                )
            };
            self.emit_transfers();
            let progress_runtime = self.clone();
            let progress = Arc::new(move |bytes: i64| {
                progress_runtime.update_progress(session_id, bytes);
            });
            let attempt_route = next_route;
            let attempt_future = async {
                match attempt_route {
                    DataRoute::Lan => {
                        let endpoint = self.peer_endpoint(&peer);
                        match endpoint {
                            Some(address) => {
                                download_lan(
                                    address,
                                    &fingerprint,
                                    session_id,
                                    &token,
                                    &summary,
                                    &destination,
                                    authorized_target.as_deref(),
                                    staging,
                                    received_bytes.clone(),
                                    progress,
                                    self.inner
                                        .developer
                                        .data_controller(crate::developer::DataRouteKind::Lan),
                                )
                                .await
                            }
                            None => Err(super::DownloadAttemptError {
                                reconnect: false,
                                message: "LAN endpoint is unavailable".to_string(),
                                reason: None,
                                tunnel_retryable: None,
                                staging,
                            }),
                        }
                    }
                    DataRoute::Tunnel => {
                        self.download_tunnel(
                            session_id,
                            &peer,
                            &fingerprint,
                            &token,
                            &summary,
                            &destination,
                            authorized_target.as_deref(),
                            staging,
                            received_bytes.clone(),
                            progress,
                        )
                        .await
                    }
                }
            };
            tokio::pin!(attempt_future);
            let attempt = tokio::select! {
                biased;
                _ = cancel.cancelled() => return,
                result = &mut attempt_future => result,
            };
            match attempt {
                Ok(staging) => {
                    if cancel.is_cancelled() {
                        return;
                    }
                    self.publish_and_result(session_id, staging);
                    return;
                }
                Err(error) => {
                    if error.reconnect {
                        let mut sessions = self.inner.sessions.lock().unwrap();
                        let Some(session) = sessions.get_mut(&session_id) else {
                            return;
                        };
                        session.staging = error.staging;
                        // A local entry failure requires a fresh connection, not a route attempt.
                        // Keep next_route and the selector unchanged; a failed reconnect will
                        // return a normal route error on the next iteration.
                        continue;
                    }
                    let retryable = error.tunnel_retryable.unwrap_or(true);
                    tracing::warn!(
                        %session_id,
                        route = ?next_route,
                        retryable,
                        message = %error.message,
                        "file.v4 route failed"
                    );
                    if let Some(reason) = error.reason {
                        let staging = error.staging;
                        if let Some(mut staging) = staging {
                            staging.mark_incomplete_files_failed(reason);
                            self.publish_and_result_with_reason(session_id, staging, Some(reason));
                        } else {
                            self.complete_failed(session_id, reason, &error.message);
                        }
                        return;
                    }
                    let advertised_routes = self
                        .inner
                        .sessions
                        .lock()
                        .unwrap()
                        .get(&session_id)
                        .map(|session| session.advertised_routes.clone())
                        .unwrap_or_default();
                    let availability = self.route_availability(&peer, &advertised_routes).await;
                    let failure = {
                        let mut sessions = self.inner.sessions.lock().unwrap();
                        let Some(session) = sessions.get_mut(&session_id) else {
                            return;
                        };
                        session.staging = error.staging;
                        session.record.temp_path = session
                            .staging
                            .as_ref()
                            .map(|area| area.root().to_string_lossy().to_string());
                        session.record.updated_at = self.now_millis();
                        let _ = self.inner.database.save_transfer(&session.record);
                        session
                            .route_selector
                            .as_mut()
                            .map(|selector| {
                                selector.update_availability(availability);
                                if next_route == DataRoute::Tunnel && !retryable {
                                    selector.disable_tunnel();
                                }
                                selector.failed(next_route, self.monotonic_millis())
                            })
                            .unwrap_or(RouteFailure::Exhausted)
                    };
                    match failure {
                        RouteFailure::Retry { delay, .. } => {
                            if !delay.is_zero() {
                                tokio::select! {
                                    biased;
                                    _ = cancel.cancelled() => return,
                                    _ = self.sleep(delay) => {}
                                }
                            }
                            let advertised_routes = self
                                .inner
                                .sessions
                                .lock()
                                .unwrap()
                                .get(&session_id)
                                .map(|session| session.advertised_routes.clone())
                                .unwrap_or_default();
                            let availability =
                                self.route_availability(&peer, &advertised_routes).await;
                            let selected = self
                                .inner
                                .sessions
                                .lock()
                                .unwrap()
                                .get_mut(&session_id)
                                .and_then(|session| {
                                    session.route_selector.as_mut().and_then(|selector| {
                                        selector.update_availability(availability);
                                        selector.select(self.monotonic_millis()).ok()
                                    })
                                });
                            match selected {
                                Some(selected) => {
                                    next_route = selected;
                                }
                                None => {
                                    self.finish_route_exhausted(session_id);
                                    return;
                                }
                            }
                        }
                        RouteFailure::Exhausted => {
                            self.finish_route_exhausted(session_id);
                            return;
                        }
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn download_tunnel(
        &self,
        session_id: Uuid,
        peer: &str,
        fingerprint: &str,
        token: &str,
        summary: &OfferSummary,
        destination: &Path,
        authorized_target: Option<&Path>,
        staging: Option<StagingArea>,
        received_bytes: ReceivedBytes,
        progress: super::ProgressCallback,
    ) -> Result<StagingArea, super::DownloadAttemptError> {
        let peer_id = match Uuid::parse_str(peer) {
            Ok(id) => id,
            Err(_) => {
                return Err(super::DownloadAttemptError {
                    reconnect: false,
                    message: "peer device id is invalid".to_string(),
                    reason: None,
                    tunnel_retryable: None,
                    staging,
                })
            }
        };
        let mut quota_retry = 0_usize;
        let mut quota_deferred = false;
        let (allocation, exchange_deadline) = loop {
            let setup_budget = self
                .inner
                .sessions
                .lock()
                .unwrap()
                .get(&session_id)
                .and_then(|session| session.route_selector.as_ref())
                .map(|selector| selector.no_progress_remaining(self.monotonic_millis()))
                .unwrap_or(Duration::ZERO);
            if setup_budget.is_zero() {
                return Err(super::DownloadAttemptError {
                    reconnect: false,
                    message: "tunnel allocation exceeded the recovery budget".to_string(),
                    reason: None,
                    tunnel_retryable: None,
                    staging,
                });
            }
            let request = AllocateTunnelRequest {
                peer_device_id: peer_id,
                request_id: Uuid::new_v4(),
            };
            let result = tokio::select! {
                _ = self.sleep(setup_budget) => Err(AppError::message(
                    "tunnel allocation made no progress before the recovery deadline",
                )),
                result = self.allocate_tunnel(&request) => result,
            };
            match result {
                Ok(allocation) => {
                    let received_at = self.monotonic_millis();
                    let exchange_deadline = received_at.saturating_add(
                        i64::try_from(allocation.exchange_expires_in.as_millis())
                            .unwrap_or(i64::MAX),
                    );
                    if quota_deferred {
                        if let Some(selector) = self
                            .inner
                            .sessions
                            .lock()
                            .unwrap()
                            .get_mut(&session_id)
                            .and_then(|session| session.route_selector.as_mut())
                        {
                            selector.resume_after_quota_wait();
                        }
                    }
                    break (allocation, exchange_deadline);
                }
                Err(AppError::Tunnel(
                    crate::network::tunnel::TunnelError::TunnelQuotaExceeded,
                )) => {
                    let delay = QUOTA_RETRY_DELAYS[quota_retry.min(QUOTA_RETRY_DELAYS.len() - 1)];
                    quota_retry = quota_retry.saturating_add(1);
                    let wait = {
                        let mut sessions = self.inner.sessions.lock().unwrap();
                        let Some(session) = sessions.get_mut(&session_id) else {
                            return Err(super::DownloadAttemptError {
                                reconnect: false,
                                message: "transfer session ended during quota wait".to_string(),
                                reason: None,
                                tunnel_retryable: None,
                                staging,
                            });
                        };
                        let remaining = MAX_QUOTA_WAIT.saturating_sub(session.quota_wait);
                        if remaining.is_zero() {
                            Duration::ZERO
                        } else {
                            let wait = delay.min(remaining);
                            session.quota_wait += wait;
                            if let Some(selector) = session.route_selector.as_mut() {
                                if quota_deferred {
                                    selector.extend_for_quota_wait(wait);
                                } else {
                                    selector.defer_quota_wait(wait);
                                }
                            }
                            wait
                        }
                    };
                    quota_deferred = true;
                    if wait.is_zero() {
                        return Err(super::DownloadAttemptError {
                            reconnect: false,
                            message: "tunnel quota wait exceeded its session limit".to_string(),
                            reason: Some(REASON_ROUTE_FAILED),
                            tunnel_retryable: None,
                            staging,
                        });
                    }
                    self.sleep(wait).await;
                    let exhausted = self
                        .inner
                        .sessions
                        .lock()
                        .unwrap()
                        .get(&session_id)
                        .is_none_or(|session| session.quota_wait >= MAX_QUOTA_WAIT);
                    if exhausted {
                        return Err(super::DownloadAttemptError {
                            reconnect: false,
                            message: "tunnel quota wait exceeded its session limit".to_string(),
                            reason: Some(REASON_ROUTE_FAILED),
                            tunnel_retryable: None,
                            staging,
                        });
                    }
                }
                Err(error) => {
                    if quota_deferred {
                        if let Some(selector) = self
                            .inner
                            .sessions
                            .lock()
                            .unwrap()
                            .get_mut(&session_id)
                            .and_then(|session| session.route_selector.as_mut())
                        {
                            selector.resume_after_quota_wait();
                        }
                    }
                    let tunnel_retryable = match &error {
                        AppError::Tunnel(error) => error.is_retryable(),
                        _ => true,
                    };
                    return Err(super::DownloadAttemptError {
                        reconnect: false,
                        message: error.to_string(),
                        reason: None,
                        tunnel_retryable: Some(tunnel_retryable),
                        staging,
                    });
                }
            }
        };
        let (route_message, route_cancel) = {
            let mut sessions = self.inner.sessions.lock().unwrap();
            let Some(session) = sessions.get_mut(&session_id) else {
                return Err(super::DownloadAttemptError {
                    reconnect: false,
                    message: "transfer session ended".to_string(),
                    reason: Some(REASON_INTERRUPTED),
                    tunnel_retryable: None,
                    staging,
                });
            };
            let attempt = session.next_route_attempt;
            session.next_route_attempt = session.next_route_attempt.saturating_add(1);
            let payload = match serde_json::to_value(FileV4RoutePayload {
                session_id: session_id.to_string(),
                message_id: String::new(),
                kind: "tunnel".to_string(),
                tunnel_id: Some(allocation.tunnel_id.to_string()),
                attempt,
            }) {
                Ok(payload) => payload,
                Err(error) => {
                    return Err(super::DownloadAttemptError {
                        reconnect: false,
                        message: error.to_string(),
                        reason: None,
                        tunnel_retryable: None,
                        staging,
                    })
                }
            };
            let route_message =
                match reliable_payload(FILE_V4_ROUTE_TYPE, session_id, payload, None) {
                    Ok(message) => message,
                    Err(error) => {
                        return Err(super::DownloadAttemptError {
                            reconnect: false,
                            message: error.to_string(),
                            reason: None,
                            tunnel_retryable: None,
                            staging,
                        })
                    }
                };
            if let Some(cancel) = session.active_tunnel_cancel.take() {
                cancel.cancel();
            }
            let route_cancel = CancellationToken::new();
            session.active_tunnel_id = Some(allocation.tunnel_id);
            session.paired_tunnel_id = None;
            session.active_route_message_id = Some(route_message.message_id);
            session.active_tunnel_cancel = Some(route_cancel.clone());
            if let Some(selector) = session.route_selector.as_mut() {
                selector.replace_tunnel(allocation.tunnel_id);
            }
            if let Err(error) = session
                .engine
                .queue(route_message.clone(), self.monotonic_millis())
            {
                return Err(super::DownloadAttemptError {
                    reconnect: false,
                    message: error.to_string(),
                    reason: None,
                    tunnel_retryable: None,
                    staging,
                });
            }
            (route_message, route_cancel)
        };
        let pairing_budget = self
            .inner
            .sessions
            .lock()
            .unwrap()
            .get(&session_id)
            .and_then(|session| session.route_selector.as_ref())
            .map(|selector| selector.no_progress_remaining(self.monotonic_millis()))
            .unwrap_or(Duration::ZERO);
        if pairing_budget.is_zero() {
            self.supersede_route(session_id, route_message.message_id);
            self.cancel_tunnel_best_effort(allocation.tunnel_id).await;
            return Err(super::DownloadAttemptError {
                reconnect: false,
                message: "tunnel pairing exceeded the recovery budget".to_string(),
                reason: None,
                tunnel_retryable: None,
                staging,
            });
        }
        let exchange_budget = Duration::from_millis(
            exchange_deadline
                .saturating_sub(self.monotonic_millis())
                .max(0) as u64,
        );
        if exchange_budget.is_zero() {
            self.supersede_route(session_id, route_message.message_id);
            self.cancel_tunnel_best_effort(allocation.tunnel_id).await;
            return Err(super::DownloadAttemptError {
                reconnect: false,
                message: "tunnel route was superseded at its exchange deadline".to_string(),
                reason: None,
                tunnel_retryable: None,
                staging,
            });
        }
        if let Some(session) = self.inner.sessions.lock().unwrap().get_mut(&session_id) {
            let _ = session
                .engine
                .configure_route(route_message.message_id, exchange_deadline);
        }
        enum PairingResult {
            Connected(TunnelStream),
            Superseded,
            Failed {
                message: String,
                tunnel_retryable: bool,
            },
        }
        let pairing = tokio::select! {
            biased;
            _ = route_cancel.cancelled() => PairingResult::Failed {
                message: "sender rejected the tunnel route".to_string(),
                tunnel_retryable: true,
            },
            _ = self.sleep(exchange_budget) => PairingResult::Superseded,
            _ = self.sleep(pairing_budget) => PairingResult::Failed {
                message: "tunnel pairing made no progress before the recovery deadline".to_string(),
                tunnel_retryable: true,
            },
            result = self.connect_tunnel(
                &allocation.node_url,
                &allocation.ticket,
                allocation.allow_plain_ws,
            ) => {
                match result {
                    Ok(stream) => PairingResult::Connected(stream),
                    Err(error) => {
                        let tunnel_retryable = match &error {
                            AppError::Tunnel(error) => error.is_retryable(),
                            _ => true,
                        };
                        PairingResult::Failed {
                            message: error.to_string(),
                            tunnel_retryable,
                        }
                    }
                }
            }
        };
        let stream = match pairing {
            PairingResult::Connected(stream) => {
                if let Some(session) = self.inner.sessions.lock().unwrap().get_mut(&session_id) {
                    session.paired_tunnel_id = Some(allocation.tunnel_id);
                    let _ = session.engine.mark_route_paired(route_message.message_id);
                }
                stream
            }
            PairingResult::Superseded => {
                self.supersede_route(session_id, route_message.message_id);
                self.cancel_tunnel_best_effort(allocation.tunnel_id).await;
                return Err(super::DownloadAttemptError {
                    reconnect: false,
                    message: "tunnel route was superseded at its exchange deadline".to_string(),
                    reason: None,
                    tunnel_retryable: None,
                    staging,
                });
            }
            PairingResult::Failed {
                message,
                tunnel_retryable,
            } => {
                self.supersede_route(session_id, route_message.message_id);
                self.cancel_tunnel_best_effort(allocation.tunnel_id).await;
                return Err(super::DownloadAttemptError {
                    reconnect: false,
                    message,
                    reason: None,
                    tunnel_retryable: Some(tunnel_retryable),
                    staging,
                });
            }
        };
        let closer = stream.closer();
        let attempt = download_tunnel_stream(
            stream,
            fingerprint,
            session_id,
            token,
            summary,
            destination,
            authorized_target,
            staging,
            received_bytes,
            progress,
            self.inner
                .developer
                .disabled_controller(crate::developer::DataRouteKind::Tunnel),
        )
        .await;
        match attempt {
            Ok(staging) => match closer.close_normal().await {
                Ok(()) => Ok(staging),
                Err(error) => Err(super::DownloadAttemptError {
                    reconnect: false,
                    message: error.to_string(),
                    reason: None,
                    tunnel_retryable: Some(error.is_retryable()),
                    staging: Some(staging),
                }),
            },
            Err(error) => {
                let _ = closer.close_normal().await;
                Err(error)
            }
        }
    }

    async fn serve_tunnel(
        &self,
        session_id: Uuid,
        tunnel_id: Uuid,
        route_cancel: CancellationToken,
        session_cancel: CancellationToken,
    ) -> AppResult<()> {
        tokio::select! {
            biased;
            _ = session_cancel.cancelled() => Ok(()),
            _ = route_cancel.cancelled() => Ok(()),
            result = self.serve_tunnel_inner(session_id, tunnel_id) => result,
        }
    }

    async fn serve_tunnel_inner(&self, session_id: Uuid, tunnel_id: Uuid) -> AppResult<()> {
        let ticket = self.request_tunnel_ticket(tunnel_id).await?;
        let still_current = self
            .inner
            .sessions
            .lock()
            .unwrap()
            .get(&session_id)
            .is_some_and(|session| session.active_tunnel_id == Some(tunnel_id));
        if !still_current {
            return Ok(());
        }
        let stream = self
            .connect_tunnel(&ticket.node_url, &ticket.ticket, ticket.allow_plain_ws)
            .await?;
        if let Some(session) = self.inner.sessions.lock().unwrap().get_mut(&session_id) {
            if session.active_tunnel_id == Some(tunnel_id) {
                session.paired_tunnel_id = Some(tunnel_id);
            }
        }
        let closer = stream.closer();
        let result = self.serve_tunnel_stream(stream).await;
        let close_result = closer.close_normal().await.map_err(tunnel_error);
        result?;
        close_result
    }

    fn publish_and_result(&self, session_id: Uuid, staging: StagingArea) {
        self.publish_and_result_with_reason(session_id, staging, None);
    }

    fn publish_and_result_with_reason(
        &self,
        session_id: Uuid,
        mut staging: StagingArea,
        session_reason: Option<&str>,
    ) {
        {
            let mut sessions = self.inner.sessions.lock().unwrap();
            let Some(session) = sessions.get_mut(&session_id) else {
                return;
            };
            session.publishing = true;
            session.engine.set_phase(Phase::Publishing);
            session.record.status = "publishing".to_string();
            session.record.temp_path = Some(staging.root().to_string_lossy().to_string());
            session.record.updated_at = self.now_millis();
            let _ = self.inner.database.save_transfer(&session.record);
        }
        self.emit_transfers();
        let manifest = staging.manifest().clone();
        let result = staging.publish();
        match result {
            Ok(publication) => {
                self.queue_publication_result(session_id, &manifest, publication, session_reason)
            }
            Err(error) => {
                tracing::warn!(%session_id, %error, "file.v4 publication failed");
                self.complete_failed(
                    session_id,
                    REASON_GENERIC,
                    "The received items could not be saved",
                );
            }
        }
    }

    fn queue_publication_result(
        &self,
        session_id: Uuid,
        manifest: &Manifest,
        publication: PublicationResult,
        session_reason: Option<&str>,
    ) {
        let mut sessions = self.inner.sessions.lock().unwrap();
        let Some(session) = sessions.get_mut(&session_id) else {
            return;
        };
        let payload = super::result::publication_result(
            session_id,
            &session.summary,
            manifest,
            &publication,
            session_reason,
            REASON_GENERIC,
        );
        let outcome = payload.outcome.clone();
        let payload_value = serde_json::to_value(&payload).unwrap();
        let _ = queue(
            session,
            FILE_V4_RESULT_TYPE,
            payload_value,
            None,
            self.monotonic_millis(),
        );
        session.engine.set_phase(Phase::Finalizing);
        let transferred_bytes = if outcome == "success" {
            session.summary.total_bytes
        } else {
            let failed = publication
                .failures
                .iter()
                .map(|failure| failure.index)
                .collect::<HashSet<_>>();
            manifest
                .entries
                .iter()
                .enumerate()
                .filter(|(index, entry)| entry.kind == EntryKind::File && !failed.contains(index))
                .filter_map(|(_, entry)| entry.size)
                .sum()
        };
        session.record.status = match outcome.as_str() {
            "success" => "completed",
            "partial" => "partial",
            _ => "failed",
        }
        .to_string();
        session.record.transferred_bytes = transferred_bytes;
        session.record.final_path = publication
            .published
            .first()
            .map(|item| item.path.to_string_lossy().to_string());
        session.record.temp_path = None;
        session.record.result_json = serde_json::to_string(&payload).ok();
        session.record.updated_at = self.now_millis();
        let finished_record = session.record.clone();
        let notify_finished = session.role == Side::Receiver;
        let _ = self.inner.database.save_transfer(&session.record);
        drop(sessions);
        if notify_finished {
            self.inner
                .dependencies
                .events
                .receive_finished(&finished_record);
        }
        self.emit_transfers();
    }

    fn finish_route_exhausted(&self, session_id: Uuid) {
        let staging = self
            .inner
            .sessions
            .lock()
            .unwrap()
            .get_mut(&session_id)
            .and_then(|session| session.staging.take());
        if let Some(mut staging) = staging {
            staging.mark_incomplete_files_failed(REASON_ROUTE_FAILED);
            self.publish_and_result_with_reason(session_id, staging, Some(REASON_ROUTE_FAILED));
        } else {
            self.complete_failed(
                session_id,
                REASON_ROUTE_FAILED,
                "The data routes were exhausted",
            );
        }
    }

    fn complete_failed(&self, session_id: Uuid, reason: &str, message: &str) {
        let mut sessions = self.inner.sessions.lock().unwrap();
        let Some(session) = sessions.get_mut(&session_id) else {
            return;
        };
        let payload = super::result::failed_result(session_id, &session.summary, reason, message);
        let payload_value = serde_json::to_value(&payload).unwrap();
        let _ = queue(
            session,
            FILE_V4_RESULT_TYPE,
            payload_value,
            None,
            self.monotonic_millis(),
        );
        session.engine.set_phase(Phase::Finalizing);
        session.record.status = "failed".to_string();
        session.record.temp_path = None;
        session.record.error = Some(reason.to_string());
        session.record.result_json = serde_json::to_string(&payload).ok();
        session.record.updated_at = self.now_millis();
        let finished_record = session.record.clone();
        let notify_finished = session.role == Side::Receiver;
        let _ = self.inner.database.save_transfer(&session.record);
        drop(sessions);
        if notify_finished {
            self.inner
                .dependencies
                .events
                .receive_finished(&finished_record);
        }
        self.emit_transfers();
    }

    fn finish(&self, session_id: Uuid, status: &str, reason: Option<&str>, message: Option<&str>) {
        self.finish_inner(session_id, status, reason, message, None);
    }

    fn finish_preserving(
        &self,
        session_id: Uuid,
        status: &str,
        reason: Option<&str>,
        message: Option<&str>,
        preserve_message_type: &str,
    ) {
        self.finish_inner(
            session_id,
            status,
            reason,
            message,
            Some(preserve_message_type),
        );
    }

    fn finish_inner(
        &self,
        session_id: Uuid,
        status: &str,
        reason: Option<&str>,
        message: Option<&str>,
        preserve_message_type: Option<&str>,
    ) {
        let mut sessions = self.inner.sessions.lock().unwrap();
        let Some(session) = sessions.get_mut(&session_id) else {
            return;
        };
        session.cancel.cancel();
        if let Some(cancel) = session.active_tunnel_cancel.take() {
            cancel.cancel();
        }
        let abandoned_tunnel = session
            .active_tunnel_id
            .filter(|tunnel_id| session.paired_tunnel_id != Some(*tunnel_id));
        let unregister_data_plane = if session.role == Side::Sender {
            Some(session_id.to_string())
        } else {
            if !session.publishing {
                if let Some(staging) = session.staging.take() {
                    let _ = staging.cancel();
                }
            }
            None
        };
        session
            .engine
            .make_terminal_preserving(self.monotonic_millis(), preserve_message_type);
        session.record.status = status.to_string();
        if session.role == Side::Sender {
            if status == "completed" {
                session.record.transferred_bytes = session.record.file_size;
            }
            if session.record.route == "pending" {
                session.record.route = if session.active_tunnel_id.is_some() {
                    "tunnel".to_string()
                } else {
                    "lan".to_string()
                };
            }
        }
        session.record.temp_path = None;
        session.record.error = reason
            .map(str::to_string)
            .or_else(|| message.map(str::to_string));
        session.record.updated_at = self.now_millis();
        let finished_record = session.record.clone();
        let notify_finished =
            session.role == Side::Receiver && matches!(status, "completed" | "partial" | "failed");
        let _ = self.inner.database.save_transfer(&session.record);
        drop(sessions);
        if let Some(session_id) = unregister_data_plane {
            self.unregister_data_plane(&session_id);
        }
        if notify_finished {
            self.inner
                .dependencies
                .events
                .receive_finished(&finished_record);
        }
        if let Some(tunnel_id) = abandoned_tunnel {
            let runtime = self.clone();
            tokio::spawn(async move { runtime.cancel_tunnel_best_effort(tunnel_id).await });
        }
        self.emit_transfers();
    }

    fn queue_reason(
        &self,
        session_id: Uuid,
        message_type: &str,
        reason: &str,
        message: &str,
    ) -> AppResult<()> {
        let payload = serde_json::to_value(FileV4ReasonPayload {
            session_id: session_id.to_string(),
            message_id: String::new(),
            reason: reason.to_string(),
            message: message.to_string(),
            details: None,
        })?;
        let mut sessions = self.inner.sessions.lock().unwrap();
        let session = sessions
            .get_mut(&session_id)
            .ok_or_else(|| AppError::message("transfer session does not exist"))?;
        queue(
            session,
            message_type,
            payload,
            None,
            self.monotonic_millis(),
        )
    }

    fn queue_route_failed(
        &self,
        session_id: Uuid,
        tunnel_id: Option<Uuid>,
        reason: &str,
        message: &str,
    ) -> AppResult<()> {
        let payload = serde_json::to_value(FileV4RouteFailedPayload {
            session_id: session_id.to_string(),
            message_id: String::new(),
            tunnel_id: tunnel_id.map(|id| id.to_string()),
            reason: reason.to_string(),
            message: message.to_string(),
        })?;
        let mut sessions = self.inner.sessions.lock().unwrap();
        let Some(session) = sessions.get_mut(&session_id) else {
            return Ok(());
        };
        if session.engine.phase == Phase::Terminal
            || tunnel_id.is_some_and(|id| session.active_tunnel_id != Some(id))
        {
            return Ok(());
        }
        queue(
            session,
            FILE_V4_ROUTE_FAILED_TYPE,
            payload,
            None,
            self.monotonic_millis(),
        )
    }

    fn user_text(&self, key: crate::i18n::TextKey) -> String {
        let language = self
            .inner
            .database
            .load_settings()
            .ok()
            .flatten()
            .map(|settings| settings.language)
            .unwrap_or_else(crate::i18n::default_language_code);
        crate::i18n::text(&language, key).to_string()
    }

    fn manifest_error_text(&self, error: &ManifestError) -> String {
        use crate::i18n::TextKey;
        let key = match error {
            ManifestError::Empty => TextKey::TransferSelectionEmpty,
            ManifestError::TooManyEntries
            | ManifestError::TooLarge
            | ManifestError::SourceTooLarge => TextKey::TransferSelectionTooLarge,
            ManifestError::SelectionConflict
            | ManifestError::PathConflict(_)
            | ManifestError::Hierarchy(_) => TextKey::TransferSelectionConflict,
            _ => TextKey::TransferSelectionUnreadable,
        };
        self.user_text(key)
    }

    fn now_millis(&self) -> i64 {
        self.inner.dependencies.clock.now_millis()
    }

    fn monotonic_millis(&self) -> i64 {
        self.inner.dependencies.clock.monotonic_millis()
    }

    async fn sleep(&self, duration: Duration) {
        self.inner.dependencies.clock.sleep(duration).await;
    }

    fn update_sender_activity(&self, session_id: Uuid) {
        let mut sessions = self.inner.sessions.lock().unwrap();
        let Some(session) = sessions.get_mut(&session_id) else {
            return;
        };
        session.last_activity_at = self.monotonic_millis();
        if session.role != Side::Sender {
            return;
        }
        let route = if session.active_tunnel_id.is_some() {
            "tunnel"
        } else {
            "lan"
        };
        if session.record.route == route {
            return;
        }
        session.record.route = route.to_string();
        session.record.updated_at = self.now_millis();
        let record = session.record.clone();
        let _ = self.inner.database.save_transfer(&record);
        drop(sessions);
        self.emit_transfers();
    }

    fn update_progress(&self, session_id: Uuid, bytes: i64) {
        let mut sessions = self.inner.sessions.lock().unwrap();
        let Some(session) = sessions.get_mut(&session_id) else {
            return;
        };
        let now = self.monotonic_millis();
        session.last_activity_at = now;
        if session.role == Side::Sender
            || matches!(
                session.engine.phase,
                Phase::Publishing | Phase::Finalizing | Phase::Terminal
            )
        {
            return;
        }
        session.engine.set_phase(Phase::Transferring);
        if let Some(selector) = session.route_selector.as_mut() {
            selector.progress(now);
        }
        if bytes < 0 {
            return;
        }
        let bytes = bytes.clamp(0, session.record.file_size.max(0));
        if bytes <= session.record.transferred_bytes {
            return;
        }
        session.record.transferred_bytes = bytes;
        session.record.status = "transferring".to_string();
        if session.record.route == "pending" {
            session.record.route = if session.active_tunnel_id.is_some() {
                "tunnel".to_string()
            } else {
                "lan".to_string()
            };
        }
        let progress_message = (session.engine.phase == Phase::Transferring
            && bytes != session.last_reported_progress_bytes
            && now.saturating_sub(session.last_reported_progress_at) >= PROGRESS_REPORT_INTERVAL_MS)
            .then(|| {
                session.last_reported_progress_at = now;
                session.last_reported_progress_bytes = bytes;
                (session.engine.peer_device_id.clone(), bytes)
            });
        let should_emit = bytes == session.record.file_size
            || now.saturating_sub(session.last_progress_at)
                >= crate::runtime::TRANSFER_PROGRESS_INTERVAL_MS;
        let progress_event = should_emit.then(|| {
            let bytes_per_second = calculate_bytes_per_second(
                bytes.saturating_sub(session.last_progress_bytes),
                now.saturating_sub(session.last_progress_at),
            );
            session.last_progress_at = now;
            session.last_progress_bytes = bytes;
            session.record.updated_at = self.now_millis();
            let record = session.record.clone();
            let _ = self.inner.database.save_transfer(&record);
            (record, bytes_per_second)
        });
        drop(sessions);
        if let Some((peer, received_bytes)) = progress_message {
            self.send_progress_best_effort(peer, session_id, received_bytes);
        }
        if let Some((record, bytes_per_second)) = progress_event {
            self.emit_progress(&record, bytes_per_second);
        }
    }

    fn send_progress_best_effort(&self, peer: String, session_id: Uuid, received_bytes: i64) {
        let transport = self.inner.dependencies.control.clone();
        tauri::async_runtime::spawn(async move {
            let Ok(message) = BusinessEnvelope::from_payload(
                FILE_V4_PROGRESS_TYPE,
                FileV4ProgressPayload {
                    session_id: session_id.to_string(),
                    received_bytes,
                },
            ) else {
                return;
            };
            let _ = transport.send(&peer, message, None, None).await;
        });
    }

    fn start_scheduler(&self) {
        let runtime = self.clone();
        tauri::async_runtime::spawn(async move {
            loop {
                runtime.sleep(SCHEDULER_INTERVAL).await;
                runtime.tick().await;
            }
        });
    }

    async fn tick(&self) {
        let now = self.monotonic_millis();
        let wall_now = self.now_millis();
        let (actions, expired_tombstones, idle_senders, progress_reports) = {
            let mut sessions = self.inner.sessions.lock().unwrap();
            let mut actions = Vec::new();
            let mut expired = Vec::new();
            let mut idle = Vec::new();
            let mut progress = Vec::new();
            for (session_id, session) in sessions.iter_mut() {
                if session.engine.tombstone_expired(now) {
                    expired.push(*session_id);
                    continue;
                }
                if session.role == Side::Sender
                    && session.engine.phase == Phase::Serving
                    && now.saturating_sub(session.last_activity_at) >= SENDER_IDLE_TIMEOUT_MS
                {
                    idle.push((session.engine.peer_device_id.clone(), *session_id));
                    continue;
                }
                if session.role == Side::Receiver
                    && session.engine.phase == Phase::Transferring
                    && session.record.transferred_bytes != session.last_reported_progress_bytes
                    && now.saturating_sub(session.last_reported_progress_at)
                        >= PROGRESS_REPORT_INTERVAL_MS
                {
                    session.last_reported_progress_at = now;
                    session.last_reported_progress_bytes = session.record.transferred_bytes;
                    progress.push((
                        session.engine.peer_device_id.clone(),
                        *session_id,
                        session.record.transferred_bytes,
                    ));
                }
                for action in session.engine.tick(now) {
                    actions.push((session.engine.peer_device_id.clone(), *session_id, action));
                }
                let retry_count = session.engine.retry_count() as i64;
                if retry_count != session.record.retry_count {
                    session.record.retry_count = retry_count;
                    session.record.updated_at = wall_now;
                    let _ = self.inner.database.save_transfer(&session.record);
                }
            }
            (actions, expired, idle, progress)
        };
        for (peer, session_id, received_bytes) in progress_reports {
            self.send_progress_best_effort(peer, session_id, received_bytes);
        }
        for (peer, session_id) in idle_senders {
            let _ = self.queue_reason(
                session_id,
                FILE_V4_CANCEL_TYPE,
                REASON_PEER_UNREACHABLE,
                "The transfer timed out waiting for the receiver",
            );
            self.finish_preserving(
                session_id,
                "failed",
                Some(REASON_PEER_UNREACHABLE),
                None,
                FILE_V4_CANCEL_TYPE,
            );
            tracing::warn!(%peer, %session_id, "file.v4 sender idle timeout expired");
        }
        for session_id in expired_tombstones {
            self.inner.sessions.lock().unwrap().remove(&session_id);
        }
        for (peer, session_id, action) in actions {
            match action {
                DeliveryAction::Send(message) => {
                    let envelope = BusinessEnvelope {
                        message_type: message.message_type,
                        payload: message.payload,
                    };
                    let _ = self
                        .send_control(
                            &peer,
                            envelope,
                            Some(message.envelope_id.to_string()),
                            message.correlation_id,
                        )
                        .await;
                }
                DeliveryAction::DeliveryExpired { .. } => {
                    if self.finalize_receiver_result(session_id) {
                        continue;
                    }
                    self.finish(session_id, "failed", Some(REASON_PEER_UNREACHABLE), None);
                    if let Ok(cancel) = BusinessEnvelope::from_payload(
                        FILE_V4_CANCEL_TYPE,
                        FileV4ReasonPayload {
                            session_id: session_id.to_string(),
                            message_id: Uuid::new_v4().to_string(),
                            reason: REASON_PEER_UNREACHABLE.to_string(),
                            message: "Control delivery deadline expired".to_string(),
                            details: None,
                        },
                    ) {
                        let _ = self.send_control(&peer, cancel, None, None).await;
                    }
                }
            }
        }
    }

    fn expire_offer(&self, session_id: Uuid) {
        let runtime = self.clone();
        tokio::spawn(async move {
            runtime.sleep(OFFER_EXPIRY).await;
            let should_expire = runtime
                .inner
                .sessions
                .lock()
                .unwrap()
                .get(&session_id)
                .is_some_and(|session| {
                    matches!(session.engine.phase, Phase::Offered | Phase::Pending)
                });
            if should_expire {
                let _ = runtime.queue_reason(
                    session_id,
                    FILE_V4_CANCEL_TYPE,
                    REASON_OFFER_EXPIRED,
                    "The transfer offer expired",
                );
                runtime.finish_preserving(
                    session_id,
                    "cancelled",
                    Some(REASON_OFFER_EXPIRED),
                    None,
                    FILE_V4_CANCEL_TYPE,
                );
                runtime.emit_offer_ended(session_id);
            }
        });
    }

    async fn route_availability(
        &self,
        device_id: &str,
        advertised_routes: &[String],
    ) -> RouteAvailability {
        let mode = self.inner.developer.file_route(device_id);
        RouteAvailability {
            lan: mode != crate::developer::FileRouteOverride::TunnelOnly
                && advertised_routes.iter().any(|route| route == "lan")
                && self.lan_available(device_id),
            tunnel: mode != crate::developer::FileRouteOverride::LanOnly
                && advertised_routes.iter().any(|route| route == "tunnel")
                && self.tunnel_available().await,
        }
    }

    async fn tunnel_available(&self) -> bool {
        self.inner.dependencies.tunnel.available().await
    }

    fn lan_available(&self, device_id: &str) -> bool {
        self.inner.dependencies.lan.is_available(device_id)
    }

    fn peer_endpoint(&self, device_id: &str) -> Option<SocketAddr> {
        self.inner.dependencies.lan.peer_endpoint(device_id)
    }

    async fn send_control(
        &self,
        peer: &str,
        message: BusinessEnvelope,
        envelope_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppResult<()> {
        self.inner
            .dependencies
            .control
            .send(peer, message, envelope_id, correlation_id)
            .await
    }

    fn register_data_plane(
        &self,
        session_id: &str,
        token: &str,
        source: ManifestSource,
        on_activity: Arc<dyn Fn(i64) + Send + Sync>,
    ) -> AppResult<String> {
        self.inner
            .dependencies
            .lan
            .register_data_plane(session_id, token, source, on_activity)
    }

    fn unregister_data_plane(&self, session_id: &str) {
        self.inner
            .dependencies
            .lan
            .unregister_data_plane(session_id);
    }

    async fn allocate_tunnel(
        &self,
        request: &AllocateTunnelRequest,
    ) -> AppResult<TunnelAllocation> {
        self.inner.dependencies.tunnel.allocate(request).await
    }

    async fn connect_tunnel(
        &self,
        node_url: &str,
        ticket: &str,
        allow_plain_ws: bool,
    ) -> AppResult<TunnelStream> {
        self.inner
            .dependencies
            .tunnel
            .connect(node_url, ticket, allow_plain_ws)
            .await
    }

    async fn request_tunnel_ticket(&self, tunnel_id: Uuid) -> AppResult<TunnelTicket> {
        self.inner.dependencies.tunnel.ticket(tunnel_id).await
    }

    async fn cancel_tunnel_best_effort(&self, tunnel_id: Uuid) {
        if let Err(error) = self.inner.dependencies.tunnel.cancel(tunnel_id).await {
            tracing::debug!(%tunnel_id, %error, "failed to cancel abandoned tunnel");
        }
    }

    fn supersede_route(&self, session_id: Uuid, message_id: Uuid) {
        let now = self.monotonic_millis();
        if let Some(session) = self.inner.sessions.lock().unwrap().get_mut(&session_id) {
            let _ = session.engine.supersede(message_id, now);
            if session.active_route_message_id == Some(message_id) {
                session.active_route_message_id = None;
                session.active_tunnel_cancel = None;
            }
        }
    }

    async fn serve_tunnel_stream(&self, stream: TunnelStream) -> AppResult<()> {
        self.inner.dependencies.lan.serve_tunnel(stream).await
    }

    fn emit_offer_requested(&self, request: FileOfferRequest) {
        self.inner.dependencies.events.offer_requested(request);
    }

    fn emit_offer_ended(&self, session_id: Uuid) {
        self.inner.dependencies.events.offer_ended(session_id);
    }

    fn emit_progress(&self, record: &FileTransferRecord, bytes_per_second: f64) {
        self.inner
            .dependencies
            .events
            .progress(record, bytes_per_second);
    }

    fn emit_transfers(&self) {
        if let Ok(transfers) = self.inner.database.load_transfers(200) {
            self.inner.dependencies.events.transfers_updated(transfers);
        }
    }
}

fn queue(
    session: &mut Session,
    message_type: &str,
    payload: Value,
    correlation_id: Option<String>,
    now_millis: i64,
) -> AppResult<()> {
    let message = reliable_payload(
        message_type,
        session.engine.session_id,
        payload,
        correlation_id,
    )?;
    session
        .engine
        .queue(message, now_millis)
        .map_err(AppError::message)
}

fn reliable_payload(
    message_type: &str,
    session_id: Uuid,
    mut payload: Value,
    correlation_id: Option<String>,
) -> AppResult<ReliableMessage> {
    let message = ReliableMessage::new(message_type, session_id, payload.clone(), correlation_id);
    let object = payload
        .as_object_mut()
        .ok_or_else(|| AppError::message("file.v4 payload must be an object"))?;
    object.insert("sessionId".to_string(), json!(session_id.to_string()));
    object.insert(
        "messageId".to_string(),
        json!(message.message_id.to_string()),
    );
    Ok(ReliableMessage { payload, ..message })
}

fn message_ids(payload: &Value) -> Option<(Uuid, Uuid)> {
    let session_id = payload.get("sessionId")?.as_str()?;
    let message_id = payload.get("messageId")?.as_str()?;
    Some((
        parse_v4_uuid(session_id).ok()?,
        parse_v4_uuid(message_id).ok()?,
    ))
}

fn parse_v4_uuid(value: &str) -> AppResult<Uuid> {
    let uuid = Uuid::parse_str(value).map_err(|_| AppError::message("invalid UUID"))?;
    if uuid.get_version() != Some(Version::Random) {
        return Err(AppError::message("UUID is not version 4"));
    }
    Ok(uuid)
}

fn transfer_token() -> String {
    let mut bytes = [0_u8; 32];
    OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

fn validate_transfer_token(token: &str) -> AppResult<()> {
    if token.contains('=') {
        return Err(AppError::message("invalid transfer token"));
    }
    let decoded = URL_SAFE_NO_PAD
        .decode(token)
        .map_err(|_| AppError::message("invalid transfer token"))?;
    if decoded.len() < 32 {
        return Err(AppError::message("transfer token is too short"));
    }
    Ok(())
}

fn protocol_summary(summary: &OfferSummary) -> FileV4OfferSummary {
    FileV4OfferSummary {
        top_level_count: summary.top_level_count as i64,
        top_level: summary
            .top_level
            .iter()
            .map(|item| FileV4TopLevelSummary {
                name: item.name.clone(),
                kind: match item.kind {
                    EntryKind::File => "file",
                    EntryKind::Dir => "dir",
                }
                .to_string(),
                size: item.size,
            })
            .collect(),
        file_count: summary.file_count as i64,
        dir_count: summary.dir_count as i64,
        total_bytes: summary.total_bytes,
        skipped_count: summary.skipped_count as i64,
    }
}

fn manifest_summary(summary: &FileV4OfferSummary) -> AppResult<OfferSummary> {
    if summary.top_level_count <= 0
        || summary.file_count < 0
        || summary.dir_count < 0
        || summary.total_bytes < 0
        || summary.skipped_count < 0
        || summary.file_count.saturating_add(summary.dir_count) < summary.top_level_count
        || summary.file_count.saturating_add(summary.dir_count) > MAX_MANIFEST_ENTRIES as i64
        || summary.top_level_count > MAX_MANIFEST_ENTRIES as i64
        || summary.top_level.len() > 32
        || summary.top_level.len() as i64 != summary.top_level_count.min(32)
    {
        return Err(AppError::message("invalid transfer summary"));
    }
    let mut top_level_keys = HashSet::new();
    let top_level = summary
        .top_level
        .iter()
        .map(|item| {
            if item.name.contains('/')
                || item.size < 0
                || validate_protocol_path(&item.name).is_err()
                || !top_level_keys.insert(item.name.to_ascii_lowercase())
            {
                return Err(AppError::message("invalid top-level transfer item"));
            }
            let kind = match item.kind.as_str() {
                "file" => EntryKind::File,
                "dir" => EntryKind::Dir,
                _ => return Err(AppError::message("invalid top-level transfer kind")),
            };
            Ok(super::TopLevelSummary {
                name: item.name.clone(),
                kind,
                size: item.size,
            })
        })
        .collect::<AppResult<Vec<_>>>()?;
    let listed_bytes = top_level
        .iter()
        .try_fold(0_i64, |total, item| total.checked_add(item.size))
        .ok_or_else(|| AppError::message("invalid top-level transfer sizes"))?;
    if summary.top_level_count <= 32 && listed_bytes != summary.total_bytes {
        return Err(AppError::message("invalid top-level transfer sizes"));
    }
    Ok(OfferSummary {
        top_level_count: summary.top_level_count as usize,
        top_level,
        file_count: summary.file_count as usize,
        dir_count: summary.dir_count as usize,
        total_bytes: summary.total_bytes,
        skipped_count: summary.skipped_count as usize,
    })
}

fn normalize_reason(reason: &str) -> &'static str {
    match reason {
        REASON_CHECKSUM_MISMATCH => REASON_CHECKSUM_MISMATCH,
        REASON_DESTINATION_EXISTS => REASON_DESTINATION_EXISTS,
        REASON_GENERIC => REASON_GENERIC,
        REASON_INTERRUPTED => REASON_INTERRUPTED,
        REASON_MANIFEST_INVALID => REASON_MANIFEST_INVALID,
        REASON_NAME_CONFLICT => REASON_NAME_CONFLICT,
        REASON_NO_ROUTE => REASON_NO_ROUTE,
        REASON_OFFER_EXPIRED => REASON_OFFER_EXPIRED,
        REASON_PEER_UNREACHABLE => REASON_PEER_UNREACHABLE,
        REASON_ROUTE_FAILED => REASON_ROUTE_FAILED,
        REASON_ROUTE_UNSUPPORTED => REASON_ROUTE_UNSUPPORTED,
        REASON_SOURCE_CHANGED => REASON_SOURCE_CHANGED,
        REASON_STORAGE_FULL => REASON_STORAGE_FULL,
        REASON_USER_CANCELLED => REASON_USER_CANCELLED,
        REASON_USER_REJECTED => REASON_USER_REJECTED,
        REASON_WRITE_FAILED => REASON_WRITE_FAILED,
        _ => REASON_GENERIC,
    }
}

fn validate_result(
    result: &FileV4ResultPayload,
    summary: &OfferSummary,
    manifest: Option<&Manifest>,
) -> bool {
    let counts = &result.counts;
    if counts.files != summary.file_count as i64
        || counts.dirs != summary.dir_count as i64
        || counts.succeeded_files < 0
        || counts.failed_files < 0
        || counts.failed_dirs < 0
        || counts.succeeded_files.saturating_add(counts.failed_files) != counts.files
        || counts.failed_dirs > counts.dirs
        || result.failures.len() > 1000
    {
        return false;
    }
    match result.outcome.as_str() {
        "success" => {
            if result.reason.is_some()
                || counts.failed_files != 0
                || counts.failed_dirs != 0
                || !result.failures.is_empty()
                || result.failures_truncated
            {
                return false;
            }
        }
        "partial" => {
            if result.reason.is_none()
                || (counts.failed_files == 0 && counts.failed_dirs == 0)
                || counts.succeeded_files == 0 && counts.dirs == counts.failed_dirs
            {
                return false;
            }
        }
        "failed" => {
            if result.reason.is_none() || counts.succeeded_files != 0 {
                return false;
            }
        }
        _ => return false,
    }
    let mut previous = None;
    for failure in &result.failures {
        let Ok(index) = usize::try_from(failure.index) else {
            return false;
        };
        if previous.is_some_and(|previous| index <= previous) {
            return false;
        }
        previous = Some(index);
        if let Some(manifest) = manifest {
            if index >= manifest.entries.len() {
                return false;
            }
        }
        if !matches!(
            normalize_reason(&failure.reason),
            REASON_CHECKSUM_MISMATCH
                | REASON_DESTINATION_EXISTS
                | REASON_NAME_CONFLICT
                | REASON_SOURCE_CHANGED
                | REASON_WRITE_FAILED
                | REASON_ROUTE_FAILED
                | REASON_STORAGE_FULL
                | REASON_GENERIC
        ) {
            return false;
        }
    }
    true
}

fn cancel_is_ignored(session: &Session) -> bool {
    session.publishing || matches!(session.engine.phase, Phase::Publishing | Phase::Finalizing)
}

fn display_name(summary: &OfferSummary) -> String {
    if summary.top_level_count == 1 {
        summary
            .top_level
            .first()
            .map(|item| item.name.clone())
            .unwrap_or_default()
    } else {
        String::new()
    }
}

fn tunnel_error(error: impl std::fmt::Display) -> AppError {
    AppError::message(error.to_string())
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
