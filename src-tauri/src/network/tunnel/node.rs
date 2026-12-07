use std::{
    future::Future,
    pin::Pin,
    task::{Context, Poll},
    time::Duration,
};

use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::TcpStream,
    sync::{mpsc, oneshot, watch},
    time::timeout,
};
use tokio_tungstenite::{
    connect_async_tls_with_config,
    tungstenite::{
        client::IntoClientRequest,
        http::{header::AUTHORIZATION, HeaderValue, StatusCode},
        protocol::{frame::coding::CloseCode, CloseFrame, WebSocketConfig},
        Error as WebSocketError, Message,
    },
    MaybeTlsStream, WebSocketStream,
};
use tokio_util::sync::PollSender;

use super::{
    error::{io_error, NodeClose, NodeRejection, TunnelError},
    rest::validate_node_url,
};

const MAX_INCOMING_MESSAGE_SIZE: usize = 1024 * 1024;
const OUTGOING_MESSAGE_SIZE: usize = 64 * 1024;

#[derive(Debug, Clone)]
pub struct NodeConnector {
    developer: crate::developer::DeveloperState,
    connect_timeout: Duration,
    channel_capacity: usize,
}

impl NodeConnector {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_config(connect_timeout: Duration, channel_capacity: usize) -> Self {
        Self {
            developer: crate::developer::DeveloperState::default(),
            connect_timeout,
            channel_capacity: channel_capacity.max(1),
        }
    }

    pub fn with_developer(mut self, developer: crate::developer::DeveloperState) -> Self {
        self.developer = developer;
        self
    }

    pub async fn connect(
        &self,
        node_url: &str,
        ticket: &str,
        allow_plain_ws: bool,
    ) -> Result<TunnelStream, TunnelError> {
        let started = std::time::Instant::now();
        let result = self.connect_inner(node_url, ticket, allow_plain_ws).await;
        if let Err(error) = &result {
            if crate::developer::traffic_enabled() {
                crate::developer::record_traffic(crate::developer::TrafficEvent {
                    created_at: crate::models::unix_now_millis(),
                    direction: "out".into(),
                    category: "tunnel".into(),
                    route: Some("tunnel".into()),
                    kind: "tunnel node connect".into(),
                    status: node_status(error),
                    duration_ms: started.elapsed().as_millis() as i64,
                    detail: serde_json::json!({"error": error.to_string()}).to_string(),
                    ..Default::default()
                });
            }
        }
        result
    }

    async fn connect_inner(
        &self,
        node_url: &str,
        ticket: &str,
        allow_plain_ws: bool,
    ) -> Result<TunnelStream, TunnelError> {
        validate_node_url(node_url.to_string(), allow_plain_ws)?;
        if self.developer.consume_node_fault(false).is_some() {
            return Err(map_connect_error(WebSocketError::Io(std::io::Error::new(
                std::io::ErrorKind::ConnectionRefused, "developer node connect fault",
            ))));
        }
        let mut request = node_url
            .into_client_request()
            .map_err(|error| TunnelError::InvalidResponse(error.to_string()))?;
        let mut authorization = HeaderValue::from_str(&format!("Bearer {ticket}"))
            .map_err(|_| TunnelError::InvalidResponse("invalid tunnel ticket".to_string()))?;
        authorization.set_sensitive(true);
        request.headers_mut().insert(AUTHORIZATION, authorization);
        let websocket_config = WebSocketConfig::default()
            .write_buffer_size(OUTGOING_MESSAGE_SIZE)
            .max_write_buffer_size(MAX_INCOMING_MESSAGE_SIZE + OUTGOING_MESSAGE_SIZE)
            .max_message_size(Some(MAX_INCOMING_MESSAGE_SIZE))
            .max_frame_size(Some(MAX_INCOMING_MESSAGE_SIZE));
        let req_headers = crate::developer::traffic_enabled().then(|| {
            crate::developer::headers_to_json(
                request
                    .headers()
                    .iter()
                    .map(|(name, value)| (name.as_str(), value.as_bytes())),
            )
        });
        let (mut websocket, handshake) = timeout(
            self.connect_timeout,
            connect_async_tls_with_config(request, Some(websocket_config), false, None),
        )
        .await
        .map_err(|_| TunnelError::Timeout)?
        .map_err(map_connect_error)?;

        loop {
            let message = websocket
                .next()
                .await
                .ok_or(TunnelError::NodeClosed(NodeClose::Abnormal(1006)))?
                .map_err(map_stream_error)?;
            match message {
                Message::Text(text) if is_paired_message(&text) => {
                    if let Some(req_headers) = req_headers {
                        let resp_headers = crate::developer::headers_to_json(
                            handshake
                                .headers()
                                .iter()
                                .map(|(name, value)| (name.as_str(), value.as_bytes())),
                        );
                        crate::developer::record_traffic(crate::developer::TrafficEvent {
                            created_at: crate::models::unix_now_millis(),
                            direction: "out".into(),
                            category: "tunnel".into(),
                            route: Some("tunnel".into()),
                            kind: "tunnel node connect".into(),
                            status: handshake.status().as_u16().to_string(),
                            detail: crate::developer::http_detail_json(
                                Some(req_headers),
                                Some(resp_headers),
                                None,
                            ),
                            body: Some(text.to_string()),
                            ..Default::default()
                        });
                    }
                    return Ok(spawn_stream(websocket, self.channel_capacity, self.developer.clone()));
                }
                Message::Text(_) => {
                    return Err(TunnelError::NodeProtocol(
                        "unexpected text frame before paired".to_string(),
                    ));
                }
                Message::Binary(_) => {
                    return Err(TunnelError::NodeProtocol(
                        "data frame received before paired".to_string(),
                    ));
                }
                Message::Ping(payload) => websocket
                    .send(Message::Pong(payload))
                    .await
                    .map_err(map_stream_error)?,
                Message::Pong(_) => {}
                Message::Close(frame) => {
                    return Err(TunnelError::NodeClosed(close_kind(
                        frame.as_ref().map(|frame| frame.code),
                    )));
                }
                Message::Frame(_) => {
                    return Err(TunnelError::NodeProtocol(
                        "unexpected raw frame before paired".to_string(),
                    ));
                }
            }
        }
    }
}

impl Default for NodeConnector {
    fn default() -> Self {
        Self {
            developer: crate::developer::DeveloperState::default(),
            connect_timeout: Duration::from_secs(15),
            channel_capacity: 4,
        }
    }
}

#[derive(Debug, Deserialize)]
struct PairedMessage {
    #[serde(rename = "type")]
    message_type: String,
}

fn is_paired_message(text: &str) -> bool {
    serde_json::from_str::<PairedMessage>(text)
        .is_ok_and(|message| message.message_type == "paired")
}

#[derive(Clone)]
pub struct TunnelCloser {
    control: mpsc::UnboundedSender<ControlMessage>,
    terminal: watch::Receiver<Option<TunnelError>>,
    abort: watch::Sender<bool>,
}

impl TunnelCloser {
    pub async fn close_normal(&self) -> Result<(), TunnelError> {
        if matches!(
            self.terminal.borrow().as_ref(),
            Some(TunnelError::NodeClosed(NodeClose::Normal))
        ) {
            return Ok(());
        }
        let (completion, result) = oneshot::channel();
        self.control
            .send(ControlMessage::CloseNormal(completion))
            .map_err(|_| self.terminal_error())?;
        result.await.map_err(|_| self.terminal_error())?
    }

    pub async fn wait_ended(&self) -> TunnelError {
        let mut terminal = self.terminal.clone();
        loop {
            if let Some(error) = terminal.borrow().clone() {
                return error;
            }
            if terminal.changed().await.is_err() {
                return TunnelError::NodeClosed(NodeClose::Abnormal(1006));
            }
        }
    }

    pub fn terminal_error(&self) -> TunnelError {
        self.terminal
            .borrow()
            .clone()
            .unwrap_or(TunnelError::NodeClosed(NodeClose::Abnormal(1006)))
    }
}

enum ControlMessage {
    CloseNormal(oneshot::Sender<Result<(), TunnelError>>),
}

enum OutgoingMessage {
    Data(Vec<u8>),
    Flush(oneshot::Sender<Result<(), TunnelError>>),
}

pub struct TunnelStream {
    incoming: mpsc::Receiver<Result<Vec<u8>, TunnelError>>,
    outgoing: PollSender<OutgoingMessage>,
    current: Vec<u8>,
    current_offset: usize,
    flush: Option<oneshot::Receiver<Result<(), TunnelError>>>,
    traffic_started: Option<std::time::Instant>,
    closer: TunnelCloser,
}

impl TunnelStream {
    pub fn closer(&self) -> TunnelCloser {
        self.closer.clone()
    }

    fn io_error(&self) -> std::io::Error {
        io_error(self.closer.terminal_error())
    }
}

impl Drop for TunnelStream {
    fn drop(&mut self) {
        if let Some(started) = self.traffic_started.take() {
            let terminal = self.closer.terminal.borrow().clone();
            let status = terminal
                .as_ref()
                .map(node_status)
                .unwrap_or_else(|| "aborted".to_string());
            let detail = terminal
                .as_ref()
                .map(|error| serde_json::json!({"error": error.to_string()}).to_string())
                .unwrap_or_else(|| "{}".to_string());
            crate::developer::record_traffic(crate::developer::TrafficEvent {
                created_at: crate::models::unix_now_millis(),
                direction: "in".into(),
                category: "tunnel".into(),
                route: Some("tunnel".into()),
                kind: "tunnel node disconnect".into(),
                status,
                detail,
                duration_ms: started.elapsed().as_millis() as i64,
                ..Default::default()
            });
        }
        if self.closer.control.strong_count() == 1 {
            let _ = self.closer.abort.send(true);
        }
    }
}

impl AsyncRead for TunnelStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        if buffer.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        loop {
            if self.current_offset < self.current.len() {
                let count = (self.current.len() - self.current_offset).min(buffer.remaining());
                let start = self.current_offset;
                let end = start + count;
                buffer.put_slice(&self.current[start..end]);
                self.current_offset = end;
                return Poll::Ready(Ok(()));
            }
            match self.incoming.poll_recv(context) {
                Poll::Ready(Some(Ok(bytes))) => {
                    self.current = bytes;
                    self.current_offset = 0;
                }
                Poll::Ready(Some(Err(error))) => return Poll::Ready(Err(io_error(error))),
                Poll::Ready(None) => {
                    return match self.closer.terminal_error() {
                        TunnelError::NodeClosed(NodeClose::Normal) => Poll::Ready(Ok(())),
                        error => Poll::Ready(Err(io_error(error))),
                    };
                }
                Poll::Pending => return Poll::Pending,
            }
        }
    }
}

impl AsyncWrite for TunnelStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        if buffer.is_empty() {
            return Poll::Ready(Ok(0));
        }
        match self.outgoing.poll_reserve(context) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Err(_)) => Poll::Ready(Err(self.io_error())),
            Poll::Ready(Ok(())) => {
                let count = buffer.len().min(OUTGOING_MESSAGE_SIZE);
                self.outgoing
                    .send_item(OutgoingMessage::Data(buffer[..count].to_vec()))
                    .map_err(|_| self.io_error())?;
                Poll::Ready(Ok(count))
            }
        }
    }

    fn poll_flush(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<std::io::Result<()>> {
        if self.flush.is_none() {
            match self.outgoing.poll_reserve(context) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Err(_)) => return Poll::Ready(Err(self.io_error())),
                Poll::Ready(Ok(())) => {
                    let (completion, result) = oneshot::channel();
                    self.outgoing
                        .send_item(OutgoingMessage::Flush(completion))
                        .map_err(|_| self.io_error())?;
                    self.flush = Some(result);
                }
            }
        }
        let result = match Pin::new(self.flush.as_mut().expect("flush receiver")).poll(context) {
            Poll::Pending => return Poll::Pending,
            Poll::Ready(Ok(result)) => result.map_err(io_error),
            Poll::Ready(Err(_)) => Err(self.io_error()),
        };
        self.flush = None;
        Poll::Ready(result)
    }

    fn poll_shutdown(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        self.poll_flush(context)
    }
}

fn spawn_stream(
    websocket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    channel_capacity: usize,
    developer: crate::developer::DeveloperState,
) -> TunnelStream {
    let (incoming_tx, incoming_rx) = mpsc::channel(channel_capacity);
    let (outgoing_tx, outgoing_rx) = mpsc::channel(channel_capacity);
    let (control_tx, control_rx) = mpsc::unbounded_channel();
    let (terminal_tx, terminal_rx) = watch::channel(None);
    let (abort_tx, abort_rx) = watch::channel(false);
    tokio::spawn(websocket_pump(
        websocket,
        incoming_tx,
        outgoing_rx,
        control_rx,
        terminal_tx,
        abort_rx,
        developer,
    ));
    TunnelStream {
        incoming: incoming_rx,
        outgoing: PollSender::new(outgoing_tx),
        current: Vec::new(),
        current_offset: 0,
        flush: None,
        traffic_started: crate::developer::traffic_enabled().then(std::time::Instant::now),
        closer: TunnelCloser {
            control: control_tx,
            terminal: terminal_rx,
            abort: abort_tx,
        },
    }
}

async fn websocket_pump(
    websocket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    incoming: mpsc::Sender<Result<Vec<u8>, TunnelError>>,
    mut outgoing: mpsc::Receiver<OutgoingMessage>,
    mut control: mpsc::UnboundedReceiver<ControlMessage>,
    terminal: watch::Sender<Option<TunnelError>>,
    mut abort: watch::Receiver<bool>,
    developer: crate::developer::DeveloperState,
) {
    if let Some(Some(code)) = developer.consume_node_fault(true) {
        let _ = terminal.send(Some(TunnelError::NodeClosed(close_kind(Some(CloseCode::from(code))))));
        return;
    }
    let controller = developer.data_controller(crate::developer::DataRouteKind::Tunnel);
    let read_controller = controller.clone();
    let (mut writer, mut reader) = websocket.split();
    let (reader_stop_tx, mut reader_stop_rx) = watch::channel(false);
    let reader_terminal = terminal.clone();
    let read_task = tokio::spawn(async move {
        let error = loop {
            let message = tokio::select! {
                _ = reader_stop_rx.changed() => return,
                message = reader.next() => message,
            };
            match message {
                Some(Ok(Message::Binary(bytes))) => {
                    if read_controller.active() {
                        if let Err(error) = read_controller.consume(bytes.len()).await {
                            break map_stream_error(WebSocketError::Io(error));
                        }
                    }
                    let sent = tokio::select! {
                        _ = reader_stop_rx.changed() => return,
                        sent = incoming.send(Ok(bytes.to_vec())) => sent,
                    };
                    if sent.is_err() {
                        return;
                    }
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                Some(Ok(Message::Close(frame))) => {
                    break TunnelError::NodeClosed(close_kind(
                        frame.as_ref().map(|frame| frame.code),
                    ));
                }
                Some(Ok(Message::Text(_) | Message::Frame(_))) => {
                    break TunnelError::NodeProtocol(
                        "unexpected non-binary frame after paired".to_string(),
                    );
                }
                Some(Err(error)) => break map_stream_error(error),
                None => break TunnelError::NodeClosed(NodeClose::Abnormal(1006)),
            }
        };
        let _ = reader_terminal.send(Some(error));
    });

    let mut flush_pongs = tokio::time::interval(Duration::from_millis(100));
    let mut terminal_rx = terminal.subscribe();
    let mut closing = false;
    let mut outgoing_open = true;
    loop {
        let result = tokio::select! {
            biased;
            changed = abort.changed() => {
                if changed.is_err() || *abort.borrow() {
                    break;
                }
                Ok(())
            }
            changed = terminal_rx.changed() => {
                if changed.is_ok() && terminal_rx.borrow().is_some() {
                    writer.flush().await.map_err(map_stream_error)
                } else {
                    Ok(())
                }
            }
            message = control.recv(), if !closing => match message {
                Some(ControlMessage::CloseNormal(completion)) => {
                    let result = writer.send(Message::Close(Some(CloseFrame {
                        code: CloseCode::Normal,
                        reason: "".into(),
                    }))).await.map_err(map_stream_error);
                    if result.is_ok() {
                        closing = true;
                    }
                    let _ = completion.send(result.clone());
                    result
                }
                None => break,
            },
            message = outgoing.recv(), if !closing && outgoing_open => match message {
                Some(OutgoingMessage::Data(bytes)) => {
                    let gate = if controller.active() { controller.consume(bytes.len()).await } else { Ok(()) };
                    match gate {
                        Ok(()) => writer.send(Message::Binary(bytes.into())).await.map_err(map_stream_error),
                        Err(error) => Err(map_stream_error(WebSocketError::Io(error))),
                    }
                },
                Some(OutgoingMessage::Flush(completion)) => {
                    let result = writer.flush().await.map_err(map_stream_error);
                    let _ = completion.send(result.clone());
                    result
                }
                None => {
                    outgoing_open = false;
                    Ok(())
                }
            },
            _ = flush_pongs.tick(), if !closing => writer.flush().await.map_err(map_stream_error),
        };
        if let Err(error) = result {
            let _ = terminal.send(Some(error));
            break;
        }
        if terminal_rx.borrow().is_some() {
            break;
        }
    }
    if terminal.borrow().is_none() {
        let _ = terminal.send(Some(TunnelError::NodeClosed(NodeClose::Abnormal(1006))));
    }
    let _ = reader_stop_tx.send(true);
    read_task.abort();
    let _ = read_task.await;
}

fn node_status(error: &TunnelError) -> String {
    let code = match error {
        TunnelError::NodeRejected(NodeRejection::Unauthorized) => 401,
        TunnelError::NodeRejected(NodeRejection::Conflict) => 409,
        TunnelError::NodeRejected(NodeRejection::Unavailable) => 503,
        TunnelError::NodeClosed(close) => match close {
            NodeClose::Normal => 1000,
            NodeClose::UnsupportedData => 1003,
            NodeClose::PolicyViolation => 1008,
            NodeClose::MessageTooBig => 1009,
            NodeClose::PairingTimeout => 4001,
            NodeClose::PeerClosed => 4002,
            NodeClose::IdleTimeout => 4003,
            NodeClose::MaxDuration => 4004,
            NodeClose::ByteLimit => 4005,
            NodeClose::NodeDraining => 4006,
            NodeClose::Stalled => 4007,
            NodeClose::Replaced => 4008,
            NodeClose::Cancelled => 4009,
            NodeClose::UnknownPrivate(code) | NodeClose::Abnormal(code) => *code,
        },
        TunnelError::HttpStatus(status) => *status,
        _ => return "failed".to_string(),
    };
    code.to_string()
}

fn map_connect_error(error: WebSocketError) -> TunnelError {
    match error {
        WebSocketError::Http(response) => match response.status() {
            StatusCode::UNAUTHORIZED => TunnelError::NodeRejected(NodeRejection::Unauthorized),
            StatusCode::CONFLICT => TunnelError::NodeRejected(NodeRejection::Conflict),
            StatusCode::SERVICE_UNAVAILABLE => {
                TunnelError::NodeRejected(NodeRejection::Unavailable)
            }
            status => TunnelError::HttpStatus(status.as_u16()),
        },
        WebSocketError::Io(error) if error.kind() == std::io::ErrorKind::TimedOut => {
            TunnelError::Timeout
        }
        error => TunnelError::Transport(error.to_string()),
    }
}

fn map_stream_error(error: WebSocketError) -> TunnelError {
    match error {
        WebSocketError::Capacity(_) => TunnelError::NodeClosed(NodeClose::MessageTooBig),
        WebSocketError::ConnectionClosed
        | WebSocketError::AlreadyClosed
        | WebSocketError::Io(_)
        | WebSocketError::Protocol(_) => TunnelError::NodeClosed(NodeClose::Abnormal(1006)),
        error => TunnelError::Transport(error.to_string()),
    }
}

fn close_kind(code: Option<CloseCode>) -> NodeClose {
    code.map(u16::from)
        .map(NodeClose::from_code)
        .unwrap_or(NodeClose::Abnormal(1006))
}

#[cfg(test)]
#[path = "node_tests.rs"]
mod tests;
