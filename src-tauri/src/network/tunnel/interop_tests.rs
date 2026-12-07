use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::{header, Request, Response, StatusCode};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::time::{sleep, Instant};

use super::{
    connect_http1, serve_http1, NodeClose, NodeConnector, TunnelError, TunnelHttpServerConfig,
};
use crate::network::tls::CertificateFingerprint;

const BODY_SIZE: usize = 4 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Fixture {
    node_url: String,
    session_secret: String,
    devices: HashMap<String, FixtureDevice>,
}

#[derive(Deserialize)]
struct FixtureDevice {
    side: String,
    #[serde(rename = "tlsRole")]
    tls_role: String,
    ticket: String,
}

#[tokio::test]
#[ignore]
async fn tunnel_interop() {
    let Some(fixture_path) = std::env::var_os("COLINK_TUNNEL_INTEROP_FIXTURE").map(PathBuf::from)
    else {
        println!("INTEROP SKIP missing=COLINK_TUNNEL_INTEROP_FIXTURE");
        return;
    };
    let Some(device_id) =
        std::env::var_os("COLINK_TUNNEL_INTEROP_DEVICE").and_then(|value| value.into_string().ok())
    else {
        println!("INTEROP SKIP missing=COLINK_TUNNEL_INTEROP_DEVICE");
        return;
    };
    let expected = std::env::var("COLINK_TUNNEL_INTEROP_EXPECT").ok();
    match run_interop(&fixture_path, &device_id, expected.as_deref()).await {
        Ok((side, tls_role, sent, received)) => {
            println!("INTEROP OK side={side} tlsRole={tls_role} sent={sent} received={received}");
        }
        Err((side, tls_role, error)) => {
            println!("INTEROP FAIL side={side} tlsRole={tls_role} error={error}");
            panic!("tunnel interop failed: {error}");
        }
    }
}

async fn run_interop(
    fixture_path: &Path,
    device_id: &str,
    expected: Option<&str>,
) -> Result<(&'static str, &'static str, usize, usize), (&'static str, &'static str, TunnelError)> {
    let fixture_bytes = tokio::fs::read(fixture_path).await.map_err(|error| {
        (
            "unknown",
            "unknown",
            TunnelError::Transport(error.to_string()),
        )
    })?;
    let fixture: Fixture = serde_json::from_slice(&fixture_bytes).map_err(|error| {
        (
            "unknown",
            "unknown",
            TunnelError::InvalidResponse(error.to_string()),
        )
    })?;
    let device = fixture.devices.get(device_id).ok_or_else(|| {
        (
            "unknown",
            "unknown",
            TunnelError::InvalidResponse("interop device is not in the fixture".to_string()),
        )
    })?;
    let side = match device.side.as_str() {
        "requester" => "requester",
        "peer" => "peer",
        _ => {
            return Err((
                "unknown",
                "unknown",
                TunnelError::InvalidResponse("interop fixture has an invalid side".to_string()),
            ))
        }
    };
    let result = match device.tls_role.as_str() {
        "server" => run_server(fixture_path, &fixture, device, expected).await,
        "client" => run_client(fixture_path, &fixture, device, expected).await,
        _ => Err((
            "unknown",
            TunnelError::InvalidResponse("interop fixture has an invalid tlsRole".to_string()),
        )),
    };
    result
        .map(|(tls_role, sent, received)| (side, tls_role, sent, received))
        .map_err(|(tls_role, error)| (side, tls_role, error))
}

async fn run_server(
    fixture_path: &Path,
    fixture: &Fixture,
    device: &FixtureDevice,
    expected: Option<&str>,
) -> Result<(&'static str, usize, usize), (&'static str, TunnelError)> {
    if !matches!(expected, None | Some("fingerprint-mismatch")) {
        return Err((
            "server",
            TunnelError::InvalidResponse("unknown interop expectation".to_string()),
        ));
    }
    let config = TunnelHttpServerConfig::generate_ephemeral().map_err(|error| ("server", error))?;
    write_fingerprint_atomically(fixture_path, &config.certificate_fingerprint())
        .await
        .map_err(|error| ("server", error))?;
    let stream = NodeConnector::new()
        .connect(&fixture.node_url, &device.ticket, true)
        .await
        .map_err(|error| ("server", error))?;
    let closer = stream.closer();
    let session_secret = fixture.session_secret.clone();
    let valid_request = Arc::new(AtomicBool::new(false));
    let request_seen = Arc::new(AtomicBool::new(false));
    let observed = valid_request.clone();
    let observed_request = request_seen.clone();
    let result = serve_http1(stream, config, move |request| {
        let session_secret = session_secret.clone();
        let observed = observed.clone();
        let observed_request = observed_request.clone();
        async move {
            observed_request.store(true, Ordering::SeqCst);
            let authorized = request
                .headers()
                .get(header::AUTHORIZATION)
                .and_then(|value| value.to_str().ok())
                .is_some_and(|value| value == format!("Bearer {session_secret}"));
            if !authorized {
                return Ok(Response::builder()
                    .status(StatusCode::UNAUTHORIZED)
                    .header(header::CONTENT_LENGTH, 0)
                    .header(header::CONNECTION, "close")
                    .body(Full::new(Bytes::new()))
                    .expect("401 response"));
            }
            if request.method() != hyper::Method::POST || request.uri().path() != "/interop" {
                return Ok(Response::builder()
                    .status(StatusCode::NOT_FOUND)
                    .header(header::CONTENT_LENGTH, 0)
                    .header(header::CONNECTION, "close")
                    .body(Full::new(Bytes::new()))
                    .expect("404 response"));
            }
            let body = request
                .into_body()
                .collect()
                .await
                .map_err(|error| TunnelError::Http(error.to_string()))?
                .to_bytes();
            if body.len() != BODY_SIZE
                || body
                    .iter()
                    .enumerate()
                    .any(|(index, byte)| *byte != (index % 251) as u8)
            {
                return Err(TunnelError::Http(
                    "interop request body does not match the required pattern".to_string(),
                ));
            }
            observed.store(true, Ordering::SeqCst);
            let received_hash = format!("{:x}", Sha256::digest(&body));
            let response = (0..BODY_SIZE)
                .map(|index| (index % 241) as u8)
                .collect::<Vec<_>>();
            Ok(Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_LENGTH, response.len())
                .header("X-Received-Sha256", received_hash)
                .header(header::CONNECTION, "close")
                .body(Full::new(Bytes::from(response)))
                .expect("interop response"))
        }
    })
    .await;
    if expected == Some("fingerprint-mismatch") {
        if request_seen.load(Ordering::SeqCst) {
            return Err((
                "server",
                TunnelError::Http(
                    "HTTP request was sent after the fingerprint mismatch".to_string(),
                ),
            ));
        }
        if result.is_ok() {
            return Err((
                "server",
                TunnelError::Tls("mismatched fingerprint unexpectedly succeeded".to_string()),
            ));
        }
        return match closer.wait_ended().await {
            TunnelError::NodeClosed(NodeClose::Normal) => Ok(("server", 0, 0)),
            error => Err(("server", error)),
        };
    }
    let stream = result.map_err(|error| ("server", error))?;
    if !valid_request.load(Ordering::SeqCst) {
        return Err((
            "server",
            TunnelError::Http("interop request was not accepted".to_string()),
        ));
    }
    match closer.wait_ended().await {
        TunnelError::NodeClosed(NodeClose::Normal) => {
            drop(stream);
            Ok(("server", BODY_SIZE, BODY_SIZE))
        }
        error => Err(("server", error)),
    }
}

async fn run_client(
    fixture_path: &Path,
    fixture: &Fixture,
    device: &FixtureDevice,
    expected: Option<&str>,
) -> Result<(&'static str, usize, usize), (&'static str, TunnelError)> {
    let mut fingerprint = wait_for_fingerprint(fixture_path)
        .await
        .map_err(|error| ("client", error))?;
    let expect_mismatch = expected == Some("fingerprint-mismatch");
    if expect_mismatch {
        let mut bytes = fingerprint.into_bytes();
        bytes[0] = if bytes[0] == b'0' { b'1' } else { b'0' };
        fingerprint = String::from_utf8(bytes).expect("hex fingerprint");
    } else if expected.is_some() {
        return Err((
            "client",
            TunnelError::InvalidResponse("unknown interop expectation".to_string()),
        ));
    }
    let stream = NodeConnector::new()
        .connect(&fixture.node_url, &device.ticket, true)
        .await
        .map_err(|error| ("client", error))?;
    let closer = stream.closer();
    let mut client = match connect_http1(stream, &fingerprint).await {
        Ok(_client) if expect_mismatch => {
            return Err((
                "client",
                TunnelError::Tls("wrong fingerprint unexpectedly succeeded".to_string()),
            ));
        }
        Ok(client) => client,
        Err(TunnelError::CertificatePinMismatch) if expect_mismatch => {
            closer
                .close_normal()
                .await
                .map_err(|error| ("client", error))?;
            match closer.wait_ended().await {
                TunnelError::NodeClosed(NodeClose::Normal) => return Ok(("client", 0, 0)),
                error => return Err(("client", error)),
            }
        }
        Err(error) => return Err(("client", error)),
    };
    let body = (0..BODY_SIZE)
        .map(|index| (index % 251) as u8)
        .collect::<Vec<_>>();
    let body_hash = format!("{:x}", Sha256::digest(&body));
    let response = client
        .request(
            Request::builder()
                .method("POST")
                .uri("/interop")
                .header(
                    header::AUTHORIZATION,
                    format!("Bearer {}", fixture.session_secret),
                )
                .header(header::CONTENT_LENGTH, body.len())
                .header(header::CONNECTION, "close")
                .body(Full::new(Bytes::from(body)))
                .expect("interop request"),
        )
        .await
        .map_err(|error| ("client", error))?;
    if response.status() != StatusCode::OK {
        return Err((
            "client",
            TunnelError::Http(format!("interop returned {}", response.status())),
        ));
    }
    if response
        .headers()
        .get("X-Received-Sha256")
        .and_then(|value| value.to_str().ok())
        != Some(body_hash.as_str())
    {
        return Err((
            "client",
            TunnelError::Http("interop response hash does not match".to_string()),
        ));
    }
    let response = response
        .into_body()
        .collect()
        .await
        .map_err(|error| ("client", TunnelError::Http(error.to_string())))?
        .to_bytes();
    if response.len() != BODY_SIZE
        || response
            .iter()
            .enumerate()
            .any(|(index, byte)| *byte != (index % 241) as u8)
    {
        return Err((
            "client",
            TunnelError::Http("interop response body is invalid".to_string()),
        ));
    }
    let stream = client.finish().await.map_err(|error| ("client", error))?;
    closer
        .close_normal()
        .await
        .map_err(|error| ("client", error))?;
    match closer.wait_ended().await {
        TunnelError::NodeClosed(NodeClose::Normal) => {}
        error => return Err(("client", error)),
    }
    drop(stream);
    Ok(("client", BODY_SIZE, BODY_SIZE))
}

fn fingerprint_path(fixture_path: &Path) -> PathBuf {
    PathBuf::from(format!("{}.fingerprint", fixture_path.display()))
}

async fn write_fingerprint_atomically(
    fixture_path: &Path,
    fingerprint: &str,
) -> Result<(), TunnelError> {
    let destination = fingerprint_path(fixture_path);
    let temporary = PathBuf::from(format!(
        "{}.tmp.{}",
        destination.display(),
        std::process::id()
    ));
    for path in [&destination, &temporary] {
        match tokio::fs::remove_file(path).await {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(TunnelError::Transport(error.to_string())),
        }
    }
    tokio::fs::write(&temporary, fingerprint)
        .await
        .map_err(|error| TunnelError::Transport(error.to_string()))?;
    tokio::fs::rename(&temporary, &destination)
        .await
        .map_err(|error| TunnelError::Transport(error.to_string()))
}

async fn wait_for_fingerprint(fixture_path: &Path) -> Result<String, TunnelError> {
    let path = fingerprint_path(fixture_path);
    let fixture_modified = tokio::fs::metadata(fixture_path)
        .await
        .and_then(|metadata| metadata.modified())
        .map_err(|error| TunnelError::Transport(error.to_string()))?;
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        match tokio::fs::metadata(&path).await {
            Ok(metadata)
                if metadata
                    .modified()
                    .map_err(|error| TunnelError::Transport(error.to_string()))?
                    >= fixture_modified =>
            {
                let fingerprint = tokio::fs::read_to_string(&path)
                    .await
                    .map_err(|error| TunnelError::Transport(error.to_string()))?;
                let fingerprint = fingerprint.trim();
                CertificateFingerprint::parse_lower_hex(fingerprint)
                    .map_err(|_| TunnelError::InvalidCertificateFingerprint)?;
                return Ok(fingerprint.to_string());
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(TunnelError::Transport(error.to_string())),
        }
        if Instant::now() >= deadline {
            return Err(TunnelError::Timeout);
        }
        sleep(Duration::from_millis(100)).await;
    }
}
