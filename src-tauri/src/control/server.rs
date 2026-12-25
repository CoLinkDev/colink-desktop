//! HTTP layer of the local control service: request checks, routing, and JSON envelopes.
//! Method handling is behind [`Dispatch`] so the checks can be tested without the app.

use std::{convert::Infallible, sync::Arc};

use async_trait::async_trait;
use bytes::Bytes;
use colink_control::{ErrorBody, ErrorCode, ErrorResponse, API_PATH_PREFIX, MAX_REQUEST_BODY_BYTES};
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    body::Incoming,
    header::{
        HeaderName, HeaderValue, ACCESS_CONTROL_ALLOW_HEADERS, ACCESS_CONTROL_ALLOW_METHODS,
        ACCESS_CONTROL_ALLOW_ORIGIN, ACCESS_CONTROL_MAX_AGE, AUTHORIZATION, CONTENT_TYPE, HOST,
        ORIGIN, VARY,
    },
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CallContext {
    pub peer_loopback: bool,
}

#[async_trait]
pub(crate) trait Dispatch: Send + Sync + 'static {
    /// Runs `method` with `params`, which is always a JSON object.
    async fn call(&self, method: &str, params: Value, ctx: CallContext) -> Result<Value, ControlError>;
}

pub(crate) struct Context {
    pub token: String,
    pub port: u16,
    /// Accept requests from web pages (they carry `Origin`) and answer CORS preflights.
    pub allow_browser: bool,
    /// Accept any `Host`, so other devices can call through this device's network address.
    pub allow_remote: bool,
    pub dispatcher: Arc<dyn Dispatch>,
}

enum Reply {
    Result(Value),
    Preflight,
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
            let (stream, peer_loopback) = match accepted {
                Ok((stream, addr)) => (stream, addr.ip().is_loopback()),
                Err(error) => {
                    tracing::debug!(%error, "control service accept failed");
                    tokio::select! {
                        _ = cancel.cancelled() => break,
                        _ = tokio::time::sleep(std::time::Duration::from_millis(100)) => {}
                    }
                    continue;
                }
            };
            let context = context.clone();
            let cancel = cancel.clone();
            tokio::spawn(async move {
                tokio::select! {
                    _ = cancel.cancelled() => {}
                    result = serve_connection(stream, context, CallContext { peer_loopback }) => {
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

pub(crate) async fn serve_connection<S>(
    stream: S,
    context: Arc<Context>,
    call_context: CallContext,
) -> hyper::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    hyper::server::conn::http1::Builder::new()
        .serve_connection(
            TokioIo::new(stream),
            service_fn(move |request| {
                let context = context.clone();
                async move { Ok::<_, Infallible>(handle(&context, request, call_context).await) }
            }),
        )
        .await
}

async fn handle(
    context: &Context,
    request: Request<Incoming>,
    call_context: CallContext,
) -> Response<Full<Bytes>> {
    let origin = request.headers().get(ORIGIN).cloned();
    let mut response = match route(context, request, call_context).await {
        Ok(Reply::Result(result)) => json_response(StatusCode::OK, &result),
        Ok(Reply::Preflight) => preflight_response(),
        Err(error) => error_response(error),
    };
    if let (true, Some(origin)) = (context.allow_browser, origin) {
        let headers = response.headers_mut();
        headers.insert(ACCESS_CONTROL_ALLOW_ORIGIN, origin);
        headers.insert(VARY, HeaderValue::from_static("Origin"));
    }
    response
}

async fn route(
    context: &Context,
    request: Request<Incoming>,
    call_context: CallContext,
) -> Result<Reply, ControlError> {
    let headers = request.headers();
    if !context.allow_remote {
        check_host(headers, context.port)?;
    }
    // Browsers attach Origin to cross-origin requests; command-line clients do not.
    let from_browser = headers.contains_key(ORIGIN);
    if from_browser && !context.allow_browser {
        return Err(ControlError::new(
            ErrorCode::Forbidden,
            "requests from web pages are turned off in CoLink Desktop settings",
        ));
    }
    // Preflights never carry credentials, so they are answered before the token check.
    if from_browser && request.method() == Method::OPTIONS {
        return Ok(Reply::Preflight);
    }
    check_token(headers, &context.token)?;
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
    context
        .dispatcher
        .call(&method, params, call_context)
        .await
        .map(Reply::Result)
}

/// A DNS-rebinding page reaches 127.0.0.1 under its own host name; other devices use
/// this device's network address.
fn check_host(headers: &HeaderMap, port: u16) -> Result<(), ControlError> {
    let host = headers.get(HOST).and_then(|value| value.to_str().ok()).unwrap_or_default();
    let allowed = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    if allowed.iter().any(|candidate| candidate.eq_ignore_ascii_case(host)) {
        return Ok(());
    }
    Err(ControlError::new(
        ErrorCode::Forbidden,
        "access through addresses other than 127.0.0.1 and localhost is turned off in CoLink Desktop settings",
    ))
}

fn check_token(headers: &HeaderMap, token: &str) -> Result<(), ControlError> {
    let presented = headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .unwrap_or_default();
    if !constant_time_eq(presented.as_bytes(), token.as_bytes()) {
        return Err(ControlError::new(ErrorCode::Unauthorized, "missing or invalid token"));
    }
    Ok(())
}

fn preflight_response() -> Response<Full<Bytes>> {
    let mut response = Response::new(Full::new(Bytes::new()));
    *response.status_mut() = StatusCode::NO_CONTENT;
    let headers = response.headers_mut();
    headers.insert(ACCESS_CONTROL_ALLOW_METHODS, HeaderValue::from_static("POST"));
    headers.insert(
        ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static("Authorization, Content-Type"),
    );
    headers.insert(ACCESS_CONTROL_MAX_AGE, HeaderValue::from_static("600"));
    // Chromium asks public pages for this before they may reach a loopback address.
    headers.insert(
        HeaderName::from_static("access-control-allow-private-network"),
        HeaderValue::from_static("true"),
    );
    response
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
        .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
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
        async fn call(
            &self,
            method: &str,
            params: Value,
            ctx: CallContext,
        ) -> Result<Value, ControlError> {
            match method {
                "echo" => Ok(json!({"method": method, "params": params, "loopback": ctx.peer_loopback})),
                "loopback_only" => {
                    if !ctx.peer_loopback {
                        return Err(ControlError::new(
                            ErrorCode::Forbidden,
                            "sign-in is only accepted from this computer",
                        ));
                    }
                    Ok(json!({"ok": true}))
                }
                "fail" => Err(ControlError::new(ErrorCode::Failed, "设备不在线")),
                _ => Err(ControlError::new(ErrorCode::UnknownMethod, "unknown")),
            }
        }
    }

    struct Call {
        method: Method,
        path: &'static str,
        host: String,
        token: Option<&'static str>,
        origin: Option<&'static str>,
        body: Option<Vec<u8>>,
        allow_browser: bool,
        allow_remote: bool,
        peer_loopback: bool,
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
                allow_browser: false,
                allow_remote: false,
                peer_loopback: true,
            }
        }
    }

    struct Reply {
        status: StatusCode,
        headers: HeaderMap,
        body: Value,
    }

    async fn send(call: Call) -> Reply {
        let context = Arc::new(Context {
            token: TOKEN.to_string(),
            port: PORT,
            allow_browser: call.allow_browser,
            allow_remote: call.allow_remote,
            dispatcher: Arc::new(Echo),
        });
        let (client, server) = tokio::io::duplex(4 * 1024 * 1024);
        let serving = tokio::spawn(serve_connection(
            server,
            context,
            CallContext { peer_loopback: call.peer_loopback },
        ));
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
        let headers = response.headers().clone();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        drop(sender);
        connection.await.unwrap().unwrap();
        serving.await.unwrap().unwrap();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            assert_eq!(headers[CONTENT_TYPE], "application/json");
            serde_json::from_slice(&bytes).unwrap()
        };
        Reply { status, headers, body }
    }

    fn error_code(reply: &Reply) -> &str {
        reply.body["error"]["code"].as_str().unwrap()
    }

    #[tokio::test]
    async fn authorized_call_without_body_gets_empty_params() {
        let reply = send(Call::post("/v1/echo")).await;
        assert_eq!(reply.status, StatusCode::OK);
        assert_eq!(reply.body, json!({"method": "echo", "params": {}, "loopback": true}));
        assert!(!reply.headers.contains_key(ACCESS_CONTROL_ALLOW_ORIGIN));
    }

    #[tokio::test]
    async fn peer_loopback_context_is_passed_to_dispatcher() {
        let ok_reply = send(Call::post("/v1/loopback_only")).await;
        assert_eq!(ok_reply.status, StatusCode::OK);

        let mut remote = Call::post("/v1/loopback_only");
        remote.allow_remote = true;
        remote.peer_loopback = false;
        let denied = send(remote).await;
        assert_eq!(denied.status, StatusCode::FORBIDDEN);
        assert_eq!(error_code(&denied), "forbidden");
    }

    #[tokio::test]
    async fn authorized_call_passes_json_params() {
        let mut call = Call::post("/v1/echo");
        call.body = Some(br#"{"refresh":true}"#.to_vec());
        let reply = send(call).await;
        assert_eq!(reply.status, StatusCode::OK);
        assert_eq!(reply.body["params"], json!({"refresh": true}));
    }

    #[tokio::test]
    async fn localhost_host_is_accepted() {
        let mut call = Call::post("/v1/echo");
        call.host = format!("localhost:{PORT}");
        assert_eq!(send(call).await.status, StatusCode::OK);
    }

    #[tokio::test]
    async fn missing_or_wrong_token_is_unauthorized() {
        for token in [None, Some("wrong-token"), Some("test-toke")] {
            let mut call = Call::post("/v1/echo");
            call.token = token;
            let reply = send(call).await;
            assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
            assert_eq!(error_code(&reply), "unauthorized");
        }
    }

    #[tokio::test]
    async fn browser_origin_is_forbidden_by_default_even_with_token() {
        let mut call = Call::post("/v1/echo");
        call.origin = Some("https://evil.example");
        let reply = send(call).await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN);
        assert_eq!(error_code(&reply), "forbidden");
        assert!(!reply.headers.contains_key(ACCESS_CONTROL_ALLOW_ORIGIN));
    }

    #[tokio::test]
    async fn browser_preflight_is_forbidden_by_default() {
        let mut call = Call::post("/v1/echo");
        call.method = Method::OPTIONS;
        call.token = None;
        call.origin = Some("https://app.example");
        assert_eq!(send(call).await.status, StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn allowed_browser_gets_preflight_and_cors_headers() {
        let mut preflight = Call::post("/v1/echo");
        preflight.method = Method::OPTIONS;
        preflight.token = None;
        preflight.origin = Some("https://app.example");
        preflight.allow_browser = true;
        let reply = send(preflight).await;
        assert_eq!(reply.status, StatusCode::NO_CONTENT);
        assert_eq!(reply.headers[ACCESS_CONTROL_ALLOW_ORIGIN], "https://app.example");
        assert_eq!(reply.headers[ACCESS_CONTROL_ALLOW_METHODS], "POST");
        assert_eq!(reply.headers[ACCESS_CONTROL_ALLOW_HEADERS], "Authorization, Content-Type");
        assert_eq!(reply.headers["access-control-allow-private-network"], "true");

        let mut call = Call::post("/v1/echo");
        call.origin = Some("https://app.example");
        call.allow_browser = true;
        let reply = send(call).await;
        assert_eq!(reply.status, StatusCode::OK);
        assert_eq!(reply.headers[ACCESS_CONTROL_ALLOW_ORIGIN], "https://app.example");
        assert_eq!(reply.headers[VARY], "Origin");
    }

    #[tokio::test]
    async fn allowed_browser_still_needs_token_and_can_read_the_error() {
        let mut call = Call::post("/v1/echo");
        call.origin = Some("https://app.example");
        call.allow_browser = true;
        call.token = None;
        let reply = send(call).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
        assert_eq!(reply.headers[ACCESS_CONTROL_ALLOW_ORIGIN], "https://app.example");
    }

    #[tokio::test]
    async fn allowed_browser_still_needs_loopback_host_unless_remote_is_allowed() {
        let mut call = Call::post("/v1/echo");
        call.origin = Some("http://rebind.example");
        call.host = format!("rebind.example:{PORT}");
        call.allow_browser = true;
        assert_eq!(send(call).await.status, StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn foreign_host_or_wrong_port_is_forbidden_by_default() {
        for host in ["192.168.1.20:41234".to_string(), "127.0.0.1:1".to_string(), String::new()] {
            let mut call = Call::post("/v1/echo");
            call.host = host;
            let reply = send(call).await;
            assert_eq!(reply.status, StatusCode::FORBIDDEN);
            assert_eq!(error_code(&reply), "forbidden");
        }
    }

    #[tokio::test]
    async fn allowed_remote_accepts_any_host_but_still_needs_token() {
        let mut call = Call::post("/v1/echo");
        call.host = "192.168.1.20:41234".to_string();
        call.allow_remote = true;
        assert_eq!(send(call).await.status, StatusCode::OK);

        let mut call = Call::post("/v1/echo");
        call.host = "192.168.1.20:41234".to_string();
        call.allow_remote = true;
        call.token = Some("wrong");
        assert_eq!(send(call).await.status, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn allowed_remote_does_not_allow_browsers() {
        let mut call = Call::post("/v1/echo");
        call.allow_remote = true;
        call.origin = Some("https://app.example");
        assert_eq!(send(call).await.status, StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn checks_run_before_routing() {
        let mut call = Call::post("/v1/does-not-exist");
        call.token = None;
        assert_eq!(send(call).await.status, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn non_post_is_bad_request() {
        for method in [Method::GET, Method::OPTIONS] {
            let mut call = Call::post("/v1/echo");
            call.method = method;
            let reply = send(call).await;
            assert_eq!(reply.status, StatusCode::BAD_REQUEST);
            assert_eq!(error_code(&reply), "bad_request");
        }
    }

    #[tokio::test]
    async fn unknown_paths_and_methods_are_not_found() {
        for path in ["/v1/", "/v2/echo", "/v1/echo/extra", "/v1/missing"] {
            let reply = send(Call::post(path)).await;
            assert_eq!(reply.status, StatusCode::NOT_FOUND, "{path}");
            assert_eq!(error_code(&reply), "unknown_method");
        }
    }

    #[tokio::test]
    async fn malformed_or_non_object_body_is_bad_request() {
        for body in [b"{".to_vec(), b"[1]".to_vec(), b"true".to_vec()] {
            let mut call = Call::post("/v1/echo");
            call.body = Some(body);
            let reply = send(call).await;
            assert_eq!(reply.status, StatusCode::BAD_REQUEST);
            assert_eq!(error_code(&reply), "bad_request");
        }
    }

    #[tokio::test]
    async fn oversized_body_is_bad_request() {
        let mut call = Call::post("/v1/echo");
        let mut body = b"{\"x\":\"".to_vec();
        body.resize(MAX_REQUEST_BODY_BYTES + 16, b'a');
        body.extend_from_slice(b"\"}");
        call.body = Some(body);
        let reply = send(call).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST);
        assert_eq!(error_code(&reply), "bad_request");
    }

    #[tokio::test]
    async fn dispatcher_errors_keep_code_and_message() {
        let reply = send(Call::post("/v1/fail")).await;
        assert_eq!(reply.status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(reply.body, json!({"error": {"code": "failed", "message": "设备不在线"}}));
    }

    #[test]
    fn constant_time_eq_compares_whole_values() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"abcd"));
        assert!(!constant_time_eq(b"", b"a"));
    }
}
