//! Tunnel REST, node transport, and ordinary TLS 1.3 + HTTP/1.1 helpers.
//! Business protocols own signaling, authentication values, retry policy, and recovery.

mod error;
#[cfg(test)]
mod interop_tests;
mod node;
mod rest;
mod signature;
mod tls_http;

pub use error::{NodeClose, NodeRejection, TunnelError, TunnelIoError};
pub use node::{NodeConnector, TunnelCloser, TunnelStream};
pub use rest::{
    AllocateTunnelRequest, DeviceKeySynchronizer, TunnelAllocation, TunnelAvailability,
    TunnelRestClient, TunnelRestConfig, TunnelTicket,
};
pub use signature::{DeviceRequestSigner, DeviceSignatureHeaders};
pub use tls_http::{
    connect_http1, serve_http1, TunnelHttpClient, TunnelHttpRequest, TunnelHttpResponse,
    TunnelHttpServerConfig, TunnelHttpServerRequest, TunnelHttpServerResponse,
};
