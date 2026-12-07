use serde::{Deserialize, Serialize};

use super::{CutRepeat, TunnelRestFaultError, TunnelRestOperation};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FaultSettings {
    pub lan: LanFaults,
    pub cloud: CloudFaults,
    pub tunnel: TunnelFaults,
    pub server: Option<ServerFault>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanFaults {
    pub send: Option<SendFault>,
    pub stream: Option<StreamFault>,
    pub bandwidth_kbps: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudFaults {
    pub send: Option<SendFault>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TunnelFaults {
    pub rest: Option<TunnelRestFault>,
    pub node: Option<NodeFault>,
    pub stream: Option<StreamFault>,
    pub bandwidth_kbps: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendFault {
    pub prefix: String,
    pub remaining: u32,
    pub fired: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamFault {
    pub after_bytes: Option<u64>,
    pub after_seconds: Option<u64>,
    pub repeat: CutRepeat,
    pub fired: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TunnelRestFault {
    pub operation: TunnelRestOperation,
    pub error: TunnelRestFaultError,
    pub remaining: u32,
    pub fired: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeFault {
    // None injects a connect failure; Some closes the paired stream.
    pub close_code: Option<u16>,
    pub remaining: u32,
    pub fired: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ServerFaultError {
    Http401,
    Http503,
    Timeout,
    InvalidResponse,
    Code(i32),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerFault {
    pub path_prefix: String,
    pub error: ServerFaultError,
    pub remaining: u32,
    pub fired: u64,
}
