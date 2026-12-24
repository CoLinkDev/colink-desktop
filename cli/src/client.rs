//! Finds the running app through its discovery file and calls the local control service.
//! The service always answers with a fixed-length JSON body, so a small HTTP/1.1 client
//! over a loopback socket is enough.

use std::{
    io::{self, Read, Write},
    net::{SocketAddr, TcpStream, ToSocketAddrs},
    path::{Path, PathBuf},
    time::Duration,
};

use colink_control::{
    Discovery, ErrorCode, ErrorResponse, API_PATH_PREFIX, API_VERSION, DEBUG_IDENTIFIER,
    DISCOVERY_FILE_NAME, RELEASE_IDENTIFIER,
};
use serde::{de::DeserializeOwned, Serialize};

use crate::error::CliError;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
/// Refreshing devices probes the local network and the cloud, which can take a while.
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Instance {
    /// The installed app.
    Release,
    /// A development build started with `pnpm tauri:debug-dev`.
    Debug,
}

/// Discovery file of `instance`, or the `COLINK_CONTROL_FILE` override.
pub fn discovery_path(instance: Instance) -> Result<PathBuf, CliError> {
    if let Some(path) = std::env::var_os("COLINK_CONTROL_FILE") {
        return Ok(PathBuf::from(path));
    }
    let identifier = match instance {
        Instance::Release => RELEASE_IDENTIFIER,
        Instance::Debug => DEBUG_IDENTIFIER,
    };
    let data_dir = dirs::data_dir()
        .ok_or_else(|| CliError::Internal("cannot locate the application data directory".into()))?;
    Ok(data_dir.join(identifier).join(DISCOVERY_FILE_NAME))
}

pub struct Client {
    host: String,
    port: u16,
    token: String,
}

/// Address to connect to: `COLINK_CONTROL_HOST`, or loopback. Another address only works
/// while the app allows access from other addresses.
pub fn control_host() -> String {
    std::env::var("COLINK_CONTROL_HOST")
        .ok()
        .map(|host| host.trim().to_string())
        .filter(|host| !host.is_empty())
        .unwrap_or_else(|| "127.0.0.1".to_string())
}

impl Client {
    pub fn connect(discovery_path: &Path, host: String) -> Result<Self, CliError> {
        let bytes = match std::fs::read(discovery_path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(CliError::NoDiscovery);
            }
            Err(error) => {
                return Err(CliError::Internal(format!(
                    "cannot read {}: {error}",
                    discovery_path.display()
                )));
            }
        };
        let discovery: Discovery = serde_json::from_slice(&bytes).map_err(|error| {
            CliError::Internal(format!("cannot parse {}: {error}", discovery_path.display()))
        })?;
        if discovery.api_version != API_VERSION {
            return Err(CliError::Incompatible {
                app: discovery.api_version,
            });
        }
        if !discovery.enabled {
            return Err(CliError::Disabled);
        }
        match (discovery.port, discovery.token) {
            (Some(port), Some(token)) => Ok(Self { host, port, token }),
            _ => Err(CliError::Internal(format!(
                "{} is missing the port or token",
                discovery_path.display()
            ))),
        }
    }

    pub fn call<P: Serialize, R: DeserializeOwned>(&self, method: &str, params: &P) -> Result<R, CliError> {
        let body = serde_json::to_vec(params).map_err(|error| CliError::Internal(error.to_string()))?;
        let (status, response) = self.post(method, &body)?;
        if status == 200 {
            return serde_json::from_slice(&response).map_err(|error| {
                CliError::Internal(format!("unexpected response from CoLink Desktop: {error}"))
            });
        }
        match serde_json::from_slice::<ErrorResponse>(&response) {
            Ok(ErrorResponse { error }) => Err(CliError::App {
                code: error.code,
                message: error.message,
            }),
            Err(_) => Err(CliError::Internal(format!(
                "unexpected response from CoLink Desktop (HTTP {status})"
            ))),
        }
    }

    fn post(&self, method: &str, body: &[u8]) -> Result<(u16, Vec<u8>), CliError> {
        let mut stream = connect(&resolve(&self.host, self.port)?).map_err(|error| {
            match error.kind() {
                // The app wrote the file but is gone: it crashed or was killed.
                io::ErrorKind::ConnectionRefused => CliError::NotRunning,
                _ => CliError::Internal(format!("cannot connect to CoLink Desktop: {error}")),
            }
        })?;
        stream
            .set_read_timeout(Some(RESPONSE_TIMEOUT))
            .map_err(|error| CliError::Internal(error.to_string()))?;
        let head = format!(
            "POST {API_PATH_PREFIX}{method} HTTP/1.1\r\nHost: {host}:{port}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n",
            host = host_header(&self.host),
            port = self.port,
            token = self.token,
            length = body.len(),
        );
        let mut response = Vec::new();
        stream
            .write_all(head.as_bytes())
            .and_then(|()| stream.write_all(body))
            .and_then(|()| stream.read_to_end(&mut response))
            .map_err(|error| match error.kind() {
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => CliError::App {
                    code: ErrorCode::Failed,
                    message: "CoLink Desktop did not respond in time".into(),
                },
                _ => CliError::Internal(format!("connection to CoLink Desktop failed: {error}")),
            })?;
        parse_response(&response)
    }
}

fn resolve(host: &str, port: u16) -> Result<Vec<SocketAddr>, CliError> {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    (bare, port)
        .to_socket_addrs()
        .ok()
        .map(Iterator::collect::<Vec<_>>)
        .filter(|addresses| !addresses.is_empty())
        .ok_or_else(|| CliError::Internal(format!("cannot resolve COLINK_CONTROL_HOST `{host}`")))
}

/// Tries each address in turn: `localhost` resolves to `::1` before `127.0.0.1` on some
/// systems, while the app listens on IPv4.
fn connect(addresses: &[SocketAddr]) -> io::Result<TcpStream> {
    let mut last_error = io::Error::new(io::ErrorKind::AddrNotAvailable, "no address");
    for address in addresses {
        match TcpStream::connect_timeout(address, CONNECT_TIMEOUT) {
            Ok(stream) => return Ok(stream),
            Err(error) => last_error = error,
        }
    }
    Err(last_error)
}

/// IPv6 literals need brackets in a Host header.
fn host_header(host: &str) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_string()
    }
}

/// Splits a complete HTTP/1.1 response into its status code and body.
fn parse_response(response: &[u8]) -> Result<(u16, Vec<u8>), CliError> {
    let malformed = || CliError::Internal("malformed response from CoLink Desktop".into());
    let split = response
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or_else(malformed)?;
    let head = std::str::from_utf8(&response[..split]).map_err(|_| malformed())?;
    let body = &response[split + 4..];
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .and_then(|line| line.split(' ').nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(malformed)?;
    let mut content_length = None;
    let mut chunked = false;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            content_length = Some(value.parse::<usize>().map_err(|_| malformed())?);
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            chunked = value.eq_ignore_ascii_case("chunked");
        }
    }
    let body = if chunked {
        decode_chunked(body).ok_or_else(malformed)?
    } else if let Some(length) = content_length {
        body.get(..length).ok_or_else(malformed)?.to_vec()
    } else {
        body.to_vec()
    };
    Ok((status, body))
}

fn decode_chunked(mut body: &[u8]) -> Option<Vec<u8>> {
    let mut decoded = Vec::new();
    loop {
        let line_end = body.windows(2).position(|window| window == b"\r\n")?;
        let size_text = std::str::from_utf8(&body[..line_end]).ok()?;
        let size = usize::from_str_radix(size_text.split(';').next()?.trim(), 16).ok()?;
        body = &body[line_end + 2..];
        if size == 0 {
            return Some(decoded);
        }
        decoded.extend_from_slice(body.get(..size)?);
        body = body.get(size + 2..)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        net::{Ipv4Addr, TcpListener},
        thread,
    };

    #[test]
    fn ipv6_hosts_get_brackets() {
        assert_eq!(host_header("::1"), "[::1]");
        assert_eq!(host_header("[::1]"), "[::1]");
        assert_eq!(host_header("192.168.1.2"), "192.168.1.2");
        assert!(resolve("[::1]", 80).unwrap()[0].is_ipv6());
    }

    #[test]
    fn parses_fixed_length_response() {
        let (status, body) =
            parse_response(b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 2\r\n\r\n{}").unwrap();
        assert_eq!(status, 200);
        assert_eq!(body, b"{}");
    }

    #[test]
    fn parses_chunked_response() {
        let (status, body) = parse_response(
            b"HTTP/1.1 500 Internal Server Error\r\nTransfer-Encoding: chunked\r\n\r\n3\r\n{\"a\r\n5;x=1\r\n\":1}\n\r\n0\r\n\r\n",
        )
        .unwrap();
        assert_eq!(status, 500);
        assert_eq!(body, b"{\"a\":1}\n");
    }

    #[test]
    fn rejects_truncated_response() {
        assert!(parse_response(b"HTTP/1.1 200 OK\r\ncontent-length: 10\r\n\r\n{}").is_err());
        assert!(parse_response(b"HTTP/1.1 200 OK\r\n").is_err());
        assert!(parse_response(b"garbage\r\n\r\n").is_err());
    }

    fn write_discovery(directory: &Path, discovery: &Discovery) -> PathBuf {
        let path = directory.join(DISCOVERY_FILE_NAME);
        std::fs::write(&path, serde_json::to_vec(discovery).unwrap()).unwrap();
        path
    }

    #[test]
    fn missing_file_means_not_running() {
        let directory = tempfile::tempdir().unwrap();
        let error = Client::connect(&directory.path().join(DISCOVERY_FILE_NAME), "127.0.0.1".into()).err().unwrap();
        assert!(matches!(error, CliError::NoDiscovery));
    }

    #[test]
    fn disabled_file_means_disabled() {
        let directory = tempfile::tempdir().unwrap();
        let path = write_discovery(directory.path(), &Discovery::disabled(1));
        assert!(matches!(Client::connect(&path, "127.0.0.1".into()).err().unwrap(), CliError::Disabled));
    }

    #[test]
    fn other_api_version_is_incompatible() {
        let directory = tempfile::tempdir().unwrap();
        let mut discovery = Discovery::enabled(1, 1, "t".into());
        discovery.api_version = API_VERSION + 1;
        let path = write_discovery(directory.path(), &discovery);
        assert!(matches!(
            Client::connect(&path, "127.0.0.1".into()).err().unwrap(),
            CliError::Incompatible { app } if app == API_VERSION + 1
        ));
    }

    #[test]
    fn stale_port_means_not_running() {
        let port = {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            listener.local_addr().unwrap().port()
        };
        let directory = tempfile::tempdir().unwrap();
        let path = write_discovery(directory.path(), &Discovery::enabled(1, port, "t".into()));
        let client = Client::connect(&path, "127.0.0.1".into()).unwrap();
        let error = client.call::<_, serde_json::Value>("status", &serde_json::json!({})).err().unwrap();
        assert!(matches!(error, CliError::NotRunning));
    }

    /// Serves one canned response and returns the raw request it received.
    fn serve_once(response: &'static [u8]) -> (u16, thread::JoinHandle<String>) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut buffer = [0u8; 4096];
            loop {
                let read = stream.read(&mut buffer).unwrap();
                request.extend_from_slice(&buffer[..read]);
                if let Some(split) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&request[..split]).to_lowercase();
                    let length = head
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length: "))
                        .map(|value| value.trim().parse::<usize>().unwrap())
                        .unwrap_or(0);
                    if request.len() >= split + 4 + length {
                        break;
                    }
                }
            }
            stream.write_all(response).unwrap();
            String::from_utf8(request).unwrap()
        });
        (port, handle)
    }

    #[test]
    fn sends_token_host_and_params_and_reads_result() {
        let (port, server) = serve_once(
            b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 11\r\n\r\n{\"ok\":true}",
        );
        let client = Client { host: "127.0.0.1".into(), port, token: "secret".into() };
        let result: serde_json::Value = client
            .call("devices.list", &serde_json::json!({"refresh": true}))
            .unwrap();
        assert_eq!(result, serde_json::json!({"ok": true}));
        let request = server.join().unwrap();
        assert!(request.starts_with("POST /v1/devices.list HTTP/1.1\r\n"), "{request}");
        assert!(request.contains(&format!("\r\nHost: 127.0.0.1:{port}\r\n")));
        assert!(request.contains("\r\nAuthorization: Bearer secret\r\n"));
        assert!(request.ends_with("\r\n\r\n{\"refresh\":true}"));
    }

    #[test]
    fn app_errors_keep_code_and_message() {
        let body = "{\"error\":{\"code\":\"unauthorized\",\"message\":\"missing or invalid token\"}}";
        let response: &'static [u8] = Box::leak(
            format!("HTTP/1.1 401 Unauthorized\r\ncontent-length: {}\r\n\r\n{body}", body.len())
                .into_bytes()
                .into_boxed_slice(),
        );
        let (port, server) = serve_once(response);
        let client = Client { host: "localhost".into(), port, token: "wrong".into() };
        let error = client.call::<_, serde_json::Value>("status", &serde_json::json!({})).err().unwrap();
        server.join().unwrap();
        match error {
            CliError::App { code, message } => {
                assert_eq!(code, ErrorCode::Unauthorized);
                assert_eq!(message, "missing or invalid token");
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }
}
