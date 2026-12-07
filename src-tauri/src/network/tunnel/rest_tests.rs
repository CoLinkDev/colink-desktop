use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

use async_trait::async_trait;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::Mutex,
};
use uuid::Uuid;

use super::*;
use crate::{
    crypto::keys::generate_key_pair,
    developer::{
        DeveloperState, FaultSettings, TunnelRestFault, TunnelRestFaultError, TunnelRestOperation,
    },
};

struct RawRequest {
    request_line: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

async fn read_request(stream: &mut TcpStream) -> RawRequest {
    let mut bytes = Vec::new();
    let header_end = loop {
        if let Some(end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            break end + 4;
        }
        let mut buffer = [0_u8; 1024];
        let read = stream.read(&mut buffer).await.expect("read request");
        assert_ne!(read, 0, "request ended before headers");
        bytes.extend_from_slice(&buffer[..read]);
    };
    let headers_text = String::from_utf8(bytes[..header_end].to_vec()).expect("headers utf8");
    let mut lines = headers_text.split("\r\n");
    let request_line = lines.next().expect("request line").to_string();
    let headers = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.to_ascii_lowercase(), value.trim().to_string()))
        .collect::<HashMap<_, _>>();
    let content_length = headers
        .get("content-length")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);
    while bytes.len() - header_end < content_length {
        let mut buffer = [0_u8; 1024];
        let read = stream.read(&mut buffer).await.expect("read body");
        assert_ne!(read, 0, "request ended before body");
        bytes.extend_from_slice(&buffer[..read]);
    }
    RawRequest {
        request_line,
        headers,
        body: bytes[header_end..header_end + content_length].to_vec(),
    }
}

async fn write_response(stream: &mut TcpStream, status: u16, body: &str) {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        410 => "Gone",
        429 => "Too Many Requests",
        503 => "Service Unavailable",
        _ => "Error",
    };
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream
        .write_all(response.as_bytes())
        .await
        .expect("write response");
}

async fn single_response(
    status: u16,
    body: String,
) -> (String, tokio::task::JoinHandle<RawRequest>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let base_url = format!("http://{}", listener.local_addr().expect("address"));
    let task = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        let request = read_request(&mut stream).await;
        write_response(&mut stream, status, &body).await;
        request
    });
    (base_url, task)
}

fn signer() -> DeviceRequestSigner {
    let pair = generate_key_pair().unwrap();
    DeviceRequestSigner::new(
        "550e8400-e29b-41d4-a716-446655440000",
        "660e8400-e29b-41d4-a716-446655440001",
        &pair.public_key,
        &pair.private_key,
    )
    .unwrap()
}

fn client(base_url: &str) -> TunnelRestClient {
    TunnelRestClient::new(base_url, "access", signer()).unwrap()
}

fn assert_signed(request: &RawRequest) {
    assert_eq!(
        request.headers.get("authorization").unwrap(),
        "Bearer access"
    );
    for name in [
        "colink-device-id",
        "colink-timestamp",
        "colink-nonce",
        "colink-key-id",
        "colink-signature",
    ] {
        assert!(request.headers.contains_key(name), "missing {name}");
    }
    assert!(!request.headers.contains_key("content-encoding"));
}

fn developer_with_tunnel_fault(error: TunnelRestFaultError, remaining: u32) -> DeveloperState {
    let developer = DeveloperState::default();
    developer.update_faults(FaultSettings {
        tunnel: crate::developer::TunnelFaults { rest: Some(TunnelRestFault {
            operation: TunnelRestOperation::Availability,
            error,
            remaining,
            fired: 0,
        }), ..Default::default() },
        ..FaultSettings::default()
    });
    developer
}

#[tokio::test]
async fn injected_key_sync_error_uses_corrective_retry() {
    let (base_url, task) = single_response(
        200,
        r#"{"code":0,"data":{"available":true},"message":"ok"}"#.to_string(),
    )
    .await;
    let synchronizer = Arc::new(TestKeySynchronizer::default());
    let developer = developer_with_tunnel_fault(TunnelRestFaultError::Code2021, 1);
    let rest = client(&base_url)
        .with_key_synchronizer(synchronizer.clone())
        .with_developer(developer.clone());

    assert!(rest.availability().await.unwrap().available);
    assert_eq!(synchronizer.0.load(Ordering::SeqCst), 1);
    assert_eq!(developer.snapshot().faults.tunnel.rest.unwrap().remaining, 0);
    task.await.unwrap();
}

#[tokio::test]
async fn injected_key_sync_error_is_bounded_to_one_corrective_retry() {
    let synchronizer = Arc::new(TestKeySynchronizer::default());
    let developer = developer_with_tunnel_fault(TunnelRestFaultError::Code2021, 2);
    let error = client("http://127.0.0.1:9")
        .with_key_synchronizer(synchronizer.clone())
        .with_developer(developer)
        .availability()
        .await;

    assert_eq!(error, Err(TunnelError::DeviceKeyOutOfSync));
    assert!(!error.unwrap_err().is_retryable());
    assert_eq!(synchronizer.0.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn injected_timestamp_error_retries_without_skewing_clock() {
    let (base_url, task) = single_response(
        200,
        r#"{"code":0,"data":{"available":true},"message":"ok"}"#.to_string(),
    )
    .await;
    let offset = Arc::new(std::sync::atomic::AtomicI64::new(0));
    let developer = developer_with_tunnel_fault(TunnelRestFaultError::Code2022, 1);
    let rest = client(&base_url)
        .with_timestamp_offset(offset.clone())
        .with_developer(developer);

    assert!(rest.availability().await.unwrap().available);
    assert!(offset.load(Ordering::SeqCst).abs() < 5_000);
    task.await.unwrap();
}

#[tokio::test]
async fn maps_every_tunnel_and_signature_error_code() {
    let expected = [
        (2020, TunnelError::InvalidDeviceSignature),
        (2021, TunnelError::DeviceKeyOutOfSync),
        (7001, TunnelError::TunnelUnavailable),
        (7003, TunnelError::InvalidPeer),
        (7004, TunnelError::TunnelNotFound),
        (7005, TunnelError::TicketExchangeClosed),
        (7006, TunnelError::TunnelNodeUnavailable),
        (7007, TunnelError::TunnelQuotaExceeded),
        (7008, TunnelError::RequestIdConflict),
        (7009, TunnelError::TunnelAlreadyPaired),
    ];
    for (code, expected) in expected {
        let body = format!(r#"{{"code":{code},"data":null,"message":"error"}}"#);
        let (base_url, task) = single_response(400, body).await;
        assert_eq!(client(&base_url).availability().await, Err(expected));
        assert_signed(&task.await.unwrap());
    }
}

#[tokio::test]
async fn maps_shared_endpoint_error_codes_and_unknown_envelopes() {
    let cases = [
        (1030, TunnelError::Unauthorized),
        (2010, TunnelError::DeviceNotFound),
        (3001, TunnelError::RateLimited),
        (4001, TunnelError::InvalidRequest),
    ];
    for (code, expected) in cases {
        let body = format!(r#"{{"code":{code},"data":null,"message":"error"}}"#);
        let (base_url, task) = single_response(400, body).await;
        assert_eq!(client(&base_url).availability().await, Err(expected));
        task.await.unwrap();
    }

    let body = r#"{"code":9000000000,"data":null,"message":"future"}"#.to_string();
    let (base_url, task) = single_response(418, body).await;
    assert!(matches!(
        client(&base_url).availability().await,
        Err(TunnelError::Protocol {
            code: 9000000000,
            status: 418,
            ..
        })
    ));
    task.await.unwrap();
}

#[tokio::test]
async fn detects_unsupported_only_for_plain_404_or_405() {
    for status in [404, 405] {
        let (base_url, task) = single_response(status, "not a CoLink envelope".to_string()).await;
        assert_eq!(
            client(&base_url).availability().await,
            Err(TunnelError::Unsupported)
        );
        task.await.unwrap();
    }

    let body = r#"{"code":7004,"data":null,"message":"missing"}"#.to_string();
    let (base_url, task) = single_response(404, body).await;
    assert_eq!(
        client(&base_url).availability().await,
        Err(TunnelError::TunnelNotFound)
    );
    task.await.unwrap();
}

#[tokio::test]
async fn four_endpoints_are_signed_and_do_not_send_device_id() {
    let peer_id = Uuid::new_v4();

    let (base_url, task) = single_response(
        200,
        r#"{"code":0,"data":{"available":true},"message":"ok"}"#.to_string(),
    )
    .await;
    client(&base_url).availability().await.unwrap();
    let request = task.await.unwrap();
    assert_eq!(
        request.request_line,
        "GET /api/v1/tunnels/availability HTTP/1.1"
    );
    assert_signed(&request);
    assert!(request.body.is_empty());

    let tunnel_id = Uuid::new_v4();
    let response = format!(
        r#"{{"code":0,"data":{{"tunnelId":"{tunnel_id}","nodeUrl":"ws://127.0.0.1:9/tunnel/v1","ticket":"opaque","ticketExpiresInMs":30000,"exchangeExpiresInMs":120000}},"message":"ok"}}"#
    );
    let (base_url, task) = single_response(200, response).await;
    client(&base_url)
        .allocate(&AllocateTunnelRequest::new(peer_id))
        .await
        .unwrap();
    let request = task.await.unwrap();
    assert_eq!(request.request_line, "POST /api/v1/tunnels HTTP/1.1");
    assert_signed(&request);
    let body: Value = serde_json::from_slice(&request.body).unwrap();
    assert!(body.get("deviceId").is_none());
    assert_eq!(body["peerDeviceId"], peer_id.to_string());

    let response = format!(
        r#"{{"code":0,"data":{{"tunnelId":"{tunnel_id}","nodeUrl":"ws://127.0.0.1:9/tunnel/v1","ticket":"opaque","ticketExpiresInMs":30000,"exchangeExpiresInMs":75000}},"message":"ok"}}"#
    );
    let (base_url, task) = single_response(200, response).await;
    client(&base_url).ticket(tunnel_id).await.unwrap();
    let request = task.await.unwrap();
    assert_eq!(
        request.request_line,
        format!("POST /api/v1/tunnels/{tunnel_id}/tickets HTTP/1.1")
    );
    assert_signed(&request);
    assert!(request.body.is_empty());

    let (base_url, task) =
        single_response(200, r#"{"code":0,"data":null,"message":"ok"}"#.to_string()).await;
    client(&base_url).cancel(tunnel_id).await.unwrap();
    let request = task.await.unwrap();
    assert_eq!(
        request.request_line,
        format!("DELETE /api/v1/tunnels/{tunnel_id} HTTP/1.1")
    );
    assert_signed(&request);
    assert!(request.body.is_empty());
}

#[tokio::test]
async fn allocation_transport_retry_reuses_body_but_refreshes_signature() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    let captured = Arc::new(Mutex::new(Vec::new()));
    let requests = captured.clone();
    let tunnel_id = Uuid::new_v4();
    let task = tokio::spawn(async move {
        for attempt in 0..2 {
            let (mut stream, _) = listener.accept().await.unwrap();
            let request = read_request(&mut stream).await;
            requests.lock().await.push(request);
            if attempt == 0 {
                drop(stream);
            } else {
                let body = format!(
                    r#"{{"code":0,"data":{{"tunnelId":"{tunnel_id}","nodeUrl":"ws://127.0.0.1:9/tunnel/v1","ticket":"opaque","ticketExpiresInMs":30000,"exchangeExpiresInMs":120000}},"message":"ok"}}"#
                );
                write_response(&mut stream, 200, &body).await;
            }
        }
    });

    let allocation = AllocateTunnelRequest::new(Uuid::new_v4());
    TunnelRestClient::with_config(
        &base_url,
        "access",
        signer(),
        TunnelRestConfig {
            request_timeout: Duration::from_secs(2),
            allocation_attempts: 2,
        },
    )
    .unwrap()
    .allocate(&allocation)
    .await
    .unwrap();
    task.await.unwrap();

    let requests = captured.lock().await;
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].body, requests[1].body);
    assert_ne!(
        requests[0].headers["colink-nonce"],
        requests[1].headers["colink-nonce"]
    );
    assert_ne!(
        requests[0].headers["colink-signature"],
        requests[1].headers["colink-signature"]
    );
}

#[derive(Default)]
struct TestKeySynchronizer(AtomicUsize);

#[async_trait]
impl DeviceKeySynchronizer for TestKeySynchronizer {
    async fn synchronize_device_key(&self) -> Result<(), TunnelError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

struct FailingKeySynchronizer;

#[async_trait]
impl DeviceKeySynchronizer for FailingKeySynchronizer {
    async fn synchronize_device_key(&self) -> Result<(), TunnelError> {
        Err(TunnelError::Transport("key sync failed".to_string()))
    }
}

#[tokio::test]
async fn key_sync_failure_stops_without_retrying_the_tunnel_request() {
    let (base_url, task) = single_response(
        409,
        r#"{"code":2021,"data":null,"message":"key"}"#.to_string(),
    )
    .await;
    assert_eq!(
        client(&base_url)
            .with_key_synchronizer(Arc::new(FailingKeySynchronizer))
            .availability()
            .await,
        Err(TunnelError::Transport("key sync failed".to_string()))
    );
    task.await.unwrap();
}

async fn retry_server(
    first_status: u16,
    first_body: &'static str,
) -> (
    String,
    Arc<Mutex<Vec<RawRequest>>>,
    tokio::task::JoinHandle<()>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    let requests = Arc::new(Mutex::new(Vec::new()));
    let captured = requests.clone();
    let task = tokio::spawn(async move {
        for attempt in 0..2 {
            let (mut stream, _) = listener.accept().await.unwrap();
            captured.lock().await.push(read_request(&mut stream).await);
            if attempt == 0 {
                write_response(&mut stream, first_status, first_body).await;
            } else {
                write_response(
                    &mut stream,
                    200,
                    r#"{"code":0,"data":{"available":true},"message":"ok"}"#,
                )
                .await;
            }
        }
    });
    (base_url, requests, task)
}

#[tokio::test]
async fn key_and_timestamp_errors_retry_once_with_fresh_signatures() {
    let (base_url, requests, task) =
        retry_server(409, r#"{"code":2021,"data":null,"message":"key"}"#).await;
    let synchronizer = Arc::new(TestKeySynchronizer::default());
    let rest = client(&base_url).with_key_synchronizer(synchronizer.clone());
    assert!(rest.availability().await.unwrap().available);
    task.await.unwrap();
    assert_eq!(synchronizer.0.load(Ordering::SeqCst), 1);
    assert_fresh_retries(&requests.lock().await);

    let server_time = unix_now_millis().unwrap().saturating_add(600_000);
    let first_body = Box::leak(
        format!(r#"{{"code":2022,"data":{{"serverTimeMs":{server_time}}},"message":"time"}}"#)
            .into_boxed_str(),
    );
    let (base_url, requests, task) = retry_server(400, first_body).await;
    assert!(client(&base_url).availability().await.unwrap().available);
    task.await.unwrap();
    let requests = requests.lock().await;
    assert_fresh_retries(&requests);
    let first = requests[0].headers["colink-timestamp"]
        .parse::<i64>()
        .unwrap();
    let second = requests[1].headers["colink-timestamp"]
        .parse::<i64>()
        .unwrap();
    assert!(second.saturating_sub(first) > 500_000);
}

fn assert_fresh_retries(requests: &[RawRequest]) {
    assert_eq!(requests.len(), 2);
    assert_ne!(
        requests[0].headers["colink-nonce"],
        requests[1].headers["colink-nonce"]
    );
    assert_ne!(
        requests[0].headers["colink-signature"],
        requests[1].headers["colink-signature"]
    );
}

async fn repeated_error_server(
    status: u16,
    body: &'static str,
) -> (String, tokio::task::JoinHandle<Vec<RawRequest>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let mut requests = Vec::new();
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().await.unwrap();
            requests.push(read_request(&mut stream).await);
            write_response(&mut stream, status, body).await;
        }
        requests
    });
    (base_url, task)
}

#[tokio::test]
async fn key_and_timestamp_recovery_are_each_bounded_to_one_retry() {
    let (base_url, task) =
        repeated_error_server(409, r#"{"code":2021,"data":null,"message":"key"}"#).await;
    let synchronizer = Arc::new(TestKeySynchronizer::default());
    let error = client(&base_url)
        .with_key_synchronizer(synchronizer.clone())
        .availability()
        .await;
    assert_eq!(error, Err(TunnelError::DeviceKeyOutOfSync));
    assert_eq!(synchronizer.0.load(Ordering::SeqCst), 1);
    assert_fresh_retries(&task.await.unwrap());

    let (base_url, task) = repeated_error_server(
        400,
        r#"{"code":2022,"data":{"serverTimeMs":1764563400123},"message":"time"}"#,
    )
    .await;
    assert_eq!(
        client(&base_url).availability().await,
        Err(TunnelError::RequestTimestampOutOfRange {
            server_time_ms: 1_764_563_400_123,
        })
    );
    assert_fresh_retries(&task.await.unwrap());
}

#[tokio::test]
async fn timestamp_offset_is_shared_with_client_clones_and_later_requests() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    let server_time = unix_now_millis().unwrap().saturating_add(600_000);
    let task = tokio::spawn(async move {
        let mut requests = Vec::new();
        for attempt in 0..3 {
            let (mut stream, _) = listener.accept().await.unwrap();
            requests.push(read_request(&mut stream).await);
            if attempt == 0 {
                write_response(
                    &mut stream,
                    400,
                    &format!(
                        r#"{{"code":2022,"data":{{"serverTimeMs":{server_time}}},"message":"time"}}"#
                    ),
                )
                .await;
            } else {
                write_response(
                    &mut stream,
                    200,
                    r#"{"code":0,"data":{"available":true},"message":"ok"}"#,
                )
                .await;
            }
        }
        requests
    });

    let rest = client(&base_url);
    let cloned = rest.clone();
    assert!(rest.availability().await.unwrap().available);
    assert!(cloned.availability().await.unwrap().available);
    let requests = task.await.unwrap();
    let timestamps = requests
        .iter()
        .map(|request| request.headers["colink-timestamp"].parse::<i64>().unwrap())
        .collect::<Vec<_>>();
    assert!(timestamps[1].saturating_sub(timestamps[0]) > 500_000);
    assert!(timestamps[2].saturating_sub(timestamps[0]) > 500_000);
}

#[tokio::test]
async fn invalid_signature_is_not_retried() {
    let (base_url, task) = single_response(
        400,
        r#"{"code":2020,"data":null,"message":"invalid"}"#.to_string(),
    )
    .await;
    assert_eq!(
        client(&base_url).availability().await,
        Err(TunnelError::InvalidDeviceSignature)
    );
    task.await.unwrap();
}

#[test]
fn node_url_scheme_follows_rest_base_url_policy() {
    assert!(client("http://server.example").allow_plain_ws());
    assert!(!client("https://server.example").allow_plain_ws());
    assert!(validate_node_url("ws://node.example/tunnel/v1".to_string(), true).is_ok());
    assert!(validate_node_url("wss://node.example/tunnel/v1".to_string(), true).is_ok());
    assert!(validate_node_url("wss://node.example/tunnel/v1".to_string(), false).is_ok());
    assert!(matches!(
        validate_node_url("ws://node.example/tunnel/v1".to_string(), false),
        Err(TunnelError::InvalidResponse(_))
    ));
    for value in [
        "ws://user@node.example/tunnel/v1",
        "ws://node.example/tunnel/v1#fragment",
    ] {
        assert!(matches!(
            validate_node_url(value.to_string(), true),
            Err(TunnelError::InvalidResponse(_))
        ));
    }
}

#[tokio::test]
async fn parses_relative_deadline_milliseconds() {
    let tunnel_id = Uuid::new_v4();
    let body = format!(
        r#"{{"code":0,"data":{{"tunnelId":"{tunnel_id}","nodeUrl":"ws://127.0.0.1:9/tunnel/v1","ticket":"opaque","ticketExpiresInMs":1234,"exchangeExpiresInMs":5678}},"message":"ok"}}"#
    );
    let (base_url, task) = single_response(200, body).await;
    let ticket = client(&base_url).ticket(tunnel_id).await.unwrap();
    assert_eq!(ticket.ticket_expires_in, Duration::from_millis(1_234));
    assert_eq!(ticket.exchange_expires_in, Duration::from_millis(5_678));
    task.await.unwrap();
}
