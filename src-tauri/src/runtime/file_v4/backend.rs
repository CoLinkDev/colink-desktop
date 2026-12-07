use std::{
    future::Future,
    net::SocketAddr,
    pin::Pin,
    sync::{atomic::AtomicI64, Arc},
    time::{Duration, Instant},
};

use async_trait::async_trait;
use tauri::{AppHandle, Emitter};
use tauri_plugin_notification::NotificationExt;
use uuid::Uuid;

use crate::{
    api::DEVICES_PATH,
    error::{AppError, AppResult},
    i18n::{self, TextKey},
    models::{unix_now_millis, FileOfferRequest, FileTransferRecord},
    network::{
        cloud::CloudConnectionManager,
        http::HttpClient,
        lan::LanManager,
        transport::TransportManager,
        tunnel::{
            AllocateTunnelRequest, DeviceKeySynchronizer, DeviceRequestSigner, TunnelAllocation,
            TunnelRestClient, TunnelStream, TunnelTicket,
        },
    },
    protocol::BusinessEnvelope,
    runtime::{
        progress::TransferProgressPayload, FILE_OFFER_ENDED_EVENT, FILE_OFFER_REQUESTED_EVENT,
        TRANSFERS_UPDATED_EVENT, TRANSFER_PROGRESS_EVENT,
    },
    store::db::Database,
};

use super::ManifestSource;

#[async_trait]
pub(crate) trait LanView: Send + Sync {
    fn is_service_running(&self) -> bool {
        true
    }
    fn is_available(&self, device_id: &str) -> bool;
    fn peer_endpoint(&self, device_id: &str) -> Option<SocketAddr>;
    fn register_data_plane(
        &self,
        session_id: &str,
        token: &str,
        source: ManifestSource,
        on_activity: Arc<dyn Fn(i64) + Send + Sync>,
    ) -> AppResult<String>;
    fn unregister_data_plane(&self, session_id: &str);
    async fn serve_tunnel(&self, stream: TunnelStream) -> AppResult<()>;
}

#[async_trait]
pub(crate) trait TunnelProvider: Send + Sync {
    async fn available(&self) -> bool;
    async fn allocate(&self, request: &AllocateTunnelRequest) -> AppResult<TunnelAllocation>;
    async fn ticket(&self, tunnel_id: Uuid) -> AppResult<TunnelTicket>;
    async fn cancel(&self, tunnel_id: Uuid) -> AppResult<()>;
    async fn connect(
        &self,
        node_url: &str,
        ticket: &str,
        allow_plain_ws: bool,
    ) -> AppResult<TunnelStream>;
}

#[async_trait]
pub(crate) trait ControlTransport: Send + Sync {
    async fn send(
        &self,
        peer: &str,
        message: BusinessEnvelope,
        envelope_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppResult<()>;
}

pub(crate) trait Clock: Send + Sync {
    fn now_millis(&self) -> i64;
    fn monotonic_millis(&self) -> i64;
    fn sleep(&self, duration: Duration) -> Pin<Box<dyn Future<Output = ()> + Send + 'static>>;
}

pub(crate) trait RuntimeEvents: Send + Sync {
    fn device_name(&self, device_id: &str) -> String;
    fn offer_requested(&self, request: FileOfferRequest);
    fn offer_ended(&self, session_id: Uuid);
    fn receive_started(&self, record: &FileTransferRecord);
    fn receive_finished(&self, record: &FileTransferRecord);
    fn progress(&self, record: &FileTransferRecord, bytes_per_second: f64);
    fn transfers_updated(&self, transfers: Vec<FileTransferRecord>);
}

pub(crate) struct FileV4Dependencies {
    pub lan: Arc<dyn LanView>,
    pub tunnel: Arc<dyn TunnelProvider>,
    pub control: Arc<dyn ControlTransport>,
    pub clock: Arc<dyn Clock>,
    pub events: Arc<dyn RuntimeEvents>,
}

impl FileV4Dependencies {
    pub fn production(
        app: AppHandle,
        database: Database,
        lan: LanManager,
        cloud: CloudConnectionManager,
        http: HttpClient,
        transport: TransportManager,
        developer: crate::developer::DeveloperState,
    ) -> Self {
        let events_database = database.clone();
        Self {
            lan: Arc::new(ProductionLan(lan)),
            tunnel: Arc::new(ProductionTunnel {
                cloud,
                database,
                http,
                timestamp_offset_ms: Arc::new(AtomicI64::new(0)),
                developer,
            }),
            control: Arc::new(ProductionControl(transport)),
            clock: Arc::new(SystemClock::default()),
            events: Arc::new(ProductionEvents {
                app,
                database: events_database,
            }),
        }
    }
}

struct ProductionLan(LanManager);

#[async_trait]
impl LanView for ProductionLan {
    fn is_service_running(&self) -> bool {
        self.0.is_active()
    }

    fn is_available(&self, device_id: &str) -> bool {
        self.0.is_available(device_id)
    }

    fn peer_endpoint(&self, device_id: &str) -> Option<SocketAddr> {
        self.0
            .peer_endpoint(device_id)
            .and_then(|(ip, port)| format!("{ip}:{port}").parse().ok())
    }

    fn register_data_plane(
        &self,
        session_id: &str,
        token: &str,
        source: ManifestSource,
        on_activity: Arc<dyn Fn(i64) + Send + Sync>,
    ) -> AppResult<String> {
        self.0
            .register_file_v4_transfer(session_id, token, source, on_activity)
    }

    fn unregister_data_plane(&self, session_id: &str) {
        self.0.unregister_file_v4_transfer(session_id);
    }

    async fn serve_tunnel(&self, stream: TunnelStream) -> AppResult<()> {
        self.0.serve_file_v4_tunnel(stream).await
    }
}

struct ProductionTunnel {
    cloud: CloudConnectionManager,
    database: Database,
    http: HttpClient,
    timestamp_offset_ms: Arc<AtomicI64>,
    developer: crate::developer::DeveloperState,
}

struct ProductionKeySynchronizer {
    database: Database,
    http: HttpClient,
    server_url: String,
    access_token: String,
    device_id: String,
    public_key: String,
}

#[async_trait]
impl DeviceKeySynchronizer for ProductionKeySynchronizer {
    async fn synchronize_device_key(&self) -> Result<(), crate::network::tunnel::TunnelError> {
        let path = format!("{DEVICES_PATH}/{}/key", self.device_id);
        self.http
            .put_empty(
                &self.server_url,
                &path,
                &serde_json::json!({ "publicKey": self.public_key }),
                Some(&self.access_token),
            )
            .await
            .map_err(|error| crate::network::tunnel::TunnelError::Transport(error.to_string()))?;
        if let Ok(Some(mut identity)) = self.database.load_device_identity() {
            if identity.device_id == self.device_id && identity.public_key == self.public_key {
                identity.cloud_key_sync_pending = false;
                let _ = self.database.save_device_identity(&identity);
            }
        }
        Ok(())
    }
}

impl ProductionTunnel {
    fn client(&self) -> AppResult<TunnelRestClient> {
        let settings = self
            .database
            .load_settings()?
            .ok_or_else(|| AppError::message("settings are not initialized"))?;
        let session = self
            .database
            .load_session()?
            .ok_or_else(|| AppError::message("cloud session is unavailable"))?;
        let identity = self
            .database
            .load_device_identity()?
            .ok_or_else(|| AppError::message("device identity is unavailable"))?;
        if identity.user_id.as_deref() != Some(session.user_id.as_str()) {
            return Err(AppError::message(
                "device identity is not bound to this account",
            ));
        }
        let signer = DeviceRequestSigner::new(
            &session.user_id,
            &identity.device_id,
            &identity.public_key,
            &identity.private_key,
        )
        .map_err(|error| AppError::message(error.to_string()))?;
        let synchronizer = Arc::new(ProductionKeySynchronizer {
            database: self.database.clone(),
            http: self.http.clone(),
            server_url: settings.server_url.clone(),
            access_token: session.access_token.clone(),
            device_id: identity.device_id,
            public_key: identity.public_key,
        });
        TunnelRestClient::new(&settings.server_url, session.access_token, signer)
            .map(|client| {
                client
                    .with_timestamp_offset(self.timestamp_offset_ms.clone())
                    .with_key_synchronizer(synchronizer)
                    .with_developer(self.developer.clone())
            })
            .map_err(|error| AppError::message(error.to_string()))
    }
}

#[async_trait]
impl TunnelProvider for ProductionTunnel {
    async fn available(&self) -> bool {
        if !self.cloud.is_connected() {
            return false;
        }
        let Ok(client) = self.client() else {
            return false;
        };
        client
            .availability()
            .await
            .is_ok_and(|availability| availability.available)
    }

    async fn allocate(&self, request: &AllocateTunnelRequest) -> AppResult<TunnelAllocation> {
        self.client()?
            .allocate(request)
            .await
            .map_err(AppError::from)
    }

    async fn ticket(&self, tunnel_id: Uuid) -> AppResult<TunnelTicket> {
        self.client()?
            .ticket(tunnel_id)
            .await
            .map_err(AppError::from)
    }

    async fn cancel(&self, tunnel_id: Uuid) -> AppResult<()> {
        self.client()?
            .cancel(tunnel_id)
            .await
            .map_err(AppError::from)
    }

    async fn connect(
        &self,
        node_url: &str,
        ticket: &str,
        allow_plain_ws: bool,
    ) -> AppResult<TunnelStream> {
        crate::network::tunnel::NodeConnector::new()
            .with_developer(self.developer.clone())
            .connect(node_url, ticket, allow_plain_ws)
            .await
            .map_err(AppError::from)
    }
}

struct ProductionControl(TransportManager);

#[async_trait]
impl ControlTransport for ProductionControl {
    async fn send(
        &self,
        peer: &str,
        message: BusinessEnvelope,
        envelope_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppResult<()> {
        self.0
            .send(peer, message, envelope_id, correlation_id)
            .await
            .map(|_| ())
    }
}

struct SystemClock {
    started_at: Instant,
}

impl Default for SystemClock {
    fn default() -> Self {
        Self {
            started_at: Instant::now(),
        }
    }
}

impl Clock for SystemClock {
    fn now_millis(&self) -> i64 {
        unix_now_millis()
    }

    fn monotonic_millis(&self) -> i64 {
        i64::try_from(self.started_at.elapsed().as_millis()).unwrap_or(i64::MAX)
    }

    fn sleep(&self, duration: Duration) -> Pin<Box<dyn Future<Output = ()> + Send + 'static>> {
        Box::pin(tokio::time::sleep(duration))
    }
}

struct ProductionEvents {
    app: AppHandle,
    database: Database,
}

impl ProductionEvents {
    fn language(&self) -> String {
        self.database
            .load_settings()
            .ok()
            .flatten()
            .map(|settings| settings.language)
            .unwrap_or_else(i18n::default_language_code)
    }

    fn transfers_route(&self, device_id: &str) -> String {
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("deviceId", device_id)
            .finish();
        format!("/transfers?{query}")
    }

    fn notification_name(&self, record: &FileTransferRecord) -> String {
        if record.item_count > 1 || record.file_name.is_empty() {
            i18n::text(&self.language(), TextKey::TransferItems).to_string()
        } else {
            record.file_name.clone()
        }
    }

    fn notify(&self, title_key: TextKey, body_key: TextKey, file_name: &str) {
        let language = self.language();
        let title = i18n::text(&language, title_key);
        let body = i18n::message(&language, body_key, &[("file", file_name.to_string())]);
        let _ = self
            .app
            .notification()
            .builder()
            .title(title)
            .body(body)
            .show();
    }
}

impl RuntimeEvents for ProductionEvents {
    fn device_name(&self, device_id: &str) -> String {
        self.database
            .load_cached_devices()
            .ok()
            .and_then(|items| {
                items
                    .into_iter()
                    .find(|item| item.device_id == device_id)
                    .map(|item| item.name)
            })
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| device_id.to_string())
    }

    fn offer_requested(&self, request: FileOfferRequest) {
        let route = self.transfers_route(&request.device_id);
        let _ = crate::shell::show_main_window(&self.app, Some(&route));
        let _ = self.app.emit(FILE_OFFER_REQUESTED_EVENT, request);
    }

    fn offer_ended(&self, session_id: Uuid) {
        let _ = self
            .app
            .emit(FILE_OFFER_ENDED_EVENT, session_id.to_string());
    }

    fn receive_started(&self, record: &FileTransferRecord) {
        let name = self.notification_name(record);
        self.notify(
            TextKey::FileReceiveTitle,
            TextKey::FileReceiveStarted,
            &name,
        );
    }

    fn receive_finished(&self, record: &FileTransferRecord) {
        let name = self.notification_name(record);
        match record.status.as_str() {
            "completed" => self.notify(
                TextKey::FileReceiveCompleteTitle,
                TextKey::FileSaved,
                &name,
            ),
            "partial" => self.notify(
                TextKey::FileReceiveFailedTitle,
                TextKey::FileReceivePartial,
                &name,
            ),
            "failed" => self.notify(
                TextKey::FileReceiveFailedTitle,
                TextKey::FileReceiveFailed,
                &name,
            ),
            _ => {}
        }
    }

    fn progress(&self, record: &FileTransferRecord, bytes_per_second: f64) {
        let _ = self.app.emit(
            TRANSFER_PROGRESS_EVENT,
            TransferProgressPayload {
                record: record.clone(),
                bytes_per_second,
            },
        );
    }

    fn transfers_updated(&self, transfers: Vec<FileTransferRecord>) {
        let _ = self.app.emit(TRANSFERS_UPDATED_EVENT, transfers);
    }
}
