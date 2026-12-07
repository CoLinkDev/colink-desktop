use std::{convert::Infallible, error::Error, net::SocketAddr};

use bytes::Bytes;
use http_body_util::{combinators::BoxBody, BodyExt, Empty, Full, Limited, StreamBody};
use hyper::{
    body::{Frame, Incoming},
    client::conn::http1::{self, SendRequest},
    header::{
        ACCEPT_RANGES, AUTHORIZATION, CACHE_CONTROL, CONNECTION, CONTENT_LENGTH, CONTENT_RANGE,
        CONTENT_TYPE, RANGE,
    },
    service::service_fn,
    Method, Request, Response, StatusCode,
};
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWrite};
use tokio_rustls::server::TlsStream;
use tokio_stream::wrappers::ReceiverStream;

use crate::{
    error::{AppError, AppResult},
    protocol::{CameraDataFrame, SwimEnvelope},
    runtime_events::RuntimeEvent,
    sync::MutexExt,
};

use super::{FileV3AuthorizedRequest, FileV3Request, LanContext, LanManager, SWIM_MAX_BODY_BYTES};

pub(crate) type HttpBody = BoxBody<Bytes, Box<dyn Error + Send + Sync>>;

pub(crate) async fn connect_http1<S>(
    stream: S,
) -> AppResult<(
    SendRequest<Empty<Bytes>>,
    tokio::task::JoinHandle<AppResult<()>>,
)>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (sender, connection) = http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|error| AppError::message(error.to_string()))?;
    let connection = tokio::spawn(async move {
        connection
            .await
            .map_err(|error| AppError::message(error.to_string()))
    });
    Ok((sender, connection))
}

pub(crate) async fn serve_plain<S>(
    manager: LanManager,
    generation: u64,
    context: LanContext,
    stream: S,
    remote_addr: SocketAddr,
) -> AppResult<()>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    hyper::server::conn::http1::Builder::new()
        .keep_alive(true)
        .serve_connection(
            TokioIo::new(stream),
            service_fn(move |request| {
                let manager = manager.clone();
                let context = context.clone();
                async move {
                    Ok::<_, Infallible>(
                        route_plain(manager, generation, context, remote_addr, request).await,
                    )
                }
            }),
        )
        .with_upgrades()
        .await
        .map_err(|error| AppError::message(error.to_string()))
}

async fn route_plain(
    manager: LanManager,
    generation: u64,
    context: LanContext,
    remote_addr: SocketAddr,
    mut request: Request<Incoming>,
) -> Response<Full<Bytes>> {
    if hyper_tungstenite::is_upgrade_request(&request) {
        let route = match manager.resolve_inbound_route(request.uri()) {
            Ok(route) => route,
            Err((status, message)) => return plain_response(status, Bytes::from(message)),
        };
        let (response, websocket) = match hyper_tungstenite::upgrade(&mut request, None) {
            Ok(upgrade) => upgrade,
            Err(_) => return plain_response(StatusCode::BAD_REQUEST, Bytes::new()),
        };
        tokio::spawn(async move {
            let result = async {
                let stream = websocket
                    .await
                    .map_err(|error| AppError::message(error.to_string()))?;
                manager
                    .handle_inbound_websocket(generation, context, stream, route)
                    .await
            }
            .await;
            if let Err(error) = result {
                tracing::debug!(%error, "LAN websocket connection failed");
            }
        });
        return response;
    }

    let path = request.uri().path();
    if path.starts_with("/transfer/v3/")
        || path.starts_with("/transfer/v4/")
        || path.starts_with("/camera/v2/")
    {
        return plain_response(StatusCode::MISDIRECTED_REQUEST, Bytes::new());
    }
    if request.method() == Method::POST && path == "/peer/swim/v1" {
        return handle_swim(manager, generation, context, remote_addr, request).await;
    }
    plain_response(StatusCode::NOT_FOUND, Bytes::new())
}

async fn handle_swim(
    manager: LanManager,
    generation: u64,
    context: LanContext,
    remote_addr: SocketAddr,
    request: Request<Incoming>,
) -> Response<Full<Bytes>> {
    let body = match Limited::new(request.into_body(), SWIM_MAX_BODY_BYTES)
        .collect()
        .await
    {
        Ok(body) => body.to_bytes(),
        Err(_) => return plain_response(StatusCode::BAD_REQUEST, Bytes::new()),
    };
    let message = match serde_json::from_slice::<SwimEnvelope>(&body) {
        Ok(message) => message,
        Err(_) => return plain_response(StatusCode::BAD_REQUEST, Bytes::new()),
    };
    let response = match manager
        .handle_swim_message(generation, &context, message, remote_addr)
        .await
    {
        Ok(response) => response,
        Err(_) => return plain_response(StatusCode::BAD_REQUEST, Bytes::new()),
    };
    match serde_json::to_vec(&response) {
        Ok(body) => plain_response(StatusCode::OK, Bytes::from(body)),
        Err(_) => plain_response(StatusCode::INTERNAL_SERVER_ERROR, Bytes::new()),
    }
}

fn plain_response(status: StatusCode, body: Bytes) -> Response<Full<Bytes>> {
    Response::builder()
        .status(status)
        .header(CONTENT_TYPE, "application/json")
        .header(CONTENT_LENGTH, body.len().to_string())
        .header(CONNECTION, "close")
        .body(Full::new(body))
        .expect("valid plaintext HTTP response")
}

pub(crate) async fn serve_tls<S>(
    manager: LanManager,
    stream: TlsStream<S>,
    connection_route: &'static str,
) -> AppResult<()>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let controller = if connection_route == "lan" {
        manager.developer.data_controller(crate::developer::DataRouteKind::Lan)
    } else {
        manager.developer.disabled_controller(crate::developer::DataRouteKind::Tunnel)
    };
    let stream = crate::developer::FaultIo::new(stream, controller);
    let connection = manager
        .inner
        .lock_unpoisoned()
        .file_v4_data_plane
        .begin_connection_for_route(connection_route);
    let close_guard = connection.clone();
    let serving = hyper::server::conn::http1::Builder::new()
        .keep_alive(true)
        .serve_connection(
            TokioIo::new(stream),
            service_fn(move |request| {
                let manager = manager.clone();
                let connection = connection.clone();
                async move { Ok::<_, Infallible>(route(manager, connection, request).await) }
            }),
        );
    tokio::select! {
        result = serving => result.map_err(|error| AppError::message(error.to_string())),
        () = close_guard.closed() => Ok(()),
    }
}

async fn route(
    manager: LanManager,
    connection: crate::runtime::file_v4::ConnectionGuard,
    request: Request<Incoming>,
) -> Response<HttpBody> {
    if request.uri().path().starts_with("/transfer/v4/") {
        let registry = manager.inner.lock_unpoisoned().file_v4_data_plane.clone();
        let response = match registry.handle(&connection, request).await {
            Ok(response) => response,
            Err(never) => match never {},
        };
        return response.map(|body| {
            body.map_err(|error| Box::new(error) as Box<dyn Error + Send + Sync>)
                .boxed()
        });
    }
    if request.uri().path().starts_with("/transfer/v3/") {
        return handle_file_v3(manager, request).await;
    }
    if request.uri().path().starts_with("/camera/v2/") {
        return handle_camera_v2(manager, request).await;
    }
    empty(StatusCode::NOT_FOUND)
}

async fn handle_file_v3(manager: LanManager, request: Request<Incoming>) -> Response<HttpBody> {
    if request.method() != Method::GET {
        return empty(StatusCode::NOT_FOUND);
    }
    let path = request.uri().path();
    let Some(session_id) = path
        .strip_prefix("/transfer/v3/")
        .filter(|value| !value.is_empty() && !value.contains('/'))
    else {
        return empty(StatusCode::NOT_FOUND);
    };
    if request.uri().query().is_some() {
        return empty(StatusCode::NOT_FOUND);
    }
    let token = request
        .headers()
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "));
    let authorized = match token {
        Some(token) => manager.begin_file_v3_request(session_id, token),
        None => FileV3Request::Unauthorized,
    };
    let authorized = match authorized {
        FileV3Request::Authorized(request) => request,
        FileV3Request::NotFound => return empty(StatusCode::NOT_FOUND),
        FileV3Request::Unauthorized => return empty(StatusCode::UNAUTHORIZED),
        FileV3Request::Conflict => return empty(StatusCode::CONFLICT),
    };
    let range_header = request
        .headers()
        .get(RANGE)
        .and_then(|value| value.to_str().ok());
    let response = file_v3_response(
        manager.clone(),
        session_id.to_string(),
        authorized,
        range_header,
    )
    .await;
    if response.status().is_client_error() || response.status().is_server_error() {
        manager.end_file_v3_request(session_id);
    }
    response
}

async fn file_v3_response(
    manager: LanManager,
    session_id: String,
    request: FileV3AuthorizedRequest,
    range_header: Option<&str>,
) -> Response<HttpBody> {
    let metadata = match tokio::fs::metadata(&request.source_path).await {
        Ok(metadata) if metadata.is_file() => metadata,
        _ => return empty(StatusCode::NOT_FOUND),
    };
    let total_size = metadata.len();
    let range_start = match range_header {
        Some(value) => match super::parse_file_v3_range(value, total_size) {
            Some(value) => value,
            None => {
                return response(
                    StatusCode::RANGE_NOT_SATISFIABLE,
                    boxed_full(Bytes::new()),
                    &[(CONTENT_RANGE, format!("bytes */{total_size}"))],
                    Some(0),
                )
            }
        },
        None => 0,
    };
    let remaining = total_size - range_start;
    let mut file = match tokio::fs::File::open(&request.source_path).await {
        Ok(file) => file,
        Err(_) => return empty(StatusCode::NOT_FOUND),
    };
    if file
        .seek(std::io::SeekFrom::Start(range_start))
        .await
        .is_err()
    {
        return empty(StatusCode::NOT_FOUND);
    }

    let (sender, receiver) = tokio::sync::mpsc::channel(2);
    tokio::spawn(async move {
        let mut sent = 0_u64;
        let mut buffer = vec![0_u8; 64 * 1024];
        while sent < remaining {
            let read_limit = (remaining - sent).min(buffer.len() as u64) as usize;
            let read = match file.read(&mut buffer[..read_limit]).await {
                Ok(0) | Err(_) => break,
                Ok(read) => read,
            };
            sent += read as u64;
            if sender
                .send(Ok(Frame::data(Bytes::copy_from_slice(&buffer[..read]))))
                .await
                .is_err()
            {
                break;
            }
            let transferred = i64::try_from(range_start.saturating_add(sent)).unwrap_or(i64::MAX);
            let _ = (request.on_progress)(transferred);
        }
        if sent == remaining {
            let _ = (request.on_progress)(i64::try_from(total_size).unwrap_or(i64::MAX));
        }
        manager.end_file_v3_request(&session_id);
    });
    let body = BodyExt::boxed(StreamBody::new(ReceiverStream::new(receiver)));
    let mut headers = vec![
        (CONTENT_TYPE, "application/octet-stream".to_string()),
        (ACCEPT_RANGES, "bytes".to_string()),
    ];
    let status = if range_header.is_some() {
        headers.push((
            CONTENT_RANGE,
            format!(
                "bytes {range_start}-{}/{total_size}",
                total_size.saturating_sub(1)
            ),
        ));
        StatusCode::PARTIAL_CONTENT
    } else {
        StatusCode::OK
    };
    response(status, body, &headers, Some(remaining))
}

async fn handle_camera_v2(manager: LanManager, request: Request<Incoming>) -> Response<HttpBody> {
    if request.method() != Method::GET {
        return empty(StatusCode::NOT_FOUND);
    }
    let path = request.uri().path();
    let Some(session_id) = path
        .strip_prefix("/camera/v2/")
        .filter(|value| !value.is_empty() && !value.contains('/'))
    else {
        return empty(StatusCode::NOT_FOUND);
    };
    if request.uri().query().is_some() {
        return empty(StatusCode::NOT_FOUND);
    }
    let token = request
        .headers()
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "));
    let authorized = token.is_some_and(|token| manager.consume_camera_v2_token(session_id, token));
    if !authorized {
        let exists = manager
            .inner
            .lock_unpoisoned()
            .camera_v2_tokens
            .contains_key(session_id);
        return empty(if exists {
            StatusCode::UNAUTHORIZED
        } else {
            StatusCode::NOT_FOUND
        });
    }

    let (camera_sender, mut camera_receiver) =
        tokio::sync::mpsc::channel::<CameraDataFrame>(super::CAMERA_SEND_BUFFER_CAPACITY);
    manager
        .inner
        .lock_unpoisoned()
        .camera_senders
        .insert(session_id.to_string(), camera_sender);
    let (body_sender, body_receiver) = tokio::sync::mpsc::channel(2);
    let session_id = session_id.to_string();
    let event_tx = manager.event_tx.clone();
    tokio::spawn(async move {
        tracing::info!(%session_id, "LAN camera v2 data stream attached");
        let _ = event_tx.send(RuntimeEvent::LanCameraConnected {
            session_id: session_id.clone(),
        });
        while let Some(frame) = camera_receiver.recv().await {
            if body_sender
                .send(Ok(Frame::data(Bytes::from(frame.encode()))))
                .await
                .is_err()
            {
                break;
            }
        }
        manager.unregister_camera(&session_id);
        tracing::info!(%session_id, "LAN camera v2 data stream detached");
        let _ = event_tx.send(RuntimeEvent::LanCameraClosed { session_id });
    });
    let body = BodyExt::boxed(StreamBody::new(ReceiverStream::new(body_receiver)));
    response(
        StatusCode::OK,
        body,
        &[
            (CONTENT_TYPE, "application/octet-stream".to_string()),
            (CACHE_CONTROL, "no-store".to_string()),
        ],
        None,
    )
}

fn box_full_body(body: Full<Bytes>) -> HttpBody {
    body.map_err(|never: Infallible| -> Box<dyn Error + Send + Sync> { match never {} })
        .boxed()
}

fn boxed_full(bytes: Bytes) -> HttpBody {
    box_full_body(Full::new(bytes))
}

fn empty(status: StatusCode) -> Response<HttpBody> {
    response(status, boxed_full(Bytes::new()), &[], Some(0))
}

fn response(
    status: StatusCode,
    body: HttpBody,
    headers: &[(hyper::header::HeaderName, String)],
    content_length: Option<u64>,
) -> Response<HttpBody> {
    let mut builder = Response::builder().status(status);
    if let Some(content_length) = content_length {
        builder = builder.header(CONTENT_LENGTH, content_length.to_string());
    }
    for (name, value) in headers {
        builder = builder.header(name, value);
    }
    builder.body(body).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        models::DeviceIdentity,
        protocol::{SwimGossip, SwimPayload},
        store::db::Database,
    };
    use hyper::header::HOST;
    use tempfile::tempdir;

    fn plaintext_fixture() -> (tempfile::TempDir, LanManager, LanContext) {
        let root = tempdir().unwrap();
        let database = Database::new(root.path().join("lan-http.sqlite3"));
        let (event_tx, _event_rx) = tokio::sync::mpsc::unbounded_channel();
        let manager = LanManager::new(database, event_tx);
        let context = LanContext {
            device: DeviceIdentity {
                user_id: None,
                device_id: "local-device".to_string(),
                name: "Local".to_string(),
                device_type: "desktop".to_string(),
                public_key: "public".to_string(),
                private_key: "private".to_string(),
                cloud_key_sync_pending: false,
            },
            incarnation: 1,
        };
        (root, manager, context)
    }

    #[tokio::test]
    async fn plaintext_data_plane_paths_return_421_through_hyper() {
        let (_root, manager, context) = plaintext_fixture();
        for path in [
            "/transfer/v3/session",
            "/transfer/v4/session/manifest",
            "/camera/v2/session",
        ] {
            let (client, server) = tokio::io::duplex(16 * 1024);
            let serving = tokio::spawn(serve_plain(
                manager.clone(),
                0,
                context.clone(),
                server,
                "127.0.0.1:40000".parse().unwrap(),
            ));
            let (mut sender, connection) = connect_http1(client).await.unwrap();
            let connection = tokio::spawn(async move { connection.await.unwrap() });
            let request = Request::builder()
                .method(Method::GET)
                .uri(path)
                .header(HOST, "localhost")
                .body(Empty::<Bytes>::new())
                .unwrap();
            let response = sender.send_request(request).await.unwrap();
            assert_eq!(response.status(), StatusCode::MISDIRECTED_REQUEST);
            drop(sender);
            connection.await.unwrap().unwrap();
            serving.await.unwrap().unwrap();
        }
    }

    #[tokio::test]
    async fn plaintext_swim_post_keeps_json_wire_behavior() {
        let (_root, manager, context) = plaintext_fixture();
        let (client, server) = tokio::io::duplex(16 * 1024);
        let serving = tokio::spawn(serve_plain(
            manager,
            0,
            context,
            server,
            "127.0.0.1:40001".parse().unwrap(),
        ));
        let (mut sender, connection) = http1::handshake(TokioIo::new(client)).await.unwrap();
        let connection = tokio::spawn(connection);
        let ping = SwimEnvelope {
            message_type: "swim.ping".to_string(),
            payload: SwimPayload {
                seq: 7,
                from: "peer-device".to_string(),
                incarnation: Some(1),
                target: None,
                gossip: Vec::<SwimGossip>::new(),
            },
        };
        let body = serde_json::to_vec(&ping).unwrap();
        let request = Request::builder()
            .method(Method::POST)
            .uri("/peer/swim/v1")
            .header(HOST, "localhost")
            .header(CONTENT_TYPE, "application/json")
            .body(Full::new(Bytes::from(body)))
            .unwrap();
        let response = sender.send_request(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[CONTENT_TYPE], "application/json");
        let ack = serde_json::from_slice::<SwimEnvelope>(
            &response.into_body().collect().await.unwrap().to_bytes(),
        )
        .unwrap();
        assert_eq!(ack.message_type, "swim.ack");
        assert_eq!(ack.payload.seq, 7);
        assert_eq!(ack.payload.from, "local-device");
        drop(sender);
        connection.await.unwrap().unwrap();
        serving.await.unwrap().unwrap();
    }

    #[test]
    fn v3_response_headers_keep_wire_content_types() {
        let response = response(
            StatusCode::OK,
            boxed_full(Bytes::from_static(b"body")),
            &[
                (CONTENT_TYPE, "application/octet-stream".to_string()),
                (ACCEPT_RANGES, "bytes".to_string()),
            ],
            Some(4),
        );
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[CONTENT_TYPE], "application/octet-stream");
        assert_eq!(response.headers()[CONTENT_LENGTH], "4");
        assert_eq!(response.headers()[ACCEPT_RANGES], "bytes");
    }

    #[test]
    fn camera_response_has_no_content_length() {
        let response = response(
            StatusCode::OK,
            boxed_full(Bytes::new()),
            &[
                (CONTENT_TYPE, "application/octet-stream".to_string()),
                (CACHE_CONTROL, "no-store".to_string()),
            ],
            None,
        );
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[CONTENT_TYPE], "application/octet-stream");
        assert_eq!(response.headers()[CACHE_CONTROL], "no-store");
        assert!(!response.headers().contains_key(CONTENT_LENGTH));
    }
}
