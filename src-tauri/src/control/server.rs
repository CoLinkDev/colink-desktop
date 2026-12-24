//! HTTP layer of the local control service: request checks, routing, and JSON envelopes.
//! Method handling is behind [`Dispatch`] so the checks can be tested without the app.

use std::{convert::Infallible, sync::Arc};

use async_trait::async_trait;
use bytes::Bytes;
use colink_control::{ErrorBody, ErrorCode, ErrorResponse, API_PATH_PREFIX, MAX_REQUEST_BODY_BYTES};
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    body::Incoming,
    header::{AUTHORIZATION, CONTENT_TYPE, HOST, ORIGIN},
    service::service_fn,
    HeaderMap, Method, Request, Response, StatusCode,
};
use hyper_util::rt::TokioIo;
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ControlError {
    pub code: ErrorCode,
    pub message: String,
}

impl ControlError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

#[async_trait]
pub(crate) trait Dispatch: Send + Sync + 'static {
    /// Runs `method` with `params`, which is always a JSON object.
    async fn call(&self, method: &str, params: Value) -> Result<Value, ControlError>;
}

pub(crate) struct Context {
    pub token: String,
    pub port: u16,
    pub dispatcher: Arc<dyn Dispatch>,
}

/// Accepts connections on `listener` until `cancel` fires. Cancelling also closes open
/// connections, so a token stops working as soon as the service is turned off.
pub(crate) fn spawn(listener: std::net::TcpListener, context: Arc<Context>, cancel: CancellationToken) {
    tauri::async_runtime::spawn(async move {
        let listener = match tokio::net::TcpListener::from_std(listener) {
            Ok(listener) => listener,
            Err(error) => {
                tracing::warn!(%error, "failed to start the control service listener");
                return;
            }
        };
        loop {
            let accepted = tokio::select! {
                _ = cancel.cancelled() => break,
                accepted = listener.accept() => accepted,
            };
            let stream = match accepted {
                Ok((stream, _)) => stream,
                Err(error) => {
                    tracing::debug!(%error, "control service accept failed");
                    continue;
                }
            };
            let context = context.clone();
            let cancel = cancel.clone();
            tokio::spawn(async move {
                tokio::select! {
                    _ = cancel.cancelled() => {}
                    result = serve_connection(stream, context) => {
                        if let Err(error) = result {
                            tracing::debug!(%error, "control service connection failed");
                        }
                    }
                }
            });
        }
        tracing::debug!("control service stopped");
    });
}

pub(crate) async fn serve_connection<S>(stream: S, context: Arc<Context>) -> hyper::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    hyper::server::conn::http1::Builder::new()
        .serve_connection(
            TokioIo::new(stream),
            service_fn(move |request| {
                let context = context.clone();
                async move { Ok::<_, Infallible>(handle(&context, request).await) }
            }),
        )
        .await
}

async fn handle(context: &Context, request: Request<Incoming>) -> Response<Full<Bytes>> {
    match route(context, request).await {
        Ok(result) => json_response(StatusCode::OK, &result),
        Err(error) => error_response(error),
    }
}

async fn route(context: &Context, request: Request<Incoming>) -> Result<Value, ControlError> {
    check_headers(request.headers(), context)?;
    if request.method() != Method::POST {
        return Err(ControlError::new(ErrorCode::BadRequest, "control calls must use POST"));
    }
    let method = request
        .uri()
        .path()
        .strip_prefix(API_PATH_PREFIX)
        .filter(|method| !method.is_empty() && !method.contains('/'))
        .map(str::to_string)
        .ok_or_else(|| ControlError::new(ErrorCode::UnknownMethod, "unknown control path"))?;
    let body = Limited::new(request.into_body(), MAX_REQUEST_BODY_BYTES)
        .collect()
        .await
        .map_err(|_| {
            ControlError::new(ErrorCode::BadRequest, "request body is unreadable or too large")
        })?
        .to_bytes();
    let params = if body.is_empty() {
        Value::Object(Default::default())
    } else {
        serde_json::from_slice::<Value>(&body)
            .map_err(|error| ControlError::new(ErrorCode::BadRequest, format!("invalid JSON body: {error}")))?
    };
    if !params.is_object() {
        return Err(ControlError::new(ErrorCode::BadRequest, "parameters must be a JSON object"));
    }
    context.dispatcher.call(&method, params).await
}

fn check_headers(headers: &HeaderMap, context: &Context) -> Result<(), ControlError> {
    // Browsers attach Origin to cross-origin POSTs; nothing else talking to this service does.
    if headers.contains_key(ORIGIN) {
        return Err(ControlError::new(ErrorCode::Forbidden, "browser requests are not accepted"));
    }
    // A DNS-rebinding page reaches 127.0.0.1 under its own host name.
    let host = headers.get(HOST).and_then(|value| value.to_str().ok()).unwrap_or_default();
    let allowed = [
        format!("127.0.0.1:{}", context.port),
        format!("localhost:{}", context.port),
    ];
    if !allowed.iter().any(|candidate| candidate.eq_ignore_ascii_case(host)) {
        return Err(ControlError::new(ErrorCode::Forbidden, "host must be the loopback address"));
    }
    let presented = headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .unwrap_or_default();
    if !constant_time_eq(presented.as_bytes(), context.token.as_bytes()) {
        return Err(ControlError::new(ErrorCode::Unauthorized, "missing or invalid token"));
    }
    Ok(())
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    left.iter().zip(right).fold(0u8, |diff, (a, b)| diff | (a ^ b)) == 0
}

fn error_response(error: ControlError) -> Response<Full<Bytes>> {
    let status = StatusCode::from_u16(error.code.http_status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let body = ErrorResponse {
        error: ErrorBody {
            code: error.code,
            message: error.message,
        },
    };
    json_response(status, &body)
}

fn json_response<T: serde::Serialize>(status: StatusCode, body: &T) -> Response<Full<Bytes>> {
    let bytes = serde_json::to_vec(body).unwrap_or_else(|_| b"null".to_vec());
    let mut response = Response::new(Full::new(Bytes::from(bytes)));
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(CONTENT_TYPE, hyper::header::HeaderValue::from_static("application/json"));
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::Empty;
    use hyper::client::conn::http1;
    use serde_json::json;

    const TOKEN: &str = "test-token";
    const PORT: u16 = 41234;

    struct Echo;

    #[async_trait]
    impl Dispatch for Echo {
        async fn call(&self, method: &str, params: Value) -> Result<Value, ControlError> {
            match method {
                "echo" => Ok(json!({"method": method, "params": params})),
                "fail" => Err(ControlError::new(ErrorCode::Failed, "设备不在线")),
                _ => Err(ControlError::new(ErrorCode::UnknownMethod, "unknown")),
            }
        }
    }

    fn context() -> Arc<Context> {
        Arc::new(Context {
            token: TOKEN.to_string(),
            port: PORT,
            dispatcher: Arc::new(Echo),
        })
    }

    struct Call {
        method: Method,
        path: &'static str,
        host: String,
        token: Option<&'static str>,
        origin: Option<&'static str>,
        body: Option<Vec<u8>>,
    }

    impl Call {
        fn post(path: &'static str) -> Self {
            Self {
                method: Method::POST,
                path,
                host: format!("127.0.0.1:{PORT}"),
                token: Some(TOKEN),
                origin: None,
                body: None,
            }
        }
    }

    async fn send(call: Call) -> (StatusCode, Value) {
        let (client, server) = tokio::io::duplex(4 * 1024 * 1024);
        let serving = tokio::spawn(serve_connection(server, context()));
        let (mut sender, connection) = http1::handshake(TokioIo::new(client)).await.unwrap();
        let connection = tokio::spawn(connection);
        let mut builder = Request::builder()
            .method(call.method)
            .uri(call.path)
            .header(HOST, call.host);
        if let Some(token) = call.token {
            builder = builder.header(AUTHORIZATION, format!("Bearer {token}"));
        }
        if let Some(origin) = call.origin {
            builder = builder.header(ORIGIN, origin);
        }
        let response = match call.body {
            Some(body) => sender
                .send_request(builder.body(Full::new(Bytes::from(body))).unwrap().map(|b| b.boxed()))
                .await
                .unwrap(),
            None => sender
                .send_request(builder.body(Empty::<Bytes>::new()).unwrap().map(|b| b.boxed()))
                .await
                .unwrap(),
        };
        let status = response.status();
        assert_eq!(response.headers()[CONTENT_TYPE], "application/json");
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        drop(sender);
        connection.await.unwrap().unwrap();
        serving.await.unwrap().unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    fn error_code(body: &Value) -> &str {
        body["error"]["code"].as_str().unwrap()
    }

    #[tokio::test]
    async fn authorized_call_without_body_gets_empty_params() {
        let (status, body) = send(Call::post("/v1/echo")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, json!({"method": "echo", "params": {}}));
    }

    #[tokio::test]
    async fn authorized_call_passes_json_params() {
        let mut call = Call::post("/v1/echo");
        call.body = Some(br#"{"refresh":true}"#.to_vec());
        let (status, body) = send(call).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["params"], json!({"refresh": true}));
    }

    #[tokio::test]
    async fn localhost_host_is_accepted() {
        let mut call = Call::post("/v1/echo");
        call.host = format!("localhost:{PORT}");
        assert_eq!(send(call).await.0, StatusCode::OK);
    }

    #[tokio::test]
    async fn missing_or_wrong_token_is_unauthorized() {
        for token in [None, Some("wrong-token"), Some("test-toke")] {
            let mut call = Call::post("/v1/echo");
            call.token = token;
            let (status, body) = send(call).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
            assert_eq!(error_code(&body), "unauthorized");
        }
    }

    #[tokio::test]
    async fn browser_origin_is_forbidden_even_with_token() {
        let mut call = Call::post("/v1/echo");
        call.origin = Some("https://evil.example");
        let (status, body) = send(call).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(error_code(&body), "forbidden");
    }

    #[tokio::test]
    async fn foreign_host_or_wrong_port_is_forbidden() {
        for host in ["evil.example:41234".to_string(), "127.0.0.1:1".to_string(), String::new()] {
            let mut call = Call::post("/v1/echo");
            call.host = host;
            let (status, body) = send(call).await;
            assert_eq!(status, StatusCode::FORBIDDEN);
            assert_eq!(error_code(&body), "forbidden");
        }
    }

    #[tokio::test]
    async fn checks_run_before_routing() {
        let mut call = Call::post("/v1/does-not-exist");
        call.token = None;
        assert_eq!(send(call).await.0, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn non_post_is_bad_request() {
        let mut call = Call::post("/v1/echo");
        call.method = Method::GET;
        let (status, body) = send(call).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error_code(&body), "bad_request");
    }

    #[tokio::test]
    async fn unknown_paths_and_methods_are_not_found() {
        for path in ["/v1/", "/v2/echo", "/v1/echo/extra", "/v1/missing"] {
            let (status, body) = send(Call::post(path)).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
            assert_eq!(error_code(&body), "unknown_method");
        }
    }

    #[tokio::test]
    async fn malformed_or_non_object_body_is_bad_request() {
        for body in [b"{".to_vec(), b"[1]".to_vec(), b"true".to_vec()] {
            let mut call = Call::post("/v1/echo");
            call.body = Some(body);
            let (status, body) = send(call).await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
            assert_eq!(error_code(&body), "bad_request");
        }
    }

    #[tokio::test]
    async fn oversized_body_is_bad_request() {
        let mut call = Call::post("/v1/echo");
        let mut body = b"{\"x\":\"".to_vec();
        body.resize(MAX_REQUEST_BODY_BYTES + 16, b'a');
        body.extend_from_slice(b"\"}");
        call.body = Some(body);
        let (status, body) = send(call).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error_code(&body), "bad_request");
    }

    #[tokio::test]
    async fn dispatcher_errors_keep_code_and_message() {
        let (status, body) = send(Call::post("/v1/fail")).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(body, json!({"error": {"code": "failed", "message": "设备不在线"}}));
    }

    #[test]
    fn constant_time_eq_compares_whole_values() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"abcd"));
        assert!(!constant_time_eq(b"", b"a"));
    }
}
