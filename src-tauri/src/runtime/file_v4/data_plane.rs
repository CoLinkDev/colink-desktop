use std::{
    collections::HashMap,
    convert::Infallible,
    fs,
    io::{self, Write},
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll},
};

use bytes::Bytes;
use http_body_util::{combinators::BoxBody, BodyExt, Full, StreamBody};
use hyper::body::{Body, SizeHint};
use hyper::{
    body::Frame,
    header::{
        ACCEPT_RANGES, AUTHORIZATION, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, ETAG, IF_RANGE,
        RANGE,
    },
    Method, Request, Response, StatusCode,
};
use tar::{Builder as TarBuilder, Header as TarHeader};

use tokio::{
    io::{AsyncReadExt, AsyncSeekExt},
    sync::{mpsc, watch},
};
use tokio_stream::wrappers::ReceiverStream;

use crate::network::tls::constant_time_equals;

use super::manifest::{
    etag_for, metadata_matches, source_metadata_matches, EntryKind, ManifestSource, SourceMetadata,
};

pub type HttpBody = BoxBody<Bytes, io::Error>;
pub type HttpResponse = Response<HttpBody>;

#[derive(Clone)]
pub struct DataPlaneRegistry {
    inner: Arc<Mutex<RegistryState>>,
}

#[derive(Default)]
struct RegistryState {
    sessions: HashMap<String, Arc<SourceSession>>,
    next_connection_id: u64,
    newest_connection: HashMap<String, u64>,
    connections: HashMap<u64, watch::Sender<bool>>,
    #[cfg(test)]
    cut_once: Option<CutOnceFault>,
}

#[cfg(test)]
struct CutOnceFault {
    session_id: String,
    file_index: usize,
    after_bytes: usize,
    used: bool,
    resumed_with_validator: bool,
}

pub struct SourceSession {
    pub token: String,
    pub source: ManifestSource,
    pub on_activity: Arc<dyn Fn(i64) + Send + Sync>,
}

impl DataPlaneRegistry {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(RegistryState::default())),
        }
    }

    pub fn register(&self, session_id: String, session: SourceSession) {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .sessions
            .insert(session_id, Arc::new(session));
    }

    pub fn deregister(&self, session_id: &str) {
        let mut state = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.sessions.remove(session_id);
        if let Some(connection_id) = state.newest_connection.remove(session_id) {
            if let Some(cancel) = state.connections.get(&connection_id) {
                let _ = cancel.send(true);
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn configure_cut_once(
        &self,
        session_id: String,
        file_index: usize,
        after_bytes: usize,
    ) {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .cut_once = Some(CutOnceFault {
            session_id,
            file_index,
            after_bytes,
            used: false,
            resumed_with_validator: false,
        });
    }

    #[cfg(test)]
    pub(crate) fn cut_once_state(&self) -> Option<(bool, bool)> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .cut_once
            .as_ref()
            .map(|fault| (fault.used, fault.resumed_with_validator))
    }

    #[cfg(test)]
    pub fn begin_connection(&self) -> ConnectionGuard {
        self.begin_connection_inner(None)
    }

    pub fn begin_connection_for_route(&self, route: &'static str) -> ConnectionGuard {
        self.begin_connection_inner(Some(route))
    }

    fn begin_connection_inner(&self, route: Option<&'static str>) -> ConnectionGuard {
        let (connection_id, cancelled) = {
            let mut state = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.next_connection_id = state.next_connection_id.saturating_add(1);
            let connection_id = state.next_connection_id;
            let (cancel, cancelled) = watch::channel(false);
            state.connections.insert(connection_id, cancel);
            (connection_id, cancelled)
        };
        ConnectionGuard {
            lifecycle: Arc::new(ConnectionLifecycle {
                registry: self.clone(),
                connection_id,
                route,
            }),
            cancelled,
        }
    }

    pub async fn handle<B>(
        &self,
        connection: &ConnectionGuard,
        request: Request<B>,
    ) -> Result<HttpResponse, Infallible> {
        let enabled = crate::developer::traffic_enabled();
        let req_headers = enabled.then(|| {
            crate::developer::headers_to_json(
                request
                    .headers()
                    .iter()
                    .map(|(name, value)| (name.as_str(), value.as_bytes())),
            )
        });
        let raw_kind = enabled.then(|| {
            let uri_path = match request.uri().query() {
                Some(query) => format!("{}?{query}", request.uri().path()),
                None => request.uri().path().to_string(),
            };
            format!(
                "{} {}",
                request.method(),
                crate::developer::redact_path(&uri_path)
            )
        });
        let route = match self.authorize_route(
            connection,
            request.method(),
            request.uri(),
            request.headers(),
        ) {
            Ok(route) => route,
            Err(status) => {
                let response = empty(status);
                if let (Some(req_headers), Some(kind)) = (req_headers, raw_kind) {
                    let resp_headers = crate::developer::headers_to_json(
                        response
                            .headers()
                            .iter()
                            .map(|(name, value)| (name.as_str(), value.as_bytes())),
                    );
                    crate::developer::record_traffic(crate::developer::TrafficEvent {
                        created_at: crate::models::unix_now_millis(),
                        direction: "in".into(),
                        category: "data".into(),
                        route: connection.lifecycle.route.map(str::to_string),
                        kind,
                        status: status.as_u16().to_string(),
                        detail: crate::developer::http_detail_json(
                            Some(req_headers),
                            Some(resp_headers),
                            None,
                        ),
                        ..Default::default()
                    });
                }
                return Ok(response);
            }
        };
        let mut event = req_headers.map(|req_headers| {
            let request_kind = match route.route.kind {
                RouteKind::Manifest => {
                    format!("GET /transfer/v4/{}/manifest", route.route.session_id)
                }
                RouteKind::File(index) => {
                    format!("GET /transfer/v4/{}/files/{index}", route.route.session_id)
                }
                RouteKind::Batch { from, to } => format!(
                    "GET /transfer/v4/{}/batch?from={from}&to={to}",
                    route.route.session_id
                ),
            };
            let range = request
                .headers()
                .get(RANGE)
                .and_then(|value| value.to_str().ok())
                .map(str::to_string);
            let mut extra = serde_json::Map::new();
            if let Some(range) = range {
                extra.insert("range".to_string(), serde_json::Value::String(range));
            }
            if !matches!(route.route.kind, RouteKind::Manifest) {
                extra.insert(
                    "responseBodyOmitted".to_string(),
                    serde_json::Value::String("binary".to_string()),
                );
            }
            let body = matches!(route.route.kind, RouteKind::Manifest).then(|| {
                crate::developer::http_body_json(
                    None,
                    crate::developer::parse_text_body(
                        &route.session.source.bytes,
                        Some("application/json"),
                    ),
                )
            }).flatten();
            (
                crate::developer::TrafficEvent {
                    created_at: crate::models::unix_now_millis(),
                    direction: "in".into(),
                    category: "data".into(),
                    route: connection.lifecycle.route.map(str::to_string),
                    kind: request_kind,
                    session_id: Some(route.route.session_id.clone()),
                    body,
                    ..Default::default()
                },
                req_headers,
                serde_json::Value::Object(extra),
            )
        });
        #[cfg(test)]
        let cut_after = self.cut_once_for_request(&route.route, request.headers());
        #[allow(unused_mut)]
        let mut response = match route.route.kind {
            RouteKind::Manifest => manifest_response(&route.session),
            RouteKind::File(index) => {
                file_streaming_response(&route.session, index, request.headers()).await
            }
            RouteKind::Batch { from, to } => batch_streaming_response(route.session, from, to),
        };
        #[cfg(test)]
        if let Some(after_bytes) = cut_after {
            response = response.map(|body| CutOnceBody::new(body, after_bytes).boxed());
        }
        if let Some((mut event, req_headers, extra)) = event.take() {
            let resp_headers = crate::developer::headers_to_json(
                response
                    .headers()
                    .iter()
                    .map(|(name, value)| (name.as_str(), value.as_bytes())),
            );
            event.detail = crate::developer::http_detail_json(
                Some(req_headers),
                Some(resp_headers),
                Some(extra),
            );
            let response_status = response.status();
            Ok(response.map(|body| TrafficBody::new(body, event, response_status).boxed()))
        } else {
            Ok(response)
        }
    }

    #[cfg(test)]
    fn cut_once_for_request(&self, route: &Route, headers: &hyper::HeaderMap) -> Option<usize> {
        let mut state = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let fault = state.cut_once.as_mut()?;
        if route.session_id != fault.session_id
            || !matches!(route.kind, RouteKind::File(index) if index == fault.file_index)
        {
            return None;
        }
        if fault.used {
            if headers.contains_key(RANGE) && headers.contains_key(IF_RANGE) {
                fault.resumed_with_validator = true;
            }
            None
        } else {
            fault.used = true;
            Some(fault.after_bytes)
        }
    }

    fn authorize_route(
        &self,
        connection: &ConnectionGuard,
        method: &Method,
        uri: &hyper::Uri,
        headers: &hyper::HeaderMap,
    ) -> Result<AuthorizedRoute, StatusCode> {
        if method != Method::GET {
            return Err(StatusCode::BAD_REQUEST);
        }
        let Some(route) = parse_route(uri) else {
            return Err(StatusCode::BAD_REQUEST);
        };
        let session = {
            let mut state = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let Some(session) = state.sessions.get(&route.session_id).cloned() else {
                return Err(StatusCode::NOT_FOUND);
            };
            let authorized = bearer_token(headers).is_some_and(|token| {
                constant_time_equals(session.token.as_bytes(), token.as_bytes())
            });
            if !authorized {
                return Err(StatusCode::UNAUTHORIZED);
            }
            if let Some(previous) = state
                .newest_connection
                .insert(route.session_id.clone(), connection.lifecycle.connection_id)
            {
                if previous != connection.lifecycle.connection_id {
                    if let Some(cancel) = state.connections.get(&previous) {
                        let _ = cancel.send(true);
                    }
                }
            }
            session
        };
        (session.on_activity)(0);
        if !connection.is_current(&route.session_id) {
            return Err(StatusCode::NOT_FOUND);
        }
        Ok(AuthorizedRoute { route, session })
    }
}

struct TrafficBody {
    inner: HttpBody,
    event: Option<crate::developer::TrafficEvent>,
    response_status: String,
    started: std::time::Instant,
    bytes: i64,
}

impl TrafficBody {
    fn new(inner: HttpBody, event: crate::developer::TrafficEvent, status: StatusCode) -> Self {
        Self {
            inner,
            event: Some(event),
            response_status: status.as_u16().to_string(),
            started: std::time::Instant::now(),
            bytes: 0,
        }
    }

    fn finish(&mut self, status: &str) {
        let Some(mut event) = self.event.take() else {
            return;
        };
        event.size_bytes = self.bytes;
        event.status = status.to_string();
        event.duration_ms = self.started.elapsed().as_millis() as i64;
        crate::developer::record_traffic(event);
    }

    fn finish_success(&mut self) {
        let status = self.response_status.clone();
        self.finish(&status);
    }
}

impl Body for TrafficBody {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        match Pin::new(&mut self.inner).poll_frame(context) {
            Poll::Ready(Some(Ok(frame))) => {
                if let Some(data) = frame.data_ref() {
                    self.bytes = self.bytes.saturating_add(data.len() as i64);
                }
                if self.inner.is_end_stream() {
                    self.finish_success();
                }
                Poll::Ready(Some(Ok(frame)))
            }
            Poll::Ready(Some(Err(error))) => {
                self.finish("aborted");
                Poll::Ready(Some(Err(error)))
            }
            Poll::Ready(None) => {
                self.finish_success();
                Poll::Ready(None)
            }
            Poll::Pending => Poll::Pending,
        }
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

impl Drop for TrafficBody {
    fn drop(&mut self) {
        self.finish("aborted");
    }
}

#[cfg(test)]
struct CutOnceBody {
    inner: HttpBody,
    remaining: usize,
    failed: bool,
}

#[cfg(test)]
impl CutOnceBody {
    fn new(inner: HttpBody, remaining: usize) -> Self {
        Self {
            inner,
            remaining,
            failed: false,
        }
    }
}

#[cfg(test)]
impl Body for CutOnceBody {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        if self.remaining == 0 && !self.failed {
            self.failed = true;
            return Poll::Ready(Some(Err(io::Error::new(
                io::ErrorKind::ConnectionReset,
                "interop cut-once fault",
            ))));
        }
        let frame = match Pin::new(&mut self.inner).poll_frame(context) {
            Poll::Ready(Some(Ok(frame))) => frame,
            other => return other,
        };
        match frame.into_data() {
            Ok(mut data) if data.len() > self.remaining => {
                let prefix = data.split_to(self.remaining);
                self.remaining = 0;
                Poll::Ready(Some(Ok(Frame::data(prefix))))
            }
            Ok(data) => {
                self.remaining = self.remaining.saturating_sub(data.len());
                Poll::Ready(Some(Ok(Frame::data(data))))
            }
            Err(frame) => Poll::Ready(Some(Ok(frame))),
        }
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

struct AuthorizedRoute {
    route: Route,
    session: Arc<SourceSession>,
}

impl Default for DataPlaneRegistry {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone)]
pub struct ConnectionGuard {
    lifecycle: Arc<ConnectionLifecycle>,
    cancelled: watch::Receiver<bool>,
}

impl ConnectionGuard {
    pub async fn closed(&self) {
        let mut cancelled = self.cancelled.clone();
        if *cancelled.borrow() {
            return;
        }
        let _ = cancelled.changed().await;
    }

    pub fn is_current(&self, session_id: &str) -> bool {
        self.lifecycle
            .registry
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .newest_connection
            .get(session_id)
            .is_none_or(|newest| *newest == self.lifecycle.connection_id)
    }
}

struct ConnectionLifecycle {
    registry: DataPlaneRegistry,
    connection_id: u64,
    route: Option<&'static str>,
}

impl Drop for ConnectionLifecycle {
    fn drop(&mut self) {
        let mut state = self
            .registry
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.connections.remove(&self.connection_id);
        state
            .newest_connection
            .retain(|_, connection_id| *connection_id != self.connection_id);
    }
}

struct Route {
    session_id: String,
    kind: RouteKind,
}

#[derive(Clone, Copy)]
enum RouteKind {
    Manifest,
    File(usize),
    Batch { from: usize, to: usize },
}

fn parse_route(uri: &hyper::Uri) -> Option<Route> {
    let path = uri.path();
    let rest = path.strip_prefix("/transfer/v4/")?;
    let (session_id, tail) = rest.split_once('/')?;
    if session_id.is_empty() || uuid::Uuid::parse_str(session_id).is_err() {
        return None;
    }
    let kind = if tail == "manifest" && uri.query().is_none() {
        RouteKind::Manifest
    } else if let Some(index) = tail.strip_prefix("files/") {
        if index.is_empty() || index.contains('/') || uri.query().is_some() {
            return None;
        }
        RouteKind::File(index.parse().ok()?)
    } else if tail == "batch" {
        let query = uri.query()?;
        let mut from = None;
        let mut to = None;
        for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
            match key.as_ref() {
                "from" if from.is_none() => from = value.parse::<usize>().ok(),
                "to" if to.is_none() => to = value.parse::<usize>().ok(),
                _ => return None,
            }
        }
        let from = from?;
        let to = to?;
        if from >= to {
            return None;
        }
        RouteKind::Batch { from, to }
    } else {
        return None;
    };
    Some(Route {
        session_id: session_id.to_string(),
        kind,
    })
}

fn bearer_token(headers: &hyper::HeaderMap) -> Option<&str> {
    headers
        .get(AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .filter(|token| !token.is_empty())
}

fn manifest_response(session: &SourceSession) -> HttpResponse {
    response(
        StatusCode::OK,
        Bytes::copy_from_slice(&session.source.bytes),
        &[(CONTENT_TYPE, "application/json")],
    )
}

async fn file_streaming_response(
    session: &SourceSession,
    index: usize,
    headers: &hyper::HeaderMap,
) -> HttpResponse {
    let Some(entry) = session.source.manifest.entries.get(index) else {
        return empty(StatusCode::NOT_FOUND);
    };
    if entry.kind != EntryKind::File {
        return empty(StatusCode::NOT_FOUND);
    }
    let (Some(path), Some(expected)) = (
        session.source.paths.get(index).and_then(Option::as_ref),
        session.source.metadata.get(index).and_then(|value| *value),
    ) else {
        return empty(StatusCode::GONE);
    };
    if !metadata_matches(path, expected).unwrap_or(false) {
        return empty(StatusCode::GONE);
    }
    let etag = etag_for(expected);
    let range = match headers.get(RANGE) {
        None => None,
        Some(value) => {
            let Ok(value) = value.to_str() else {
                return range_unsatisfiable(expected.size);
            };
            match parse_range(value, expected.size) {
                Some(range) => Some(range),
                None => return range_unsatisfiable(expected.size),
            }
        }
    };
    let range = range.filter(|_| {
        headers
            .get(IF_RANGE)
            .and_then(|value| value.to_str().ok())
            .is_none_or(|value| value == etag)
    });
    let (start, end, status) = match range {
        Some((start, end)) => (start, end, StatusCode::PARTIAL_CONTENT),
        None => (0, expected.size.saturating_sub(1), StatusCode::OK),
    };
    let length = if expected.size == 0 {
        0
    } else {
        end - start + 1
    };
    let Ok(mut file) = open_source_file(path, expected) else {
        return empty(StatusCode::GONE);
    };
    if file.seek(std::io::SeekFrom::Start(start)).await.is_err() {
        return empty(StatusCode::GONE);
    }

    let source_path = path.clone();
    let on_activity = session.on_activity.clone();
    let (sender, receiver) = mpsc::channel::<Result<Frame<Bytes>, io::Error>>(8);
    tokio::spawn(async move {
        let mut remaining = length;
        let mut buffer = vec![0_u8; 64 * 1024];
        while remaining > 0 {
            let limit = buffer.len().min(remaining as usize);
            match file.read(&mut buffer[..limit]).await {
                Ok(0) => {
                    let _ = sender
                        .send(Err(io::Error::new(
                            io::ErrorKind::UnexpectedEof,
                            "source changed during transfer",
                        )))
                        .await;
                    return;
                }
                Ok(read) => {
                    remaining -= read as u64;
                    on_activity(read as i64);
                    if sender
                        .send(Ok(Frame::data(Bytes::copy_from_slice(&buffer[..read]))))
                        .await
                        .is_err()
                    {
                        return;
                    }
                }
                Err(error) => {
                    let _ = sender.send(Err(error)).await;
                    return;
                }
            }
        }
        let handle_matches = file
            .metadata()
            .await
            .is_ok_and(|metadata| source_metadata_matches(&metadata, expected));
        let path_matches = metadata_matches(&source_path, expected).unwrap_or(false);
        if !handle_matches || !path_matches {
            let _ = sender
                .send(Err(io::Error::other("source changed during transfer")))
                .await;
        }
    });

    let mut builder = Response::builder()
        .status(status)
        .header(CONTENT_TYPE, "application/octet-stream")
        .header(ACCEPT_RANGES, "bytes")
        .header(ETAG, etag)
        .header(CONTENT_LENGTH, length.to_string());
    if status == StatusCode::PARTIAL_CONTENT {
        builder = builder.header(
            CONTENT_RANGE,
            format!("bytes {start}-{end}/{}", expected.size),
        );
    }
    builder
        .body(BodyExt::boxed(StreamBody::new(ReceiverStream::new(
            receiver,
        ))))
        .unwrap()
}

fn parse_range(value: &str, size: u64) -> Option<(u64, u64)> {
    let value = value.strip_prefix("bytes=")?;
    if value.contains(',') {
        return None;
    }
    let (start, end) = value.split_once('-')?;
    if size == 0 {
        return None;
    }
    if start.is_empty() {
        let suffix = end.parse::<u64>().ok()?;
        if suffix == 0 {
            return None;
        }
        let start = size.saturating_sub(suffix.min(size));
        return Some((start, size - 1));
    }
    let start = start.parse::<u64>().ok()?;
    if start >= size {
        return None;
    }
    let end = if end.is_empty() {
        size - 1
    } else {
        end.parse::<u64>().ok()?.min(size - 1)
    };
    (start <= end).then_some((start, end))
}

fn range_unsatisfiable(size: u64) -> HttpResponse {
    response(
        StatusCode::RANGE_NOT_SATISFIABLE,
        Bytes::new(),
        &[(CONTENT_RANGE, &format!("bytes */{size}"))],
    )
}

fn open_source_file(
    path: &std::path::Path,
    expected: SourceMetadata,
) -> io::Result<tokio::fs::File> {
    open_source_file_std(path, expected).map(tokio::fs::File::from_std)
}

fn open_source_file_std(path: &std::path::Path, expected: SourceMetadata) -> io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    if !source_metadata_matches(&file.metadata()?, expected)
        || !metadata_matches(path, expected).unwrap_or(false)
    {
        return Err(io::Error::other("source no longer matches the manifest"));
    }
    Ok(file)
}

fn append_tar_file<W: Write>(
    builder: &mut TarBuilder<W>,
    session: &SourceSession,
    index: usize,
) -> io::Result<bool> {
    let entry = &session.source.manifest.entries[index];
    if entry.kind != EntryKind::File {
        return Ok(false);
    }
    let (path, expected) = match (
        session.source.paths[index].as_ref(),
        session.source.metadata[index],
    ) {
        (Some(path), Some(expected)) => (path, expected),
        _ => return Err(io::Error::other("source no longer matches the manifest")),
    };
    let mut source = open_source_file_std(path, expected)
        .map_err(|_| io::Error::other("source no longer matches the manifest"))?;
    builder.append_pax_extensions([("path", entry.path.as_bytes())])?;
    let mut header = TarHeader::new_ustar();
    header.set_size(expected.size);
    header.set_mode(0o644);
    header.set_uid(0);
    header.set_gid(0);
    header.set_mtime((expected.mtime.max(0) as u64) / 1000);
    header.set_cksum();
    builder.append_data(&mut header, format!("entry-{index}"), &mut source)?;
    if !source_metadata_matches(&source.metadata()?, expected)
        || !metadata_matches(path, expected).unwrap_or(false)
    {
        return Err(io::Error::other("source changed during batch transfer"));
    }
    Ok(true)
}

fn batch_streaming_response(session: Arc<SourceSession>, from: usize, to: usize) -> HttpResponse {
    if from >= to || to > session.source.manifest.entries.len() {
        return empty(StatusCode::BAD_REQUEST);
    }
    for index in from..to {
        if session.source.manifest.entries[index].kind != EntryKind::File {
            continue;
        }
        let available = match (
            session.source.paths[index].as_ref(),
            session.source.metadata[index],
        ) {
            (Some(path), Some(expected)) => open_source_file_std(path, expected).is_ok(),
            _ => false,
        };
        if !available {
            return empty(StatusCode::GONE);
        }
    }
    let (sender, receiver) = mpsc::channel::<Result<Frame<Bytes>, io::Error>>(8);
    tokio::task::spawn_blocking(move || {
        let writer = ChannelWriter::new(sender, session.on_activity.clone());
        let mut builder = TarBuilder::new(writer);
        builder.mode(tar::HeaderMode::Deterministic);
        let mut failure = None;
        for index in from..to {
            if let Err(error) = append_tar_file(&mut builder, &session, index) {
                failure = Some(error);
                break;
            }
        }
        if failure.is_none() {
            if let Err(error) = builder.finish() {
                failure = Some(error);
            }
        }
        if let Some(error) = failure {
            builder.get_mut().send_error(error);
        }
    });
    Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "application/x-tar")
        .body(BodyExt::boxed(StreamBody::new(ReceiverStream::new(
            receiver,
        ))))
        .unwrap()
}

struct ChannelWriter {
    sender: mpsc::Sender<Result<Frame<Bytes>, io::Error>>,
    buffer: Vec<u8>,
    on_activity: Arc<dyn Fn(i64) + Send + Sync>,
}

impl ChannelWriter {
    fn new(
        sender: mpsc::Sender<Result<Frame<Bytes>, io::Error>>,
        on_activity: Arc<dyn Fn(i64) + Send + Sync>,
    ) -> Self {
        Self {
            sender,
            buffer: Vec::with_capacity(64 * 1024),
            on_activity,
        }
    }

    fn send_error(&mut self, error: io::Error) {
        let _ = self.send_buffer();
        let _ = self.sender.blocking_send(Err(error));
    }

    fn send_buffer(&mut self) -> io::Result<()> {
        if self.buffer.is_empty() {
            return Ok(());
        }
        let bytes = Bytes::from(std::mem::replace(
            &mut self.buffer,
            Vec::with_capacity(64 * 1024),
        ));
        (self.on_activity)(bytes.len() as i64);
        self.sender
            .blocking_send(Ok(Frame::data(bytes)))
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "client disconnected"))
    }
}

impl Write for ChannelWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.buffer.extend_from_slice(bytes);
        if self.buffer.len() >= 64 * 1024 {
            self.send_buffer()?;
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.send_buffer()
    }
}

impl Drop for ChannelWriter {
    fn drop(&mut self) {
        let _ = self.send_buffer();
    }
}

fn empty(status: StatusCode) -> HttpResponse {
    response(status, Bytes::new(), &[])
}

fn response(
    status: StatusCode,
    body: Bytes,
    headers: &[(hyper::header::HeaderName, &str)],
) -> HttpResponse {
    let mut builder = Response::builder()
        .status(status)
        .header(CONTENT_LENGTH, body.len().to_string());
    for (name, value) in headers {
        builder = builder.header(name, *value);
    }
    builder.body(full_body(body)).unwrap()
}

fn full_body(body: Bytes) -> HttpBody {
    Full::new(body)
        .map_err(|never: Infallible| match never {})
        .boxed()
}

#[cfg(test)]
mod tests {
    use std::fs;

    use http_body_util::{BodyExt, Empty};
    use hyper::header::HeaderValue;
    use tempfile::tempdir;
    use uuid::Uuid;

    use super::*;
    use crate::runtime::file_v4::manifest::build_manifest;

    fn fixture() -> (tempfile::TempDir, DataPlaneRegistry, String, String) {
        let root = tempdir().unwrap();
        let file = root.path().join("file.txt");
        fs::write(&file, b"abcdefghij").unwrap();
        let session_id = Uuid::new_v4().to_string();
        let registry = DataPlaneRegistry::new();
        registry.register(
            session_id.clone(),
            SourceSession {
                token: "secret".to_string(),
                source: build_manifest(&[file]).unwrap(),
                on_activity: Arc::new(|_| {}),
            },
        );
        (root, registry, session_id, "secret".to_string())
    }

    async fn request(
        registry: &DataPlaneRegistry,
        connection: &ConnectionGuard,
        uri: &str,
        token: Option<&str>,
        range: Option<&str>,
        if_range: Option<&str>,
    ) -> HttpResponse {
        let mut request = Request::builder()
            .method(Method::GET)
            .uri(uri)
            .body(Empty::<Bytes>::new())
            .unwrap();
        let headers = request.headers_mut();
        if let Some(token) = token {
            headers.insert(
                AUTHORIZATION,
                HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
            );
        }
        if let Some(range) = range {
            headers.insert(RANGE, HeaderValue::from_str(range).unwrap());
        }
        if let Some(if_range) = if_range {
            headers.insert(IF_RANGE, HeaderValue::from_str(if_range).unwrap());
        }
        registry.handle(connection, request).await.unwrap()
    }

    #[tokio::test]
    async fn authenticates_every_endpoint() {
        let (_root, registry, session_id, token) = fixture();
        let connection = registry.begin_connection();
        for tail in ["manifest", "files/0", "batch?from=0&to=1"] {
            let uri = format!("/transfer/v4/{session_id}/{tail}");
            assert_eq!(
                request(&registry, &connection, &uri, None, None, None)
                    .await
                    .status(),
                StatusCode::UNAUTHORIZED
            );
            assert_eq!(
                request(&registry, &connection, &uri, Some("wrong"), None, None)
                    .await
                    .status(),
                StatusCode::UNAUTHORIZED
            );
            assert!(
                request(&registry, &connection, &uri, Some(&token), None, None)
                    .await
                    .status()
                    .is_success()
            );
        }
    }

    #[tokio::test]
    async fn serves_ranges_and_honors_if_range() {
        let (_root, registry, session_id, token) = fixture();
        let connection = registry.begin_connection();
        let uri = format!("/transfer/v4/{session_id}/files/0");
        let full = request(&registry, &connection, &uri, Some(&token), None, None).await;
        let etag = full.headers()[ETAG].to_str().unwrap().to_string();
        let partial = request(
            &registry,
            &connection,
            &uri,
            Some(&token),
            Some("bytes=3-6"),
            Some(&etag),
        )
        .await;
        assert_eq!(partial.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(partial.headers()[CONTENT_RANGE], "bytes 3-6/10");
        assert_eq!(
            partial.into_body().collect().await.unwrap().to_bytes(),
            "defg"
        );

        let restarted = request(
            &registry,
            &connection,
            &uri,
            Some(&token),
            Some("bytes=3-"),
            Some("\"stale\""),
        )
        .await;
        assert_eq!(restarted.status(), StatusCode::OK);
        assert_eq!(
            restarted.into_body().collect().await.unwrap().to_bytes(),
            "abcdefghij"
        );
        assert_eq!(
            request(
                &registry,
                &connection,
                &uri,
                Some(&token),
                Some("bytes=99-"),
                None
            )
            .await
            .status(),
            StatusCode::RANGE_NOT_SATISFIABLE
        );
    }

    #[tokio::test]
    async fn newest_authenticated_connection_wins() {
        let (_root, registry, session_id, token) = fixture();
        let first = registry.begin_connection();
        let uri = format!("/transfer/v4/{session_id}/manifest");
        assert_eq!(
            request(&registry, &first, &uri, Some(&token), None, None)
                .await
                .status(),
            StatusCode::OK
        );
        let second = registry.begin_connection();
        assert_eq!(
            request(&registry, &second, &uri, Some(&token), None, None)
                .await
                .status(),
            StatusCode::OK
        );
        assert!(!first.is_current(&session_id));
        assert!(second.is_current(&session_id));
    }

    #[tokio::test]
    async fn returns_gone_after_source_change() {
        let (root, registry, session_id, token) = fixture();
        fs::write(root.path().join("file.txt"), b"changed-size").unwrap();
        let connection = registry.begin_connection();
        let uri = format!("/transfer/v4/{session_id}/files/0");
        assert_eq!(
            request(&registry, &connection, &uri, Some(&token), None, None)
                .await
                .status(),
            StatusCode::GONE
        );
    }

    #[tokio::test]
    async fn batch_returns_gone_when_a_manifest_file_changed() {
        let root = tempdir().unwrap();
        let first = root.path().join("a.txt");
        let middle = root.path().join("b.txt");
        let trailing = root.path().join("c.txt");
        fs::write(&first, b"a").unwrap();
        fs::write(&middle, b"b").unwrap();
        fs::write(&trailing, b"c").unwrap();
        let session_id = Uuid::new_v4().to_string();
        let registry = DataPlaneRegistry::new();
        registry.register(
            session_id.clone(),
            SourceSession {
                token: "secret".to_string(),
                source: build_manifest(&[first, middle.clone(), trailing.clone()]).unwrap(),
                on_activity: Arc::new(|_| {}),
            },
        );
        fs::remove_file(middle).unwrap();
        fs::remove_file(trailing).unwrap();
        let connection = registry.begin_connection();
        let response = request(
            &registry,
            &connection,
            &format!("/transfer/v4/{session_id}/batch?from=0&to=3"),
            Some("secret"),
            None,
            None,
        )
        .await;
        assert_eq!(response.status(), StatusCode::GONE);
    }

    #[tokio::test]
    async fn batch_omits_directory_entries_including_trailing_directories() {
        let root = tempdir().unwrap();
        let tree = root.path().join("Tree");
        fs::create_dir_all(tree.join("z-empty")).unwrap();
        fs::write(tree.join("a.txt"), b"a").unwrap();
        let session_id = Uuid::new_v4().to_string();
        let registry = DataPlaneRegistry::new();
        registry.register(
            session_id.clone(),
            SourceSession {
                token: "secret".to_string(),
                source: build_manifest(&[tree]).unwrap(),
                on_activity: Arc::new(|_| {}),
            },
        );
        let connection = registry.begin_connection();
        let response = request(
            &registry,
            &connection,
            &format!("/transfer/v4/{session_id}/batch?from=0&to=3"),
            Some("secret"),
            None,
            None,
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let mut archive = tar::Archive::new(std::io::Cursor::new(bytes));
        let paths = archive
            .entries()
            .unwrap()
            .map(|entry| entry.unwrap().path().unwrap().to_string_lossy().to_string())
            .collect::<Vec<_>>();
        assert_eq!(paths, ["Tree/a.txt"]);
    }

    #[tokio::test]
    async fn rejects_malformed_paths_queries_and_non_file_indexes() {
        let (root, registry, session_id, token) = fixture();
        let directory = root.path().join("Dir");
        fs::create_dir(&directory).unwrap();
        registry.register(
            session_id.clone(),
            SourceSession {
                token: token.clone(),
                source: build_manifest(&[directory]).unwrap(),
                on_activity: Arc::new(|_| {}),
            },
        );
        let connection = registry.begin_connection();
        for uri in [
            format!("/transfer/v4/{session_id}/files/not-a-number"),
            format!("/transfer/v4/{session_id}/batch?from=2&to=1"),
            format!("/transfer/v4/{session_id}/batch?from=0&to=1&extra=1"),
        ] {
            assert_eq!(
                request(&registry, &connection, &uri, Some(&token), None, None)
                    .await
                    .status(),
                StatusCode::BAD_REQUEST
            );
        }
        assert_eq!(
            request(
                &registry,
                &connection,
                &format!("/transfer/v4/{}/manifest", Uuid::new_v4()),
                Some(&token),
                None,
                None
            )
            .await
            .status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            request(
                &registry,
                &connection,
                &format!("/transfer/v4/{session_id}/files/0"),
                Some(&token),
                None,
                None
            )
            .await
            .status(),
            StatusCode::NOT_FOUND
        );
    }

    #[test]
    fn authorize_route_calls_on_activity_outside_registry_lock() {
        let root = tempdir().unwrap();
        let file = root.path().join("file.txt");
        fs::write(&file, b"abcdefghij").unwrap();
        let session_id = Uuid::new_v4().to_string();
        let registry = DataPlaneRegistry::new();
        let callback_registry = registry.clone();
        let called = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let called_flag = called.clone();
        registry.register(
            session_id.clone(),
            SourceSession {
                token: "secret".to_string(),
                source: build_manifest(&[file]).unwrap(),
                on_activity: Arc::new(move |_| {
                    called_flag.store(true, std::sync::atomic::Ordering::SeqCst);
                    callback_registry.deregister("nonexistent-session");
                }),
            },
        );
        let connection = registry.begin_connection();
        let uri: hyper::Uri = format!("/transfer/v4/{session_id}/manifest")
            .parse()
            .unwrap();
        let mut headers = hyper::HeaderMap::new();
        headers.insert(AUTHORIZATION, HeaderValue::from_static("Bearer secret"));
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let test_registry = registry.clone();
        std::thread::spawn(move || {
            let result = test_registry.authorize_route(&connection, &Method::GET, &uri, &headers);
            let _ = done_tx.send(result.is_ok());
        });
        let ok = done_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("authorize_route deadlocked while invoking on_activity");
        assert!(ok);
        assert!(called.load(std::sync::atomic::Ordering::SeqCst));
    }
}
