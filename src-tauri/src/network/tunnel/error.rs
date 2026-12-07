use std::{fmt, io};

use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeRejection {
    Unauthorized,
    Conflict,
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeClose {
    Normal,
    UnsupportedData,
    PolicyViolation,
    MessageTooBig,
    PairingTimeout,
    PeerClosed,
    IdleTimeout,
    MaxDuration,
    ByteLimit,
    NodeDraining,
    Stalled,
    Replaced,
    Cancelled,
    UnknownPrivate(u16),
    Abnormal(u16),
}

impl NodeClose {
    pub fn from_code(code: u16) -> Self {
        match code {
            1000 => Self::Normal,
            1003 => Self::UnsupportedData,
            1008 => Self::PolicyViolation,
            1009 => Self::MessageTooBig,
            4001 => Self::PairingTimeout,
            4002 => Self::PeerClosed,
            4003 => Self::IdleTimeout,
            4004 => Self::MaxDuration,
            4005 => Self::ByteLimit,
            4006 => Self::NodeDraining,
            4007 => Self::Stalled,
            4008 => Self::Replaced,
            4009 => Self::Cancelled,
            4000..=4999 => Self::UnknownPrivate(code),
            code => Self::Abnormal(code),
        }
    }
}

#[derive(Debug, Clone, Error, PartialEq, Eq)]
pub enum TunnelError {
    #[error("tunnel capability is unsupported")]
    Unsupported,
    #[error("authentication failed")]
    Unauthorized,
    #[error("request was rate limited")]
    RateLimited,
    #[error("invalid request")]
    InvalidRequest,
    #[error("device was not found")]
    DeviceNotFound,
    #[error("tunnel is unavailable")]
    TunnelUnavailable,
    #[error("peer device is invalid")]
    InvalidPeer,
    #[error("tunnel was not found")]
    TunnelNotFound,
    #[error("ticket exchange is closed")]
    TicketExchangeClosed,
    #[error("tunnel node is unavailable")]
    TunnelNodeUnavailable,
    #[error("tunnel quota was exceeded")]
    TunnelQuotaExceeded,
    #[error("allocation request id conflicts with an earlier request")]
    RequestIdConflict,
    #[error("tunnel is already paired")]
    TunnelAlreadyPaired,
    #[error("device request signature is invalid")]
    InvalidDeviceSignature,
    #[error("device public key is out of sync")]
    DeviceKeyOutOfSync,
    #[error("device request timestamp is out of range")]
    RequestTimestampOutOfRange { server_time_ms: i64 },
    #[error("device request signing failed: {0}")]
    Signing(String),
    #[error("server returned protocol error {code} (HTTP {status})")]
    Protocol {
        code: i64,
        status: u16,
        message: String,
    },
    #[error("server returned HTTP status {0}")]
    HttpStatus(u16),
    #[error("transport failed: {0}")]
    Transport(String),
    #[error("request timed out")]
    Timeout,
    #[error("invalid server response: {0}")]
    InvalidResponse(String),
    #[error("node rejected the connection: {0:?}")]
    NodeRejected(NodeRejection),
    #[error("node closed the connection: {0:?}")]
    NodeClosed(NodeClose),
    #[error("tunnel node protocol violation: {0}")]
    NodeProtocol(String),
    #[error("certificate fingerprint is invalid")]
    InvalidCertificateFingerprint,
    #[error("TLS certificate fingerprint does not match")]
    CertificatePinMismatch,
    #[error("TLS stream was truncated")]
    TlsTruncated,
    #[error("TLS failed: {0}")]
    Tls(String),
    #[error("HTTP/1.1 failed: {0}")]
    Http(String),
}

impl TunnelError {
    pub fn from_protocol(code: i64, status: u16, message: String) -> Self {
        match code {
            1030 | 1020 | 1021 => Self::Unauthorized,
            2010 => Self::DeviceNotFound,
            2020 => Self::InvalidDeviceSignature,
            2021 => Self::DeviceKeyOutOfSync,
            3001 => Self::RateLimited,
            4001 | 4002 => Self::InvalidRequest,
            7001 => Self::TunnelUnavailable,
            7003 => Self::InvalidPeer,
            7004 => Self::TunnelNotFound,
            7005 => Self::TicketExchangeClosed,
            7006 => Self::TunnelNodeUnavailable,
            7007 => Self::TunnelQuotaExceeded,
            7008 => Self::RequestIdConflict,
            7009 => Self::TunnelAlreadyPaired,
            _ => Self::Protocol {
                code,
                status,
                message,
            },
        }
    }

    pub fn is_retryable(&self) -> bool {
        !matches!(
            self,
            Self::Unsupported
                | Self::InvalidPeer
                | Self::RequestIdConflict
                | Self::InvalidDeviceSignature
                | Self::DeviceKeyOutOfSync
                | Self::RequestTimestampOutOfRange { .. }
                | Self::InvalidResponse(_)
        )
    }

    pub fn allocation_retryable(&self) -> bool {
        matches!(self, Self::Transport(_) | Self::Timeout)
    }
}

#[derive(Debug, Clone)]
pub struct TunnelIoError(pub TunnelError);

impl fmt::Display for TunnelIoError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

impl std::error::Error for TunnelIoError {}

pub(crate) fn io_error(error: TunnelError) -> io::Error {
    let kind = match error {
        TunnelError::Timeout => io::ErrorKind::TimedOut,
        TunnelError::NodeClosed(NodeClose::Abnormal(1006)) | TunnelError::TlsTruncated => {
            io::ErrorKind::UnexpectedEof
        }
        _ => io::ErrorKind::Other,
    };
    io::Error::new(kind, TunnelIoError(error))
}

#[cfg(test)]
mod tests {
    use super::TunnelError;

    #[test]
    fn classifies_session_retryability() {
        for error in [
            TunnelError::InvalidResponse("invalid nodeUrl".to_string()),
            TunnelError::Unsupported,
            TunnelError::InvalidPeer,
            TunnelError::RequestIdConflict,
            TunnelError::InvalidDeviceSignature,
            TunnelError::DeviceKeyOutOfSync,
            TunnelError::RequestTimestampOutOfRange { server_time_ms: 0 },
        ] {
            assert!(!error.is_retryable(), "{error:?}");
        }
        for error in [
            TunnelError::Transport("offline".to_string()),
            TunnelError::Timeout,
            TunnelError::HttpStatus(503),
            TunnelError::TunnelUnavailable,
            TunnelError::TicketExchangeClosed,
            TunnelError::TunnelNodeUnavailable,
            TunnelError::NodeProtocol("invalid paired response".to_string()),
        ] {
            assert!(error.is_retryable(), "{error:?}");
        }
    }
}
