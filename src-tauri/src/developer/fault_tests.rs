use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[test]
fn transports_match_count_fire_and_reset_independently() {
    let state = DeveloperState::default();
    assert!(!state.consume_send_fault(true, "file.v4.offer"));
    assert!(!state.consume_send_fault(false, "file.v4.offer"));
    assert!(state.consume_node_fault(false).is_none());
    assert!(state.consume_server_fault("/api/v1/auth/refresh").is_none());
    let send = SendFault { prefix: "file.v4.".into(), remaining: 2, fired: 0 };
    state.update_faults(FaultSettings {
        lan: LanFaults { send: Some(send.clone()), ..Default::default() },
        cloud: CloudFaults { send: Some(send) },
        tunnel: TunnelFaults { node: Some(NodeFault { close_code: Some(4007), remaining: 1, fired: 0 }), ..Default::default() },
        server: Some(ServerFault { path_prefix: "/api/v1/".into(), error: ServerFaultError::Http401, remaining: 1, fired: 0 }),
    });
    assert!(!state.consume_send_fault(true, "message.v1.text"));
    assert!(state.consume_send_fault(true, "file.v4.offer"));
    assert!(state.consume_send_fault(true, "file.v4.ready"));
    assert!(!state.consume_send_fault(true, "file.v4.result"));
    assert_eq!(state.snapshot().faults.lan.send.unwrap().fired, 2);
    assert_eq!(state.snapshot().faults.cloud.send.as_ref().unwrap().remaining, 2);
    assert!(state.consume_send_fault(false, "file.v4.offer"));
    assert_eq!(state.snapshot().faults.cloud.send.unwrap().fired, 1);
    assert!(state.consume_node_fault(false).is_none());
    assert_eq!(state.consume_node_fault(true), Some(Some(4007)));
    assert!(state.consume_node_fault(true).is_none());
    assert_eq!(state.snapshot().faults.tunnel.node.unwrap().fired, 1);
    assert!(state.consume_server_fault("/api/v1/tunnels/availability").is_none());
    assert!(state.consume_server_fault("/outside").is_none());
    assert_eq!(state.consume_server_fault("/api/v1/auth/refresh"), Some(ServerFaultError::Http401));
    assert!(state.consume_server_fault("/api/v1/devices").is_none());
    assert_eq!(state.snapshot().faults.server.unwrap().fired, 1);
    state.reset();
    assert_eq!(state.snapshot().faults, FaultSettings::default());
    assert!(!state.faults_active());
}

#[tokio::test]
async fn lan_http_wrapper_cuts_reads_and_writes_and_once_allows_retry() {
    for write in [false, true] {
        let state = DeveloperState::default();
        state.update_faults(FaultSettings { lan: LanFaults {
            stream: Some(StreamFault { after_bytes: Some(4), after_seconds: None, repeat: CutRepeat::Once, fired: 0 }),
            ..Default::default()
        }, ..Default::default() });
        let (local, mut peer) = tokio::io::duplex(64);
        let mut local = FaultIo::new(local, state.data_controller(DataRouteKind::Lan));
        let error = if write {
            local.write_all(b"test").await.unwrap();
            local.flush().await.unwrap_err()
        } else {
            peer.write_all(b"test").await.unwrap();
            local.read_exact(&mut [0; 4]).await.unwrap_err()
        };
        assert_eq!(error.kind(), std::io::ErrorKind::ConnectionReset);
        assert_eq!(state.snapshot().faults.lan.stream.unwrap().fired, 1);
        let (local, mut peer) = tokio::io::duplex(64);
        let mut local = FaultIo::new(local, state.data_controller(DataRouteKind::Lan));
        local.write_all(b"retry").await.unwrap();
        local.flush().await.unwrap();
        let mut bytes = [0; 5];
        peer.read_exact(&mut bytes).await.unwrap();
        assert_eq!(&bytes, b"retry");
    }
}

#[tokio::test]
async fn disabled_http_wrapper_is_bidirectional_passthrough() {
    let state = DeveloperState::default();
    let (local, mut peer) = tokio::io::duplex(64);
    let mut local = FaultIo::new(local, state.data_controller(DataRouteKind::Lan));
    local.write_all(b"out").await.unwrap();
    peer.read_exact(&mut [0; 3]).await.unwrap();
    peer.write_all(b"in").await.unwrap();
    let mut bytes = [0; 2];
    local.read_exact(&mut bytes).await.unwrap();
    assert_eq!(&bytes, b"in");
}

#[tokio::test]
async fn reset_releases_inflight_bandwidth_wait() {
    let state = DeveloperState::default();
    state.update_faults(FaultSettings { lan: LanFaults { bandwidth_kbps: 1, ..Default::default() }, ..Default::default() });
    let controller = state.data_controller(DataRouteKind::Lan);
    controller.consume(1024 * 1024).await.unwrap();
    let pending = tokio::spawn(async move { controller.consume(1).await });
    tokio::task::yield_now().await;
    state.reset();
    tokio::time::timeout(Duration::from_millis(100), pending).await.unwrap().unwrap().unwrap();
}

#[test]
fn tunnel_cancel_fault_has_same_classification_and_count() {
    let state = DeveloperState::default();
    state.update_faults(FaultSettings { tunnel: TunnelFaults { rest: Some(TunnelRestFault {
        operation: TunnelRestOperation::Cancel, error: TunnelRestFaultError::Code7006, remaining: 1, fired: 0,
    }), ..Default::default() }, ..Default::default() });
    assert!(state.consume_tunnel_fault(TunnelRestOperation::Allocate).is_none());
    assert!(matches!(state.consume_tunnel_fault(TunnelRestOperation::Cancel), Some(TunnelError::TunnelNodeUnavailable)));
    assert!(state.consume_tunnel_fault(TunnelRestOperation::Cancel).is_none());
    assert_eq!(state.snapshot().faults.tunnel.rest.unwrap().fired, 1);
}
