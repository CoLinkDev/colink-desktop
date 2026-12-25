use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use clipboard_rs::{Clipboard, ClipboardContext};
use futures_util::{SinkExt, StreamExt};
use reqwest::StatusCode;
use serde::Deserialize;
use tauri::{AppHandle, Emitter};
use tauri_plugin_notification::NotificationExt;
use tokio::{
    net::TcpStream,
    sync::{mpsc, watch},
    time::{interval, sleep, timeout, MissedTickBehavior},
};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{handshake::client::Response, protocol::CloseFrame, Message},
    MaybeTlsStream, WebSocketStream,
};
use tracing::{debug, error, info, warn};
use url::Url;
use uuid::Uuid;

use crate::{
    api::{DeviceListResponse, DEVICES_PATH},
    auth,
    error::{AppError, AppResult},
    i18n::{self, TextKey},
    models::{AppSettings, CloudStatus, DeviceIdentity, DeviceInfo, SessionRecord},
    network::http::HttpClient,
    protocol::{
        check_business_protocol_version, BusinessEnvelope, CloudClientEnvelope,
        CloudServerEnvelope, DeviceOnlinePayload, PushNotificationPayload,
        BUSINESS_PROTOCOL_VERSION, CLOUD_WEBSOCKET_PROTOCOL_VERSION,
    },
    runtime_events::RuntimeEvent,
    shell,
    store::db::Database,
    sync::MutexExt,
};

const WS_TICKET_PATH: &str = "/api/v1/ws/ticket";
const WS_CONNECT_PATH: &str = "/ws/v1";
const WS_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const CLOUD_INBOUND_TIMEOUT: Duration = Duration::from_secs(75);
const CLOUD_LIVENESS_CHECK_INTERVAL: Duration = Duration::from_secs(5);
const CLOUD_WRITE_TIMEOUT: Duration = Duration::from_secs(15);
const DEVICE_SYNC_INTERVAL: Duration = Duration::from_secs(5 * 60);

pub const AUTH_INVALIDATED_EVENT: &str = "auth-invalidated";
pub const CLOUD_STATUS_EVENT: &str = "cloud-status";
pub const DEVICES_UPDATED_EVENT: &str = "devices-updated";

#[derive(Clone)]
pub struct CloudConnectionManager {
    app: AppHandle,
    database: Database,
    http: HttpClient,
    event_tx: mpsc::UnboundedSender<RuntimeEvent>,
    inner: Arc<Mutex<ManagerState>>,
}

struct ManagerState {
    generation: u64,
    cancel: Option<watch::Sender<bool>>,
    command_tx: Option<mpsc::UnboundedSender<CloudCommand>>,
    camera_tx: Option<mpsc::Sender<CloudCommand>>,
    status: CloudStatus,
    business_versions: HashMap<String, String>,
}

#[derive(Clone)]
struct ConnectionContext {
    settings: AppSettings,
    session: SessionRecord,
    device: DeviceIdentity,
}

enum ContextLoad {
    Ready(Box<ConnectionContext>),
    NoSession,
    Invalidated(String),
    Retryable(String),
}

enum ConnectionExit {
    Cancelled,
    Disconnected {
        connected_for: Duration,
        reason: Option<String>,
    },
}

enum CloudCommand {
    Disconnect,
    Relay {
        to: String,
        envelope_id: Option<String>,
        correlation_id: Option<String>,
        message: BusinessEnvelope,
    },
}

impl CloudCommand {
    fn is_camera_frame(&self) -> bool {
        matches!(
            self,
            Self::Relay { message, .. } if message.message_type == crate::protocol::CAMERA_FRAME_TYPE
        )
    }
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct TicketRequest<'a> {
    device_id: &'a str,
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct DeviceRegisterRequest<'a> {
    device_id: &'a str,
    name: &'a str,
    #[serde(rename = "type")]
    device_type: &'a str,
    public_key: &'a str,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeviceRegisterResponse {
    device_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TicketResponse {
    ticket: String,
}

impl CloudConnectionManager {
    pub fn new(
        app: AppHandle,
        database: Database,
        http: HttpClient,
        event_tx: mpsc::UnboundedSender<RuntimeEvent>,
    ) -> Self {
        Self {
            app,
            database,
            http,
            event_tx,
            inner: Arc::new(Mutex::new(ManagerState {
                generation: 0,
                cancel: None,
                command_tx: None,
                camera_tx: None,
                status: CloudStatus::disconnected(),
                business_versions: HashMap::new(),
            })),
        }
    }

    pub fn snapshot(&self) -> CloudStatus {
        self.inner.lock_unpoisoned().status.clone()
    }

    pub fn is_connected(&self) -> bool {
        self.snapshot().connected
    }

    pub fn ensure_business_compatible(&self, device_id: &str) -> AppResult<()> {
        let version = {
            self.inner
                .lock_unpoisoned()
                .business_versions
                .get(device_id)
                .cloned()
        };
        let Some(version) = version else {
            return Ok(());
        };
        let compatibility = check_business_protocol_version(&version);
        if compatibility.compatible {
            Ok(())
        } else {
            Err(AppError::message(
                compatibility
                    .message
                    .or(compatibility.reason)
                    .unwrap_or_else(|| "business protocol version incompatible".to_string()),
            ))
        }
    }

    pub fn business_version(&self, device_id: &str) -> Option<String> {
        self.inner
            .lock_unpoisoned()
            .business_versions
            .get(device_id)
            .cloned()
    }

    pub fn start(&self) {
        let (cancel_tx, cancel_rx) = watch::channel(false);
        let generation = {
            let mut inner = self.inner.lock_unpoisoned();
            if let Some(cancel) = inner.cancel.take() {
                let _ = cancel.send(true);
            }
            inner.generation += 1;
            inner.cancel = Some(cancel_tx);
            inner.command_tx = None;
            inner.camera_tx = None;
            inner.business_versions.clear();
            inner.status = CloudStatus::connecting();
            inner.generation
        };

        self.emit_status(CloudStatus::connecting());
        info!(generation = generation, "cloud connection starting");

        let manager = self.clone();
        tauri::async_runtime::spawn(async move {
            manager.run(generation, cancel_rx).await;
        });
    }

    pub fn restart(&self) {
        self.start();
    }

    pub fn stop(&self) {
        {
            let mut inner = self.inner.lock_unpoisoned();
            if let Some(cancel) = inner.cancel.take() {
                let _ = cancel.send(true);
            }
            inner.generation += 1;
            inner.command_tx = None;
            inner.camera_tx = None;
            inner.business_versions.clear();
            inner.status = CloudStatus::disconnected();
        }

        self.emit_status(CloudStatus::disconnected());
        info!("cloud connection stopped");
        let _ = self.event_tx.send(RuntimeEvent::CloudUnavailable);
        let _ = self.event_tx.send(RuntimeEvent::CloudDisconnected(Some(
            "cloud connection stopped".to_string(),
        )));
    }

    pub fn stop_quiet(&self) {
        {
            let mut inner = self.inner.lock_unpoisoned();
            if let Some(cancel) = inner.cancel.take() {
                let _ = cancel.send(true);
            }
            inner.generation += 1;
            inner.command_tx = None;
            inner.camera_tx = None;
            inner.business_versions.clear();
            inner.status = CloudStatus::disconnected();
        }

        self.emit_status(CloudStatus::disconnected());
        info!("cloud connection stopped");
        let _ = self.event_tx.send(RuntimeEvent::CloudUnavailable);
    }

    pub fn disconnect_for_developer(&self) -> AppResult<()> {
        self.send_command(CloudCommand::Disconnect)
    }

    pub fn send_relay(
        &self,
        to: &str,
        message: BusinessEnvelope,
        envelope_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppResult<()> {
        if self.http.developer.consume_send_fault(false, &message.message_type) {
            return Err(AppError::localized(self.user_text(TextKey::CloudUnavailable)));
        }
        debug!(to, message_type = %message.message_type, "queueing cloud relay");
        self.send_command(CloudCommand::Relay {
            to: to.to_string(),
            envelope_id,
            correlation_id,
            message,
        })
    }

    async fn run(&self, generation: u64, mut cancel_rx: watch::Receiver<bool>) {
        let mut attempt = 0_u32;

        loop {
            if is_cancelled(&cancel_rx) {
                return;
            }

            let context = match self.load_context().await {
                ContextLoad::Ready(context) => *context,
                ContextLoad::NoSession => {
                    debug!("cloud connection skipped because no session exists");
                    let _ = self.update_status_if_current(generation, CloudStatus::disconnected());
                    self.clear_command_sender(generation);
                    let _ = self.event_tx.send(RuntimeEvent::CloudUnavailable);
                    return;
                }
                ContextLoad::Invalidated(message) => {
                    warn!(%message, "cloud auth invalidated while loading context");
                    self.invalidate_auth(message, generation);
                    return;
                }
                ContextLoad::Retryable(message) => {
                    warn!(attempt = attempt + 1, %message, "cloud context load failed");
                    attempt += 1;
                    let status = CloudStatus::reconnecting(attempt, Some(message.clone()));
                    if self.update_status_if_current(generation, status.clone()) {
                        self.emit_status(status);
                    }
                    let _ = self.event_tx.send(RuntimeEvent::CloudUnavailable);
                    if wait_or_cancel(backoff_delay(attempt), &mut cancel_rx).await {
                        return;
                    }
                    continue;
                }
            };

            let phase = if attempt == 0 {
                CloudStatus::connecting()
            } else {
                CloudStatus::reconnecting(attempt, None)
            };
            if self.update_status_if_current(generation, phase.clone()) {
                self.emit_status(phase);
            }
            info!(attempt = attempt, "cloud connect attempt starting");

            match self.connect_once(generation, context, &mut cancel_rx).await {
                Ok(ConnectionExit::Cancelled) => {
                    debug!("cloud connection cancelled");
                    return;
                }
                Ok(ConnectionExit::Disconnected {
                    connected_for,
                    reason,
                }) => {
                    warn!(
                        connected_for_ms = connected_for.as_millis() as u64,
                        reason = reason.as_deref().unwrap_or("unknown"),
                        "cloud connection disconnected"
                    );
                    self.clear_command_sender(generation);
                    attempt = if connected_for.as_secs() >= 60 {
                        1
                    } else {
                        attempt.saturating_add(1).max(1)
                    };
                    let status = CloudStatus::reconnecting(attempt, reason.clone());
                    if self.update_status_if_current(generation, status.clone()) {
                        self.emit_status(status);
                    }
                    let _ = self.event_tx.send(RuntimeEvent::CloudDisconnected(reason));
                    let _ = self.event_tx.send(RuntimeEvent::CloudUnavailable);
                    if wait_or_cancel(backoff_delay(attempt), &mut cancel_rx).await {
                        return;
                    }
                }
                Err(ConnectionFailure::Invalidated(message)) => {
                    warn!(%message, "cloud auth invalidated");
                    self.clear_command_sender(generation);
                    self.invalidate_auth(message, generation);
                    return;
                }
                Err(ConnectionFailure::Retryable(message)) => {
                    warn!(%message, "cloud connect attempt failed");
                    self.clear_command_sender(generation);
                    attempt += 1;
                    let status = CloudStatus::reconnecting(attempt, Some(message.clone()));
                    if self.update_status_if_current(generation, status.clone()) {
                        self.emit_status(status);
                    }
                    let _ = self
                        .event_tx
                        .send(RuntimeEvent::CloudDisconnected(Some(message)));
                    let _ = self.event_tx.send(RuntimeEvent::CloudUnavailable);
                    if wait_or_cancel(backoff_delay(attempt), &mut cancel_rx).await {
                        return;
                    }
                }
            }
        }
    }

    async fn load_context(&self) -> ContextLoad {
        let settings = match self.database.load_settings() {
            Ok(Some(settings)) => settings,
            Ok(None) => {
                return ContextLoad::Retryable("local settings are not initialized".to_string())
            }
            Err(error) => return ContextLoad::Retryable(error.to_string()),
        };

        let session = match self.database.load_session() {
            Ok(Some(session)) => session,
            Ok(None) => return ContextLoad::NoSession,
            Err(error) => return ContextLoad::Retryable(error.to_string()),
        };

        let session =
            match auth::refresh_session_if_needed(&self.database, &self.http, &settings, session)
                .await
            {
                Ok(session) => session,
                Err(error) if is_auth_error(&error) => {
                    return ContextLoad::Invalidated(error.to_string());
                }
                Err(error) => return ContextLoad::Retryable(error.to_string()),
            };

        let device = match self.database.load_device_identity() {
            Ok(Some(device)) => device,
            Ok(None) => {
                return ContextLoad::Retryable("current device is not registered".to_string())
            }
            Err(error) => return ContextLoad::Retryable(error.to_string()),
        };

        let first_sync = self
            .sync_current_device_identity(&settings, &session, &device)
            .await;
        let (device, refreshed_session) = match retry_after_auth_refresh(
            first_sync,
            || auth::force_refresh_session(&self.database, &self.http, &settings, session.clone()),
            |new_session| {
                let new_session = new_session.clone();
                let settings = &settings;
                let device = &device;
                async move {
                    self.sync_current_device_identity(settings, &new_session, device)
                        .await
                }
            },
        )
        .await
        {
            Ok(result) => result,
            Err(ConnectionFailure::Invalidated(message)) => {
                return ContextLoad::Invalidated(message);
            }
            Err(ConnectionFailure::Retryable(message)) => {
                return ContextLoad::Retryable(message);
            }
        };
        let session = refreshed_session.unwrap_or(session);

        ContextLoad::Ready(Box::new(ConnectionContext {
            settings,
            session,
            device,
        }))
    }

    async fn sync_current_device_identity(
        &self,
        settings: &AppSettings,
        session: &SessionRecord,
        identity: &DeviceIdentity,
    ) -> AppResult<DeviceIdentity> {
        let request = DeviceRegisterRequest {
            device_id: &identity.device_id,
            name: &identity.name,
            device_type: &identity.device_type,
            public_key: &identity.public_key,
        };
        let response: DeviceRegisterResponse = self
            .http
            .post(
                &settings.server_url,
                DEVICES_PATH,
                &request,
                Some(&session.access_token),
            )
            .await?;

        let mut updated = identity.clone();
        updated.user_id = Some(session.user_id.clone());
        updated.device_id = response.device_id;
        updated.cloud_key_sync_pending = false;
        self.database.save_device_identity(&updated)?;
        Ok(updated)
    }

    async fn connect_once(
        &self,
        generation: u64,
        mut context: ConnectionContext,
        cancel_rx: &mut watch::Receiver<bool>,
    ) -> Result<ConnectionExit, ConnectionFailure> {
        let request = TicketRequest {
            device_id: &context.device.device_id,
        };

        debug!(device_id = %context.device.device_id, "requesting cloud websocket ticket");
        let first_ticket: AppResult<TicketResponse> = self
            .http
            .post(
                &context.settings.server_url,
                WS_TICKET_PATH,
                &request,
                Some(&context.session.access_token),
            )
            .await;
        let (ticket, refreshed_session) = retry_after_auth_refresh(
            first_ticket,
            || {
                auth::force_refresh_session(
                    &self.database,
                    &self.http,
                    &context.settings,
                    context.session.clone(),
                )
            },
            |new_session| {
                let server_url = &context.settings.server_url;
                let device_id = &context.device.device_id;
                let access_token = new_session.access_token.clone();
                async move {
                    let retry_request = TicketRequest { device_id };
                    self.http
                        .post(server_url, WS_TICKET_PATH, &retry_request, Some(&access_token))
                        .await
                }
            },
        )
        .await?;
        if let Some(session) = refreshed_session {
            context.session = session;
        }

        let ws_url = build_ws_url(
            &context.settings.server_url,
            &ticket.ticket,
            BUSINESS_PROTOCOL_VERSION,
            CLOUD_WEBSOCKET_PROTOCOL_VERSION,
        )
        .map_err(|error| ConnectionFailure::Retryable(error.to_string()))?;
        debug!(url = %ws_url, "connecting cloud websocket");
        let (stream, handshake) = match open_websocket(ws_url.as_str(), WS_CONNECT_TIMEOUT).await {
            Ok(connected) => connected,
            Err(error) => {
                if crate::developer::traffic_enabled() {
                    crate::developer::record_traffic(crate::developer::TrafficEvent {
                        created_at: crate::models::unix_now_millis(),
                        direction: "out".into(),
                        category: "cloud".into(),
                        route: Some("server".into()),
                        kind: "cloud connect".into(),
                        status: "failed".into(),
                        detail: serde_json::json!({"error": error}).to_string(),
                        ..Default::default()
                    });
                }
                return Err(ConnectionFailure::Retryable(error));
            }
        };
        let connected_at = Instant::now();
        let mut traffic_guard = CloudTrafficGuard::connected(&handshake);

        let (command_tx, mut command_rx) = mpsc::unbounded_channel();
        let (camera_tx, mut camera_rx) = mpsc::channel(1);
        self.install_command_senders(generation, command_tx, camera_tx);

        let connected = CloudStatus::connected();
        if self.update_status_if_current(generation, connected.clone()) {
            self.emit_status(connected);
        }
        info!("cloud websocket connected");

        let _ = self.sync_pending_device_key(&context).await;
        let _ = self.sync_devices_from_server(&context).await;
        let _ = self.event_tx.send(RuntimeEvent::CloudConnected);

        let (mut writer, mut reader) = stream.split();
        let mut ping_interval = interval(Duration::from_secs(30));
        ping_interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut liveness_interval = interval(CLOUD_LIVENESS_CHECK_INTERVAL);
        liveness_interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut liveness = CloudLiveness::new(Instant::now());
        let (auth_rejected_tx, mut auth_rejected_rx) = mpsc::channel::<String>(1);
        let sync_manager = self.clone();
        let mut sync_context = context.clone();
        let _device_sync_task = AbortOnDrop(tokio::spawn(async move {
            let mut device_sync_interval = interval(DEVICE_SYNC_INTERVAL);
            device_sync_interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
            device_sync_interval.tick().await;
            loop {
                device_sync_interval.tick().await;
                // The websocket outlives the access token, so refresh it before each HTTP sync.
                match sync_manager.refresh_connection_session(&mut sync_context).await {
                    Ok(true) => {}
                    Ok(false) => continue,
                    Err(error) if is_auth_error(&error) => {
                        warn!(%error, "cloud session refresh rejected during periodic sync");
                        let _ = auth_rejected_tx.send(error.to_string()).await;
                        return;
                    }
                    Err(error) => {
                        warn!(%error, "failed to refresh cloud session for periodic sync");
                        continue;
                    }
                }
                let identity = match sync_manager.database.load_device_identity() {
                    Ok(Some(identity))
                        if identity.user_id.as_deref()
                            == Some(sync_context.session.user_id.as_str()) =>
                    {
                        identity
                    }
                    Ok(Some(_)) | Ok(None) => continue,
                    Err(error) => {
                        warn!(%error, "failed to load device identity for periodic sync");
                        continue;
                    }
                };
                if let Err(error) = sync_manager
                    .sync_current_device_identity(
                        &sync_context.settings,
                        &sync_context.session,
                        &identity,
                    )
                    .await
                {
                    warn!(%error, "failed to periodically sync device identity");
                }
                if let Err(error) = sync_manager.sync_devices_from_server(&sync_context).await {
                    warn!(%error, "failed to periodically sync devices");
                }
            }
        }));

        loop {
            tokio::select! {
                changed = cancel_rx.changed() => {
                    if changed.is_ok() && is_cancelled(cancel_rx) {
                        let _ = timeout(CLOUD_WRITE_TIMEOUT, writer.send(Message::Close(None))).await;
                    }
                    return Ok(ConnectionExit::Cancelled);
                }
                Some(reason) = auth_rejected_rx.recv() => {
                    return Ok(ConnectionExit::Disconnected {
                        connected_for: connected_at.elapsed(),
                        reason: Some(reason),
                    });
                }
                _ = liveness_interval.tick() => {
                    if liveness.expired(Instant::now()) {
                        warn!("cloud websocket inbound timeout");
                        return Ok(ConnectionExit::Disconnected {
                            connected_for: connected_at.elapsed(),
                            reason: Some("cloud connection timed out".to_string()),
                        });
                    }
                }
                _ = ping_interval.tick() => {
                    let ping = CloudClientEnvelope {
                        id: Uuid::new_v4().to_string(),
                        message_type: "ping".to_string(),
                        to: None,
                        correlation_id: None,
                        payload: None,
                    };
                    if !matches!(timeout(CLOUD_WRITE_TIMEOUT, write_client_message(&mut writer, ping)).await, Ok(Ok(()))) {
                        warn!("cloud ping failed");
                        return Ok(ConnectionExit::Disconnected {
                            connected_for: connected_at.elapsed(),
                            reason: Some("cloud connection disconnected".to_string()),
                        });
                    }
                }
                command = next_cloud_command(&mut command_rx, &mut camera_rx) => {
                    let Some(command) = command else {
                        continue;
                    };

                    let outbound = match command {
                        CloudCommand::Disconnect => {
                            tracing::warn!(transport = "cloud", fault = "disconnect", "developer fault fired");
                            return Ok(ConnectionExit::Disconnected {
                                connected_for: connected_at.elapsed(),
                                reason: Some("cloud connection disconnected".to_string()),
                            });
                        }
                        CloudCommand::Relay { to, envelope_id, correlation_id, message } => {
                            debug!(to, message_type = %message.message_type, "sending cloud relay");
                            CloudClientEnvelope {
                                id: envelope_id.unwrap_or_else(|| Uuid::new_v4().to_string()),
                                message_type: "relay".to_string(),
                                to: Some(to),
                                correlation_id,
                                payload: Some(serde_json::to_value(message).map_err(|error| ConnectionFailure::Retryable(error.to_string()))?),
                            }
                        }
                    };

                    if !matches!(timeout(CLOUD_WRITE_TIMEOUT, write_client_message(&mut writer, outbound)).await, Ok(Ok(()))) {
                        warn!("cloud message send failed");
                        return Ok(ConnectionExit::Disconnected {
                            connected_for: connected_at.elapsed(),
                            reason: Some("cloud send failed".to_string()),
                        });
                    }
                }
                message = reader.next() => {
                    match message {
                        Some(Ok(Message::Text(text))) => {
                            liveness.observe(Instant::now());
                            debug!(bytes = text.len(), "received cloud text frame");
                            if let Some(acknowledgement) = self.handle_server_message(text.as_str()) {
                                if !matches!(timeout(CLOUD_WRITE_TIMEOUT, write_client_message(&mut writer, acknowledgement)).await, Ok(Ok(()))) {
                                    warn!("cloud push acknowledgement failed");
                                    return Ok(ConnectionExit::Disconnected {
                                        connected_for: connected_at.elapsed(),
                                        reason: Some("cloud push acknowledgement failed".to_string()),
                                    });
                                }
                            }
                        }
                        Some(Ok(Message::Close(frame))) => {
                            liveness.observe(Instant::now());
                            traffic_guard.closed(frame.as_ref());
                            info!("cloud websocket closed by server");
                            return Ok(ConnectionExit::Disconnected {
                                connected_for: connected_at.elapsed(),
                                reason: Some("server closed the connection".to_string()),
                            });
                        }
                        Some(Ok(Message::Ping(payload))) => {
                            liveness.observe(Instant::now());
                            if !matches!(timeout(CLOUD_WRITE_TIMEOUT, writer.send(Message::Pong(payload))).await, Ok(Ok(()))) {
                                return Ok(ConnectionExit::Disconnected {
                                    connected_for: connected_at.elapsed(),
                                    reason: Some("cloud connection disconnected".to_string()),
                                });
                            }
                        }
                        Some(Ok(_)) => {
                            liveness.observe(Instant::now());
                        }
                        Some(Err(error)) => {
                            traffic_guard.failed(&error.to_string());
                            warn!(%error, "cloud websocket read failed");
                            return Ok(ConnectionExit::Disconnected {
                                connected_for: connected_at.elapsed(),
                                reason: Some(error.to_string()),
                            });
                        }
                        None => {
                            return Ok(ConnectionExit::Disconnected {
                                connected_for: connected_at.elapsed(),
                                reason: Some("cloud connection ended".to_string()),
                            });
                        }
                    }
                }
            }
        }
    }

    fn handle_server_message(&self, raw: &str) -> Option<CloudClientEnvelope> {
        let Ok(message) = serde_json::from_str::<CloudServerEnvelope>(raw) else {
            warn!("received invalid cloud message");
            return None;
        };

        match message.message_type.as_str() {
            "device.online" => {
                debug!(
                    from = message.from.as_deref().unwrap_or("unknown"),
                    "cloud device online"
                );
                let payload = message
                    .payload
                    .and_then(|value| serde_json::from_value::<DeviceOnlinePayload>(value).ok());
                if let Some(device_id) = message.from {
                    if let Some(payload) = payload.as_ref() {
                        self.remember_business_version(&device_id, &payload.business_version);
                    }
                    let _ = self.event_tx.send(RuntimeEvent::DevicePresence {
                        device_id,
                        online: true,
                        payload,
                    });
                }
            }
            "device.offline" => {
                debug!(
                    from = message.from.as_deref().unwrap_or("unknown"),
                    "cloud device offline"
                );
                if let Some(device_id) = message.from {
                    self.forget_business_version(&device_id);
                    let _ = self.event_tx.send(RuntimeEvent::DevicePresence {
                        device_id,
                        online: false,
                        payload: None,
                    });
                }
            }
            "relay" | "broadcast" => {
                debug!(
                    from = message.from.as_deref().unwrap_or("unknown"),
                    message_type = %message.message_type,
                    "cloud business message received"
                );
                let Some(from) = message.from else {
                    return None;
                };
                let Some(payload) = message.payload else {
                    return None;
                };
                let Ok(business) = serde_json::from_value::<BusinessEnvelope>(payload) else {
                    return None;
                };
                if crate::developer::traffic_enabled() {
                    crate::developer::record_traffic(crate::developer::TrafficEvent {
                        created_at: crate::models::unix_now_millis(),
                        direction: "in".into(),
                        category: "cloud".into(),
                        peer_device_id: Some(from.clone()),
                        route: Some("relay".into()),
                        kind: business.message_type.clone(),
                        size_bytes: raw.len() as i64,
                        status: "ok".into(),
                        detail: "{}".into(),
                        body: Some(raw.to_string()),
                        correlation_id: message.correlation_id.clone(),
                        ..Default::default()
                    });
                }
                let _ = self.event_tx.send(RuntimeEvent::CloudRelay {
                    from,
                    envelope_id: message.id,
                    correlation_id: message.correlation_id,
                    message: business,
                });
            }
            "notification.push" => {
                let Some(push_id) = message.id else {
                    warn!("received cloud push without an id");
                    return None;
                };
                let Some(payload) = message.payload else {
                    warn!(push_id, "received cloud push without a payload");
                    return None;
                };
                let Ok(payload) = serde_json::from_value::<PushNotificationPayload>(payload) else {
                    warn!(push_id, "received invalid cloud push payload");
                    return None;
                };
                self.show_push_notification(&payload);
                return Some(CloudClientEnvelope {
                    id: Uuid::new_v4().to_string(),
                    message_type: "notification.push-ack".to_string(),
                    to: None,
                    correlation_id: Some(push_id),
                    payload: None,
                });
            }
            _ => {
                debug!(message_type = %message.message_type, "ignored cloud message");
            }
        }

        None
    }

    fn show_push_notification(&self, payload: &PushNotificationPayload) {
        if payload.delete.unwrap_or(false) {
            warn!(id = ?payload.id, "desktop notifications do not support remote cancellation");
            return;
        }
        let title = payload
            .title
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or("CoLink");
        let body = payload
            .markdown
            .as_deref()
            .or(payload.body.as_deref())
            .or(payload.subtitle.as_deref())
            .unwrap_or("");
        if payload.auto_copy.unwrap_or(false) {
            let copy = payload.copy.as_deref().unwrap_or(body);
            if !copy.is_empty() {
                if let Err(error) =
                    ClipboardContext::new().and_then(|context| context.set_text(copy.to_string()))
                {
                    warn!(%error, "failed to apply cloud push clipboard content");
                }
            }
        }
        if let Err(error) = self
            .app
            .notification()
            .builder()
            .title(title)
            .body(body)
            .show()
        {
            warn!(%error, "failed to display cloud push notification");
        }
    }

    /// Reloads the stored session and refreshes it when due. Returns `false` when the
    /// stored session is gone or belongs to another account; that connection is being replaced.
    async fn refresh_connection_session(&self, context: &mut ConnectionContext) -> AppResult<bool> {
        let Some(session) = self.database.load_session()? else {
            return Ok(false);
        };
        if session.user_id != context.session.user_id {
            return Ok(false);
        }
        context.session =
            auth::refresh_session_if_needed(&self.database, &self.http, &context.settings, session)
                .await?;
        Ok(true)
    }

    async fn sync_devices_from_server(&self, context: &ConnectionContext) -> AppResult<()> {
        let response: DeviceListResponse = self
            .http
            .get(
                &context.settings.server_url,
                DEVICES_PATH,
                Some(&context.session.access_token),
            )
            .await?;

        let _ = self
            .event_tx
            .send(RuntimeEvent::DevicesSnapshot(response.into_devices()));
        debug!("synced devices from cloud server");
        Ok(())
    }

    async fn sync_pending_device_key(&self, context: &ConnectionContext) -> AppResult<()> {
        let Some(identity) = self.database.load_device_identity()? else {
            return Ok(());
        };
        if !identity.cloud_key_sync_pending
            || identity.user_id.as_deref() != Some(context.session.user_id.as_str())
        {
            return Ok(());
        }

        let path = format!("{DEVICES_PATH}/{}/key", identity.device_id);
        let request = serde_json::json!({ "publicKey": identity.public_key });
        self.http
            .put_empty(
                &context.settings.server_url,
                &path,
                &request,
                Some(&context.session.access_token),
            )
            .await?;

        if let Some(mut latest) = self.database.load_device_identity()? {
            if latest.device_id == identity.device_id && latest.public_key == identity.public_key {
                latest.cloud_key_sync_pending = false;
                self.database.save_device_identity(&latest)?;
            }
        }

        debug!("synced pending device key to cloud server");
        Ok(())
    }

    fn send_command(&self, command: CloudCommand) -> AppResult<()> {
        let inner = self.inner.lock_unpoisoned();
        if command.is_camera_frame() {
            return inner
                .camera_tx
                .as_ref()
                .ok_or_else(|| AppError::localized(self.user_text(TextKey::CloudNotConnected)))?
                .try_send(command)
                .map_err(|_| AppError::message("camera transport is congested"));
        }
        inner
            .command_tx
            .as_ref()
            .ok_or_else(|| AppError::localized(self.user_text(TextKey::CloudNotConnected)))?
            .send(command)
            .map_err(|_| AppError::localized(self.user_text(TextKey::CloudUnavailable)))
    }

    fn install_command_senders(
        &self,
        generation: u64,
        sender: mpsc::UnboundedSender<CloudCommand>,
        camera_sender: mpsc::Sender<CloudCommand>,
    ) {
        let mut inner = self.inner.lock_unpoisoned();
        if inner.generation == generation {
            inner.command_tx = Some(sender);
            inner.camera_tx = Some(camera_sender);
        }
    }

    fn clear_command_sender(&self, generation: u64) {
        let mut inner = self.inner.lock_unpoisoned();
        if inner.generation == generation {
            inner.command_tx = None;
            inner.camera_tx = None;
            inner.business_versions.clear();
        }
    }

    fn remember_business_version(&self, device_id: &str, business_version: &str) {
        self.inner
            .lock_unpoisoned()
            .business_versions
            .insert(device_id.to_string(), business_version.to_string());
    }

    fn forget_business_version(&self, device_id: &str) {
        self.inner
            .lock_unpoisoned()
            .business_versions
            .remove(device_id);
    }

    fn invalidate_auth(&self, message: String, generation: u64) {
        if !self.update_status_if_current(generation, CloudStatus::disconnected()) {
            return;
        }

        if let Err(error) =
            crate::notes::service::release_current_account_data(&self.app, &self.database)
        {
            error!(%error, "failed to release notes during auth invalidation");
            return;
        }
        if let Err(error) = self.database.clear_session() {
            error!(%error, "failed to clear session during auth invalidation");
        }
        if let Err(error) = self.database.clear_cached_devices() {
            error!(%error, "failed to clear device cache during auth invalidation");
        }
        if let Err(error) = self.database.clear_cloud_trust() {
            error!(%error, "failed to clear cloud trust during auth invalidation");
        }
        warn!(%message, "invalidating cloud auth");
        self.emit_devices(Vec::new());
        self.emit_status(CloudStatus::disconnected());
        let _ = self
            .event_tx
            .send(RuntimeEvent::AuthInvalidated(message.clone()));
        let _ = self.app.emit(AUTH_INVALIDATED_EVENT, message);
    }

    fn update_status_if_current(&self, generation: u64, status: CloudStatus) -> bool {
        let mut inner = self.inner.lock_unpoisoned();
        if inner.generation != generation {
            return false;
        }

        inner.status = status;
        true
    }

    fn emit_status(&self, status: CloudStatus) {
        let _ = self.app.emit(CLOUD_STATUS_EVENT, status);
        let _ = shell::refresh_tray(&self.app);
    }

    fn emit_devices(&self, devices: Vec<DeviceInfo>) {
        let _ = self.app.emit(DEVICES_UPDATED_EVENT, devices);
        let _ = shell::refresh_tray(&self.app);
    }
}

async fn open_websocket(
    url: &str,
    connect_timeout: Duration,
) -> Result<(WebSocketStream<MaybeTlsStream<TcpStream>>, Response), String> {
    timeout(connect_timeout, connect_async(url))
        .await
        .map_err(|_| {
            format!(
                "cloud websocket connect timed out after {} seconds",
                connect_timeout.as_secs()
            )
        })?
        .map_err(|error| error.to_string())
}

impl CloudConnectionManager {
    fn user_text(&self, key: TextKey) -> String {
        let language = self
            .database
            .load_settings()
            .ok()
            .flatten()
            .map(|settings| settings.language)
            .unwrap_or_else(i18n::default_language_code);
        i18n::text(&language, key).to_string()
    }
}

enum ConnectionFailure {
    Invalidated(String),
    Retryable(String),
}

async fn retry_after_auth_refresh<T, S, Refresh, RefreshFut, Retry, RetryFut>(
    first: AppResult<T>,
    refresh: Refresh,
    retry: Retry,
) -> Result<(T, Option<S>), ConnectionFailure>
where
    Refresh: FnOnce() -> RefreshFut,
    RefreshFut: std::future::Future<Output = AppResult<S>>,
    Retry: FnOnce(&S) -> RetryFut,
    RetryFut: std::future::Future<Output = AppResult<T>>,
{
    match first {
        Ok(value) => Ok((value, None)),
        Err(error) if !is_auth_error(&error) => Err(ConnectionFailure::Retryable(error.to_string())),
        Err(_) => {
            let refreshed = match refresh().await {
                Ok(session) => session,
                Err(error) if is_auth_error(&error) => {
                    return Err(ConnectionFailure::Invalidated(error.to_string()));
                }
                Err(error) => return Err(ConnectionFailure::Retryable(error.to_string())),
            };
            match retry(&refreshed).await {
                Ok(value) => Ok((value, Some(refreshed))),
                Err(error) if is_auth_error(&error) => {
                    Err(ConnectionFailure::Invalidated(error.to_string()))
                }
                Err(error) => Err(ConnectionFailure::Retryable(error.to_string())),
            }
        }
    }
}

fn is_auth_error(error: &AppError) -> bool {
    match error {
        AppError::Network(network) => network.status() == Some(StatusCode::UNAUTHORIZED),
        AppError::HttpStatus { status } => *status == StatusCode::UNAUTHORIZED,
        AppError::Protocol { code, .. } => AppError::is_auth_protocol_code(*code),
        AppError::Message(message) => {
            message.eq_ignore_ascii_case("unauthorized")
                || message.eq_ignore_ascii_case("invalid refresh token")
                || message.eq_ignore_ascii_case("token revoked")
        }
        _ => false,
    }
}

fn build_ws_url(
    base_url: &str,
    ticket: &str,
    business_version: &str,
    ws_version: &str,
) -> Result<Url, url::ParseError> {
    let mut url = Url::parse(base_url)?;

    match url.scheme() {
        "https" => {
            let _ = url.set_scheme("wss");
        }
        _ => {
            let _ = url.set_scheme("ws");
        }
    }

    url.set_path(WS_CONNECT_PATH);
    url.query_pairs_mut()
        .clear()
        .append_pair("ticket", ticket)
        .append_pair("businessVersion", business_version)
        .append_pair("wsVersion", ws_version);
    Ok(url)
}

async fn next_cloud_command(
    command_rx: &mut mpsc::UnboundedReceiver<CloudCommand>,
    camera_rx: &mut mpsc::Receiver<CloudCommand>,
) -> Option<CloudCommand> {
    tokio::select! {
        command = command_rx.recv() => command,
        camera = camera_rx.recv() => camera,
    }
}

fn backoff_delay(attempt: u32) -> Duration {
    let exponent = attempt.saturating_sub(1).min(16);
    let seconds = 2_u64.pow(exponent).min(30);
    Duration::from_secs(seconds)
}

fn is_cancelled(cancel_rx: &watch::Receiver<bool>) -> bool {
    *cancel_rx.borrow()
}

async fn wait_or_cancel(duration: Duration, cancel_rx: &mut watch::Receiver<bool>) -> bool {
    tokio::select! {
        _ = sleep(duration) => false,
        changed = cancel_rx.changed() => changed.is_ok() && *cancel_rx.borrow(),
    }
}

async fn write_client_message<S>(
    writer: &mut S,
    message: CloudClientEnvelope,
) -> Result<(), tokio_tungstenite::tungstenite::Error>
where
    S: futures_util::Sink<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
{
    let payload = serde_json::to_string(&message)
        .map_err(|error| tokio_tungstenite::tungstenite::Error::Io(std::io::Error::other(error)))?;
    writer.send(Message::Text(payload.into())).await
}

struct CloudTrafficGuard {
    connected_at: Instant,
    status: Option<String>,
    detail: Option<String>,
}

impl CloudTrafficGuard {
    fn connected(handshake: &tokio_tungstenite::tungstenite::handshake::client::Response) -> Self {
        let enabled = crate::developer::traffic_enabled();
        if enabled {
            let resp_headers = crate::developer::headers_to_json(
                handshake
                    .headers()
                    .iter()
                    .map(|(name, value)| (name.as_str(), value.as_bytes())),
            );
            crate::developer::record_traffic(crate::developer::TrafficEvent {
                created_at: crate::models::unix_now_millis(),
                direction: "out".into(),
                category: "cloud".into(),
                route: Some("server".into()),
                kind: "cloud connect".into(),
                status: handshake.status().as_u16().to_string(),
                detail: crate::developer::http_detail_json(None, Some(resp_headers), None),
                ..Default::default()
            });
        }
        Self {
            connected_at: Instant::now(),
            status: enabled.then(|| "closed".to_string()),
            detail: enabled.then(|| "{}".to_string()),
        }
    }

    fn closed(&mut self, frame: Option<&CloseFrame>) {
        if self.status.is_some() {
            if let Some(frame) = frame {
                self.status = Some(u16::from(frame.code).to_string());
                self.detail =
                    Some(serde_json::json!({"reason": frame.reason.to_string()}).to_string());
            }
        }
    }

    fn failed(&mut self, error: &str) {
        if self.status.is_some() {
            self.status = Some("error".to_string());
            self.detail = Some(serde_json::json!({"error": error}).to_string());
        }
    }
}

impl Drop for CloudTrafficGuard {
    fn drop(&mut self) {
        let Some(status) = self.status.take() else {
            return;
        };
        crate::developer::record_traffic(crate::developer::TrafficEvent {
            created_at: crate::models::unix_now_millis(),
            direction: "in".into(),
            category: "cloud".into(),
            route: Some("server".into()),
            kind: "cloud disconnect".into(),
            status,
            duration_ms: self.connected_at.elapsed().as_millis() as i64,
            detail: self.detail.take().unwrap_or_else(|| "{}".to_string()),
            ..Default::default()
        });
    }
}

struct CloudLiveness {
    last_inbound: Instant,
}

impl CloudLiveness {
    fn new(now: Instant) -> Self {
        Self { last_inbound: now }
    }

    fn observe(&mut self, now: Instant) {
        self.last_inbound = now;
    }

    fn expired(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.last_inbound) >= CLOUD_INBOUND_TIMEOUT
    }
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use futures_util::SinkExt;
    use tokio::net::TcpListener;
    use tokio_tungstenite::{
        accept_hdr_async,
        tungstenite::{
            handshake::server::{ErrorResponse, Request, Response},
            http::StatusCode,
            Message,
        },
    };

    use super::{
        backoff_delay, build_ws_url, open_websocket, retry_after_auth_refresh, CloudLiveness,
        ConnectionFailure, WS_CONNECT_PATH,
    };
    use crate::error::AppError;
    use reqwest::StatusCode as ReqwestStatusCode;
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };

    #[tokio::test]
    async fn retry_after_auth_refresh_succeeds_after_refresh_and_retry() {
        let result = retry_after_auth_refresh(
            Err::<&str, AppError>(AppError::HttpStatus {
                status: ReqwestStatusCode::UNAUTHORIZED,
            }),
            || async { Ok("new-session".to_string()) },
            |session| {
                let session = session.clone();
                async move {
                    assert_eq!(session, "new-session");
                    Ok("ok")
                }
            },
        )
        .await;
        match result {
            Ok((value, session)) => {
                assert_eq!(value, "ok");
                assert_eq!(session.as_deref(), Some("new-session"));
            }
            Err(_) => panic!("expected success after refresh and retry"),
        }
    }

    #[tokio::test]
    async fn retry_after_auth_refresh_invalidates_when_refresh_returns_auth_error() {
        let result = retry_after_auth_refresh(
            Err::<&str, AppError>(AppError::HttpStatus {
                status: ReqwestStatusCode::UNAUTHORIZED,
            }),
            || async {
                Err::<String, AppError>(AppError::HttpStatus {
                    status: ReqwestStatusCode::UNAUTHORIZED,
                })
            },
            |_| async { panic!("retry must not run when refresh fails") },
        )
        .await;
        assert!(matches!(result, Err(ConnectionFailure::Invalidated(_))));
    }

    #[tokio::test]
    async fn retry_after_auth_refresh_retries_later_when_refresh_returns_network_error() {
        let result = retry_after_auth_refresh(
            Err::<&str, AppError>(AppError::HttpStatus {
                status: ReqwestStatusCode::UNAUTHORIZED,
            }),
            || async { Err::<String, AppError>(AppError::message("network down")) },
            |_| async { panic!("retry must not run when refresh fails") },
        )
        .await;
        assert!(matches!(result, Err(ConnectionFailure::Retryable(_))));
    }

    #[tokio::test]
    async fn retry_after_auth_refresh_invalidates_when_retry_still_returns_auth_error() {
        let result = retry_after_auth_refresh(
            Err::<&str, AppError>(AppError::HttpStatus {
                status: ReqwestStatusCode::UNAUTHORIZED,
            }),
            || async { Ok("new-session".to_string()) },
            |_| async {
                Err(AppError::HttpStatus {
                    status: ReqwestStatusCode::UNAUTHORIZED,
                })
            },
        )
        .await;
        assert!(matches!(result, Err(ConnectionFailure::Invalidated(_))));
    }

    #[tokio::test]
    async fn retry_after_auth_refresh_skips_refresh_on_non_auth_error() {
        let refreshed = Arc::new(AtomicBool::new(false));
        let refreshed_flag = refreshed.clone();
        let result = retry_after_auth_refresh(
            Err::<&str, AppError>(AppError::HttpStatus {
                status: ReqwestStatusCode::INTERNAL_SERVER_ERROR,
            }),
            move || async move {
                refreshed_flag.store(true, Ordering::SeqCst);
                Ok("new-session".to_string())
            },
            |_| async { panic!("retry must not run on non-auth error") },
        )
        .await;
        assert!(matches!(result, Err(ConnectionFailure::Retryable(_))));
        assert!(!refreshed.load(Ordering::SeqCst));
    }

    #[test]
    fn cloud_liveness_expires_after_inbound_timeout_and_resets_on_observe() {
        let start = Instant::now();
        let mut liveness = CloudLiveness::new(start);
        assert!(!liveness.expired(start));
        assert!(!liveness.expired(start + Duration::from_secs(74)));
        assert!(liveness.expired(start + Duration::from_secs(75)));

        let refreshed = start + Duration::from_secs(60);
        liveness.observe(refreshed);
        assert!(!liveness.expired(refreshed + Duration::from_secs(74)));
        assert!(liveness.expired(refreshed + Duration::from_secs(75)));
    }

    #[test]
    fn builds_websocket_url_from_http_base_url() {
        let url = build_ws_url(
            "http://example.com/base?ignored=true",
            "ticket value",
            "business.v1",
            "1.1.0",
        )
        .expect("url");

        assert_eq!(url.scheme(), "ws");
        assert_eq!(url.host_str(), Some("example.com"));
        assert_eq!(url.path(), WS_CONNECT_PATH);
        assert_eq!(
            url.query(),
            Some("ticket=ticket+value&businessVersion=business.v1&wsVersion=1.1.0")
        );
    }

    #[test]
    fn builds_secure_websocket_url_from_https_base_url() {
        let url =
            build_ws_url("https://example.com", "ticket", "business.v1", "1.1.0").expect("url");

        assert_eq!(url.scheme(), "wss");
        assert_eq!(url.path(), WS_CONNECT_PATH);
    }

    #[test]
    fn caps_cloud_reconnect_backoff_at_thirty_seconds() {
        assert_eq!(backoff_delay(1), Duration::from_secs(1));
        assert_eq!(backoff_delay(2), Duration::from_secs(2));
        assert_eq!(backoff_delay(6), Duration::from_secs(30));
        assert_eq!(backoff_delay(99), Duration::from_secs(30));
    }

    #[tokio::test]
    async fn websocket_handshake_sends_ticket_business_and_cloud_websocket_versions() {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock server");
        let address = listener.local_addr().expect("mock server address");
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.expect("accept client");
            let mut websocket =
                accept_hdr_async(stream, |request: &Request, response: Response| {
                    assert_eq!(request.uri().path(), WS_CONNECT_PATH);
                    assert_eq!(
                        request.uri().query(),
                        Some("ticket=test-ticket&businessVersion=business.v1&wsVersion=1.1.0"),
                    );
                    Ok(response)
                })
                .await
                .expect("complete websocket handshake");
            websocket
                .send(Message::Close(None))
                .await
                .expect("close websocket");
        });

        let url = format!(
            "ws://{address}{WS_CONNECT_PATH}?ticket=test-ticket&businessVersion=business.v1&wsVersion=1.1.0"
        );
        let (_websocket, response) = open_websocket(&url, Duration::from_secs(2))
            .await
            .expect("client handshake");

        assert_eq!(response.status(), StatusCode::SWITCHING_PROTOCOLS);
        server.await.expect("mock server task");
    }

    #[tokio::test]
    async fn websocket_handshake_surfaces_server_rejection() {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock server");
        let address = listener.local_addr().expect("mock server address");
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.expect("accept client");
            let result = accept_hdr_async(stream, |_request: &Request, _response: Response| {
                let mut rejection = ErrorResponse::new(Some("invalid ticket".to_string()));
                *rejection.status_mut() = StatusCode::UNAUTHORIZED;
                Err(rejection)
            })
            .await;
            assert!(result.is_err());
        });

        let url = format!("ws://{address}{WS_CONNECT_PATH}?ticket=invalid");
        let error = open_websocket(&url, Duration::from_secs(2))
            .await
            .expect_err("server must reject handshake");

        assert!(error.contains("401"));
        server.await.expect("mock server task");
    }
}
