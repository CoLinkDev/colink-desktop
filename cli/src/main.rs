//! `colink`: control a running CoLink Desktop from the command line.

mod client;
mod error;
mod format;

use std::{
    io::{IsTerminal, Read, Write},
    path::PathBuf,
    process::ExitCode,
    thread,
    time::{Duration, Instant},
};

use clap::{Parser, Subcommand};
use colink_control::{
    is_terminal_transfer_status, methods, Device, DevicesListParams, IdParams, Message,
    MessagesListParams, MessagesSendParams, Offer, OffersRespondParams, StatusResult, Transfer,
    TransfersListParams, TransfersSendParams,
};
use serde::{de::IgnoredAny, Serialize};

use client::{Client, Instance};
use error::CliError;

const AFTER_HELP: &str = "\
CoLink Desktop must be running with \"Allow command-line control\" turned on in Settings.
Devices are named by id or by name, as `colink devices` shows them.

Exit codes:
  0  success
  1  other error
  2  invalid command line
  3  CoLink Desktop is not running
  4  refused: command-line control is off, or the request was rejected
  5  CoLink Desktop could not complete the operation, a transfer did not complete,
     or --timeout passed

Environment:
  COLINK_INSTANCE      default for --instance
  COLINK_CONTROL_FILE  path of the discovery file, instead of the instance's default
  COLINK_CONTROL_HOST  address to connect to instead of 127.0.0.1; needs \"Allow access
                       from other addresses\" in CoLink Desktop settings. Paths then refer
                       to the computer that runs CoLink Desktop";

const POLL_INTERVAL: Duration = Duration::from_millis(500);

#[derive(Debug, Parser)]
#[command(name = "colink", version, about = "Control CoLink Desktop from the command line", after_help = AFTER_HELP)]
struct Cli {
    /// Which CoLink Desktop build to control.
    #[arg(long, value_enum, global = true, default_value = "release", env = "COLINK_INSTANCE")]
    instance: Instance,

    /// Print JSON instead of text. Errors go to stderr as {"error":{"code","message"}}.
    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Show the app, the signed-in account, this device, and the cloud connection.
    Status,
    /// List the account's other devices and how each one can be reached.
    Devices {
        /// Probe the local network and fetch the cloud list first, like the app's refresh button.
        #[arg(long)]
        refresh: bool,
    },
    /// Send a text message or files to a device.
    Send {
        #[command(subcommand)]
        what: SendWhat,
    },
    /// Show recent text messages, oldest first.
    Messages {
        /// Only messages with this device.
        #[arg(long)]
        device: Option<String>,
        /// Only messages created after this time, in Unix milliseconds.
        #[arg(long)]
        since: Option<i64>,
        /// How many of the newest messages to show (1-500).
        #[arg(long, default_value_t = colink_control::DEFAULT_LIST_LIMIT)]
        limit: u32,
    },
    /// List recent file transfers, most recently updated first.
    Transfers {
        /// Only transfers with this device.
        #[arg(long)]
        device: Option<String>,
        /// How many transfers to show (1-500).
        #[arg(long, default_value_t = colink_control::DEFAULT_LIST_LIMIT)]
        limit: u32,
    },
    /// Show, wait for, or cancel one transfer.
    Transfer {
        #[command(subcommand)]
        action: TransferAction,
    },
    /// List incoming file offers that wait for an answer, or answer one.
    Offers {
        #[command(subcommand)]
        action: Option<OfferAction>,
    },
}

#[derive(Debug, Subcommand)]
enum SendWhat {
    /// Send a text message. Pass `-` as the text to read it from standard input.
    Text {
        /// Device to send to.
        #[arg(long)]
        to: String,
        /// The message; several words are joined with spaces.
        #[arg(required = true, num_args = 1..)]
        text: Vec<String>,
    },
    /// Send files or folders. Several paths go as one transfer when the device supports it.
    File {
        /// Device to send to.
        #[arg(long)]
        to: String,
        #[arg(required = true, num_args = 1..)]
        paths: Vec<PathBuf>,
        /// Wait until the transfer ends, showing progress on stderr.
        #[arg(long)]
        wait: bool,
        /// Stop waiting after this many seconds.
        #[arg(long, requires = "wait")]
        timeout: Option<u64>,
    },
}

#[derive(Debug, Subcommand)]
enum TransferAction {
    /// Show one transfer.
    Show { id: String },
    /// Wait until a transfer ends, showing progress on stderr.
    Wait {
        id: String,
        /// Stop waiting after this many seconds.
        #[arg(long)]
        timeout: Option<u64>,
    },
    /// Cancel a transfer that is still running.
    Cancel { id: String },
}

#[derive(Debug, Subcommand)]
enum OfferAction {
    /// Accept an offer.
    Accept {
        id: String,
        /// Folder to save into, instead of the receive folder in CoLink Desktop settings.
        #[arg(long)]
        to_dir: Option<PathBuf>,
    },
    /// Reject an offer.
    Reject { id: String },
}

/// What a command prints, and an error to report after it, such as a transfer that
/// ended without completing.
struct Report {
    stdout: String,
    error: Option<CliError>,
}

impl From<String> for Report {
    fn from(stdout: String) -> Self {
        Self { stdout, error: None }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let (stdout, error) = match run(&cli) {
        Ok(report) => (report.stdout, report.error),
        Err(error) => (String::new(), Some(error)),
    };
    print_stdout(&stdout);
    let Some(error) = error else {
        return ExitCode::SUCCESS;
    };
    if cli.json {
        let body = serde_json::json!({"error": {"code": error.code(), "message": error.message()}});
        eprintln!("{body}");
    } else {
        eprintln!("colink: {}", error.message());
    }
    ExitCode::from(error.exit_code())
}

fn run(cli: &Cli) -> Result<Report, CliError> {
    let client = Client::connect(&client::discovery_path(cli.instance)?, client::control_host())?;
    let json = cli.json;
    match &cli.command {
        Command::Status => {
            let status: StatusResult = client.call(methods::STATUS, &serde_json::json!({}))?;
            render(json, &status, format::status(&status))
        }
        Command::Devices { refresh } => {
            let params = DevicesListParams { refresh: *refresh };
            let devices: Vec<Device> = client.call(methods::DEVICES_LIST, &params)?;
            render(json, &devices, format::devices(&devices))
        }
        Command::Send { what: SendWhat::Text { to, text } } => {
            let params = MessagesSendParams { device: to.clone(), text: message_text(text)? };
            let message: Message = client.call(methods::MESSAGES_SEND, &params)?;
            let name = message.device_name.as_deref().unwrap_or(to);
            let text = format!("Sent to {name} via {}.\n", message.route);
            render(json, &message, text)
        }
        Command::Send { what: SendWhat::File { to, paths, wait, timeout } } => {
            let params = TransfersSendParams { device: to.clone(), paths: absolute_paths(paths)? };
            let transfers: Vec<Transfer> = client.call(methods::TRANSFERS_SEND, &params)?;
            if *wait {
                let ids: Vec<String> = transfers.into_iter().map(|transfer| transfer.id).collect();
                return wait_and_report(&client, &ids, *timeout, json);
            }
            let mut text = format::transfers(&transfers);
            for transfer in &transfers {
                text.push_str(&format!("Follow it with: colink transfer wait {}\n", transfer.id));
            }
            render(json, &transfers, text)
        }
        Command::Messages { device, since, limit } => {
            let params = MessagesListParams { device: device.clone(), since: *since, limit: Some(*limit) };
            let messages: Vec<Message> = client.call(methods::MESSAGES_LIST, &params)?;
            render(json, &messages, format::messages(&messages))
        }
        Command::Transfers { device, limit } => {
            let params = TransfersListParams { device: device.clone(), limit: Some(*limit) };
            let transfers: Vec<Transfer> = client.call(methods::TRANSFERS_LIST, &params)?;
            render(json, &transfers, format::transfers(&transfers))
        }
        Command::Transfer { action: TransferAction::Show { id } } => {
            let transfer: Transfer = client.call(methods::TRANSFERS_GET, &IdParams { id: id.clone() })?;
            render(json, &transfer, format::transfer(&transfer))
        }
        Command::Transfer { action: TransferAction::Wait { id, timeout } } => {
            wait_and_report(&client, std::slice::from_ref(id), *timeout, json)
        }
        Command::Transfer { action: TransferAction::Cancel { id } } => {
            let _: IgnoredAny = client.call(methods::TRANSFERS_CANCEL, &IdParams { id: id.clone() })?;
            render(json, &serde_json::json!({"id": id, "cancelled": true}), format!("Cancelled transfer {id}.\n"))
        }
        Command::Offers { action: None } => {
            let offers: Vec<Offer> = client.call(methods::OFFERS_LIST, &serde_json::json!({}))?;
            render(json, &offers, format::offers(&offers))
        }
        Command::Offers { action: Some(OfferAction::Accept { id, to_dir }) } => {
            let destination = to_dir.as_ref().map(absolute_path).transpose()?;
            let params = OffersRespondParams { id: id.clone(), accept: true, destination };
            let _: IgnoredAny = client.call(methods::OFFERS_RESPOND, &params)?;
            render(json, &serde_json::json!({"id": id, "accepted": true}), format!("Accepted offer {id}.\n"))
        }
        Command::Offers { action: Some(OfferAction::Reject { id }) } => {
            let params = OffersRespondParams { id: id.clone(), accept: false, destination: None };
            let _: IgnoredAny = client.call(methods::OFFERS_RESPOND, &params)?;
            render(json, &serde_json::json!({"id": id, "accepted": false}), format!("Rejected offer {id}.\n"))
        }
    }
}

fn render<T: Serialize>(json: bool, value: &T, text: String) -> Result<Report, CliError> {
    if !json {
        return Ok(text.into());
    }
    let mut output = serde_json::to_string_pretty(value).map_err(|error| CliError::Internal(error.to_string()))?;
    output.push('\n');
    Ok(output.into())
}

fn message_text(words: &[String]) -> Result<String, CliError> {
    if words.len() == 1 && words[0] == "-" {
        let mut text = String::new();
        std::io::stdin()
            .read_to_string(&mut text)
            .map_err(|error| CliError::Internal(format!("cannot read standard input: {error}")))?;
        return Ok(text.trim_end_matches(['\r', '\n']).to_string());
    }
    Ok(words.join(" "))
}

/// The app resolves paths itself, so relative ones are made absolute here.
fn absolute_path(path: &PathBuf) -> Result<String, CliError> {
    let absolute = std::path::absolute(path)
        .map_err(|error| CliError::Internal(format!("invalid path {}: {error}", path.display())))?;
    absolute
        .into_os_string()
        .into_string()
        .map_err(|path| CliError::Internal(format!("path is not valid Unicode: {}", PathBuf::from(path).display())))
}

fn absolute_paths(paths: &[PathBuf]) -> Result<Vec<String>, CliError> {
    paths.iter().map(absolute_path).collect()
}

fn wait_and_report(client: &Client, ids: &[String], timeout: Option<u64>, json: bool) -> Result<Report, CliError> {
    let live = !json && std::io::stderr().is_terminal();
    let transfers = wait_for(
        ids,
        timeout.map(Duration::from_secs),
        |id| client.call(methods::TRANSFERS_GET, &IdParams { id: id.to_string() }),
        thread::sleep,
        |transfer| {
            if live {
                eprint!("\r\x1b[2K{}", format::progress(transfer));
                let _ = std::io::stderr().flush();
            }
        },
    )?;
    if live {
        eprintln!();
    }
    let mut report = render(json, &transfers, format::transfers(&transfers))?;
    report.error = outcome(&transfers);
    Ok(report)
}

/// Polls every transfer until all have ended or `timeout` passes, and returns their last
/// state.
fn wait_for(
    ids: &[String],
    timeout: Option<Duration>,
    mut fetch: impl FnMut(&str) -> Result<Transfer, CliError>,
    mut sleep: impl FnMut(Duration),
    mut progress: impl FnMut(&Transfer),
) -> Result<Vec<Transfer>, CliError> {
    let deadline = timeout.map(|timeout| Instant::now() + timeout);
    loop {
        let transfers = ids.iter().map(|id| fetch(id)).collect::<Result<Vec<_>, _>>()?;
        let active = transfers.iter().find(|transfer| !is_terminal_transfer_status(&transfer.status));
        match active {
            None => return Ok(transfers),
            Some(transfer) => progress(transfer),
        }
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            return Ok(transfers);
        }
        sleep(POLL_INTERVAL);
    }
}

/// Success only when every transfer completed.
fn outcome(transfers: &[Transfer]) -> Option<CliError> {
    transfers.iter().find(|transfer| transfer.status != "completed").map(|transfer| {
        if is_terminal_transfer_status(&transfer.status) {
            CliError::TransferEnded {
                id: transfer.id.clone(),
                status: transfer.status.clone(),
                error: transfer.error.clone(),
            }
        } else {
            CliError::Timeout { id: transfer.id.clone(), status: transfer.status.clone() }
        }
    })
}

fn print_stdout(output: &str) {
    let mut stdout = std::io::stdout().lock();
    // A closed pipe (`colink devices | head -1`) is not an error worth reporting.
    let _ = stdout.write_all(output.as_bytes()).and_then(|()| stdout.flush());
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    fn transfer(id: &str, status: &str) -> Transfer {
        Transfer {
            id: id.into(),
            device_id: "d1".into(),
            device_name: None,
            direction: "outbound".into(),
            name: "a.txt".into(),
            size: 10,
            transferred_bytes: 0,
            status: status.into(),
            route: "lan".into(),
            error: None,
            path: None,
            item_count: 1,
            file_count: 1,
            dir_count: 0,
            created_at: 0,
            updated_at: 0,
        }
    }

    #[test]
    fn wait_polls_until_every_transfer_ends() {
        let mut states = VecDeque::from([
            ("a", "sending"),
            ("b", "completed"),
            ("a", "transferring"),
            ("b", "completed"),
            ("a", "completed"),
            ("b", "completed"),
        ]);
        let mut sleeps = 0;
        let mut reported = Vec::new();
        let result = wait_for(
            &["a".to_string(), "b".to_string()],
            None,
            |id| {
                let (expected, status) = states.pop_front().unwrap();
                assert_eq!(id, expected);
                Ok(transfer(id, status))
            },
            |_| sleeps += 1,
            |transfer| reported.push(transfer.status.clone()),
        )
        .unwrap();
        assert!(states.is_empty());
        assert_eq!(sleeps, 2);
        assert_eq!(reported, ["sending", "transferring"]);
        assert!(outcome(&result).is_none());
    }

    #[test]
    fn wait_stops_at_the_timeout_and_reports_it() {
        let result = wait_for(
            &["a".to_string()],
            Some(Duration::ZERO),
            |id| Ok(transfer(id, "sending")),
            |_| panic!("must not sleep after the deadline"),
            |_| {},
        )
        .unwrap();
        assert!(matches!(outcome(&result), Some(CliError::Timeout { status, .. }) if status == "sending"));
    }

    #[test]
    fn wait_passes_fetch_errors_through() {
        let error = wait_for(
            &["a".to_string()],
            None,
            |_| Err(CliError::NotRunning),
            |_| {},
            |_| {},
        )
        .err()
        .unwrap();
        assert!(matches!(error, CliError::NotRunning));
    }

    #[test]
    fn ended_transfers_other_than_completed_fail() {
        let mut rejected = transfer("a", "rejected");
        rejected.error = Some("对方拒绝".into());
        match outcome(&[transfer("b", "completed"), rejected]) {
            Some(CliError::TransferEnded { id, status, error }) => {
                assert_eq!((id.as_str(), status.as_str()), ("a", "rejected"));
                assert_eq!(error.as_deref(), Some("对方拒绝"));
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
    }

    #[test]
    fn json_output_uses_wire_field_names() {
        let report = render(true, &vec![transfer("a", "completed")], String::new()).unwrap();
        let value: serde_json::Value = serde_json::from_str(&report.stdout).unwrap();
        assert_eq!(value[0]["transferredBytes"], 0);
        assert!(report.stdout.ends_with('\n'));
    }

    #[test]
    fn text_words_are_joined() {
        assert_eq!(message_text(&["你好".into(), "world".into()]).unwrap(), "你好 world");
    }

    #[test]
    fn relative_paths_become_absolute() {
        let absolute = absolute_path(&PathBuf::from("a.txt")).unwrap();
        assert!(std::path::Path::new(&absolute).is_absolute());
        assert!(absolute.ends_with("a.txt"));
    }

    #[test]
    fn command_line_parses() {
        let cli = Cli::try_parse_from(["colink", "devices", "--refresh", "--json", "--instance", "debug"]).unwrap();
        assert!(cli.json);
        assert_eq!(cli.instance, Instance::Debug);
        assert!(matches!(cli.command, Command::Devices { refresh: true }));
        assert!(Cli::try_parse_from(["colink"]).is_err());
        assert!(Cli::try_parse_from(["colink", "--instance", "beta", "status"]).is_err());

        let cli = Cli::try_parse_from(["colink", "send", "file", "--to", "Pad", "a", "b", "--wait", "--timeout", "30"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Send { what: SendWhat::File { ref paths, wait: true, timeout: Some(30), .. } } if paths.len() == 2
        ));
        assert!(Cli::try_parse_from(["colink", "send", "file", "--to", "Pad", "a", "--timeout", "30"]).is_err());
        assert!(Cli::try_parse_from(["colink", "send", "text", "--to", "Pad"]).is_err());
        let cli = Cli::try_parse_from(["colink", "offers"]).unwrap();
        assert!(matches!(cli.command, Command::Offers { action: None }));
        let cli = Cli::try_parse_from(["colink", "offers", "accept", "s1", "--to-dir", "D:/in"]).unwrap();
        assert!(matches!(cli.command, Command::Offers { action: Some(OfferAction::Accept { .. }) }));
        let cli = Cli::try_parse_from(["colink", "messages", "--device", "Pad", "--since", "5"]).unwrap();
        assert!(matches!(cli.command, Command::Messages { since: Some(5), limit: 50, .. }));
    }
}
