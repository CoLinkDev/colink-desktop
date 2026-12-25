use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, Mutex},
};

use base64::{engine::general_purpose::STANDARD, Engine};
use rfd::FileDialog;
use tauri::{async_runtime::JoinHandle, AppHandle, Emitter};
use tauri_plugin_notification::NotificationExt;
use tokio::{
    sync::{mpsc, oneshot, Mutex as AsyncMutex, Notify},
    time::{Duration, Instant},
};
use tracing::{debug, info, warn};
use uuid::Uuid;

mod camera;
mod camera_capture;
pub(crate) mod file_v4;
mod filesystem;
mod progress;
mod route;
mod transfer;
mod terminal;
mod utils;

use self::route::TransferRoute;
pub use self::terminal::RemoteTerminalSupport;
pub use self::camera::RemoteCameraSupport;
use self::terminal::TerminalManager;
use self::camera::CameraManager;
use self::camera_capture::CameraCaptureService;

use crate::{
    device_presence,
    error::{AppError, AppResult},
    i18n::{self, TextKey},
    models::{
        unix_now_millis, DeviceInfo, FileTransferRecord, LanPairingCandidate,
        LanPairingDecisionPayload, SendTextPayload, StartLanPairingPayload, TextMessageRecord,
        RemoteFilesystemDownload, RemoteFilesystemUpload, MAX_TEXT_LENGTH,
    },
    music::MusicService,
    network::{
        cloud::CloudConnectionManager, http::HttpClient, lan::LanManager,
        transport::TransportManager,
    },
    protocol::{
        BusinessEnvelope, FileAcceptPayload, FileAckPayload,
        FileCancelPayload, FileChunkPayload, FileDonePayload, FileFinishPayload, FileOfferPayload,
        FileReadyPayload, FileRejectPayload, FileRetransmitPayload, FileV3AcceptPayload,
        FileV3OfferPayload, FileV3ReadyPayload, TextMessagePayload, TextMessageReceiptPayload,
        FILE_ACCEPT_TYPE, FILE_ACK_TYPE, FILE_CANCEL_TYPE, FILE_CHUNK_TYPE, FILE_DONE_TYPE,
        FILE_OFFER_TYPE, FILE_READY_TYPE, FILE_REJECT_TYPE, FILE_RETRANSMIT_TYPE, MUSIC_ALIVE_TYPE,
        FILE_V3_ACCEPT_TYPE, FILE_V3_ACK_TYPE, FILE_V3_CANCEL_TYPE, FILE_V3_CHUNK_TYPE,
        FILE_V3_DONE_TYPE, FILE_V3_FINISH_TYPE, FILE_V3_OFFER_TYPE, FILE_V3_READY_TYPE,
        FILE_V3_REJECT_TYPE, FILE_V3_RETRANSMIT_TYPE,
        MUSIC_REQUEST_TYPE, SYSINFO_ALIVE_TYPE, TEXT_MESSAGE_TYPE, TEXT_MESSAGE_RECEIPT_TYPE, FS_DOWNLOAD_TYPE, FS_UPLOAD_TYPE,
        FS_UPLOAD_READY_TYPE,
        FS_ERROR_TYPE, FS_LIST_RESULT_TYPE, FS_LIST_TYPE, FS_ROOTS_RESULT_TYPE, FS_ROOTS_TYPE,
        FS_STAT_RESULT_TYPE, FS_STAT_TYPE, SYSTEM_CONTROL_ACK_TYPE, SYSTEM_CONTROL_COMMAND_TYPE,
        SYSTEM_CONTROL_ERROR_TYPE,
        SYSTEM_CONTROL_QUERY_TYPE, SYSTEM_CONTROL_RESULT_TYPE, PendingPowerActionPayload,
        SystemControlAction,
        SystemControlAckPayload, SystemControlCommandPayload, SystemControlErrorPayload,
        SystemControlQueryPayload,
        TERMINAL_CLOSE_TYPE, TERMINAL_DATA_TYPE, TERMINAL_OPEN_ACK_TYPE, TERMINAL_OPEN_TYPE,
        TERMINAL_RESIZE_TYPE, TerminalClosePayload, TerminalDataPayload, TerminalOpenAckPayload,
        TerminalOpenPayload, TerminalResizePayload, CameraAlivePayload, CameraClosePayload,
        CameraConfigPayload, CameraFramePayload, CameraV2ConfigAckPayload,
        CameraV2ConfigPayload, CameraV2OpenAckPayload, CameraV2OpenPayload,
        CameraListPayload, CameraListResultPayload, CameraOpenAckPayload, CameraOpenPayload,
        CameraReadyPayload, CAMERA_ALIVE_TYPE, CAMERA_CLOSE_TYPE, CAMERA_CONFIG_TYPE, CAMERA_FRAME_TYPE,
        CAMERA_LIST_RESULT_TYPE, CAMERA_LIST_TYPE, CAMERA_OPEN_ACK_TYPE, CAMERA_OPEN_TYPE, CAMERA_READY_TYPE,
        CAMERA_V2_ALIVE_TYPE, CAMERA_V2_CLOSE_TYPE, CAMERA_V2_CONFIG_ACK_TYPE,
        CAMERA_V2_CONFIG_TYPE, CAMERA_V2_FRAME_TYPE, CAMERA_V2_LIST_RESULT_TYPE,
        CAMERA_V2_LIST_TYPE, CAMERA_V2_OPEN_ACK_TYPE, CAMERA_V2_OPEN_TYPE,
        CAMERA_V2_READY_TYPE,
    },
    runtime_events::RuntimeEvent,
    store::db::Database,
    sysinfo::SysInfoService,
    system_control::{
        can_schedule_system_control_action, execute_system_control, query_system_control,
        SystemControlExecution,
    },
    sync::MutexExt,
    tray_indicator::TrayIndicator,
};

pub const MESSAGES_UPDATED_EVENT: &str = "messages-updated";
pub const TRANSFERS_UPDATED_EVENT: &str = "transfers-updated";
pub const TRANSFER_PROGRESS_EVENT: &str = "transfer-progress";
pub const TRANSFER_PREPARING_EVENT: &str = "transfer-preparing";
pub const LAN_PAIRING_REQUESTED_EVENT: &str = "lan-pairing-requested";
pub const LAN_PAIRING_COMPLETED_EVENT: &str = "lan-pairing-completed";
pub const LAN_PAIRING_FAILED_EVENT: &str = "lan-pairing-failed";
pub const LAN_PAIRING_CANDIDATES_UPDATED_EVENT: &str = "lan-pairing-candidates-updated";
pub const FILE_OFFER_REQUESTED_EVENT: &str = "file-offer-requested";
pub const FILE_OFFER_ENDED_EVENT: &str = "file-offer-ended";
pub const REMOTE_FILESYSTEM_DOWNLOADS_UPDATED_EVENT: &str = "remote-filesystem-downloads-updated";
pub const REMOTE_FILESYSTEM_UPLOADS_UPDATED_EVENT: &str = "remote-filesystem-uploads-updated";
pub(crate) const TRANSFER_PROGRESS_INTERVAL_MS: i64 = 500;
const FILE_ACK_INTERVAL_CHUNKS: i64 = 7;
const LAN_SEND_WINDOW_CHUNKS: i64 = 8;
const RELAY_SEND_WINDOW_CHUNKS: i64 = FILE_ACK_INTERVAL_CHUNKS;
pub(super) const FILE_V3_RELAY_SEND_WINDOW_CHUNKS: i64 = 4;
pub(super) const FILE_V3_RELAY_ACK_INTERVAL_CHUNKS: i64 = 4;
pub(super) const FILESYSTEM_REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
pub(super) const FILESYSTEM_DOWNLOAD_OFFER_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Clone)]
pub struct AppRuntime {
    inner: Arc<RuntimeInner>,
}

struct RuntimeInner {
    app: AppHandle,
    database: Database,
    cloud: CloudConnectionManager,
    lan: LanManager,
    transport: TransportManager,
    music: MusicService,
    sysinfo: SysInfoService,
    terminal: TerminalManager,
    camera: CameraManager,
    camera_capture: CameraCaptureService,
    file_v4: file_v4::FileV4Runtime,
    indicator: TrayIndicator,
    state: Mutex<RuntimeState>,
}

struct RuntimeState {
    outgoing_files: HashMap<String, OutgoingFileState>,
    incoming_files: HashMap<String, IncomingFileState>,
    file_v3_downloads: HashMap<String, JoinHandle<()>>,
    pending_file_offers: HashMap<String, PendingFileOfferState>,
    pending_filesystem_requests: HashMap<String, PendingFilesystemRequest>,
    pending_filesystem_uploads: HashMap<String, PendingFilesystemUpload>,
    remote_filesystem_downloads: HashMap<String, RemoteFilesystemDownload>,
    remote_filesystem_uploads: HashMap<String, RemoteFilesystemUpload>,
    pending_power_actions: HashMap<PowerActionConnection, PendingPowerAction>,
    pending_v3_terminal_controls: HashMap<String, PendingV3TerminalControl>,
    recent_v3_outgoing: HashMap<String, RecentV3OutgoingState>,
    next_power_action_generation: u64,
    cancelled_files: HashSet<String>,
    cleanup_done: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct PowerActionConnection {
    device_id: String,
    route: String,
}

struct PendingPowerAction {
    generation: u64,
    action: SystemControlAction,
    deadline: Instant,
    cancel_tx: oneshot::Sender<()>,
}

struct OutgoingFileState {
    source_path: PathBuf,
    record: FileTransferRecord,
    protocol: FileTransferProtocol,
    ack_notify: Arc<Notify>,
    acknowledged_chunks: i64,
    last_reported_bytes: i64,
    last_progress_at: i64,
    last_activity_at: i64,
    completion_wait_started: bool,
}

#[derive(Clone)]
struct PendingV3TerminalControl {
    session_id: String,
    device_id: String,
    route: String,
    message: BusinessEnvelope,
    expires_at: i64,
}

#[derive(Clone)]
struct RecentV3OutgoingState {
    device_id: String,
    route: String,
    expires_at: i64,
}

struct IncomingFileState {
    process_lock: Arc<AsyncMutex<()>>,
    writer: Arc<AsyncMutex<tokio::fs::File>>,
    verifier: Arc<AsyncMutex<crate::runtime::utils::FileChecksumVerifier>>,
    record: FileTransferRecord,
    protocol: FileTransferProtocol,
    transfer_token: Option<String>,
    v3_ready_received: bool,
    received_chunks: i64,
    lan_finish_received: bool,
    reorder_buffer: BTreeMap<i64, Vec<u8>>,
    gap_detected_at: Option<i64>,
    last_ack_at: i64,
    last_acknowledged_chunks: i64,
    last_activity_at: i64,
    last_reported_bytes: i64,
    last_progress_at: i64,
    filesystem_upload: Option<filesystem::FilesystemUploadDestination>,
}

#[derive(Clone)]
pub(super) struct PendingFileOfferState {
    from: String,
    route: String,
    envelope_id: Option<String>,
    filesystem_download_id: Option<String>,
    filesystem_upload: Option<filesystem::FilesystemUploadDestination>,
    protocol: FileTransferProtocol,
    payload: FileOfferPayload,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FileTransferProtocol {
    V2,
    V3,
}

pub(super) struct PendingFilesystemRequest {
    pub(super) device_id: String,
    pub(super) expected_response_type: &'static str,
    pub(super) sender: oneshot::Sender<AppResult<BusinessEnvelope>>,
}

pub(super) struct PendingFilesystemUpload {
    pub(super) device_id: String,
    pub(super) destination: filesystem::FilesystemUploadDestination,
}

impl AppRuntime {
    pub fn build(
        app: AppHandle,
        database: Database,
        http: HttpClient,
        developer: crate::developer::DeveloperState,
    ) -> (Self, CloudConnectionManager) {
        let (event_tx, event_rx) = mpsc::unbounded_channel();
        let lan = LanManager::new(database.clone(), event_tx.clone()).with_developer(developer.clone());
        let cloud = CloudConnectionManager::new(
            app.clone(),
            database.clone(),
            http.clone(),
            event_tx.clone(),
        );
        let transport = TransportManager::new(
            database.clone(),
            lan.clone(),
            cloud.clone(),
            developer.clone(),
        );
        let file_v4 = file_v4::FileV4Runtime::new(
            app.clone(),
            database.clone(),
            lan.clone(),
            cloud.clone(),
            http.clone(),
            transport.clone(),
            developer,
        );
        let indicator = TrayIndicator::new(app.clone());
        let music = MusicService::new(
            app.clone(),
            database.clone(),
            transport.clone(),
            indicator.clone(),
        );
        let sysinfo = SysInfoService::new(app.clone(), transport.clone(), indicator.clone());
        let runtime = Self {
            inner: Arc::new(RuntimeInner {
                app,
                database,
                cloud: cloud.clone(),
                lan,
                transport,
                music,
                sysinfo,
                terminal: TerminalManager::new(),
                camera: CameraManager::new(),
                camera_capture: CameraCaptureService::new(event_tx.clone()),
                file_v4,
                indicator,
                state: Mutex::new(RuntimeState {
                    outgoing_files: HashMap::new(),
                    incoming_files: HashMap::new(),
                    file_v3_downloads: HashMap::new(),
                    pending_file_offers: HashMap::new(),
                    pending_filesystem_requests: HashMap::new(),
                    pending_filesystem_uploads: HashMap::new(),
                    remote_filesystem_downloads: HashMap::new(),
                    remote_filesystem_uploads: HashMap::new(),
                    pending_power_actions: HashMap::new(),
                    pending_v3_terminal_controls: HashMap::new(),
                    recent_v3_outgoing: HashMap::new(),
                    next_power_action_generation: 0,
                    cancelled_files: HashSet::new(),
                    cleanup_done: false,
                }),
            }),
        };
        runtime.spawn_event_loop(event_rx);
        (runtime, cloud)
    }

    pub fn activate(&self) -> AppResult<()> {
        self.cleanup_unfinished_transfers()?;
        self.inner.lan.start()?;
        Ok(())
    }

    pub fn restart_lan_after_key_rotation(&self) -> AppResult<()> {
        self.inner.lan.stop();
        self.inner.lan.start()?;
        self.reconcile_device_routes()?;
        Ok(())
    }

    pub fn deactivate(&self) -> AppResult<()> {
        for session_id in self.inner.camera.close_all_host_sessions() {
            self.inner.camera_capture.stop(&session_id);
            self.inner.lan.unregister_camera(&session_id);
        }
        self.inner.lan.stop();
        self.inner.music.stop();
        self.inner.sysinfo.stop();
        let mut state = self.inner.state.lock_unpoisoned();
        let notifiers = state
            .outgoing_files
            .values()
            .map(|outgoing| outgoing.ack_notify.clone())
            .collect::<Vec<_>>();
        let file_v3_downloads = state
            .file_v3_downloads
            .drain()
            .map(|(_, task)| task)
            .collect::<Vec<_>>();
        state.cancelled_files.clear();
        state.outgoing_files.clear();
        state.incoming_files.clear();
        state.pending_v3_terminal_controls.clear();
        state.recent_v3_outgoing.clear();
        state.pending_file_offers.clear();
        state.pending_filesystem_requests.clear();
        state.pending_filesystem_uploads.clear();
        state.remote_filesystem_downloads.clear();
        state.remote_filesystem_uploads.clear();
        drop(state);
        for notify in notifiers {
            notify.notify_one();
        }
        for task in file_v3_downloads {
            task.abort();
        }
        Ok(())
    }

    pub fn reload_music_config(&self) {
        self.inner.music.notify_config_change();
    }

    pub fn handle_local_ready(&self, window_label: &str) {
        self.inner.music.handle_local_ready(window_label);
    }

    pub fn handle_local_music_alive(&self, window_label: &str) {
        self.inner.music.handle_local_alive(window_label);
    }

    pub fn handle_local_sysinfo_alive(&self, window_label: &str) {
        self.inner.sysinfo.handle_local_alive(window_label);
    }

    pub fn end_local_castboard(&self, window_label: &str) {
        self.inner.music.end_local_session(window_label);
        self.inner.sysinfo.end_local_session(window_label);
    }

    pub(crate) fn execute_local_media_control(
        &self,
        action: SystemControlAction,
    ) -> Result<(), String> {
        if !matches!(
            action,
            SystemControlAction::Play
                | SystemControlAction::Pause
                | SystemControlAction::Next
                | SystemControlAction::Previous
        ) {
            return Err("CastBoard only supports media control actions".to_string());
        }

        self.execute_system_control_command("castboard".to_string(), action, None, None, None);
        Ok(())
    }

    pub async fn send_text(&self, payload: SendTextPayload) -> AppResult<TextMessageRecord> {
        let text = payload.text.trim().to_string();
        if text.is_empty() {
            return Err(AppError::localized(self.user_text(TextKey::MessageEmpty)));
        }
        if text.chars().count() > MAX_TEXT_LENGTH {
            return Err(AppError::localized(self.user_text(TextKey::MessageTooLong)));
        }

        let message_id = Uuid::new_v4().to_string();

        let envelope = BusinessEnvelope::from_payload(
            TEXT_MESSAGE_TYPE,
            TextMessagePayload {
                message_id: message_id.clone(),
                text,
            },
        )?;
        let route = self
            .send_business_message(&payload.device_id, envelope)
            .await?;
        let record = TextMessageRecord {
            message_id,
            device_id: payload.device_id.clone(),
            direction: "outbound".to_string(),
            text: payload.text.trim().to_string(),
            route,
            created_at: unix_now_millis(),
            delivered_at: None,
        };
        self.inner.database.save_message(&record)?;
        self.emit_messages()?;
        info!(device_id = %payload.device_id, "text message sent");
        Ok(record)
    }

    pub fn pick_file_paths(&self, multiple: bool) -> AppResult<Vec<String>> {
        let dialog = FileDialog::new();
        let paths = if multiple {
            dialog.pick_files().unwrap_or_default()
        } else {
            dialog.pick_file().into_iter().collect()
        };
        Ok(paths
            .into_iter()
            .map(|item| item.to_string_lossy().to_string())
            .collect())
    }

    pub fn pick_folder_paths(&self, multiple: bool) -> AppResult<Vec<String>> {
        let dialog = FileDialog::new();
        let paths = if multiple {
            dialog.pick_folders().unwrap_or_default()
        } else {
            dialog.pick_folder().into_iter().collect()
        };
        Ok(paths
            .into_iter()
            .map(|item| item.to_string_lossy().to_string())
            .collect())
    }

    pub fn pick_folder_path(&self) -> AppResult<Option<String>> {
        Ok(FileDialog::new()
            .pick_folder()
            .map(|item| item.to_string_lossy().to_string()))
    }

    pub fn clear_transfers(&self) -> AppResult<()> {
        self.inner.database.clear_transfers()?;
        self.emit_transfers()?;
        Ok(())
    }

    pub fn replace_cached_devices(
        &self,
        devices: Vec<DeviceInfo>,
        cloud_snapshot: bool,
    ) -> AppResult<Vec<DeviceInfo>> {
        device_presence::replace_all(
            &self.inner.database,
            &self.inner.app,
            &self.inner.lan.trusted_member_states(),
            &self.inner.lan.trusted_member_types(),
            &self.inner.lan.peer_endpoints(),
            devices,
            cloud_snapshot,
        )
    }

    pub fn reset_cached_device_presence(&self) -> AppResult<Vec<DeviceInfo>> {
        device_presence::reset_cached_presence(&self.inner.database, &self.inner.app)
    }

    pub fn remove_cached_device(&self, device_id: &str) -> AppResult<Vec<DeviceInfo>> {
        device_presence::remove_cached(&self.inner.database, &self.inner.app, device_id)
    }

    pub fn list_lan_pairing_candidates(&self) -> Vec<LanPairingCandidate> {
        self.inner.lan.list_pairing_candidates()
    }

    pub fn list_lan_pairing_requests(&self) -> Vec<crate::models::LanPairingRequest> {
        self.inner.lan.list_pending_pairing_requests()
    }

    pub fn create_pair_string(&self, legacy: bool) -> AppResult<String> {
        self.inner.lan.create_pair_string(legacy)
    }

    pub fn start_lan_pairing(&self, payload: StartLanPairingPayload) -> AppResult<()> {
        self.inner.lan.start_pairing(&payload.device_id)
    }

    pub fn respond_lan_pairing(&self, payload: LanPairingDecisionPayload) -> AppResult<()> {
        self.inner
            .lan
            .respond_pairing(&payload.request_id, payload.accepted)
    }

    pub fn forget_lan_trust(&self, device_id: &str) -> AppResult<Vec<DeviceInfo>> {
        self.inner.lan.forget_trust(device_id)?;
        self.reconcile_device_routes()
    }

    fn spawn_event_loop(&self, mut event_rx: mpsc::UnboundedReceiver<RuntimeEvent>) {
        let runtime = self.clone();
        tauri::async_runtime::spawn(async move {
            info!("runtime event loop started");
            let mut dispatcher = PeerDispatcher::new(move |event| {
                let runtime = runtime.clone();
                async move {
                    runtime.handle_event(event).await;
                }
            });
            while let Some(event) = event_rx.recv().await {
                dispatcher.dispatch(event).await;
            }
            info!("runtime event loop stopped");
        });
    }

    async fn handle_event(&self, event: RuntimeEvent) {
        match event {
            RuntimeEvent::AuthInvalidated(message) => {
                warn!(%message, "runtime received auth invalidation");
            }
            RuntimeEvent::CloudConnected => {
                info!("runtime received cloud connected");
                let _ = self.activate();
                self.retry_file_v3_terminal_controls("cloud", None).await;
            }
            RuntimeEvent::CloudDisconnected(reason) => {
                warn!(
                    reason = reason.as_deref().unwrap_or("unknown"),
                    "runtime received cloud disconnected"
                );
                self.clear_filesystem_uploads_for_route("cloud");
            }
            RuntimeEvent::CloudUnavailable => {
                debug!("runtime received cloud unavailable");
                let _ = device_presence::mark_cloud_unavailable(
                    &self.inner.database,
                    &self.inner.app,
                    &self.inner.lan.trusted_member_states(),
                    &self.inner.lan.trusted_member_types(),
                    &self.inner.lan.peer_endpoints(),
                );
            }
            RuntimeEvent::CloudRelay {
                from,
                envelope_id,
                correlation_id,
                message,
            } => {
                if message.message_type != CAMERA_FRAME_TYPE
                    && message.message_type != CAMERA_V2_FRAME_TYPE
                {
                    debug!(%from, message_type = %message.message_type, "runtime received cloud relay");
                }
                self
                    .handle_business_message(&from, "cloud", envelope_id, correlation_id, message)
                    .await;
            }
            RuntimeEvent::DevicePresence {
                device_id,
                online,
                payload,
            } => {
                debug!(%device_id, online = online, "runtime received device presence");
                if !online {
                    self.clear_filesystem_uploads(&device_id, "cloud");
                    self.inner.terminal.close_for_device(&device_id);
                    self.handle_camera_device_disconnected(&device_id);
                }
                let _ = device_presence::update_one(
                    &self.inner.database,
                    &self.inner.app,
                    &self.inner.lan.trusted_member_states(),
                    &self.inner.lan.trusted_member_types(),
                    &self.inner.lan.peer_endpoints(),
                    &device_id,
                    online,
                    payload.clone(),
                );
            }
            RuntimeEvent::DevicesSnapshot(devices) => {
                debug!(count = devices.len(), "runtime received devices snapshot");
                let _ = self.replace_cached_devices(devices, true);
            }
            RuntimeEvent::LanDiscovered {
                device_id,
                ip,
                port,
                source,
            } => {
                info!(%device_id, %ip, port = port, %source, "LAN device discovered");
            }
            RuntimeEvent::LanConnected { device_id } => {
                info!(%device_id, "runtime received lan connected");
                let _ = self.reconcile_device_routes();
                self.retry_file_v3_terminal_controls("lan", Some(&device_id)).await;
            }
            RuntimeEvent::LanDisconnected { device_id } => {
                warn!(%device_id, "runtime received lan disconnected");
                self.clear_filesystem_uploads(&device_id, "lan");
                let _ = self.reconcile_device_routes();
            }
            RuntimeEvent::LanDeviceReachable { device_id } => {
                debug!(%device_id, "runtime received lan device reachable");
                let _ = self.reconcile_device_routes();
            }
            RuntimeEvent::LanDeviceUnreachable { device_id } => {
                debug!(%device_id, "runtime received lan device unreachable");
                let _ = self.reconcile_device_routes();
            }
            RuntimeEvent::LanDeviceStateChanged { device_id } => {
                debug!(%device_id, "runtime received lan device state changed");
                let _ = self.reconcile_device_routes();
            }
            RuntimeEvent::LanKeyChanged { device_id, name } => {
                warn!(%device_id, "runtime received lan key changed");
                let _ = self.reconcile_device_routes();
                let _ = self.inner.app.emit(
                    "lan-key-changed",
                    serde_json::json!({
                        "deviceId": device_id,
                        "name": name,
                    }),
                );
            }
            RuntimeEvent::LanSendFailed {
                device_id,
                messages,
            } => {
                warn!(%device_id, count = messages.len(), "runtime received failed lan sends");
                for message in messages {
                    if message.message.message_type.starts_with("file.v3.") {
                        if self.remember_file_v3_terminal_control(
                            &device_id,
                            "lan",
                            message.message.clone(),
                        ) {
                            warn!(
                                %device_id,
                                message_type = %message.message.message_type,
                                "retained direct file.v3 terminal control message for LAN retry"
                            );
                        } else {
                            warn!(
                                %device_id,
                                message_type = %message.message.message_type,
                                "discarded non-terminal direct file.v3 control message after LAN delivery failure"
                            );
                        }
                        continue;
                    }
                    if self.inner.cloud.is_connected() {
                        let _ = self.inner.cloud.send_relay(
                            &device_id,
                            message.message,
                            message.envelope_id,
                            message.correlation_id,
                        );
                    }
                }
            }
            RuntimeEvent::LanMessage {
                from,
                envelope_id,
                correlation_id,
                message,
            } => {
                if message.message_type != CAMERA_FRAME_TYPE {
                    debug!(%from, message_type = %message.message_type, "runtime received lan message");
                }
                self
                    .handle_business_message(
                        &from,
                        "lan",
                        Some(envelope_id),
                        correlation_id,
                        message,
                    )
                    .await;
            }
            RuntimeEvent::LanTransferFrame { session_id, frame } => {
                debug!(%session_id, "runtime received lan transfer frame");
                let _ = self.handle_lan_transfer_frame(&session_id, frame).await;
            }
            RuntimeEvent::LanTransferClosed { session_id } => {
                debug!(%session_id, "runtime received lan transfer closed");
                let _ = self.handle_lan_transfer_closed(&session_id);
            }
            RuntimeEvent::LanCameraFramesReady { session_id } => {
                for frame in self.inner.lan.take_camera_frames(&session_id) {
                    self.handle_lan_camera_frame(&session_id, frame);
                }
            }
            RuntimeEvent::LanCameraConnected { session_id } => {
                self.handle_lan_camera_connected(&session_id).await;
            }
            RuntimeEvent::LanCameraClosed { session_id } => {
                self.handle_lan_camera_closed(&session_id).await;
            }
            RuntimeEvent::NativeCameraFramesReady { session_id } => {
                if let Some((generation, keyframe, payload)) = self.inner.camera_capture.take_frame(&session_id) {
                    self.handle_native_camera_frame(&session_id, generation, keyframe, payload).await;
                }
            }
            RuntimeEvent::NativeCameraStopped { session_id, generation } => {
                self.handle_native_camera_stopped(&session_id, generation).await;
            }
            RuntimeEvent::NativeCameraFailed { session_id, generation, message } => {
                self.handle_native_camera_failed(&session_id, generation, message).await;
            }
            RuntimeEvent::LanPairingRequested(request) => {
                debug!(device_id = %request.device_id, reason = %request.reason, "runtime received lan pairing request");
                let device_name = if request.name.trim().is_empty() {
                    request.device_id.clone()
                } else {
                    request.name.clone()
                };
                let body = self.user_message(
                    TextKey::PairingRequestBody,
                    &[("name", device_name), ("code", request.code.clone())],
                );
                let initiated_locally = request.initiated_locally;
                let _ = self.inner.app.emit(LAN_PAIRING_REQUESTED_EVENT, request);
                if !initiated_locally {
                    let _ = self.notify(TextKey::PairingRequestTitle, &[], &body);
                }
                let _ = crate::shell::show_main_window(&self.inner.app, None);
            }
            RuntimeEvent::LanPairingCompleted(payload) => {
                debug!(
                    device_id = %payload.device_id,
                    request_id = %payload.request_id,
                    "runtime received lan pairing completed"
                );
                let _ = self.reconcile_device_routes();
                let _ = self.inner.app.emit(LAN_PAIRING_COMPLETED_EVENT, payload);
            }
            RuntimeEvent::LanPairingFailed(payload) => {
                debug!(
                    device_id = %payload.device_id,
                    request_id = %payload.request_id,
                    reason = %payload.reason,
                    "runtime received lan pairing failed"
                );
                let _ = self.inner.app.emit(LAN_PAIRING_FAILED_EVENT, payload);
            }
            RuntimeEvent::LanPairingCandidatesUpdated(candidates) => {
                debug!(
                    count = candidates.len(),
                    "runtime received lan pairing candidates"
                );
                let _ = self
                    .inner
                    .app
                    .emit(LAN_PAIRING_CANDIDATES_UPDATED_EVENT, candidates);
            }
        }
    }

    fn schedule_delayed_power_action(
        &self,
        device_id: &str,
        route: &str,
        action: SystemControlAction,
        delay_seconds: u64,
    ) {
        let connection = PowerActionConnection {
            device_id: device_id.to_string(),
            route: route.to_string(),
        };
        let delay = Duration::from_secs(delay_seconds);
        let deadline = Instant::now() + delay;
        let (generation, cancel_rx, replaced_action) = {
            let mut state = self.inner.state.lock_unpoisoned();
            state.next_power_action_generation = state.next_power_action_generation.wrapping_add(1);
            let generation = state.next_power_action_generation;
            let (cancel_tx, cancel_rx) = oneshot::channel();
            let replaced_action = state.pending_power_actions.insert(
                connection.clone(),
                PendingPowerAction {
                    generation,
                    action,
                    deadline,
                    cancel_tx,
                },
            );
            (generation, cancel_rx, replaced_action)
        };
        if let Some(replaced_action) = replaced_action {
            let _ = replaced_action.cancel_tx.send(());
        }
        let runtime = self.clone();
        tauri::async_runtime::spawn(async move {
            tokio::select! {
                _ = tokio::time::sleep_until(deadline) => {}
                _ = cancel_rx => return,
            }
            if !runtime.take_pending_power_action(&connection, generation) {
                return;
            }
            runtime.execute_system_control_command(connection.device_id, action, None, None, None);
        });
    }

    fn cancel_pending_power_action(&self, device_id: &str, route: &str) -> bool {
        let pending_action = self
            .inner
            .state
            .lock_unpoisoned()
            .pending_power_actions
            .remove(&PowerActionConnection {
                device_id: device_id.to_string(),
                route: route.to_string(),
            });
        if let Some(pending_action) = pending_action {
            let _ = pending_action.cancel_tx.send(());
            true
        } else {
            false
        }
    }

    fn take_pending_power_action(
        &self,
        connection: &PowerActionConnection,
        generation: u64,
    ) -> bool {
        let mut state = self.inner.state.lock_unpoisoned();
        if state
            .pending_power_actions
            .get(connection)
            .is_none_or(|pending_action| pending_action.generation != generation)
        {
            return false;
        }
        state.pending_power_actions.remove(connection);
        true
    }

    fn pending_power_action(
        &self,
        device_id: &str,
        route: &str,
    ) -> Option<PendingPowerActionPayload> {
        let state = self.inner.state.lock_unpoisoned();
        let pending_action = state.pending_power_actions.get(&PowerActionConnection {
            device_id: device_id.to_string(),
            route: route.to_string(),
        })?;
        let remaining_ms = pending_action.deadline.saturating_duration_since(Instant::now())
            .as_millis()
            .try_into()
            .unwrap_or(u64::MAX);
        Some(PendingPowerActionPayload {
            action: pending_action.action.as_str().to_string(),
            remaining_ms,
        })
    }

    fn execute_system_control_command(
        &self,
        from: String,
        action: SystemControlAction,
        volume: Option<i32>,
        target_mac: Option<String>,
        request_id: Option<String>,
    ) {
        let runtime = self.clone();
        tauri::async_runtime::spawn(async move {
            let result = tokio::task::spawn_blocking(move || {
                execute_system_control(action, volume, target_mac.as_deref())
            })
            .await;
            match result {
                Ok(Ok(SystemControlExecution::Executed)) => {
                    info!(%from, action = action.as_str(), "system control command executed");
                    if let Some(request_id) = request_id.as_deref() {
                        runtime.send_system_control_command_ack(&from, request_id).await;
                    }
                }
                Ok(Ok(SystemControlExecution::Ignored)) => {
                    if let Some(request_id) = request_id.as_deref() {
                        runtime
                            .send_system_control_command_error(
                                &from,
                                request_id,
                                "colink:system-control.command_rejected.v1",
                                "System control command is unavailable",
                            )
                            .await;
                    }
                }
                Ok(Err(error)) => {
                    warn!(%from, action = action.as_str(), %error, "system control command failed");
                    if let Some(request_id) = request_id.as_deref() {
                        let reason = if matches!(
                            error.kind(),
                            std::io::ErrorKind::NotConnected | std::io::ErrorKind::Unsupported
                        ) {
                            "colink:system-control.command_rejected.v1"
                        } else {
                            "colink:system-control.command_failed.v1"
                        };
                        runtime
                            .send_system_control_command_error(
                                &from,
                                request_id,
                                reason,
                                "System control command failed",
                            )
                            .await;
                    }
                }
                Err(error) => {
                    warn!(%from, action = action.as_str(), %error, "system control task failed");
                    if let Some(request_id) = request_id.as_deref() {
                        runtime
                            .send_system_control_command_error(
                                &from,
                                request_id,
                                "colink:system-control.command_failed.v1",
                                "System control command failed",
                            )
                            .await;
                    }
                }
            }
        });
    }

    async fn handle_business_message(
        &self,
        from: &str,
        route: &str,
        envelope_id: Option<String>,
        correlation_id: Option<String>,
        message: BusinessEnvelope,
    ) {
        self.inner.indicator.trigger(&message.message_type);
        if message.message_type.starts_with("file.v4.") {
            let is_offer = message.message_type == crate::protocol::FILE_V4_OFFER_TYPE;
            let correlation = correlation_id.as_deref().or(envelope_id.as_deref());
            let filesystem_download_id = is_offer
                .then(|| {
                    message
                        .payload
                        .get("sessionId")
                        .and_then(|value| value.as_str())
                })
                .flatten()
                .and_then(|session_id| {
                    self.associate_remote_filesystem_file_offer(from, correlation, session_id)
                });
            let filesystem_upload = is_offer
                .then(|| self.consume_filesystem_upload(from, correlation))
                .flatten();
            let purpose = (filesystem_download_id.is_some() || filesystem_upload.is_some())
                .then(|| "filesystemDownload".to_string());
            let filesystem_request_id = filesystem_download_id.clone();
            if let Err(error) = self
                .inner
                .file_v4
                .handle(from, correlation_id, filesystem_upload, purpose, message)
                .await
            {
                if let Some(request_id) = filesystem_request_id {
                    self.fail_remote_filesystem_download(
                        &request_id,
                        self.user_text(crate::i18n::TextKey::TransferGeneric),
                    );
                }
                tracing::warn!(%from, %error, "file.v4 message handling failed");
            }
            return;
        }
        match message.message_type.as_str() {
            TEXT_MESSAGE_TYPE => {
                if let Ok(payload) = serde_json::from_value::<TextMessagePayload>(message.payload) {
                    let record = TextMessageRecord {
                        message_id: payload.message_id.clone(),
                        device_id: from.to_string(),
                        direction: "inbound".to_string(),
                        text: payload.text.clone(),
                        route: route.to_string(),
                        created_at: unix_now_millis(),
                        delivered_at: None,
                    };
                    match self.inner.database.save_message_if_absent(&record) {
                        Ok(inserted) => {
                            if inserted {
                                let _ = self.emit_messages();
                                let _ = self.notify(
                                    TextKey::MessageFromTitle,
                                    &[("name", self.lookup_device_name(from))],
                                    &payload.text,
                                );
                                let _ = crate::shell::show_main_window(
                                    &self.inner.app,
                                    Some(&self.device_route("/transfers", from)),
                                );
                                info!(%from, %route, "text message received");
                            }
                            let receipt = BusinessEnvelope::from_payload(
                                TEXT_MESSAGE_RECEIPT_TYPE,
                                TextMessageReceiptPayload {
                                    message_id: payload.message_id,
                                },
                            );
                            match receipt {
                                Ok(receipt) => {
                                    if let Err(error) = self.send_business_message(from, receipt).await {
                                        warn!(%from, %error, "failed to send text message receipt");
                                    }
                                }
                                Err(error) => warn!(%from, %error, "failed to create text message receipt"),
                            }
                        }
                        Err(error) => warn!(%from, %error, "failed to persist text message"),
                    }
                }
            }
            TEXT_MESSAGE_RECEIPT_TYPE => {
                let Ok(payload) = serde_json::from_value::<TextMessageReceiptPayload>(message.payload) else {
                    warn!(%from, "received malformed text message receipt");
                    return;
                };
                match self.inner.database.mark_outbound_message_delivered(
                    &payload.message_id,
                    from,
                    unix_now_millis(),
                ) {
                    Ok(true) => {
                        let _ = self.emit_messages();
                        info!(%from, message_id = %payload.message_id, "text message delivered");
                    }
                    Ok(false) => debug!(%from, message_id = %payload.message_id, "ignored unmatched text message receipt"),
                    Err(error) => warn!(%from, %error, "failed to persist text message receipt"),
                }
            }
            FILE_OFFER_TYPE => {
                if let Ok(payload) = serde_json::from_value::<FileOfferPayload>(message.payload) {
                    let _ = self
                        .handle_file_offer(
                            from,
                            route,
                            envelope_id,
                            correlation_id,
                            payload,
                            FileTransferProtocol::V2,
                        )
                        .await;
                }
            }
            FILE_V3_OFFER_TYPE => {
                if let Ok(payload) = serde_json::from_value::<FileV3OfferPayload>(message.payload) {
                    if payload.file_size < 0
                        || uuid::Uuid::parse_str(&payload.session_id)
                            .ok()
                            .and_then(|value| value.get_version())
                            != Some(uuid::Version::Random)
                    {
                        return;
                    }
                    let v2_shape = FileOfferPayload {
                        session_id: payload.session_id,
                        file_name: payload.file_name,
                        file_size: payload.file_size,
                        total_chunks: 0,
                        chunk_size: crate::models::FILE_CHUNK_SIZE as i64,
                        checksum: payload.checksum,
                    };
                    let _ = self
                        .handle_file_offer(
                            from,
                            route,
                            envelope_id,
                            correlation_id,
                            v2_shape,
                            FileTransferProtocol::V3,
                        )
                        .await;
                }
            }
            FILE_ACCEPT_TYPE => {
                if let Ok(payload) = serde_json::from_value::<FileAcceptPayload>(message.payload) {
                    let runtime = self.clone();
                    tauri::async_runtime::spawn(async move {
                        let _ = runtime.start_file_send(payload).await;
                    });
                }
            }
            FILE_V3_ACCEPT_TYPE => {
                if let Ok(payload) = serde_json::from_value::<FileV3AcceptPayload>(message.payload) {
                    let runtime = self.clone();
                    let route = route.to_string();
                    let session_id = payload.session_id.clone();
                    tauri::async_runtime::spawn(async move {
                        if let Err(error) = runtime.start_file_v3_send(payload, &route).await {
                            warn!(%session_id, %error, "failed to start file.v3 transfer");
                        }
                    });
                }
            }
            FILE_REJECT_TYPE => {
                if let Ok(payload) = serde_json::from_value::<FileRejectPayload>(message.payload) {
                    let _ = self.finish_outgoing_transfer(
                        &payload.session_id,
                        "rejected",
                        self.transfer_error_from_peer(Some(&payload.reason), Some(&payload.message)),
                        None,
                    );
                }
            }
            FILE_READY_TYPE => {
                if let Ok(payload) = serde_json::from_value::<FileReadyPayload>(message.payload) {
                    let _ = self.mark_incoming_route(&payload.session_id, TransferRoute::Lan);
                }
            }
            FILE_V3_READY_TYPE => {
                if let Ok(payload) = serde_json::from_value::<FileV3ReadyPayload>(message.payload) {
                    self.start_file_v3_download(from.to_string(), route.to_string(), payload);
                }
            }
            FILE_CHUNK_TYPE => {
                if let Ok(payload) = serde_json::from_value::<FileChunkPayload>(message.payload) {
                    let _ = self.handle_file_chunk(payload).await;
                }
            }
            FILE_V3_CHUNK_TYPE => {
                if let Ok(payload) = serde_json::from_value::<FileChunkPayload>(message.payload) {
                    let _ = self.handle_file_v3_chunk(from, route, payload).await;
                }
            }
            FILE_ACK_TYPE => {
                if let Ok(payload) = serde_json::from_value::<FileAckPayload>(message.payload) {
                    let _ = self.handle_file_ack(payload);
                }
            }
            FILE_V3_ACK_TYPE => {
                if let Ok(payload) = serde_json::from_value::<FileAckPayload>(message.payload) {
                    let _ = self.handle_file_v3_ack(from, route, payload);
                }
            }
            FILE_RETRANSMIT_TYPE => {
                if let Ok(payload) =
                    serde_json::from_value::<FileRetransmitPayload>(message.payload)
                {
                    let runtime = self.clone();
                    tauri::async_runtime::spawn(async move {
                        let _ = runtime
                            .retransmit_file_chunk(&payload.session_id, payload.chunk_index, false)
                            .await;
                    });
                }
            }
            FILE_V3_RETRANSMIT_TYPE => {
                if let Ok(payload) = serde_json::from_value::<FileRetransmitPayload>(message.payload) {
                    let runtime = self.clone();
                    let from = from.to_string();
                    let route = route.to_string();
                    tauri::async_runtime::spawn(async move {
                        let _ = runtime
                            .retransmit_file_v3_chunk(
                                &from,
                                &route,
                                &payload.session_id,
                                payload.chunk_index,
                            )
                            .await;
                    });
                }
            }
            FILE_V3_FINISH_TYPE => {
                if let Ok(payload) = serde_json::from_value::<FileFinishPayload>(message.payload) {
                    let _ = self.handle_file_v3_finish(from, route, payload).await;
                }
            }
            FILE_DONE_TYPE => {
                if let Ok(payload) = serde_json::from_value::<FileDonePayload>(message.payload) {
                    let status = if payload.success {
                        "completed"
                    } else {
                        "failed"
                    };
                    let _ = self.finish_outgoing_transfer(
                        &payload.session_id,
                        status,
                        self.transfer_error_from_peer(payload.reason.as_deref(), payload.message.as_deref()),
                        None,
                    );
                }
            }
            FILE_V3_DONE_TYPE => {
                if let Ok(payload) = serde_json::from_value::<FileDonePayload>(message.payload) {
                    let _ = self.handle_file_v3_done(from, route, payload);
                }
            }
            FILE_CANCEL_TYPE => {
                if let Ok(payload) = serde_json::from_value::<FileCancelPayload>(message.payload) {
                    let _ = self.handle_file_cancel(
                        &payload.session_id,
                        payload.reason,
                        Some(payload.message),
                    );
                }
            }
            FILE_V3_REJECT_TYPE => {
                if let Ok(payload) = serde_json::from_value::<FileRejectPayload>(message.payload) {
                    let _ = self.handle_file_v3_reject(from, route, payload);
                }
            }
            FILE_V3_CANCEL_TYPE => {
                if let Ok(payload) = serde_json::from_value::<FileCancelPayload>(message.payload) {
                    let _ = self.handle_file_v3_cancel(from, route, payload);
                }
            }
            MUSIC_ALIVE_TYPE => {
                let music = self.inner.music.clone();
                let from = from.to_string();
                tauri::async_runtime::spawn(async move {
                    music.handle_alive(&from).await;
                });
            }
            MUSIC_REQUEST_TYPE => {
                let music = self.inner.music.clone();
                let from = from.to_string();
                tauri::async_runtime::spawn(async move {
                    music.handle_request(&from, envelope_id).await;
                });
            }
            SYSINFO_ALIVE_TYPE => {
                let sysinfo = self.inner.sysinfo.clone();
                let from = from.to_string();
                tauri::async_runtime::spawn(async move {
                    sysinfo.handle_alive(&from).await;
                });
            }
            FS_ROOTS_TYPE | FS_LIST_TYPE | FS_STAT_TYPE | FS_DOWNLOAD_TYPE | FS_UPLOAD_TYPE => {
                self
                    .handle_filesystem_message(
                        from,
                        route,
                        envelope_id.or(correlation_id),
                        message,
                    )
                    .await;
            }
            FS_ROOTS_RESULT_TYPE | FS_LIST_RESULT_TYPE | FS_STAT_RESULT_TYPE | FS_UPLOAD_READY_TYPE => {
                self.complete_filesystem_request(
                    from,
                    correlation_id.as_deref().or(envelope_id.as_deref()),
                    &message,
                );
            }
            FS_ERROR_TYPE => {
                let request_id = correlation_id.as_deref().or(envelope_id.as_deref());
                self.complete_filesystem_request(from, request_id, &message);
                self.complete_remote_filesystem_download_error(from, request_id, &message);
            }
            SYSTEM_CONTROL_COMMAND_TYPE => {
                let response_request_id = envelope_id
                    .clone()
                    .filter(|_| self.supports_system_control_command_ack(from, route));
                let Ok(payload) = serde_json::from_value::<SystemControlCommandPayload>(message.payload)
                else {
                    if let Some(request_id) = response_request_id.as_deref() {
                        self.send_system_control_command_error(
                            from,
                            request_id,
                            "colink:system-control.invalid_request.v1",
                            "Invalid system control command",
                        )
                        .await;
                    }
                    return;
                };
                let Some(action) = SystemControlAction::parse(&payload.action) else {
                    return;
                };
                if !action.accepts_volume(payload.volume)
                    || !action.accepts_target_mac(payload.target_mac.as_deref())
                {
                    if action != SystemControlAction::WakeOnLan {
                        if let Some(request_id) = response_request_id.as_deref() {
                            self.send_system_control_command_error(
                                from,
                                request_id,
                                "colink:system-control.invalid_request.v1",
                                "Invalid system control command",
                            )
                            .await;
                        }
                    }
                    return;
                }
                if action == SystemControlAction::CancelPower {
                    if self.cancel_pending_power_action(from, route) {
                        if let Some(request_id) = response_request_id.as_deref() {
                            self.send_system_control_command_ack(from, request_id).await;
                        }
                    }
                    return;
                }
                let delay_seconds = action
                    .supports_delay()
                    .then(|| payload.delay.unwrap_or_default().max(0) as u64);
                if let Some(delay_seconds) = delay_seconds.filter(|delay| *delay > 0) {
                    if !can_schedule_system_control_action(action) {
                        if let Some(request_id) = response_request_id.as_deref() {
                            self.send_system_control_command_error(
                                from,
                                request_id,
                                "colink:system-control.command_rejected.v1",
                                "System control command is unavailable",
                            )
                            .await;
                        }
                        return;
                    }
                    self.schedule_delayed_power_action(from, route, action, delay_seconds);
                    if let Some(request_id) = response_request_id.as_deref() {
                        self.send_system_control_command_ack(from, request_id).await;
                    }
                    return;
                }
                self.execute_system_control_command(
                    from.to_string(),
                    action,
                    payload.volume,
                    payload.target_mac,
                    response_request_id,
                );
            }
            SYSTEM_CONTROL_QUERY_TYPE => {
                let Some(request_id) = envelope_id else {
                    warn!(%from, "ignored system control query without envelope id");
                    return;
                };
                let Ok(payload) = serde_json::from_value::<SystemControlQueryPayload>(message.payload)
                else {
                    self.send_system_control_query_error(
                        from,
                        &request_id,
                        "colink:system-control.invalid_request.v1",
                        "Invalid system state query",
                    )
                    .await;
                    return;
                };
                if payload.fields.is_empty() {
                    self.send_system_control_query_error(
                        from,
                        &request_id,
                        "colink:system-control.invalid_request.v1",
                        "System state query fields must not be empty",
                    )
                    .await;
                    return;
                }
                let queries_pending_power = payload.fields.iter().any(|field| field == "pending-power");
                let runtime = self.clone();
                let from = from.to_string();
                let route = route.to_string();
                tauri::async_runtime::spawn(async move {
                    let result = tokio::task::spawn_blocking(move || query_system_control(&payload.fields))
                        .await;
                    match result {
                        Ok(Ok(mut payload)) => {
                            if queries_pending_power {
                                payload.pending_power = Some(runtime.pending_power_action(&from, &route));
                            }
                            runtime
                                .send_system_control_query_result(&from, &request_id, payload)
                                .await;
                        }
                        Ok(Err(error)) => {
                            warn!(%from, %error, "system state query failed");
                            runtime
                                .send_system_control_query_error(
                                    &from,
                                    &request_id,
                                    "colink:system-control.query_failed.v1",
                                    "Failed to read system state",
                                )
                                .await;
                        }
                        Err(error) => {
                            warn!(%from, %error, "system state query task failed");
                            runtime
                                .send_system_control_query_error(
                                    &from,
                                    &request_id,
                                    "colink:system-control.query_failed.v1",
                                    "Failed to read system state",
                                )
                                .await;
                        }
                    }
                });
            }
            TERMINAL_OPEN_TYPE => {
                let Some(request_id) = envelope_id else { return; };
                let Ok(payload) = serde_json::from_value::<TerminalOpenPayload>(message.payload) else { return; };
                let response = match self.inner.terminal.open(self.clone(), from.to_string(), payload.session_id.clone(), payload.cols, payload.rows, payload.env) {
                    Ok(()) => TerminalOpenAckPayload { session_id: payload.session_id, accepted: true, reason: None, message: None },
                    Err(error) => TerminalOpenAckPayload { session_id: payload.session_id, accepted: false, reason: Some("colink:terminal.spawn_failed.v1".to_string()), message: Some(error.to_string()) },
                };
                if let Ok(message) = BusinessEnvelope::from_payload(TERMINAL_OPEN_ACK_TYPE, response) {
                    let _ = self.send_business_message_with_correlation(from, message, Some(request_id)).await;
                }
            }
            TERMINAL_DATA_TYPE => {
                let Ok(payload) = serde_json::from_value::<TerminalDataPayload>(message.payload) else { return; };
                if payload.stream == "input" {
                    match STANDARD.decode(payload.data) {
                        Ok(data) => {
                            if let Err(error) = self.inner.terminal.write(from, &payload.session_id, &data) {
                                tracing::warn!(from, session_id = %payload.session_id, %error, "terminal input write failed");
                            }
                        }
                        Err(error) => tracing::warn!(from, session_id = %payload.session_id, %error, "terminal input decoding failed"),
                    }
                } else if payload.stream == "output" && self.inner.terminal.is_remote_session(from, &payload.session_id) {
                    self.emit_terminal_event(self::terminal::TerminalUiEvent { session_id: payload.session_id, kind: "output".to_string(), data: Some(payload.data), exit_code: None, message: None });
                }
            }
            TERMINAL_RESIZE_TYPE => {
                let Ok(payload) = serde_json::from_value::<TerminalResizePayload>(message.payload) else { return; };
                if let Err(error) = self.inner.terminal.resize(from, &payload.session_id, payload.cols, payload.rows) {
                    tracing::warn!(from, session_id = %payload.session_id, %error, "terminal resize failed");
                }
            }
            TERMINAL_CLOSE_TYPE => {
                let Ok(payload) = serde_json::from_value::<TerminalClosePayload>(message.payload) else { return; };
                if self.inner.terminal.close_remote_session(from, &payload.session_id) {
                    self.emit_terminal_event(self::terminal::TerminalUiEvent { session_id: payload.session_id, kind: "closed".to_string(), data: None, exit_code: payload.exit_code, message: None });
                } else {
                    self.inner.terminal.close_for_session(from, &payload.session_id);
                }
            }
            TERMINAL_OPEN_ACK_TYPE => {
                let Ok(payload) = serde_json::from_value::<TerminalOpenAckPayload>(message.payload) else { return; };
                if self.inner.terminal.accept_remote_session(from, &payload.session_id, correlation_id.as_deref()) {
                    if !payload.accepted { self.inner.terminal.discard_remote_session(&payload.session_id); }
                    self.emit_terminal_event(self::terminal::TerminalUiEvent { session_id: payload.session_id, kind: if payload.accepted { "opened" } else { "failed" }.to_string(), data: None, exit_code: None, message: payload.message.or(payload.reason) });
                }
            }
            CAMERA_LIST_TYPE => {
                let Some(request_id) = envelope_id else { return; };
                if serde_json::from_value::<CameraListPayload>(message.payload).is_err() { return; }
                let response_payload = match self.inner.camera_capture.list_devices() {
                    Ok(cameras) => CameraListResultPayload {
                        cameras,
                        reason: None,
                        message: None,
                    },
                    Err(error) => {
                        tracing::warn!(%error, "native camera enumeration failed");
                        CameraListResultPayload {
                            cameras: Vec::new(),
                            reason: Some("colink:camera.list_failed.v1".to_string()),
                            message: Some(error.to_string()),
                        }
                    }
                };
                if let Ok(response) = BusinessEnvelope::from_payload(CAMERA_LIST_RESULT_TYPE, response_payload) {
                    let _ = self.send_business_message_with_correlation(from, response, Some(request_id)).await;
                }
            }
            CAMERA_LIST_RESULT_TYPE => {
                let Ok(payload) = serde_json::from_value::<CameraListResultPayload>(message.payload) else { return; };
                self.handle_camera_list_result(from, correlation_id.as_deref(), payload).await;
            }
            CAMERA_V2_LIST_TYPE => {
                let Some(request_id) = envelope_id else { return; };
                if serde_json::from_value::<CameraListPayload>(message.payload).is_err() { return; }
                let runtime = self.clone();
                let from = from.to_string();
                tauri::async_runtime::spawn(async move {
                    let camera_capture = runtime.inner.camera_capture.clone();
                    let response_payload = match tokio::task::spawn_blocking(move || {
                        camera_capture.list_devices_v2()
                    })
                    .await
                    {
                        Ok(Ok(cameras)) => CameraListResultPayload {
                            cameras,
                            reason: None,
                            message: None,
                        },
                        Ok(Err(error)) => {
                            tracing::warn!(%error, "native camera v2 enumeration failed");
                            CameraListResultPayload {
                                cameras: Vec::new(),
                                reason: Some("colink:camera.list_failed.v1".to_string()),
                                message: Some(error.to_string()),
                            }
                        }
                        Err(error) => {
                            tracing::warn!(%error, "native camera v2 enumeration task failed");
                            CameraListResultPayload {
                                cameras: Vec::new(),
                                reason: Some("colink:camera.list_failed.v1".to_string()),
                                message: Some("Native camera enumeration failed".to_string()),
                            }
                        }
                    };
                    if let Ok(response) = BusinessEnvelope::from_payload(
                        CAMERA_V2_LIST_RESULT_TYPE,
                        response_payload,
                    ) {
                        let _ = runtime
                            .send_business_message_with_correlation(
                                &from,
                                response,
                                Some(request_id),
                            )
                            .await;
                    }
                });
            }
            CAMERA_V2_LIST_RESULT_TYPE => {
                let Ok(payload) = serde_json::from_value::<CameraListResultPayload>(message.payload) else { return; };
                self.handle_camera_list_result(from, correlation_id.as_deref(), payload).await;
            }
            CAMERA_OPEN_TYPE => {
                let Ok(payload) = serde_json::from_value::<CameraOpenPayload>(message.payload) else { return; };
                self.handle_camera_open(from, envelope_id, payload).await;
            }
            CAMERA_OPEN_ACK_TYPE => {
                let Ok(payload) = serde_json::from_value::<CameraOpenAckPayload>(message.payload) else { return; };
                self.handle_camera_open_ack(from, correlation_id.as_deref(), payload).await;
            }
            CAMERA_V2_OPEN_TYPE => {
                let Ok(payload) = serde_json::from_value::<CameraV2OpenPayload>(message.payload) else { return; };
                self.handle_camera_v2_open(from, envelope_id, payload).await;
            }
            CAMERA_V2_OPEN_ACK_TYPE => {
                let Ok(payload) = serde_json::from_value::<CameraV2OpenAckPayload>(message.payload) else { return; };
                self.handle_camera_v2_open_ack(from, correlation_id.as_deref(), payload).await;
            }
            CAMERA_FRAME_TYPE => {
                let Ok(payload) = serde_json::from_value::<CameraFramePayload>(message.payload) else { return; };
                self.handle_camera_frame(from, payload, false);
            }
            CAMERA_V2_FRAME_TYPE => {
                let Ok(payload) = serde_json::from_value::<CameraFramePayload>(message.payload) else { return; };
                self.handle_camera_frame(from, payload, true);
            }
            CAMERA_CLOSE_TYPE => {
                let Ok(payload) = serde_json::from_value::<CameraClosePayload>(message.payload) else { return; };
                self.handle_camera_close(from, payload, false);
            }
            CAMERA_V2_CLOSE_TYPE => {
                let Ok(payload) = serde_json::from_value::<CameraClosePayload>(message.payload) else { return; };
                self.handle_camera_close(from, payload, true);
            }
            CAMERA_READY_TYPE => {
                let Ok(payload) = serde_json::from_value::<CameraReadyPayload>(message.payload) else { return; };
                self.handle_camera_ready(from, payload, false).await;
            }
            CAMERA_V2_READY_TYPE => {
                let Ok(payload) = serde_json::from_value::<CameraReadyPayload>(message.payload) else { return; };
                self.handle_camera_ready(from, payload, true).await;
            }
            CAMERA_ALIVE_TYPE => {
                let Ok(payload) = serde_json::from_value::<CameraAlivePayload>(message.payload) else { return; };
                self.handle_camera_alive(from, payload, false).await;
            }
            CAMERA_V2_ALIVE_TYPE => {
                let Ok(payload) = serde_json::from_value::<CameraAlivePayload>(message.payload) else { return; };
                self.handle_camera_alive(from, payload, true).await;
            }
            CAMERA_CONFIG_TYPE => {
                let Ok(payload) = serde_json::from_value::<CameraConfigPayload>(message.payload) else { return; };
                self.handle_camera_config(from, envelope_id.as_deref(), payload).await;
            }
            CAMERA_V2_CONFIG_TYPE => {
                let Ok(payload) = serde_json::from_value::<CameraV2ConfigPayload>(message.payload) else { return; };
                self.handle_camera_v2_config(from, envelope_id.as_deref(), payload).await;
            }
            CAMERA_V2_CONFIG_ACK_TYPE => {
                let Ok(payload) = serde_json::from_value::<CameraV2ConfigAckPayload>(message.payload) else { return; };
                self.handle_camera_v2_config_ack(from, correlation_id.as_deref(), payload);
            }
            _ => {}
        }
    }

    fn supports_system_control_command_ack(&self, device_id: &str, route: &str) -> bool {
        let peer_version = match route {
            "lan" => self.inner.lan.peer_business_version(device_id),
            "cloud" => self.inner.cloud.business_version(device_id),
            _ => None,
        };
        peer_version.is_some_and(|version| {
            crate::protocol::supports_business_protocol_at_least(&version, 1, 17, 0)
        })
    }

    async fn send_system_control_command_ack(&self, device_id: &str, request_id: &str) {
        let result: AppResult<()> = async {
            let response = BusinessEnvelope::from_payload(
                SYSTEM_CONTROL_ACK_TYPE,
                SystemControlAckPayload::default(),
            )?;
            self.send_business_message_with_correlation(
                device_id,
                response,
                Some(request_id.to_string()),
            )
            .await?;
            Ok(())
        }
        .await;
        if let Err(error) = result {
            warn!(%device_id, %error, "failed to send system control command acknowledgement");
        }
    }

    async fn send_system_control_command_error(
        &self,
        device_id: &str,
        request_id: &str,
        reason: &str,
        message: &str,
    ) {
        let result: AppResult<()> = async {
            let response = BusinessEnvelope::from_payload(
                SYSTEM_CONTROL_ERROR_TYPE,
                SystemControlErrorPayload {
                    reason: reason.to_string(),
                    message: message.to_string(),
                    details: None,
                },
            )?;
            self.send_business_message_with_correlation(
                device_id,
                response,
                Some(request_id.to_string()),
            )
            .await?;
            Ok(())
        }
        .await;
        if let Err(error) = result {
            warn!(%device_id, %error, "failed to send system control command error");
        }
    }

    async fn send_system_control_query_result(
        &self,
        device_id: &str,
        request_id: &str,
        payload: crate::protocol::SystemControlResultPayload,
    ) {
        let result: AppResult<()> = async {
            let response = BusinessEnvelope::from_payload(SYSTEM_CONTROL_RESULT_TYPE, payload)?;
            self.send_business_message_with_correlation(
                device_id,
                response,
                Some(request_id.to_string()),
            )
            .await?;
            Ok(())
        }
        .await;
        if let Err(error) = result {
            warn!(%device_id, %error, "failed to send system state query result");
        }
    }

    async fn send_system_control_query_error(
        &self,
        device_id: &str,
        request_id: &str,
        reason: &str,
        message: &str,
    ) {
        let result: AppResult<()> = async {
            let response = BusinessEnvelope::from_payload(
                SYSTEM_CONTROL_ERROR_TYPE,
                SystemControlErrorPayload {
                    reason: reason.to_string(),
                    message: message.to_string(),
                    details: None,
                },
            )?;
            self.send_business_message_with_correlation(
                device_id,
                response,
                Some(request_id.to_string()),
            )
            .await?;
            Ok(())
        }
        .await;
        if let Err(error) = result {
            warn!(%device_id, %error, "failed to send system state query error");
        }
    }

    fn lookup_device_name(&self, device_id: &str) -> String {
        self.inner
            .database
            .load_cached_devices()
            .ok()
            .and_then(|items| {
                items
                    .into_iter()
                    .find(|item| item.device_id == device_id)
                    .map(|item| item.name)
            })
            .unwrap_or_else(|| device_id.to_string())
    }

    fn notify(
        &self,
        title_key: TextKey,
        title_args: &[(&str, String)],
        body: &str,
    ) -> AppResult<()> {
        let settings =
            self.inner.database.load_settings()?.ok_or_else(|| {
                AppError::localized(self.user_text(TextKey::SettingsNotInitialized))
            })?;
        let title = i18n::message(&settings.language, title_key, title_args);
        self.inner
            .app
            .notification()
            .builder()
            .title(&title)
            .body(body)
            .show()
            .map_err(|error| AppError::message(error.to_string()))
    }

    fn device_route(&self, path: &str, device_id: &str) -> String {
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("deviceId", device_id)
            .finish();
        format!("{path}?{query}")
    }

    fn emit_messages(&self) -> AppResult<()> {
        let messages = self.inner.database.load_messages(200)?;
        let _ = self.inner.app.emit(MESSAGES_UPDATED_EVENT, messages);
        Ok(())
    }

    fn emit_transfers(&self) -> AppResult<()> {
        let mut transfers = self.inner.database.load_transfers(200)?;
        self.format_transfer_records(&mut transfers);
        let _ = self.inner.app.emit(TRANSFERS_UPDATED_EVENT, transfers);
        Ok(())
    }

    pub(super) async fn send_business_message(
        &self,
        device_id: &str,
        message: BusinessEnvelope,
    ) -> AppResult<String> {
        self.send_business_message_with_ids(device_id, message, None, None)
            .await
    }

    pub(super) async fn send_business_message_with_correlation(
        &self,
        device_id: &str,
        message: BusinessEnvelope,
        correlation_id: Option<String>,
    ) -> AppResult<String> {
        self.send_business_message_with_ids(device_id, message, None, correlation_id)
            .await
    }

    pub(super) async fn send_business_message_with_envelope_id(
        &self,
        device_id: &str,
        message: BusinessEnvelope,
        envelope_id: String,
    ) -> AppResult<String> {
        self
            .send_business_message_with_ids(device_id, message, Some(envelope_id), None)
            .await
    }

    async fn send_business_message_with_ids(
        &self,
        device_id: &str,
        message: BusinessEnvelope,
        envelope_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppResult<String> {
        let message_type = message.message_type.clone();
        let result = self
            .inner
            .transport
            .send(device_id, message, envelope_id, correlation_id)
            .await?;
        self.inner.indicator.trigger(&message_type);
        Ok(result)
    }

    pub fn reconcile_device_routes(&self) -> AppResult<Vec<DeviceInfo>> {
        let devices = device_presence::reconcile_routes(
            &self.inner.database,
            &self.inner.app,
            &self.inner.lan.trusted_member_states(),
            &self.inner.lan.trusted_member_types(),
            &self.inner.lan.peer_endpoints(),
        )?;
        Ok(devices)
    }

    pub fn developer_disconnect_lan(&self, device_id: Option<&str>) -> usize {
        self.inner.lan.disconnect_for_developer(device_id)
    }

    pub fn lan_is_active(&self) -> bool {
        self.inner.lan.is_active()
    }

    pub fn indicator(&self) -> &TrayIndicator {
        &self.inner.indicator
    }

    pub async fn refresh_lan_for_device_list(&self) -> AppResult<()> {
        self.inner.lan.refresh_for_device_list().await?;
        self.reconcile_device_routes()?;
        Ok(())
    }

    pub(super) fn current_language(&self) -> String {
        self.inner
            .database
            .load_settings()
            .ok()
            .flatten()
            .map(|settings| settings.language)
            .unwrap_or_else(i18n::default_language_code)
    }

    pub(super) fn user_text(&self, key: TextKey) -> String {
        let language = self.current_language();
        i18n::text(&language, key).to_string()
    }

    pub(super) fn user_message(&self, key: TextKey, args: &[(&str, String)]) -> String {
        let language = self.current_language();
        i18n::message(&language, key, args)
    }
}

fn peer_event_key(event: &RuntimeEvent) -> Option<&str> {
    match event {
        RuntimeEvent::LanMessage { from, .. } | RuntimeEvent::CloudRelay { from, .. } => {
            Some(from.as_str())
        }
        _ => None,
    }
}

struct PeerDispatcher<F> {
    handler: F,
    peers: HashMap<String, mpsc::UnboundedSender<RuntimeEvent>>,
}

impl<F, Fut> PeerDispatcher<F>
where
    F: Fn(RuntimeEvent) -> Fut + Clone + Send + Sync + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    fn new(handler: F) -> Self {
        Self {
            handler,
            peers: HashMap::new(),
        }
    }

    async fn dispatch(&mut self, event: RuntimeEvent) {
        let Some(peer_id) = peer_event_key(&event).map(str::to_string) else {
            (self.handler)(event).await;
            return;
        };
        let mut event = event;
        if let Some(sender) = self.peers.get(&peer_id) {
            match sender.send(event) {
                Ok(()) => return,
                Err(error) => {
                    event = error.0;
                    self.peers.remove(&peer_id);
                }
            }
        }
        let sender = self.spawn_peer(peer_id);
        let _ = sender.send(event);
    }

    fn spawn_peer(&mut self, peer_id: String) -> mpsc::UnboundedSender<RuntimeEvent> {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let handler = self.handler.clone();
        tokio::spawn(async move {
            while let Some(event) = rx.recv().await {
                handler(event).await;
            }
        });
        self.peers.insert(peer_id, tx.clone());
        tx
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lan_message(from: &str, id: &str) -> RuntimeEvent {
        RuntimeEvent::LanMessage {
            from: from.to_string(),
            envelope_id: id.to_string(),
            correlation_id: None,
            message: BusinessEnvelope::from_payload(TEXT_MESSAGE_TYPE, serde_json::json!({ "id": id }))
                .unwrap(),
        }
    }

    fn cloud_relay(from: &str, id: &str) -> RuntimeEvent {
        RuntimeEvent::CloudRelay {
            from: from.to_string(),
            envelope_id: Some(id.to_string()),
            correlation_id: None,
            message: BusinessEnvelope::from_payload(TEXT_MESSAGE_TYPE, serde_json::json!({ "id": id }))
                .unwrap(),
        }
    }

    fn event_id(event: &RuntimeEvent) -> String {
        match event {
            RuntimeEvent::LanMessage { envelope_id, .. } => format!("lan:{envelope_id}"),
            RuntimeEvent::CloudRelay { envelope_id, .. } => {
                format!("cloud:{}", envelope_id.as_deref().unwrap_or_default())
            }
            RuntimeEvent::CloudConnected => "cloud-connected".to_string(),
            _ => "other".to_string(),
        }
    }

    #[tokio::test]
    async fn blocked_peer_does_not_block_other_peer_or_non_peer_event() {
        let block = Arc::new(Notify::new());
        let block_for_handler = block.clone();
        let (done_tx, mut done_rx) = mpsc::unbounded_channel();
        let mut dispatcher = PeerDispatcher::new(move |event| {
            let block = block_for_handler.clone();
            let done_tx = done_tx.clone();
            async move {
                if let RuntimeEvent::LanMessage { from, .. } = &event {
                    if from == "peer-a" {
                        block.notified().await;
                    }
                }
                let _ = done_tx.send(event_id(&event));
            }
        });

        dispatcher.dispatch(lan_message("peer-a", "a1")).await;
        dispatcher.dispatch(lan_message("peer-b", "b1")).await;
        dispatcher.dispatch(RuntimeEvent::CloudConnected).await;

        let mut received = Vec::new();
        for _ in 0..2 {
            let item = tokio::time::timeout(Duration::from_secs(1), done_rx.recv())
                .await
                .expect("other peer and non-peer event must finish within 1s")
                .expect("channel open");
            received.push(item);
        }
        received.sort();
        assert_eq!(received, vec!["cloud-connected", "lan:b1"]);
    }

    #[tokio::test]
    async fn same_peer_events_preserve_delivery_order_across_routes() {
        let (done_tx, mut done_rx) = mpsc::unbounded_channel();
        let mut dispatcher = PeerDispatcher::new(move |event| {
            let done_tx = done_tx.clone();
            async move {
                if matches!(&event, RuntimeEvent::LanMessage { envelope_id, .. } if envelope_id == "1") {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                let _ = done_tx.send(event_id(&event));
            }
        });

        dispatcher.dispatch(lan_message("peer-a", "1")).await;
        dispatcher.dispatch(cloud_relay("peer-a", "2")).await;
        dispatcher.dispatch(lan_message("peer-a", "3")).await;

        let mut received = Vec::new();
        for _ in 0..3 {
            let item = tokio::time::timeout(Duration::from_secs(1), done_rx.recv())
                .await
                .expect("same-peer event timed out")
                .expect("channel open");
            received.push(item);
        }
        assert_eq!(received, vec!["lan:1", "cloud:2", "lan:3"]);
    }

    #[tokio::test]
    async fn exited_peer_task_is_rebuilt_without_dropping_message() {
        let (done_tx, mut done_rx) = mpsc::unbounded_channel();
        let mut dispatcher = PeerDispatcher::new(move |event| {
            let done_tx = done_tx.clone();
            async move {
                if matches!(&event, RuntimeEvent::LanMessage { envelope_id, .. } if envelope_id == "boom") {
                    panic!("simulated peer worker exit");
                }
                let _ = done_tx.send(event_id(&event));
            }
        });

        dispatcher.dispatch(lan_message("peer-a", "boom")).await;
        tokio::time::timeout(Duration::from_secs(1), async {
            while !dispatcher
                .peers
                .get("peer-a")
                .is_some_and(mpsc::UnboundedSender::is_closed)
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("peer worker should exit after panic");

        dispatcher.dispatch(lan_message("peer-a", "after")).await;
        let received = tokio::time::timeout(Duration::from_secs(1), done_rx.recv())
            .await
            .expect("rebuilt peer worker should handle subsequent message")
            .expect("channel open");
        assert_eq!(received, "lan:after");
    }
}
