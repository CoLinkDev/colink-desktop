use std::{future::Future, pin::Pin, task::{Context, Poll}};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use super::DataPlaneController;

type Gate = Pin<Box<dyn Future<Output = std::io::Result<()>> + Send>>;

/// HTTP transport wrapper; independent of the feature using the connection.
/// Read bytes are withheld until the gate passes; write failures are reported
/// by the next write/flush, just as a buffered socket reports connection loss.
pub struct FaultIo<S> {
    inner: S,
    controller: DataPlaneController,
    read_gate: Option<Gate>,
    write_gate: Option<Gate>,
    read_bytes: Vec<u8>,
}

impl<S> FaultIo<S> {
    pub fn new(inner: S, controller: DataPlaneController) -> Self {
        Self { inner, controller, read_gate: None, write_gate: None, read_bytes: Vec::new() }
    }

    fn gate(&self, bytes: usize) -> Gate {
        let controller = self.controller.clone();
        Box::pin(async move { controller.consume(bytes).await })
    }
}

fn poll_gate(gate: &mut Option<Gate>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
    if let Some(future) = gate {
        match future.as_mut().poll(cx) {
            Poll::Pending => return Poll::Pending,
            Poll::Ready(result) => { *gate = None; result?; }
        }
    }
    Poll::Ready(Ok(()))
}

impl<S: AsyncRead + Unpin> AsyncRead for FaultIo<S> {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, output: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        let this = self.get_mut();
        if output.remaining() == 0 { return Poll::Ready(Ok(())); }
        std::task::ready!(poll_gate(&mut this.read_gate, cx))?;
        if !this.read_bytes.is_empty() {
            let count = output.remaining().min(this.read_bytes.len());
            output.put_slice(&this.read_bytes[..count]);
            this.read_bytes.drain(..count);
            return Poll::Ready(Ok(()));
        }
        if !this.controller.state.faults_active() {
            return Pin::new(&mut this.inner).poll_read(cx, output);
        }
        let mut bytes = vec![0; output.remaining().min(64 * 1024)];
        let mut input = ReadBuf::new(&mut bytes);
        std::task::ready!(Pin::new(&mut this.inner).poll_read(cx, &mut input))?;
        let count = input.filled().len();
        bytes.truncate(count);
        this.read_bytes = bytes;
        this.read_gate = Some(this.gate(count));
        std::task::ready!(poll_gate(&mut this.read_gate, cx))?;
        output.put_slice(&this.read_bytes);
        this.read_bytes.clear();
        Poll::Ready(Ok(()))
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for FaultIo<S> {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, bytes: &[u8]) -> Poll<std::io::Result<usize>> {
        let this = self.get_mut();
        std::task::ready!(poll_gate(&mut this.write_gate, cx))?;
        let count = std::task::ready!(Pin::new(&mut this.inner).poll_write(cx, bytes))?;
        if this.controller.state.faults_active() { this.write_gate = Some(this.gate(count)); }
        Poll::Ready(Ok(count))
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        let this = self.get_mut();
        std::task::ready!(poll_gate(&mut this.write_gate, cx))?;
        Pin::new(&mut this.inner).poll_flush(cx)
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        let this = self.get_mut();
        std::task::ready!(poll_gate(&mut this.write_gate, cx))?;
        Pin::new(&mut this.inner).poll_shutdown(cx)
    }
}
