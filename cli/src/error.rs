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
    Internal(String),
}

impl CliError {
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::NoDiscovery | Self::NotRunning => EXIT_NOT_RUNNING,
            Self::Disabled
            | Self::App {
                code: ErrorCode::Unauthorized | ErrorCode::Forbidden,
                ..
            } => EXIT_REFUSED,
            Self::App { .. } => EXIT_FAILED,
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
                ErrorCode::UnknownMethod => "unknown_method",
                ErrorCode::BadRequest => "bad_request",
                ErrorCode::Failed => "failed",
            },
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
        assert_eq!(app(ErrorCode::Failed).exit_code(), 5);
        assert_eq!(app(ErrorCode::BadRequest).exit_code(), 5);
        assert_eq!(app(ErrorCode::UnknownMethod).exit_code(), 5);
        assert_eq!(CliError::Incompatible { app: 2 }.exit_code(), 1);
        assert_eq!(CliError::Internal(String::new()).exit_code(), 1);
    }

    #[test]
    fn app_error_codes_match_the_wire_names() {
        for code in [
            ErrorCode::Unauthorized,
            ErrorCode::Forbidden,
            ErrorCode::UnknownMethod,
            ErrorCode::BadRequest,
            ErrorCode::Failed,
        ] {
            let wire = serde_json::to_value(code).unwrap();
            let error = CliError::App { code, message: String::new() };
            assert_eq!(wire, error.code());
        }
    }
}
