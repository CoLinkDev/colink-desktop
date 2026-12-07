use std::{
    pin::Pin,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    task::{Context, Poll},
};

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::{header, Request, Response, StatusCode};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio_rustls::TlsAcceptor;

use super::*;

const FOUR_MIB: usize = 4 * 1024 * 1024;

struct FlushOnly<T>(T);

impl<T: AsyncRead + Unpin> AsyncRead for FlushOnly<T> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.0).poll_read(context, buffer)
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for FlushOnly<T> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(context, buffer)
    }

    fn poll_flush(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(context)
    }

    fn poll_shutdown(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(context)
    }
}

fn request_body() -> Vec<u8> {
    (0..FOUR_MIB).map(|index| (index % 251) as u8).collect()
}

fn response_body() -> Vec<u8> {
    (0..FOUR_MIB).map(|index| (index % 241) as u8).collect()
}

#[tokio::test]
async fn pinned_tls_http1_transfers_four_mib_in_both_directions_with_backpressure() {
    let config = TunnelHttpServerConfig::generate_ephemeral().unwrap();
    let fingerprint = config.certificate_fingerprint();
    let (client_stream, server_stream) = tokio::io::duplex(32 * 1024);
    let (client_stream, server_stream) = (FlushOnly(client_stream), FlushOnly(server_stream));
    let expected_request = request_body();
    let sent_request = expected_request.clone();
    let expected_response = response_body();
    let sent_response = expected_response.clone();
    let server = tokio::spawn(serve_http1(server_stream, config, move |request| {
        let expected_request = expected_request.clone();
        let sent_response = sent_response.clone();
        async move {
            assert_eq!(request.method(), hyper::Method::POST);
            assert_eq!(request.uri().path(), "/interop");
            assert_eq!(
                request.headers().get(header::AUTHORIZATION).unwrap(),
                "Bearer shared-secret"
            );
            let body = request
                .into_body()
                .collect()
                .await
                .map_err(|error| TunnelError::Http(error.to_string()))?
                .to_bytes();
            assert_eq!(body.as_ref(), expected_request);
            Ok(Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_LENGTH, sent_response.len())
                .header(header::CONNECTION, "close")
                .body(Full::new(Bytes::from(sent_response)))
                .unwrap())
        }
    }));

    let mut client = connect_http1(client_stream, &fingerprint).await.unwrap();
    let request = Request::builder()
        .method("POST")
        .uri("/interop")
        .header(header::AUTHORIZATION, "Bearer shared-secret")
        .header(header::CONTENT_LENGTH, sent_request.len())
        .header(header::CONNECTION, "close")
        .body(Full::new(Bytes::from(sent_request)))
        .unwrap();
    let response = client.request(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(body.as_ref(), expected_response);
    let client_stream = client.finish().await.unwrap();
    let server_stream = server.await.unwrap().unwrap();
    drop((client_stream, server_stream));
}

#[tokio::test]
async fn test_service_rejects_missing_and_wrong_bearer_with_401() {
    for authorization in [None, Some("Bearer wrong")] {
        let config = TunnelHttpServerConfig::generate_ephemeral().unwrap();
        let fingerprint = config.certificate_fingerprint();
        let (client_stream, server_stream) = tokio::io::duplex(8 * 1024);
        let (client_stream, server_stream) = (FlushOnly(client_stream), FlushOnly(server_stream));
        let server = tokio::spawn(serve_http1(server_stream, config, |request| async move {
            let authorized = request
                .headers()
                .get(header::AUTHORIZATION)
                .is_some_and(|value| value == "Bearer expected");
            Ok(Response::builder()
                .status(if authorized {
                    StatusCode::OK
                } else {
                    StatusCode::UNAUTHORIZED
                })
                .header(header::CONTENT_LENGTH, 0)
                .header(header::CONNECTION, "close")
                .body(Full::new(Bytes::new()))
                .unwrap())
        }));
        let mut client = connect_http1(client_stream, &fingerprint).await.unwrap();
        let mut request = Request::builder()
            .method("POST")
            .uri("/interop")
            .header(header::CONTENT_LENGTH, 0)
            .header(header::CONNECTION, "close");
        if let Some(authorization) = authorization {
            request = request.header(header::AUTHORIZATION, authorization);
        }
        let response = client
            .request(request.body(Full::new(Bytes::new())).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert!(response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .is_empty());
        let client_stream = client.finish().await.unwrap();
        let server_stream = server.await.unwrap().unwrap();
        drop((client_stream, server_stream));
    }
}

#[tokio::test]
async fn wrong_fingerprint_fails_before_any_http_request() {
    let config = TunnelHttpServerConfig::generate_ephemeral().unwrap();
    let mut fingerprint = config.certificate_fingerprint().into_bytes();
    fingerprint[0] = if fingerprint[0] == b'0' { b'1' } else { b'0' };
    let fingerprint = String::from_utf8(fingerprint).unwrap();
    let requests = Arc::new(AtomicUsize::new(0));
    let observed = requests.clone();
    let (client_stream, server_stream) = tokio::io::duplex(8 * 1024);
    let (client_stream, server_stream) = (FlushOnly(client_stream), FlushOnly(server_stream));
    let server = tokio::spawn(serve_http1(server_stream, config, move |_request| {
        observed.fetch_add(1, Ordering::SeqCst);
        async move { Ok(Response::new(Full::new(Bytes::new()))) }
    }));
    assert_eq!(
        connect_http1(client_stream, &fingerprint).await.err(),
        Some(TunnelError::CertificatePinMismatch)
    );
    assert_eq!(requests.load(Ordering::SeqCst), 0);
    assert!(server.await.unwrap().is_err());
}

#[tokio::test]
async fn truncated_tls_stream_is_an_error_not_success() {
    let config = TunnelHttpServerConfig::generate_ephemeral().unwrap();
    let fingerprint = config.certificate_fingerprint();
    let tls_config = config.tls.clone();
    let (client_stream, server_stream) = tokio::io::duplex(8 * 1024);
    let (client_stream, server_stream) = (FlushOnly(client_stream), FlushOnly(server_stream));
    let server = tokio::spawn(async move {
        let mut tls = TlsAcceptor::from(tls_config)
            .accept(server_stream)
            .await
            .unwrap();
        let mut request = Vec::new();
        let mut byte = [0_u8; 1];
        while !request.ends_with(b"\r\n\r\n") {
            tls.read_exact(&mut byte).await.unwrap();
            request.push(byte[0]);
        }
        tls.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: keep-alive\r\n\r\nok")
            .await
            .unwrap();
        tls.flush().await.unwrap();
        let (stream, _) = tls.into_inner();
        drop(stream);
    });

    let mut client = connect_http1(client_stream, &fingerprint).await.unwrap();
    let response = client
        .request(
            Request::builder()
                .method("GET")
                .uri("/truncated")
                .body(Full::new(Bytes::new()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.into_body().collect().await.unwrap().to_bytes(),
        "ok"
    );
    assert!(matches!(
        client.finish().await,
        Err(TunnelError::TlsTruncated)
    ));
    server.await.unwrap();
}
