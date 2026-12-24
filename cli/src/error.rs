use colink_control::{ErrorCode, API_VERSION};

pub const EXIT_OTHER: u8 = 1;
pub const EXIT_NOT_RUNNING: u8 = 3;
pub const EXIT_REFUSED: u8 = 4;
pub const EXIT_FAILED: u8 = 5;

#[derive(Debug)]
pub enum CliError {
    /// No discovery file. An app version without command-line control writes none either.
    NoDiscovery,
    /// The discovery file points at a port nobody listens on: the app has exited.
    NotRunning,
    Disabled,
    Incompatible { app: u32 },
    /// The app answered with an error.
    App { code: ErrorCode, message: String },
    /// A transfer ended in a status other than `completed`.
    TransferEnded { id: String, status: String, error: Option<String> },
    /// A remote file request failed before a transfer started.
    RequestFailed { id: String, error: String },
    /// `--timeout` passed before the transfer ended.
    Timeout { id: String, status: String },
    Internal(String),
}

impl CliError {
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::NoDiscovery | Self::NotRunning => EXIT_NOT_RUNNING,
            Self::Disabled
            | Self::App {
                code: ErrorCode::Unauthorized | ErrorCode::Forbidden | ErrorCode::Declined,
                ..
            } => EXIT_REFUSED,
            Self::App { .. }
            | Self::TransferEnded { .. }
            | Self::RequestFailed { .. }
            | Self::Timeout { .. } => EXIT_FAILED,
            Self::Incompatible { .. } | Self::Internal(_) => EXIT_OTHER,
        }
    }

    /// Stable code printed in `--json` mode.
    pub fn code(&self) -> &'static str {
        match self {
            Self::NoDiscovery | Self::NotRunning => "not_running",
            Self::Disabled => "disabled",
            Self::Incompatible { .. } => "incompatible",
            Self::App { code, .. } => match code {
                ErrorCode::Unauthorized => "unauthorized",
                ErrorCode::Forbidden => "forbidden",
                ErrorCode::Declined => "declined",
                ErrorCode::UnknownMethod => "unknown_method",
                ErrorCode::BadRequest => "bad_request",
                ErrorCode::NotFound => "not_found",
                ErrorCode::Failed => "failed",
            },
            Self::TransferEnded { .. } => "transfer_not_completed",
            Self::RequestFailed { .. } => "request_failed",
            Self::Timeout { .. } => "timeout",
            Self::Internal(_) => "internal",
        }
    }

    pub fn message(&self) -> String {
        match self {
            Self::NoDiscovery => "CoLink Desktop is not running, or its version does not support command-line control.".into(),
            Self::NotRunning => "CoLink Desktop is not running.".into(),
            Self::Disabled => "Command-line control is off. Turn on \"Allow command-line control\" in CoLink Desktop settings.".into(),
            Self::Incompatible { app } => format!(
                "CoLink Desktop uses control API version {app}, but this colink supports version {API_VERSION}. Install matching versions."
            ),
            Self::App { message, .. } | Self::Internal(message) => message.clone(),
            Self::TransferEnded { id, status, error } => match error {
                Some(error) => format!("transfer {id} ended as {status}: {error}"),
                None => format!("transfer {id} ended as {status}"),
            },
            Self::RequestFailed { id, error } => format!("remote file request {id} failed: {error}"),
            Self::Timeout { id, status } => {
                format!("timed out waiting for transfer {id}, which is still {status}")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_codes_follow_the_documented_table() {
        let app = |code| CliError::App { code, message: String::new() };
        assert_eq!(CliError::NoDiscovery.exit_code(), 3);
        assert_eq!(CliError::NotRunning.exit_code(), 3);
        assert_eq!(CliError::Disabled.exit_code(), 4);
        assert_eq!(app(ErrorCode::Unauthorized).exit_code(), 4);
        assert_eq!(app(ErrorCode::Forbidden).exit_code(), 4);
        assert_eq!(app(ErrorCode::Declined).exit_code(), 4);
        assert_eq!(app(ErrorCode::Declined).code(), "declined");
        assert_eq!(app(ErrorCode::Failed).exit_code(), 5);
        assert_eq!(app(ErrorCode::BadRequest).exit_code(), 5);
        assert_eq!(app(ErrorCode::UnknownMethod).exit_code(), 5);
        assert_eq!(app(ErrorCode::NotFound).exit_code(), 5);
        let ended = CliError::TransferEnded { id: "f".into(), status: "failed".into(), error: None };
        assert_eq!(ended.exit_code(), 5);
        let req_failed = CliError::RequestFailed { id: "r".into(), error: "nope".into() };
        assert_eq!(req_failed.exit_code(), 5);
        assert_eq!(req_failed.code(), "request_failed");
        assert_eq!(CliError::Timeout { id: "f".into(), status: "sending".into() }.exit_code(), 5);
        assert_eq!(CliError::Incompatible { app: 2 }.exit_code(), 1);
        assert_eq!(CliError::Internal(String::new()).exit_code(), 1);
    }

    #[test]
    fn app_error_codes_match_the_wire_names() {
        for code in [
            ErrorCode::Unauthorized,
            ErrorCode::Forbidden,
            ErrorCode::Declined,
            ErrorCode::UnknownMethod,
            ErrorCode::BadRequest,
            ErrorCode::NotFound,
            ErrorCode::Failed,
        ] {
            let wire = serde_json::to_value(code).unwrap();
            let error = CliError::App { code, message: String::new() };
            assert_eq!(wire, error.code());
        }
    }
}
