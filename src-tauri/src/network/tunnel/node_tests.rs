#![allow(clippy::result_large_err)]

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{mpsc, oneshot},
};
use tokio_tungstenite::{
    accept_async, accept_hdr_async,
    tungstenite::{
        handshake::server::{ErrorResponse, Request, Response},
        http::StatusCode,
        protocol::{frame::coding::CloseCode, CloseFrame},
        Message,
    },
    WebSocketStream,
};

use super::*;

async fn listener_url() -> (TcpListener, String) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let url = format!("ws://{}/tunnel/v1", listener.local_addr().unwrap());
    (listener, url)
}

async fn accept(listener: TcpListener) -> WebSocketStream<TcpStream> {
    let (stream, _) = listener.accept().await.expect("accept");
    accept_async(stream).await.expect("websocket")
}

fn paired() -> Message {
    Message::Text(r#"{"type":"paired"}"#.into())
}

fn close(code: u16) -> Message {
    Message::Close(Some(CloseFrame {
        code: CloseCode::from(code),
        reason: "".into(),
    }))
}

fn tunnel_error(error: &std::io::Error) -> TunnelError {
    error
        .get_ref()
        .and_then(|error| error.downcast_ref::<super::super::error::TunnelIoError>())
        .expect("typed tunnel error")
        .0
        .clone()
}

#[tokio::test]
async fn injected_node_close_uses_real_close_mapping_for_every_code() {
    use crate::developer::*;
    for code in [1000, 1003, 1008, 1009, 4001, 4002, 4003, 4004, 4005, 4006, 4007, 4008, 4009] {
        let (listener, url) = listener_url().await;
        let server = tokio::spawn(async move {
            let mut socket = accept(listener).await;
            socket.send(paired()).await.unwrap();
            let _ = socket.next().await;
        });
        let state = DeveloperState::default();
        state.update_faults(FaultSettings { tunnel: TunnelFaults { node: Some(NodeFault {
            close_code: Some(code), remaining: 1, fired: 0,
        }), ..Default::default() }, ..Default::default() });
        let stream = NodeConnector::new().with_developer(state.clone()).connect(&url, "ticket", true).await.unwrap();
        let error = stream.closer().wait_ended().await;
        assert!(matches!(error, TunnelError::NodeClosed(ref close) if *close == NodeClose::from_code(code)));
        assert_eq!(state.snapshot().faults.tunnel.node.as_ref().unwrap().remaining, 0);
        assert_eq!(state.snapshot().faults.tunnel.node.unwrap().fired, 1);
        server.await.unwrap();
    }
}

#[tokio::test]
async fn injected_connect_failure_is_transport_error_and_reset_passes_through() {
    use crate::developer::*;
    let (listener, url) = listener_url().await;
    let state = DeveloperState::default();
    state.update_faults(FaultSettings { tunnel: TunnelFaults { node: Some(NodeFault {
        close_code: None, remaining: 2, fired: 0,
    }), ..Default::default() }, ..Default::default() });
    let connector = NodeConnector::new().with_developer(state.clone());
    let error = connector.connect(&url, "ticket", true).await.err().unwrap();
    assert!(matches!(error, TunnelError::Transport(_)));
    assert!(error.is_retryable());
    state.reset();
    let server = tokio::spawn(async move {
        let mut socket = accept(listener).await;
        socket.send(paired()).await.unwrap();
        socket.send(Message::Binary(b"data".to_vec().into())).await.unwrap();
    });
    let mut stream = connector.connect(&url, "ticket", true).await.unwrap();
    let mut data = [0; 4];
    stream.read_exact(&mut data).await.unwrap();
    assert_eq!(&data, b"data");
    server.await.unwrap();
}

#[tokio::test]
async fn injected_tunnel_stream_cut_covers_both_directions() {
    use crate::developer::*;
    for writing in [false, true] {
        let (listener, url) = listener_url().await;
        let server = tokio::spawn(async move {
            let mut socket = accept(listener).await;
            socket.send(paired()).await.unwrap();
            if !writing { socket.send(Message::Binary(b"data".to_vec().into())).await.unwrap(); }
            let _ = socket.next().await;
        });
        let state = DeveloperState::default();
        state.update_faults(FaultSettings { tunnel: TunnelFaults { stream: Some(StreamFault {
            after_bytes: Some(4), after_seconds: None, repeat: CutRepeat::EveryAttempt, fired: 0,
        }), ..Default::default() }, ..Default::default() });
        let mut stream = NodeConnector::new().with_developer(state.clone()).connect(&url, "ticket", true).await.unwrap();
        if writing { stream.write_all(b"data").await.unwrap(); }
        let error = tokio::time::timeout(Duration::from_secs(1), stream.closer().wait_ended()).await.unwrap();
        assert!(matches!(error, TunnelError::NodeClosed(NodeClose::Abnormal(1006))));
        assert!(error.is_retryable());
        assert_eq!(state.snapshot().faults.tunnel.stream.unwrap().fired, 1);
        server.await.unwrap();
    }
}

#[tokio::test]
async fn sends_ticket_only_in_authorization_header() {
    let (listener, url) = listener_url().await;
    let (captured_tx, captured_rx) = oneshot::channel();
    let task = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let captured_tx = std::sync::Mutex::new(Some(captured_tx));
        let mut socket = accept_hdr_async(stream, move |request: &Request, response: Response| {
            let authorization = request
                .headers()
                .get("authorization")
                .and_then(|value| value.to_str().ok())
                .map(str::to_string);
            captured_tx
                .lock()
                .unwrap()
                .take()
                .unwrap()
                .send((request.uri().to_string(), authorization))
                .unwrap();
            Ok(response)
        })
        .await
        .unwrap();
        socket.send(paired()).await.unwrap();
        while let Some(message) = socket.next().await {
            if matches!(message, Ok(Message::Close(_))) {
                break;
            }
        }
    });

    let stream = NodeConnector::new()
        .connect(&url, "opaque-ticket", true)
        .await
        .unwrap();
    let (uri, authorization) = captured_rx.await.unwrap();
    assert_eq!(uri, "/tunnel/v1");
    assert_eq!(authorization.as_deref(), Some("Bearer opaque-ticket"));
    stream.closer().close_normal().await.unwrap();
    task.await.unwrap();
}

#[tokio::test]
async fn does_not_expose_or_send_data_before_paired() {
    let (listener, url) = listener_url().await;
    let (upgraded_tx, upgraded_rx) = oneshot::channel();
    let (paired_tx, paired_rx) = oneshot::channel();
    let server = tokio::spawn(async move {
        let mut socket = accept(listener).await;
        upgraded_tx.send(()).unwrap();
        paired_rx.await.unwrap();
        socket.send(paired()).await.unwrap();
        let message = socket.next().await.unwrap().unwrap();
        assert_eq!(message, Message::Binary(b"after-paired".to_vec().into()));
    });
    let connector = NodeConnector::new();
    let client = tokio::spawn(async move { connector.connect(&url, "ticket", true).await });
    upgraded_rx.await.unwrap();
    assert!(!client.is_finished());
    paired_tx.send(()).unwrap();
    let mut stream = client.await.unwrap().unwrap();
    stream.write_all(b"after-paired").await.unwrap();
    stream.flush().await.unwrap();
    server.await.unwrap();
}

#[tokio::test]
async fn rejects_data_before_paired_and_oversized_messages() {
    let (listener, url) = listener_url().await;
    let server = tokio::spawn(async move {
        let mut socket = accept(listener).await;
        socket
            .send(Message::Binary(vec![1_u8].into()))
            .await
            .unwrap();
    });
    assert!(matches!(
        NodeConnector::new().connect(&url, "ticket", true).await,
        Err(TunnelError::NodeProtocol(_))
    ));
    server.await.unwrap();

    let (listener, url) = listener_url().await;
    let server = tokio::spawn(async move {
        let mut socket = accept(listener).await;
        socket.send(paired()).await.unwrap();
        let _ = socket
            .send(Message::Binary(
                vec![0_u8; MAX_INCOMING_MESSAGE_SIZE + 1].into(),
            ))
            .await;
    });
    let mut stream = NodeConnector::new().connect(&url, "ticket", true).await.unwrap();
    let mut byte = [0_u8; 1];
    assert_eq!(
        tunnel_error(&stream.read(&mut byte).await.unwrap_err()),
        TunnelError::NodeClosed(NodeClose::MessageTooBig)
    );
    server.await.unwrap();
}

#[tokio::test]
async fn maps_every_close_code_and_unknown_private_codes() {
    let cases = [
        (1000, NodeClose::Normal),
        (1003, NodeClose::UnsupportedData),
        (1008, NodeClose::PolicyViolation),
        (1009, NodeClose::MessageTooBig),
        (4001, NodeClose::PairingTimeout),
        (4002, NodeClose::PeerClosed),
        (4003, NodeClose::IdleTimeout),
        (4004, NodeClose::MaxDuration),
        (4005, NodeClose::ByteLimit),
        (4006, NodeClose::NodeDraining),
        (4007, NodeClose::Stalled),
        (4008, NodeClose::Replaced),
        (4009, NodeClose::Cancelled),
        (4999, NodeClose::UnknownPrivate(4999)),
    ];
    for (code, expected) in cases {
        let (listener, url) = listener_url().await;
        let server = tokio::spawn(async move {
            let mut socket = accept(listener).await;
            socket.send(paired()).await.unwrap();
            socket.send(close(code)).await.unwrap();
        });
        let mut stream = NodeConnector::new().connect(&url, "ticket", true).await.unwrap();
        let mut byte = [0_u8; 1];
        let result = stream.read(&mut byte).await;
        if expected == NodeClose::Normal {
            assert_eq!(result.unwrap(), 0);
        } else {
            assert_eq!(
                tunnel_error(&result.unwrap_err()),
                TunnelError::NodeClosed(expected)
            );
        }
        assert_eq!(
            stream.closer().wait_ended().await,
            TunnelError::NodeClosed(expected)
        );
        server.await.unwrap();
    }
}

#[tokio::test]
async fn maps_http_upgrade_rejections() {
    let cases = [
        (StatusCode::UNAUTHORIZED, NodeRejection::Unauthorized),
        (StatusCode::CONFLICT, NodeRejection::Conflict),
        (StatusCode::SERVICE_UNAVAILABLE, NodeRejection::Unavailable),
    ];
    for (status, expected) in cases {
        let (listener, url) = listener_url().await;
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let result =
                accept_hdr_async(stream, move |_request: &Request, _response: Response| {
                    let response = Response::builder()
                        .status(status)
                        .body(Some(String::new()))
                        .unwrap();
                    Err::<Response, ErrorResponse>(response)
                })
                .await;
            assert!(result.is_err());
        });
        assert_eq!(
            NodeConnector::new().connect(&url, "ticket", true).await.err(),
            Some(TunnelError::NodeRejected(expected))
        );
        server.await.unwrap();
    }
}

#[tokio::test]
async fn treats_message_boundaries_as_meaningless_and_limits_writes_to_64_kib() {
    let (listener, url) = listener_url().await;
    let outbound = (0..200_003)
        .map(|index| (index % 251) as u8)
        .collect::<Vec<_>>();
    let expected_outbound = outbound.clone();
    let inbound = (0..180_007)
        .map(|index| (index % 241) as u8)
        .collect::<Vec<_>>();
    let expected_inbound = inbound.clone();
    let server = tokio::spawn(async move {
        let mut socket = accept(listener).await;
        socket.send(paired()).await.unwrap();
        for chunk in inbound.chunks(7_919) {
            socket
                .send(Message::Binary(chunk.to_vec().into()))
                .await
                .unwrap();
        }
        let mut received = Vec::new();
        while received.len() < expected_outbound.len() {
            match socket.next().await.unwrap().unwrap() {
                Message::Binary(bytes) => {
                    assert!(bytes.len() <= OUTGOING_MESSAGE_SIZE);
                    received.extend_from_slice(&bytes);
                }
                message => panic!("unexpected message: {message:?}"),
            }
        }
        assert_eq!(received, expected_outbound);
        socket.send(close(1000)).await.unwrap();
    });

    let mut stream = NodeConnector::new().connect(&url, "ticket", true).await.unwrap();
    stream.write_all(&outbound).await.unwrap();
    stream.flush().await.unwrap();
    let mut received = vec![0_u8; expected_inbound.len()];
    for chunk in received.chunks_mut(3_071) {
        stream.read_exact(chunk).await.unwrap();
    }
    assert_eq!(received, expected_inbound);
    server.await.unwrap();
}

#[tokio::test]
async fn transfers_multiple_mebibytes_with_bounded_backpressure() {
    const CLIENT_BYTES: usize = 4 * 1024 * 1024;
    const SERVER_BYTES: usize = 3 * 1024 * 1024;
    let (listener, url) = listener_url().await;
    let server = tokio::spawn(async move {
        let socket = accept(listener).await;
        let (mut writer, mut reader) = socket.split();
        writer.send(paired()).await.unwrap();
        let send = async {
            let chunk = vec![0x5a; 32_771];
            let mut sent = 0;
            while sent < SERVER_BYTES {
                let count = (SERVER_BYTES - sent).min(chunk.len());
                writer
                    .send(Message::Binary(chunk[..count].to_vec().into()))
                    .await
                    .unwrap();
                sent += count;
            }
        };
        let receive = async {
            let mut received = 0;
            while received < CLIENT_BYTES {
                match reader.next().await.unwrap().unwrap() {
                    Message::Binary(bytes) => {
                        assert!(bytes.len() <= OUTGOING_MESSAGE_SIZE);
                        assert!(bytes.iter().all(|byte| *byte == 0xa5));
                        received += bytes.len();
                    }
                    message => panic!("unexpected message: {message:?}"),
                }
            }
            assert_eq!(received, CLIENT_BYTES);
        };
        tokio::join!(send, receive);
        writer.send(close(1000)).await.unwrap();
    });

    let stream = NodeConnector::with_config(Duration::from_secs(5), 1)
        .connect(&url, "ticket", true)
        .await
        .unwrap();
    let closer = stream.closer();
    let (mut reader, mut writer) = tokio::io::split(stream);
    let send = async move {
        let chunk = vec![0xa5; 29_989];
        let mut sent = 0;
        while sent < CLIENT_BYTES {
            let count = (CLIENT_BYTES - sent).min(chunk.len());
            writer.write_all(&chunk[..count]).await.unwrap();
            sent += count;
        }
        writer.flush().await.unwrap();
    };
    let receive = async move {
        let mut received = 0;
        let mut buffer = vec![0_u8; 23_111];
        while received < SERVER_BYTES {
            let count = reader.read(&mut buffer).await.unwrap();
            assert_ne!(count, 0);
            assert!(buffer[..count].iter().all(|byte| *byte == 0x5a));
            received += count;
        }
        assert_eq!(received, SERVER_BYTES);
    };
    tokio::join!(send, receive);
    assert_eq!(
        closer.wait_ended().await,
        TunnelError::NodeClosed(NodeClose::Normal)
    );
    server.await.unwrap();
}

#[tokio::test]
async fn answers_ping_and_closes_with_1000() {
    let (listener, url) = listener_url().await;
    let (events_tx, mut events_rx) = mpsc::unbounded_channel();
    let server = tokio::spawn(async move {
        let mut socket = accept(listener).await;
        socket.send(paired()).await.unwrap();
        socket
            .send(Message::Ping(vec![1, 2, 3].into()))
            .await
            .unwrap();
        while let Some(message) = socket.next().await {
            match message.unwrap() {
                Message::Pong(payload) => {
                    events_tx.send(("pong", payload.to_vec())).unwrap();
                }
                Message::Close(frame) => {
                    events_tx
                        .send((
                            "close",
                            frame
                                .map(|frame| u16::from(frame.code).to_be_bytes().to_vec())
                                .unwrap_or_default(),
                        ))
                        .unwrap();
                    break;
                }
                _ => {}
            }
        }
    });
    let stream = NodeConnector::new().connect(&url, "ticket", true).await.unwrap();
    let (event, payload) = events_rx.recv().await.unwrap();
    assert_eq!((event, payload), ("pong", vec![1, 2, 3]));
    stream.closer().close_normal().await.unwrap();
    let (event, payload) = events_rx.recv().await.unwrap();
    assert_eq!(event, "close");
    assert_eq!(u16::from_be_bytes(payload.try_into().unwrap()), 1000);
    server.await.unwrap();
}

#[tokio::test]
async fn closer_can_close_normally_after_stream_is_dropped() {
    let (listener, url) = listener_url().await;
    let server = tokio::spawn(async move {
        let mut socket = accept(listener).await;
        socket.send(paired()).await.unwrap();
        let message = socket.next().await.unwrap().unwrap();
        assert!(matches!(
            message,
            Message::Close(Some(frame)) if frame.code == CloseCode::Normal
        ));
        socket.flush().await.unwrap();
    });
    let stream = NodeConnector::new().connect(&url, "ticket", true).await.unwrap();
    let closer = stream.closer();
    assert_eq!(closer.control.strong_count(), 2);
    drop(stream);
    closer.close_normal().await.unwrap();
    assert_eq!(
        closer.wait_ended().await,
        TunnelError::NodeClosed(NodeClose::Normal)
    );
    server.await.unwrap();
}

#[tokio::test]
async fn maps_abnormal_disconnect_and_rejects_text_after_pairing() {
    let (listener, url) = listener_url().await;
    let server = tokio::spawn(async move {
        let mut socket = accept(listener).await;
        socket.send(paired()).await.unwrap();
    });
    let mut stream = NodeConnector::new().connect(&url, "ticket", true).await.unwrap();
    let mut byte = [0_u8; 1];
    assert_eq!(
        tunnel_error(&stream.read(&mut byte).await.unwrap_err()),
        TunnelError::NodeClosed(NodeClose::Abnormal(1006))
    );
    server.await.unwrap();

    let (listener, url) = listener_url().await;
    let server = tokio::spawn(async move {
        let mut socket = accept(listener).await;
        socket.send(paired()).await.unwrap();
        socket
            .send(Message::Text("not binary".into()))
            .await
            .unwrap();
    });
    let mut stream = NodeConnector::new().connect(&url, "ticket", true).await.unwrap();
    assert!(matches!(
        tunnel_error(&stream.read(&mut byte).await.unwrap_err()),
        TunnelError::NodeProtocol(_)
    ));
    server.await.unwrap();
}
