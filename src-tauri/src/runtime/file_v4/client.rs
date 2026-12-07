use std::{
    collections::HashMap,
    io::Cursor,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

use bytes::Bytes;
use http_body_util::{BodyExt, Empty};
use hyper::{
    body::{Body, Incoming},
    client::conn::http1::{self, SendRequest},
    header::{AUTHORIZATION, CONTENT_RANGE, ETAG, IF_RANGE, RANGE},
    Request, StatusCode,
};
use hyper_util::rt::TokioIo;
use rustls::pki_types::ServerName;
use tokio::{
    io::{AsyncRead, AsyncSeekExt, AsyncWrite, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};
use tokio_rustls::TlsConnector;
use uuid::Uuid;

use crate::{
    error::{AppError, AppResult},
    network::tls::{CertificateFingerprint, PinnedCertificateVerifier},
    runtime::utils::verify_file_checksum,
};

use super::{parse_manifest, EntryKind, OfferSummary, StagingArea};

const REASON_CHECKSUM_MISMATCH: &str = "colink:transfer.checksum_mismatch.v1";
const REASON_GENERIC: &str = "colink:transfer.generic.v1";
const REASON_MANIFEST_INVALID: &str = "colink:transfer.manifest_invalid.v1";
const REASON_SOURCE_CHANGED: &str = "colink:transfer.source_changed.v1";
const REASON_STORAGE_FULL: &str = "colink:transfer.storage_full.v1";
const REASON_WRITE_FAILED: &str = "colink:transfer.write_failed.v1";

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const DATA_IDLE_TIMEOUT: Duration = Duration::from_secs(60);
const MANIFEST_BODY_LIMIT: usize = 16 * 1024 * 1024;
const BATCH_FILE_LIMIT: u64 = 1024 * 1024;
const BATCH_BODY_LIMIT: usize = 65 * 1024 * 1024;
const BATCH_ENTRY_LIMIT: usize = 1000;

pub type ProgressCallback = Arc<dyn Fn(i64) + Send + Sync>;

#[derive(Default)]
struct ReceivedBytesInner {
    offsets: HashMap<usize, u64>,
    total: u64,
}

#[derive(Clone, Default)]
pub struct ReceivedBytes {
    inner: Arc<Mutex<ReceivedBytesInner>>,
}

impl ReceivedBytes {
    fn observe(&self, index: usize, offset: u64, manifest_size: u64) -> i64 {
        let mut inner = self.inner.lock().unwrap();
        let offset = offset.min(manifest_size);
        let current = inner.offsets.get(&index).copied().unwrap_or_default();
        if offset > current {
            inner.total = inner.total.saturating_add(offset - current);
            inner.offsets.insert(index, offset);
        }
        inner.total.min(i64::MAX as u64) as i64
    }

    #[cfg(test)]
    pub(super) fn total(&self) -> i64 {
        self.inner.lock().unwrap().total.min(i64::MAX as u64) as i64
    }
}

pub struct DownloadAttemptError {
    pub reconnect: bool,
    pub message: String,
    pub reason: Option<&'static str>,
    pub tunnel_retryable: Option<bool>,
    pub staging: Option<StagingArea>,
}

struct DownloadError {
    reconnect: bool,
    message: String,
    reason: Option<&'static str>,
}

impl DownloadError {
    fn reconnect(message: impl Into<String>) -> Self {
        Self { reconnect: true, message: message.into(), reason: None }
    }

    fn route(message: impl Into<String>) -> Self {
        Self {
            reconnect: false,
            message: message.into(),
            reason: None,
        }
    }

    fn fatal(reason: &'static str, message: impl Into<String>) -> Self {
        Self {
            reconnect: false,
            message: message.into(),
            reason: Some(reason),
        }
    }
}

impl From<AppError> for DownloadError {
    fn from(error: AppError) -> Self {
        Self::route(error.to_string())
    }
}

impl From<std::io::Error> for DownloadError {
    fn from(error: std::io::Error) -> Self {
        Self::route(error.to_string())
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn download_lan(
    address: std::net::SocketAddr,
    certificate_fingerprint: &str,
    session_id: Uuid,
    token: &str,
    summary: &OfferSummary,
    destination: &Path,
    authorized_target: Option<&Path>,
    staging: Option<StagingArea>,
    received_bytes: ReceivedBytes,
    on_progress: ProgressCallback,
    controller: crate::developer::DataPlaneController,
) -> Result<StagingArea, DownloadAttemptError> {
    let stream = match timeout(CONNECT_TIMEOUT, TcpStream::connect(address)).await {
        Ok(Ok(stream)) => stream,
        Ok(Err(error)) => {
            return Err(DownloadAttemptError {
                reconnect: false,
                message: error.to_string(),
                reason: None,
                tunnel_retryable: None,
                staging,
            })
        }
        Err(_) => {
            return Err(DownloadAttemptError {
                reconnect: false,
                message: "LAN data connection timed out".to_string(),
                reason: None,
                tunnel_retryable: None,
                staging,
            })
        }
    };
    let tls = match connect_tls(stream, certificate_fingerprint).await {
        Ok(tls) => tls,
        Err(error) => {
            return Err(DownloadAttemptError {
                reconnect: false,
                message: error.to_string(),
                reason: None,
                tunnel_retryable: None,
                staging,
            })
        }
    };
    download_stream(
        tls,
        session_id,
        token,
        summary,
        destination,
        authorized_target,
        staging,
        received_bytes,
        on_progress,
        controller,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn download_tunnel_stream<S>(
    stream: S,
    certificate_fingerprint: &str,
    session_id: Uuid,
    token: &str,
    summary: &OfferSummary,
    destination: &Path,
    authorized_target: Option<&Path>,
    staging: Option<StagingArea>,
    received_bytes: ReceivedBytes,
    on_progress: ProgressCallback,
    controller: crate::developer::DataPlaneController,
) -> Result<StagingArea, DownloadAttemptError>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let tls = match connect_tls(stream, certificate_fingerprint).await {
        Ok(tls) => tls,
        Err(error) => {
            return Err(DownloadAttemptError {
                reconnect: false,
                message: error.to_string(),
                reason: None,
                tunnel_retryable: None,
                staging,
            })
        }
    };
    download_stream(
        tls,
        session_id,
        token,
        summary,
        destination,
        authorized_target,
        staging,
        received_bytes,
        on_progress,
        controller,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn download_stream<S>(
    stream: S,
    session_id: Uuid,
    token: &str,
    summary: &OfferSummary,
    destination: &Path,
    authorized_target: Option<&Path>,
    staging: Option<StagingArea>,
    received_bytes: ReceivedBytes,
    on_progress: ProgressCallback,
    controller: crate::developer::DataPlaneController,
) -> Result<StagingArea, DownloadAttemptError>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let mut staging = staging;
    let result = download_stream_inner(
        stream,
        session_id,
        token,
        summary,
        destination,
        authorized_target,
        &mut staging,
        received_bytes,
        on_progress,
        controller,
    )
    .await;
    match result {
        Ok(()) => Ok(staging.expect("staging is created after the manifest")),
        Err(error) => Err(DownloadAttemptError {
            reconnect: error.reconnect,
            message: error.message,
            reason: error.reason,
            tunnel_retryable: None,
            staging,
        }),
    }
}

#[allow(clippy::too_many_arguments)]
async fn download_stream_inner<S>(
    stream: S,
    session_id: Uuid,
    token: &str,
    summary: &OfferSummary,
    destination: &Path,
    authorized_target: Option<&Path>,
    staging: &mut Option<StagingArea>,
    received_bytes: ReceivedBytes,
    on_progress: ProgressCallback,
    controller: crate::developer::DataPlaneController,
) -> Result<(), DownloadError>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let stream = crate::developer::FaultIo::new(stream, controller.clone());
    let (mut sender, connection) = timeout(CONNECT_TIMEOUT, http1::handshake(TokioIo::new(stream)))
        .await
        .map_err(|_| DownloadError::route("data HTTP handshake timed out"))?
        .map_err(|error| DownloadError::route(error.to_string()))?;
    let connection = tokio::spawn(connection);
    let _connection_guard = ConnectionAbortGuard(connection.abort_handle());

    if staging.is_none() {
        let manifest_bytes =
            get_manifest(&mut sender, session_id, token, controller.route_name()).await?;
        on_progress(-1);
        let manifest = parse_manifest(&manifest_bytes, summary).map_err(|_| {
            DownloadError::fatal(REASON_MANIFEST_INVALID, "transfer manifest is invalid")
        })?;
        let mut area = match authorized_target {
            Some(target) => StagingArea::create_authorized(target, session_id, manifest),
            None => StagingArea::create(destination, session_id, manifest),
        }
        .map_err(staging_creation_error)?;
        area.prepare_entries();
        *staging = Some(area);
    }

    let entry_count = staging.as_ref().unwrap().manifest().entries.len();
    for index in 0..entry_count {
        let area = staging.as_mut().unwrap();
        let entry = &area.manifest().entries[index];
        if entry.kind != EntryKind::File || area.entry_succeeded(index) || area.entry_failed(index)
        {
            continue;
        }

        if let Some(to) = batch_end(area, index) {
            let (response, mut traffic) = get_batch(
                &mut sender,
                session_id,
                token,
                index,
                to,
                controller.route_name(),
            )
            .await?;
            traffic.set_response_headers(response.headers());
            if response.status() == StatusCode::OK {
                let bytes =
                    collect_limited(response.into_body(), BATCH_BODY_LIMIT, Some(&mut traffic))
                        .await?;
                traffic.finish("200");
                let completed = apply_batch(area, index, to, &bytes)?;
                for &(completed_index, size) in &completed {
                    let total = received_bytes.observe(completed_index, size, size);
                    on_progress(total);
                    match verify_and_complete_staged_file(area, completed_index).await {
                        Ok(true) => {}
                        Ok(false) => {
                            handle_checksum_mismatch(area, completed_index)?;
                        }
                        Err(error) => {
                            restart_unverified_batch_files(area, &completed)?;
                            return Err(error);
                        }
                    }
                }
                if area.entry_succeeded(index) || area.entry_failed(index) {
                    continue;
                }
            } else if response.status() != StatusCode::GONE {
                let status = response.status();
                traffic.finish(status.as_str());
                return Err(DownloadError::route(format!(
                    "batch endpoint returned HTTP {}",
                    response.status()
                )));
            } else {
                traffic.finish(StatusCode::GONE.as_str());
            }
        }

        download_file(
            &mut sender,
            session_id,
            token,
            area,
            index,
            &received_bytes,
            &on_progress,
            &controller,
        )
        .await?;
    }
    drop(sender);
    connection.abort();
    let _ = connection.await;
    Ok(())
}

async fn download_file(
    sender: &mut SendRequest<Empty<Bytes>>,
    session_id: Uuid,
    token: &str,
    area: &mut StagingArea,
    index: usize,
    received_bytes: &ReceivedBytes,
    on_progress: &ProgressCallback,
    controller: &crate::developer::DataPlaneController,
) -> Result<bool, DownloadError> {
    let expected_size = area.manifest().entries[index].size.unwrap_or(0).max(0) as u64;

    loop {
        let path = area.staged_file_path(index)?;
        let mut offset = match tokio::fs::metadata(&path).await {
            Ok(metadata) => metadata.len(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => 0,
            Err(error) => return Err(DownloadError::from(error)),
        };
        let mut previous_validator = area.validator(index).map(str::to_string);
        let total = received_bytes.observe(index, offset, expected_size);
        on_progress(total);
        if path.exists() && previous_validator.is_none() {
            area.mark_failed(index, super::staging::REASON_NAME_CONFLICT);
            return Ok(false);
        }
        if offset > expected_size {
            area.restart_file(index)?;
            previous_validator = None;
            offset = 0;
        }
        if offset == expected_size && path.exists() {
            area.restart_file(index)?;
            previous_validator = None;
            offset = 0;
        }

        let (response, mut traffic) = get_file(
            sender,
            session_id,
            token,
            index,
            offset,
            previous_validator.as_deref(),
            controller.route_name(),
        )
        .await?;
        traffic.set_response_headers(response.headers());
        if response.status() == StatusCode::GONE {
            traffic.finish(StatusCode::GONE.as_str());
            area.restart_file(index)?;
            area.mark_failed(index, REASON_SOURCE_CHANGED);
            return Ok(false);
        }
        if !matches!(
            response.status(),
            StatusCode::OK | StatusCode::PARTIAL_CONTENT
        ) {
            let status = response.status();
            traffic.finish(status.as_str());
            return Err(DownloadError::route(format!(
                "data endpoint returned HTTP {}",
                response.status()
            )));
        }

        let status = response.status();
        let validator = response
            .headers()
            .get(ETAG)
            .and_then(|value| value.to_str().ok())
            .filter(|value| is_strong_etag(value))
            .ok_or_else(|| DownloadError::route("data endpoint omitted a strong ETag"))?
            .to_string();
        let append = status == StatusCode::PARTIAL_CONTENT && offset > 0;
        if status == StatusCode::PARTIAL_CONTENT {
            validate_content_range(response.headers(), offset, expected_size)?;
            if previous_validator
                .as_deref()
                .is_some_and(|previous| previous != validator)
            {
                return Err(DownloadError::route(
                    "data endpoint changed the validator for a resumed file",
                ));
            }
        } else if offset > 0 {
            area.restart_file(index)?;
            previous_validator = None;
            offset = 0;
        }
        area.set_validator(index, validator);

        let mut body = response.into_body();
        let mut options = tokio::fs::OpenOptions::new();
        options.write(true);
        if append {
            options.append(true);
        } else if previous_validator.is_some() {
            options.truncate(true);
        } else {
            options.create_new(true);
        }
        let output = options.open(&path).await;
        let mut output = match output {
            Ok(output) => output,
            Err(error) => {
                drop(body);
                if previous_validator.is_some() {
                    let _ = area.restart_file(index);
                }
                if is_storage_full(&error) {
                    return Err(DownloadError::fatal(
                        REASON_STORAGE_FULL,
                        "not enough storage for the transfer",
                    ));
                }
                area.mark_failed(
                    index,
                    if error.kind() == std::io::ErrorKind::AlreadyExists {
                        super::staging::REASON_NAME_CONFLICT
                    } else {
                        REASON_WRITE_FAILED
                    },
                );
                // Returning closes this HTTP connection through ConnectionAbortGuard.
                return Err(DownloadError::reconnect("staging file could not be opened"));
            }
        };
        if append {
            output.seek(std::io::SeekFrom::End(0)).await?;
        }

        let mut received = if append { offset } else { 0 };
        let mut write_error = None;
        while let Some(frame) = timeout(DATA_IDLE_TIMEOUT, body.frame())
            .await
            .map_err(|_| DownloadError::route("data connection made no progress"))?
        {
            let frame = frame.map_err(|error| DownloadError::route(error.to_string()))?;
            let Ok(data) = frame.into_data() else {
                continue;
            };
            if data.len() as u64 > expected_size.saturating_sub(received) {
                return Err(DownloadError::route(
                    "data endpoint sent more bytes than the manifest size",
                ));
            }
            traffic.add(data.len());
            #[cfg(test)]
            if let Some((fault_index, after_bytes, kind)) = area.write_fault {
                if fault_index == index && received >= after_bytes {
                    area.write_fault = None;
                    write_error = Some(std::io::Error::from(kind));
                    break;
                }
            }
            if let Err(error) = output.write_all(&data).await {
                write_error = Some(error);
                break;
            }
            received += data.len() as u64;
            on_progress(received_bytes.observe(index, received, expected_size));
        }
        drop(body);
        let write_error = match write_error {
            Some(error) => Some(error),
            None => output.flush().await.err(),
        };
        drop(output);
        if let Some(error) = write_error {
            let _ = area.restart_file(index);
            if is_storage_full(&error) {
                return Err(DownloadError::fatal(
                    REASON_STORAGE_FULL,
                    "not enough storage for the transfer",
                ));
            }
            area.mark_failed(index, REASON_WRITE_FAILED);
            return Err(DownloadError::reconnect("staging file could not be written"));
        }
        if received != expected_size {
            return Err(DownloadError::route(
                "data connection ended before the file completed",
            ));
        }

        traffic.finish(status.as_str());
        if verify_and_complete_staged_file(area, index).await? {
            return Ok(true);
        }
        if !handle_checksum_mismatch(area, index)? {
            return Ok(false);
        }
    }
}

struct ConnectionAbortGuard(tokio::task::AbortHandle);

impl Drop for ConnectionAbortGuard {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn staging_creation_error(error: std::io::Error) -> DownloadError {
    if is_storage_full(&error) {
        DownloadError::fatal(REASON_STORAGE_FULL, "not enough storage for the transfer")
    } else {
        DownloadError::fatal(
            REASON_GENERIC,
            "the transfer staging directory could not be created",
        )
    }
}

fn is_storage_full(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::StorageFull
        || matches!(error.raw_os_error(), Some(28 | 112))
}

fn is_strong_etag(value: &str) -> bool {
    value.len() >= 2 && value.starts_with('"') && value.ends_with('"') && !value.starts_with("W/")
}

async fn verify_and_complete_staged_file(
    area: &mut StagingArea,
    index: usize,
) -> Result<bool, DownloadError> {
    match verify_staged_checksum(area, index).await {
        Ok(true) => {
            area.complete_staged_file(index)?;
            Ok(true)
        }
        Ok(false) => Ok(false),
        Err(error) => {
            area.restart_file(index)?;
            Err(error)
        }
    }
}

async fn verify_staged_checksum(area: &StagingArea, index: usize) -> Result<bool, DownloadError> {
    let entry = &area.manifest().entries[index];
    let checksum = entry
        .checksum
        .clone()
        .ok_or_else(|| DownloadError::fatal(REASON_MANIFEST_INVALID, "file checksum is missing"))?;
    if checksum == "none:none" {
        return Ok(true);
    }
    let path = area.staged_file_path(index)?;
    tokio::task::spawn_blocking(move || verify_file_checksum(&path, &checksum))
        .await
        .map_err(|error| DownloadError::route(error.to_string()))?
        .map_err(DownloadError::from)
}

fn handle_checksum_mismatch(area: &mut StagingArea, index: usize) -> Result<bool, DownloadError> {
    let final_failure = area.checksum_mismatch_is_final(index);
    area.restart_file(index)?;
    if final_failure {
        area.mark_failed(index, REASON_CHECKSUM_MISMATCH);
        Ok(false)
    } else {
        Ok(true)
    }
}

async fn connect_tls<S>(
    stream: S,
    certificate_fingerprint: &str,
) -> AppResult<tokio_rustls::client::TlsStream<S>>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let expected = CertificateFingerprint::parse_sha256(certificate_fingerprint)
        .map_err(|_| AppError::message("invalid transfer certificate fingerprint"))?;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier = Arc::new(PinnedCertificateVerifier::new(expected, provider.clone()));
    let mut config = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|error| AppError::message(error.to_string()))?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    config.enable_sni = false;
    let server_name = ServerName::try_from("colink-transfer")
        .map_err(|error| AppError::message(error.to_string()))?;
    timeout(
        CONNECT_TIMEOUT,
        TlsConnector::from(Arc::new(config)).connect(server_name, stream),
    )
    .await
    .map_err(|_| AppError::message("data TLS handshake timed out"))?
    .map_err(Into::into)
}

async fn get_manifest(
    sender: &mut SendRequest<Empty<Bytes>>,
    session_id: Uuid,
    token: &str,
    route: &str,
) -> AppResult<Vec<u8>> {
    let started = std::time::Instant::now();
    let kind = format!("GET /transfer/v4/{session_id}/manifest");
    let req = request(
        format!("/transfer/v4/{session_id}/manifest"),
        token,
        None,
        None,
    )?;
    let req_headers = crate::developer::traffic_enabled().then(|| {
        crate::developer::headers_to_json(
            req.headers()
                .iter()
                .map(|(name, value)| (name.as_str(), value.as_bytes())),
        )
    });
    let response = match timeout(DATA_IDLE_TIMEOUT, sender.send_request(req)).await {
        Ok(Ok(response)) => response,
        Ok(Err(error)) => {
            if let Some(req_headers) = req_headers {
                record_data_request(
                    session_id,
                    &kind,
                    route,
                    "failed",
                    0,
                    started,
                    crate::developer::http_detail_json(
                        Some(req_headers),
                        None,
                        Some(serde_json::json!({"error": error.to_string()})),
                    ),
                    None,
                );
            }
            return Err(AppError::message(error.to_string()));
        }
        Err(_) => {
            if let Some(req_headers) = req_headers {
                record_data_request(
                    session_id,
                    &kind,
                    route,
                    "failed",
                    0,
                    started,
                    crate::developer::http_detail_json(
                        Some(req_headers),
                        None,
                        Some(serde_json::json!({"error": "manifest request timed out"})),
                    ),
                    None,
                );
            }
            return Err(AppError::message("manifest request timed out"));
        }
    };
    let status = response.status();
    let resp_headers = req_headers.as_ref().map(|_| {
        crate::developer::headers_to_json(
            response
                .headers()
                .iter()
                .map(|(name, value)| (name.as_str(), value.as_bytes())),
        )
    });
    let resp_content_type = response
        .headers()
        .get(hyper::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    if status != StatusCode::OK {
        if let Some(req_headers) = req_headers {
            record_data_request(
                session_id,
                &kind,
                route,
                status.as_str(),
                0,
                started,
                crate::developer::http_detail_json(Some(req_headers), resp_headers, None),
                None,
            );
        }
        return Err(AppError::message(format!(
            "manifest endpoint returned HTTP {}",
            status
        )));
    }
    if response
        .body()
        .size_hint()
        .upper()
        .is_some_and(|size| size > MANIFEST_BODY_LIMIT as u64)
    {
        if let Some(req_headers) = req_headers {
            record_data_request(
                session_id,
                &kind,
                route,
                "failed",
                0,
                started,
                crate::developer::http_detail_json(
                    Some(req_headers),
                    resp_headers,
                    Some(serde_json::json!({"error": "transfer manifest exceeds its size limit"})),
                ),
                None,
            );
        }
        return Err(AppError::message(
            "transfer manifest exceeds its size limit",
        ));
    }
    let bytes = match collect_limited(response.into_body(), MANIFEST_BODY_LIMIT, None).await {
        Ok(bytes) => bytes,
        Err(error) => {
            if let Some(req_headers) = req_headers {
                record_data_request(
                    session_id,
                    &kind,
                    route,
                    "failed",
                    0,
                    started,
                    crate::developer::http_detail_json(
                        Some(req_headers),
                        resp_headers,
                        Some(serde_json::json!({"error": error.to_string()})),
                    ),
                    None,
                );
            }
            return Err(error);
        }
    };
    if let Some(req_headers) = req_headers {
        let resp_body =
            crate::developer::parse_text_body(&bytes, resp_content_type.as_deref());
        record_data_request(
            session_id,
            &kind,
            route,
            status.as_str(),
            bytes.len(),
            started,
            crate::developer::http_detail_json(Some(req_headers), resp_headers, None),
            crate::developer::http_body_json(None, resp_body),
        );
    }
    Ok(bytes)
}

async fn get_file(
    sender: &mut SendRequest<Empty<Bytes>>,
    session_id: Uuid,
    token: &str,
    index: usize,
    offset: u64,
    etag: Option<&str>,
    route: &str,
) -> AppResult<(hyper::Response<Incoming>, TrafficAttempt)> {
    let req = request(
        format!("/transfer/v4/{session_id}/files/{index}"),
        token,
        (offset > 0).then(|| format!("bytes={offset}-")),
        etag.map(str::to_string),
    )?;
    let traffic = TrafficAttempt::new(
        session_id,
        route,
        &req,
        format!("GET /transfer/v4/{session_id}/files/{index}"),
        serde_json::json!({
            "range": (offset > 0).then(|| format!("bytes={offset}-")),
            "responseBodyOmitted": "binary",
        }),
    );
    let response = timeout(DATA_IDLE_TIMEOUT, sender.send_request(req))
        .await
        .map_err(|_| AppError::message("file request timed out"))?
        .map_err(|error| AppError::message(error.to_string()))?;
    Ok((response, traffic))
}

async fn get_batch(
    sender: &mut SendRequest<Empty<Bytes>>,
    session_id: Uuid,
    token: &str,
    from: usize,
    to: usize,
    route: &str,
) -> AppResult<(hyper::Response<Incoming>, TrafficAttempt)> {
    let req = request(
        format!("/transfer/v4/{session_id}/batch?from={from}&to={to}"),
        token,
        None,
        None,
    )?;
    let traffic = TrafficAttempt::new(
        session_id,
        route,
        &req,
        format!("GET /transfer/v4/{session_id}/batch?from={from}&to={to}"),
        serde_json::json!({"responseBodyOmitted": "binary"}),
    );
    let response = timeout(DATA_IDLE_TIMEOUT, sender.send_request(req))
        .await
        .map_err(|_| AppError::message("batch request timed out"))?
        .map_err(|error| AppError::message(error.to_string()))?;
    Ok((response, traffic))
}

struct TrafficAttempt {
    event: Option<crate::developer::TrafficEvent>,
    req_headers: Option<serde_json::Value>,
    resp_headers: Option<serde_json::Value>,
    extra: Option<serde_json::Value>,
    started: std::time::Instant,
    bytes: usize,
}

impl TrafficAttempt {
    fn new(
        session_id: Uuid,
        route: &str,
        req: &Request<Empty<Bytes>>,
        kind: String,
        extra: serde_json::Value,
    ) -> Self {
        let enabled = crate::developer::traffic_enabled();
        let req_headers = enabled.then(|| {
            crate::developer::headers_to_json(
                req.headers()
                    .iter()
                    .map(|(name, value)| (name.as_str(), value.as_bytes())),
            )
        });
        let event = enabled.then(|| crate::developer::TrafficEvent {
            created_at: crate::models::unix_now_millis(),
            direction: "out".into(),
            category: "data".into(),
            route: Some(route.to_string()),
            kind,
            session_id: Some(session_id.to_string()),
            detail: "{}".into(),
            ..Default::default()
        });
        Self {
            event,
            req_headers,
            resp_headers: None,
            extra: enabled.then_some(extra),
            started: std::time::Instant::now(),
            bytes: 0,
        }
    }

    fn set_response_headers(&mut self, headers: &hyper::HeaderMap) {
        if self.event.is_none() {
            return;
        }
        self.resp_headers = Some(crate::developer::headers_to_json(
            headers
                .iter()
                .map(|(name, value)| (name.as_str(), value.as_bytes())),
        ));
    }

    fn add(&mut self, bytes: usize) {
        self.bytes = self.bytes.saturating_add(bytes);
    }

    fn finish(&mut self, status: &str) {
        let Some(mut event) = self.event.take() else {
            return;
        };
        event.size_bytes = self.bytes as i64;
        event.status = status.to_string();
        event.duration_ms = self.started.elapsed().as_millis() as i64;
        event.detail = crate::developer::http_detail_json(
            self.req_headers.take(),
            self.resp_headers.take(),
            self.extra.take(),
        );
        crate::developer::record_traffic(event);
    }
}

impl Drop for TrafficAttempt {
    fn drop(&mut self) {
        self.finish("aborted");
    }
}

#[allow(clippy::too_many_arguments)]
fn record_data_request(
    session_id: Uuid,
    kind: &str,
    route: &str,
    status: &str,
    size_bytes: usize,
    started: std::time::Instant,
    detail: String,
    body: Option<String>,
) {
    crate::developer::record_traffic(crate::developer::TrafficEvent {
        created_at: crate::models::unix_now_millis(),
        direction: "out".into(),
        category: "data".into(),
        route: Some(route.to_string()),
        kind: kind.to_string(),
        size_bytes: size_bytes as i64,
        status: status.to_string(),
        duration_ms: started.elapsed().as_millis() as i64,
        session_id: Some(session_id.to_string()),
        detail,
        body,
        ..Default::default()
    });
}

async fn collect_limited(
    mut body: Incoming,
    limit: usize,
    mut traffic: Option<&mut TrafficAttempt>,
) -> AppResult<Vec<u8>> {
    let mut bytes = Vec::new();
    while let Some(frame) = timeout(DATA_IDLE_TIMEOUT, body.frame())
        .await
        .map_err(|_| AppError::message("data connection made no progress"))?
    {
        let frame = frame.map_err(|error| AppError::message(error.to_string()))?;
        let Ok(data) = frame.into_data() else {
            continue;
        };
        if let Some(traffic) = traffic.as_mut() {
            traffic.add(data.len());
        }
        if bytes.len().saturating_add(data.len()) > limit {
            return Err(AppError::message("transfer body exceeds its size limit"));
        }
        bytes.extend_from_slice(&data);
    }
    Ok(bytes)
}

fn batch_end(area: &StagingArea, from: usize) -> Option<usize> {
    let entries = &area.manifest().entries;
    let mut file_count = 0;
    let mut total_size = 0_u64;
    let mut to = from;
    while to < entries.len() {
        let entry = &entries[to];
        if area.entry_succeeded(to) || area.entry_failed(to) {
            break;
        }
        if entry.kind == EntryKind::File {
            if area.staged_file_path(to).is_ok_and(|path| path.exists()) {
                break;
            }
            let size = entry.size.unwrap_or(0).max(0) as u64;
            if size >= BATCH_FILE_LIMIT
                || file_count >= BATCH_ENTRY_LIMIT
                || total_size.saturating_add(size) > (64 * 1024 * 1024) as u64
            {
                break;
            }
            file_count += 1;
            total_size = total_size.saturating_add(size);
        }
        to += 1;
    }
    (file_count >= 2).then_some(to)
}

fn apply_batch(
    area: &mut StagingArea,
    from: usize,
    to: usize,
    bytes: &[u8],
) -> Result<Vec<(usize, u64)>, DownloadError> {
    let expected = (from..to)
        .filter(|index| {
            area.manifest().entries[*index].kind == EntryKind::File && !area.entry_failed(*index)
        })
        .collect::<Vec<_>>();
    let mut completed = Vec::new();
    let result = stage_batch(area, bytes, &expected, &mut completed);
    if result.is_err() {
        restart_unverified_batch_files(area, &completed)?;
    }
    result.map(|_| completed)
}

fn restart_unverified_batch_files(
    area: &mut StagingArea,
    completed: &[(usize, u64)],
) -> Result<(), DownloadError> {
    for &(index, _) in completed {
        if !area.entry_succeeded(index) && !area.entry_failed(index) {
            area.restart_file(index)?;
        }
    }
    Ok(())
}

fn stage_batch(
    area: &mut StagingArea,
    bytes: &[u8],
    expected: &[usize],
    completed: &mut Vec<(usize, u64)>,
) -> Result<(), DownloadError> {
    let mut expected_position = 0;
    let mut archive = tar::Archive::new(Cursor::new(bytes));
    for item in archive.entries()? {
        let mut item = item?;
        if !item.header().entry_type().is_file() {
            break;
        }
        let path = item.path_bytes();
        let Some(relative_position) = expected[expected_position..]
            .iter()
            .position(|index| area.manifest().entries[*index].path.as_bytes() == path.as_ref())
        else {
            break;
        };
        let position = expected_position + relative_position;
        let index = expected[position];
        let manifest_entry = &area.manifest().entries[index];
        let expected_size = manifest_entry.size.unwrap_or(-1).max(0) as u64;
        if item.size() != expected_size {
            break;
        }
        let mut file_bytes = Vec::with_capacity(item.size() as usize);
        std::io::Read::read_to_end(&mut item, &mut file_bytes)?;
        match area.write_unverified_file(index, &file_bytes) {
            Ok(()) if !area.entry_failed(index) => completed.push((index, expected_size)),
            Ok(()) => {}
            Err(error) if is_storage_full(&error) => {
                return Err(DownloadError::fatal(
                    REASON_STORAGE_FULL,
                    "not enough storage for the transfer",
                ));
            }
            Err(_) => {}
        }
        expected_position = position + 1;
    }
    Ok(())
}

fn request(
    uri: String,
    token: &str,
    range: Option<String>,
    if_range: Option<String>,
) -> AppResult<Request<Empty<Bytes>>> {
    let mut builder = Request::builder()
        .uri(uri)
        .header(AUTHORIZATION, format!("Bearer {token}"));
    if let Some(range) = range {
        builder = builder.header(RANGE, range);
    }
    if let Some(if_range) = if_range {
        builder = builder.header(IF_RANGE, if_range);
    }
    builder
        .body(Empty::new())
        .map_err(|error| AppError::message(error.to_string()))
}

fn validate_content_range(
    headers: &hyper::HeaderMap,
    offset: u64,
    expected_size: u64,
) -> AppResult<()> {
    let valid = headers
        .get(CONTENT_RANGE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("bytes "))
        .and_then(|value| value.split_once('/'))
        .and_then(|(range, total)| {
            let total = total.parse::<u64>().ok()?;
            let (start, end) = range.split_once('-')?;
            Some((start.parse::<u64>().ok()?, end.parse::<u64>().ok()?, total))
        })
        .is_some_and(|(start, end, total)| {
            start == offset
                && total == expected_size
                && expected_size > 0
                && end == expected_size - 1
        });
    if valid {
        Ok(())
    } else {
        Err(AppError::message("data endpoint returned an invalid range"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn checksum_io_failure_leaves_file_pending_for_retry() {
        use super::super::manifest::{Manifest, ManifestEntry};
        let destination = tempfile::tempdir().unwrap();
        let mut entry = ManifestEntry::file("empty".into(), 0, 0);
        entry.checksum = Some("sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855".into());
        let mut area = StagingArea::create(destination.path(), Uuid::new_v4(), Manifest { entries: vec![entry] }).unwrap();
        let path = area.staged_file_path(0).unwrap();
        std::fs::write(&path, b"").unwrap();
        area.set_validator(0, "\"version\"".into());
        // Simulate an IO failure between the download and the checksum read.
        std::fs::remove_file(&path).unwrap();
        assert!(verify_and_complete_staged_file(&mut area, 0).await.is_err());
        assert!(!area.entry_succeeded(0));
        assert!(!area.entry_failed(0));
        assert!(area.validator(0).is_none());
        std::fs::write(&path, b"").unwrap();
        assert!(matches!(verify_and_complete_staged_file(&mut area, 0).await, Ok(true)));
        assert!(area.entry_succeeded(0));
    }

    #[tokio::test]
    async fn open_failure_closes_unread_body_and_next_file_uses_new_connection() {
        use super::super::manifest::{Manifest, ManifestEntry};
        use tokio::io::AsyncReadExt;
        let destination = tempfile::tempdir().unwrap();
        let session_id = Uuid::new_v4();
        let manifest = Manifest { entries: vec![
            ManifestEntry::directory("missing".into()),
            ManifestEntry::file("missing/large".into(), BATCH_FILE_LIMIT as i64, 0),
            ManifestEntry::file("next".into(), 1, 0),
        ] };
        let mut area = StagingArea::create(destination.path(), session_id, manifest).unwrap();
        area.prepare_entries();
        std::fs::remove_dir(area.root().join("missing")).unwrap();
        let mut staging = Some(area);
        let summary = OfferSummary { top_level_count: 2, top_level: vec![], file_count: 2, dir_count: 1, total_bytes: BATCH_FILE_LIMIT as i64 + 1, skipped_count: 0 };
        let developer = crate::developer::DeveloperState::default();
        for first in [true, false] {
            let (client, mut server) = tokio::io::duplex(4096);
            let serving = tokio::spawn(async move {
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    request.push(server.read_u8().await.unwrap());
                }
                let index = if first { 1 } else { 2 };
                assert!(String::from_utf8(request).unwrap().contains(&format!("/files/{index} ")));
                let size = if first { BATCH_FILE_LIMIT } else { 1 };
                server.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {size}\r\nETag: \"version\"\r\n\r\n").as_bytes()).await.unwrap();
                if !first { server.write_all(b"x").await.unwrap(); }
                // The failed response never sends its remaining body. A drain would hang.
                let mut byte = [0];
                assert_eq!(server.read(&mut byte).await.unwrap(), 0);
            });
            let result = timeout(Duration::from_secs(2), download_stream_inner(
                client, session_id, "token", &summary, destination.path(), None, &mut staging,
                ReceivedBytes::default(), Arc::new(|_| {}),
                developer.disabled_controller(crate::developer::DataRouteKind::Lan),
            )).await.expect("download waited for the unread response body");
            if first {
                assert!(matches!(result, Err(DownloadError { reconnect: true, reason: None, .. })));
                assert!(staging.as_ref().unwrap().entry_failed(1));
                assert!(!staging.as_ref().unwrap().entry_succeeded(2));
            } else {
                assert!(result.is_ok());
                assert!(staging.as_ref().unwrap().entry_succeeded(2));
                assert_eq!(std::fs::read(staging.as_ref().unwrap().root().join("next")).unwrap(), b"x");
            }
            timeout(Duration::from_secs(2), serving).await.unwrap().unwrap();
        }
    }

    #[tokio::test]
    async fn batch_checksum_io_failure_redownloads_unverified_files_on_retry() {
        use super::super::manifest::{Manifest, ManifestEntry};
        use sha2::Digest;
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        use tokio::io::AsyncReadExt;

        let destination = tempfile::tempdir().unwrap();
        let session_id = Uuid::new_v4();
        let mut entries = ["first", "second", "third"].into_iter()
            .map(|name| ManifestEntry::file(name.into(), 1, 0)).collect::<Vec<_>>();
        entries[1].checksum = Some(format!("sha256:{:x}", sha2::Sha256::digest(b"b")));
        let area = StagingArea::create(destination.path(), session_id, Manifest { entries }).unwrap();
        let checksum_path = area.staged_file_path(1).unwrap();
        let mut staging = Some(area);
        let summary = OfferSummary { top_level_count: 3, top_level: vec![], file_count: 3, dir_count: 0, total_bytes: 3, skipped_count: 0 };
        let injected = Arc::new(AtomicBool::new(false));
        let fault = injected.clone();
        let progress: ProgressCallback = Arc::new(move |bytes| {
            if bytes == 2 && !fault.swap(true, Ordering::SeqCst) {
                // Called after batch staging but immediately before the checksum read.
                std::fs::remove_file(&checksum_path).unwrap();
            }
        });
        let requests = Arc::new(AtomicUsize::new(0));
        let received = ReceivedBytes::default();
        let developer = crate::developer::DeveloperState::default();
        for from in [0, 1] {
            let mut archive = tar::Builder::new(Vec::new());
            for (name, data) in [("first", b"a"), ("second", b"b"), ("third", b"c")].into_iter().skip(from) {
                let mut header = tar::Header::new_ustar();
                header.set_size(1);
                header.set_mode(0o600);
                header.set_cksum();
                archive.append_data(&mut header, name, &data[..]).unwrap();
            }
            let body = archive.into_inner().unwrap();
            let (client, mut server) = tokio::io::duplex(4096);
            let requests = requests.clone();
            let serving = tokio::spawn(async move {
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    request.push(server.read_u8().await.unwrap());
                }
                assert!(String::from_utf8(request).unwrap().contains(&format!("/batch?from={from}&to=3 ")));
                requests.fetch_add(1, Ordering::SeqCst);
                server.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len()).as_bytes()).await.unwrap();
                server.write_all(&body).await.unwrap();
                let mut byte = [0];
                assert_eq!(server.read(&mut byte).await.unwrap(), 0);
            });
            let result = timeout(Duration::from_secs(2), download_stream_inner(
                client, session_id, "token", &summary, destination.path(), None, &mut staging,
                received.clone(), progress.clone(), developer.disabled_controller(crate::developer::DataRouteKind::Lan),
            )).await.unwrap();
            let area = staging.as_ref().unwrap();
            if from == 0 {
                assert!(result.is_err());
                assert!(injected.load(Ordering::SeqCst));
                assert!(area.entry_succeeded(0));
                for index in [1, 2] {
                    assert!(!area.entry_succeeded(index));
                    assert!(!area.entry_failed(index));
                    assert!(!area.staged_file_path(index).unwrap().exists());
                }
            } else {
                assert!(result.is_ok());
                for index in 0..3 { assert!(area.entry_succeeded(index)); }
                assert_eq!(std::fs::read(area.staged_file_path(1).unwrap()).unwrap(), b"b");
                assert!(matches!(verify_staged_checksum(area, 1).await, Ok(true)));
            }
            timeout(Duration::from_secs(2), serving).await.unwrap().unwrap();
        }
        assert_eq!(requests.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn received_bytes_resume_range_does_not_double_count() {
        let received = ReceivedBytes::default();
        assert_eq!(received.observe(0, 5, 10), 5);
        assert_eq!(received.observe(0, 8, 10), 8);
        assert_eq!(received.observe(0, 8, 10), 8);
        assert_eq!(received.observe(0, 10, 10), 10);
    }

    #[test]
    fn received_bytes_survives_lan_tunnel_lan_route_changes() {
        let received = ReceivedBytes::default();
        assert_eq!(received.observe(0, 4, 10), 4); // LAN
        assert_eq!(received.observe(0, 7, 10), 7); // tunnel resume
        assert_eq!(received.observe(0, 6, 10), 7); // stale retry
        assert_eq!(received.observe(0, 10, 10), 10); // LAN resume
        assert_eq!(received.observe(1, 3, 3), 13);
        assert_eq!(received.total(), 13);
    }

    #[test]
    fn received_bytes_running_total_matches_all_high_water_marks() {
        let received = ReceivedBytes::default();
        let manifest_size = 257_u64;
        for step in 0..20_000_usize {
            let index = step.wrapping_mul(37) % 1_000;
            let offset = (step.wrapping_mul(97) % 400) as u64;
            received.observe(index, offset, manifest_size);
        }
        let inner = received.inner.lock().unwrap();
        let recomputed = inner
            .offsets
            .values()
            .copied()
            .fold(0_u64, u64::saturating_add);
        assert_eq!(inner.total, recomputed);
        assert!(inner
            .offsets
            .values()
            .all(|offset| *offset <= manifest_size));
    }

    #[test]
    fn batch_progress_counts_only_manifest_file_payloads() {
        let received = ReceivedBytes::default();
        let tar_bytes_with_headers_and_padding = 3_072_u64;
        assert_eq!(received.observe(2, 3, 3), 3);
        assert_eq!(received.observe(4, 4, 4), 7);
        assert!(tar_bytes_with_headers_and_padding > received.total() as u64);
    }

    #[test]
    fn validates_resumed_content_ranges() {
        let mut headers = hyper::HeaderMap::new();
        headers.insert(CONTENT_RANGE, "bytes 5-9/10".parse().unwrap());
        assert!(validate_content_range(&headers, 5, 10).is_ok());
        assert!(validate_content_range(&headers, 4, 10).is_err());
    }
}
