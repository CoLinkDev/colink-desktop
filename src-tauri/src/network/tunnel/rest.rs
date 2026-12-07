use std::{
    sync::{
        atomic::{AtomicI64, Ordering},
        Arc,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use rand::{rngs::OsRng, RngCore};
use reqwest::{header::CONTENT_TYPE, Method, RequestBuilder, StatusCode};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;
use url::Url;
use uuid::Uuid;

use super::{error::TunnelError, signature::DeviceRequestSigner};

const AVAILABILITY_PATH: &str = "/api/v1/tunnels/availability";
const TUNNELS_PATH: &str = "/api/v1/tunnels";

#[async_trait]
pub trait DeviceKeySynchronizer: Send + Sync {
    async fn synchronize_device_key(&self) -> Result<(), TunnelError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AllocateTunnelRequest {
    pub request_id: Uuid,
    pub peer_device_id: Uuid,
}

impl AllocateTunnelRequest {
    pub fn new(peer_device_id: Uuid) -> Self {
        Self {
            request_id: Uuid::new_v4(),
            peer_device_id,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TunnelAvailability {
    pub available: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub struct TunnelAllocation {
    pub tunnel_id: Uuid,
    pub node_url: String,
    pub allow_plain_ws: bool,
    pub ticket: String,
    pub ticket_expires_in: Duration,
    pub exchange_expires_in: Duration,
}

#[derive(Clone, PartialEq, Eq)]
pub struct TunnelTicket {
    pub tunnel_id: Uuid,
    pub node_url: String,
    pub allow_plain_ws: bool,
    pub ticket: String,
    pub ticket_expires_in: Duration,
    pub exchange_expires_in: Duration,
}

#[derive(Debug, Clone)]
pub struct TunnelRestConfig {
    pub request_timeout: Duration,
    pub allocation_attempts: usize,
}

impl Default for TunnelRestConfig {
    fn default() -> Self {
        Self {
            request_timeout: Duration::from_secs(15),
            allocation_attempts: 2,
        }
    }
}

#[derive(Clone)]
pub struct TunnelRestClient {
    client: reqwest::Client,
    base_url: Url,
    access_token: String,
    signer: DeviceRequestSigner,
    timestamp_offset_ms: Arc<AtomicI64>,
    key_synchronizer: Option<Arc<dyn DeviceKeySynchronizer>>,
    developer: Option<crate::developer::DeveloperState>,
    allocation_attempts: usize,
}

#[derive(Debug, Deserialize)]
struct Envelope {
    code: i64,
    data: Value,
    message: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AvailabilityDto {
    available: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct AllocateRequestDto {
    peer_device_id: String,
    request_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AllocationResponseDto {
    tunnel_id: String,
    node_url: String,
    ticket: String,
    ticket_expires_in_ms: u64,
    exchange_expires_in_ms: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TicketResponseDto {
    tunnel_id: String,
    node_url: String,
    ticket: String,
    ticket_expires_in_ms: u64,
    exchange_expires_in_ms: u64,
}

impl TunnelRestClient {
    pub fn new(
        base_url: &str,
        access_token: impl Into<String>,
        signer: DeviceRequestSigner,
    ) -> Result<Self, TunnelError> {
        Self::with_config(base_url, access_token, signer, TunnelRestConfig::default())
    }

    pub fn with_config(
        base_url: &str,
        access_token: impl Into<String>,
        signer: DeviceRequestSigner,
        config: TunnelRestConfig,
    ) -> Result<Self, TunnelError> {
        let client = reqwest::Client::builder()
            .timeout(config.request_timeout)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|error| TunnelError::Transport(error.to_string()))?;
        Self::with_client(
            client,
            base_url,
            access_token,
            signer,
            config.allocation_attempts,
        )
    }

    pub fn with_client(
        client: reqwest::Client,
        base_url: &str,
        access_token: impl Into<String>,
        signer: DeviceRequestSigner,
        allocation_attempts: usize,
    ) -> Result<Self, TunnelError> {
        let base_url = Url::parse(base_url)
            .map_err(|error| TunnelError::InvalidResponse(error.to_string()))?;
        Ok(Self {
            client,
            base_url,
            access_token: access_token.into(),
            signer,
            timestamp_offset_ms: Arc::new(AtomicI64::new(0)),
            key_synchronizer: None,
            developer: None,
            allocation_attempts: allocation_attempts.max(1),
        })
    }

    pub fn with_timestamp_offset(mut self, timestamp_offset_ms: Arc<AtomicI64>) -> Self {
        self.timestamp_offset_ms = timestamp_offset_ms;
        self
    }

    pub fn with_key_synchronizer(
        mut self,
        key_synchronizer: Arc<dyn DeviceKeySynchronizer>,
    ) -> Self {
        self.key_synchronizer = Some(key_synchronizer);
        self
    }

    pub fn with_developer(mut self, developer: crate::developer::DeveloperState) -> Self {
        self.developer = Some(developer);
        self
    }

    pub async fn availability(&self) -> Result<TunnelAvailability, TunnelError> {
        let response: AvailabilityDto = self
            .send_signed(
                Some(crate::developer::TunnelRestOperation::Availability),
                Method::GET,
                AVAILABILITY_PATH,
                Vec::new(),
            )
            .await?;
        Ok(TunnelAvailability {
            available: response.available,
        })
    }

    pub async fn allocate(
        &self,
        request: &AllocateTunnelRequest,
    ) -> Result<TunnelAllocation, TunnelError> {
        let body = serde_json::to_vec(&AllocateRequestDto {
            peer_device_id: request.peer_device_id.to_string(),
            request_id: request.request_id.to_string(),
        })
        .map_err(|error| TunnelError::Signing(error.to_string()))?;
        for attempt in 0..self.allocation_attempts {
            match self
                .send_signed::<AllocationResponseDto>(
                    Some(crate::developer::TunnelRestOperation::Allocate),
                    Method::POST,
                    TUNNELS_PATH,
                    body.clone(),
                )
                .await
            {
                Ok(response) => return parse_allocation(response, self.allow_plain_ws()),
                Err(error)
                    if error.allocation_retryable() && attempt + 1 < self.allocation_attempts =>
                {
                    continue;
                }
                Err(error) => return Err(error),
            }
        }
        unreachable!("allocation_attempts is at least one")
    }

    pub async fn ticket(&self, tunnel_id: Uuid) -> Result<TunnelTicket, TunnelError> {
        let path = format!("{TUNNELS_PATH}/{tunnel_id}/tickets");
        let response: TicketResponseDto = self
            .send_signed(
                Some(crate::developer::TunnelRestOperation::Ticket),
                Method::POST,
                &path,
                Vec::new(),
            )
            .await?;
        let response_tunnel_id = parse_uuid(&response.tunnel_id, "tunnelId")?;
        if response_tunnel_id != tunnel_id {
            return Err(TunnelError::InvalidResponse(
                "ticket response has a different tunnelId".to_string(),
            ));
        }
        validate_ticket(&response.ticket)?;
        let allow_plain_ws = self.allow_plain_ws();
        Ok(TunnelTicket {
            tunnel_id: response_tunnel_id,
            node_url: validate_node_url(response.node_url, allow_plain_ws)?,
            allow_plain_ws,
            ticket: response.ticket,
            ticket_expires_in: Duration::from_millis(response.ticket_expires_in_ms),
            exchange_expires_in: Duration::from_millis(response.exchange_expires_in_ms),
        })
    }

    pub async fn cancel(&self, tunnel_id: Uuid) -> Result<(), TunnelError> {
        let path = format!("{TUNNELS_PATH}/{tunnel_id}");
        let _: Value = self
            .send_signed(Some(crate::developer::TunnelRestOperation::Cancel), Method::DELETE, &path, Vec::new())
            .await?;
        Ok(())
    }

    fn allow_plain_ws(&self) -> bool {
        self.base_url.scheme() == "http"
    }

    fn endpoint(&self, path: &str) -> Result<Url, TunnelError> {
        self.base_url
            .join(path)
            .map_err(|error| TunnelError::InvalidResponse(error.to_string()))
    }

    async fn send_signed<T>(
        &self,
        operation: Option<crate::developer::TunnelRestOperation>,
        method: Method,
        target: &str,
        body: Vec<u8>,
    ) -> Result<T, TunnelError>
    where
        T: DeserializeOwned,
    {
        let mut key_retried = false;
        let mut timestamp_retried = false;
        let mut attempt = 1_i64;
        loop {
            let request = self.signed_request(method.clone(), target, &body)?;
            match self.send(request, attempt, operation).await {
                Err(TunnelError::DeviceKeyOutOfSync) if !key_retried => {
                    let Some(synchronizer) = &self.key_synchronizer else {
                        return Err(TunnelError::DeviceKeyOutOfSync);
                    };
                    synchronizer.synchronize_device_key().await?;
                    key_retried = true;
                    attempt += 1;
                }
                Err(TunnelError::RequestTimestampOutOfRange { server_time_ms })
                    if !timestamp_retried =>
                {
                    let received_at = unix_now_millis()?;
                    self.timestamp_offset_ms
                        .store(server_time_ms.saturating_sub(received_at), Ordering::SeqCst);
                    timestamp_retried = true;
                    attempt += 1;
                }
                result => return result,
            }
        }
    }

    fn signed_request(
        &self,
        method: Method,
        target: &str,
        body: &[u8],
    ) -> Result<RequestBuilder, TunnelError> {
        let timestamp =
            unix_now_millis()?.saturating_add(self.timestamp_offset_ms.load(Ordering::SeqCst));
        let mut nonce = [0_u8; 16];
        OsRng.fill_bytes(&mut nonce);
        let (_, signature) = self
            .signer
            .sign(method.as_str(), target, body, timestamp, nonce)?;
        let mut request = self
            .client
            .request(method, self.endpoint(target)?)
            .bearer_auth(&self.access_token)
            .header("CoLink-Device-Id", signature.device_id)
            .header("CoLink-Timestamp", signature.timestamp)
            .header("CoLink-Nonce", signature.nonce)
            .header("CoLink-Key-Id", signature.key_id)
            .header("CoLink-Signature", signature.signature);
        if !body.is_empty() {
            request = request
                .header(CONTENT_TYPE, "application/json")
                .body(body.to_vec());
        }
        Ok(request)
    }

    async fn send<T>(
        &self,
        request: RequestBuilder,
        attempt: i64,
        operation: Option<crate::developer::TunnelRestOperation>,
    ) -> Result<T, TunnelError>
    where
        T: DeserializeOwned,
    {
        let request = request.build().map_err(map_reqwest_error)?;
        let traffic = crate::developer::traffic_enabled().then(|| {
            let path = match request.url().query() {
                Some(query) => format!("{}?{query}", request.url().path()),
                None => request.url().path().to_string(),
            };
            let req_headers = crate::developer::headers_to_json(
                request
                    .headers()
                    .iter()
                    .map(|(name, value)| (name.as_str(), value.as_bytes())),
            );
            let req_content_type = request
                .headers()
                .get(CONTENT_TYPE)
                .and_then(|value| value.to_str().ok());
            let req_body = request
                .body()
                .and_then(|body| body.as_bytes())
                .and_then(|bytes| crate::developer::parse_text_body(bytes, req_content_type));
            (
                format!(
                    "{} {}",
                    request.method(),
                    crate::developer::redact_path(&path)
                ),
                std::time::Instant::now(),
                req_headers,
                req_body,
            )
        });
        if let Some(error) = operation.and_then(|operation| {
            self.developer
                .as_ref()
                .and_then(|developer| developer.consume_tunnel_fault(operation))
        }) {
            if let Some((kind, started, req_headers, req_body)) = traffic {
                crate::developer::record_traffic(crate::developer::TrafficEvent {
                    created_at: crate::models::unix_now_millis(),
                    direction: "out".into(),
                    category: "tunnel".into(),
                    route: Some("server".into()),
                    kind,
                    status: injected_status(&error),
                    duration_ms: started.elapsed().as_millis() as i64,
                    attempt: Some(attempt),
                    detail: crate::developer::http_detail_json(
                        Some(req_headers),
                        None,
                        Some(serde_json::json!({"injected": true})),
                    ),
                    body: crate::developer::http_body_json(req_body, None),
                    ..Default::default()
                });
            }
            return Err(error);
        }
        let response = match self.client.execute(request).await {
            Ok(response) => response,
            Err(error) => {
                if let Some((kind, started, req_headers, req_body)) = traffic {
                    crate::developer::record_traffic(crate::developer::TrafficEvent {
                        created_at: crate::models::unix_now_millis(),
                        direction: "out".into(),
                        category: "tunnel".into(),
                        route: Some("server".into()),
                        kind,
                        status: "failed".into(),
                        duration_ms: started.elapsed().as_millis() as i64,
                        attempt: Some(attempt),
                        detail: crate::developer::http_detail_json(
                            Some(req_headers),
                            None,
                            Some(serde_json::json!({"error": error.to_string()})),
                        ),
                        body: crate::developer::http_body_json(req_body, None),
                        ..Default::default()
                    });
                }
                return Err(map_reqwest_error(error));
            }
        };
        let status = response.status();
        let resp_headers = traffic.as_ref().map(|_| {
            crate::developer::headers_to_json(
                response
                    .headers()
                    .iter()
                    .map(|(name, value)| (name.as_str(), value.as_bytes())),
            )
        });
        let resp_content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let payload = match response.bytes().await {
            Ok(payload) => payload,
            Err(error) => {
                if let Some((kind, started, req_headers, req_body)) = traffic {
                    crate::developer::record_traffic(crate::developer::TrafficEvent {
                        created_at: crate::models::unix_now_millis(),
                        direction: "out".into(),
                        category: "tunnel".into(),
                        route: Some("server".into()),
                        kind,
                        status: "failed".into(),
                        duration_ms: started.elapsed().as_millis() as i64,
                        attempt: Some(attempt),
                        detail: crate::developer::http_detail_json(
                            Some(req_headers),
                            resp_headers,
                            Some(serde_json::json!({"error": error.to_string()})),
                        ),
                        body: crate::developer::http_body_json(req_body, None),
                        ..Default::default()
                    });
                }
                return Err(map_reqwest_error(error));
            }
        };
        let envelope = serde_json::from_slice::<Envelope>(&payload).ok();
        if let Some((kind, started, req_headers, req_body)) = traffic {
            let recorded_status = envelope
                .as_ref()
                .filter(|value| value.code != 0)
                .map(|value| value.code.to_string())
                .unwrap_or_else(|| status.as_u16().to_string());
            let resp_body =
                crate::developer::parse_text_body(&payload, resp_content_type.as_deref());
            crate::developer::record_traffic(crate::developer::TrafficEvent {
                created_at: crate::models::unix_now_millis(),
                direction: "out".into(),
                category: "tunnel".into(),
                route: Some("server".into()),
                kind,
                size_bytes: payload.len() as i64,
                status: recorded_status,
                duration_ms: started.elapsed().as_millis() as i64,
                attempt: Some(attempt),
                detail: crate::developer::http_detail_json(
                    Some(req_headers),
                    resp_headers,
                    None,
                ),
                body: crate::developer::http_body_json(req_body, resp_body),
                ..Default::default()
            });
        }

        let Some(envelope) = envelope else {
            if matches!(
                status,
                StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED
            ) {
                return Err(TunnelError::Unsupported);
            }
            if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
                return Err(TunnelError::Unauthorized);
            }
            return Err(TunnelError::HttpStatus(status.as_u16()));
        };

        if envelope.code == 2022 {
            let server_time_ms = envelope
                .data
                .get("serverTimeMs")
                .and_then(Value::as_i64)
                .ok_or_else(|| {
                    TunnelError::InvalidResponse(
                        "2022 response is missing data.serverTimeMs".to_string(),
                    )
                })?;
            return Err(TunnelError::RequestTimestampOutOfRange { server_time_ms });
        }
        if envelope.code != 0 {
            return Err(TunnelError::from_protocol(
                envelope.code,
                status.as_u16(),
                envelope.message,
            ));
        }
        if !status.is_success() {
            return Err(TunnelError::HttpStatus(status.as_u16()));
        }
        serde_json::from_value(envelope.data)
            .map_err(|error| TunnelError::InvalidResponse(error.to_string()))
    }
}

fn parse_allocation(
    response: AllocationResponseDto,
    allow_plain_ws: bool,
) -> Result<TunnelAllocation, TunnelError> {
    validate_ticket(&response.ticket)?;
    Ok(TunnelAllocation {
        tunnel_id: parse_uuid(&response.tunnel_id, "tunnelId")?,
        node_url: validate_node_url(response.node_url, allow_plain_ws)?,
        allow_plain_ws,
        ticket: response.ticket,
        ticket_expires_in: Duration::from_millis(response.ticket_expires_in_ms),
        exchange_expires_in: Duration::from_millis(response.exchange_expires_in_ms),
    })
}

fn unix_now_millis() -> Result<i64, TunnelError> {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| TunnelError::Signing(error.to_string()))?
        .as_millis();
    i64::try_from(millis)
        .map_err(|_| TunnelError::Signing("system time is out of range".to_string()))
}

fn map_reqwest_error(error: reqwest::Error) -> TunnelError {
    if error.is_timeout() {
        TunnelError::Timeout
    } else {
        TunnelError::Transport(error.to_string())
    }
}

pub(crate) fn validate_node_url(
    value: String,
    allow_plain_ws: bool,
) -> Result<String, TunnelError> {
    let url = Url::parse(&value)
        .map_err(|error| TunnelError::InvalidResponse(format!("invalid nodeUrl: {error}")))?;
    if !(url.scheme() == "wss" || (allow_plain_ws && url.scheme() == "ws"))
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err(TunnelError::InvalidResponse("invalid nodeUrl".to_string()));
    }
    Ok(value)
}

fn validate_ticket(value: &str) -> Result<(), TunnelError> {
    if value.is_empty() {
        Err(TunnelError::InvalidResponse(
            "tunnel ticket is empty".to_string(),
        ))
    } else {
        Ok(())
    }
}

fn injected_status(error: &TunnelError) -> String {
    match error {
        TunnelError::TunnelUnavailable => "7001",
        TunnelError::InvalidPeer => "7003",
        TunnelError::TicketExchangeClosed => "7005",
        TunnelError::TunnelNodeUnavailable => "7006",
        TunnelError::TunnelQuotaExceeded => "7007",
        TunnelError::RequestIdConflict => "7008",
        TunnelError::InvalidDeviceSignature => "2020",
        TunnelError::DeviceKeyOutOfSync => "2021",
        TunnelError::RequestTimestampOutOfRange { .. } => "2022",
        TunnelError::HttpStatus(status) => return status.to_string(),
        TunnelError::Unsupported => "404",
        TunnelError::InvalidResponse(_) => "invalid",
        _ => "failed",
    }
    .to_string()
}

fn parse_uuid(value: &str, field: &str) -> Result<Uuid, TunnelError> {
    Uuid::parse_str(value).map_err(|_| TunnelError::InvalidResponse(format!("invalid {field}")))
}

#[cfg(test)]
#[path = "rest_tests.rs"]
mod tests;
