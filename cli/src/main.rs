//! `colink`: control a running CoLink Desktop from the command line.

mod client;
mod error;
mod format;

use std::{
    io::{BufRead, IsTerminal, Read, Write},
    path::PathBuf,
    process::ExitCode,
    thread,
    time::{Duration, Instant},
};

use clap::{ArgGroup, Parser, Subcommand, ValueEnum};
use colink_control::{
    is_terminal_transfer_status, methods, AccountLoginParams, AccountRegisterParams, Device,
    DeviceParams, DeviceRenameParams, DevicesListParams, ErrorCode, FsDownloadParams, FsListParams,
    FsListing, FsRequest, FsRoot, FsUploadParams, IdParams, Message, MessagesListParams,
    MessagesSendParams, Note, NoteAttachment, NoteAttachmentAddParams, NoteAttachmentRemoveParams,
    NoteConflictResolution, NoteIdParams, NoteResolveParams, NoteSummary, NoteTag,
    NotesCreateParams, NotesListParams, NotesStorageInfo, NotesSyncOutcome, NotesUpdateParams,
    Offer, OffersRespondParams, PairingCandidate, PairingRequest, PairingRespondParams, Settings,
    SettingsSetParams, StatusResult, TagNameParams, TagRenameParams, Transfer,
    TransfersListParams, TransfersSendParams, UpdateInfo,
};
use serde::{de::IgnoredAny, Serialize};

use client::{Client, Instance};
use error::CliError;

const AFTER_HELP: &str = "\
CoLink Desktop must be running with \"Allow command-line control\" turned on in Settings.
Devices are named by id or by name, as `colink devices` shows them.
Remote file (`fs`) commands operate on the other device's filesystem; local paths refer to
the computer running CoLink Desktop.
`login` and `register` are accepted only from this computer; pass `--password-stdin` or
use an interactive terminal. `cliControl*` settings are read-only from the CLI.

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
    /// Show the current account status.
    Account,
    /// Sign in to a CoLink account (only accepted from this computer).
    Login {
        /// Account email or username.
        #[arg(long)]
        user: String,
        /// Server URL, instead of the one in CoLink Desktop settings.
        #[arg(long)]
        server: Option<String>,
        /// Read password from standard input instead of prompting interactively.
        #[arg(long = "password-stdin")]
        password_stdin: bool,
    },
    /// Create a new CoLink account and sign in (only accepted from this computer).
    Register {
        /// Email address.
        #[arg(long)]
        email: String,
        /// Username.
        #[arg(long)]
        username: String,
        /// Server URL, instead of the one in CoLink Desktop settings.
        #[arg(long)]
        server: Option<String>,
        /// Read password from standard input instead of prompting interactively.
        #[arg(long = "password-stdin")]
        password_stdin: bool,
    },
    /// Sign out of the current CoLink account.
    Logout,
    /// Check for updates, or install an available update.
    Update {
        #[command(subcommand)]
        action: Option<UpdateAction>,
    },
    /// View or change CoLink Desktop settings.
    Settings {
        #[command(subcommand)]
        action: Option<SettingsAction>,
    },
    /// List the account's other devices, or manage a device.
    Devices {
        /// Probe the local network and fetch the cloud list first, like the app's refresh button.
        #[arg(long)]
        refresh: bool,
        #[command(subcommand)]
        action: Option<DevicesAction>,
    },
    /// Manage local network device pairing.
    Pair {
        #[command(subcommand)]
        action: PairAction,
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
    /// Browse and transfer files on another device's filesystem.
    Fs {
        #[command(subcommand)]
        action: FsAction,
    },
    /// List, view, create, or update local notes (synced with the cloud).
    Notes {
        /// Filter by tag name (when listing).
        #[arg(long)]
        tag: Option<String>,
        /// Filter by text in title or body, ignoring case (when listing).
        #[arg(long)]
        query: Option<String>,
        #[command(subcommand)]
        action: Option<NotesAction>,
    },
}

#[derive(Debug, Subcommand)]
enum UpdateAction {
    /// Download and install the available update in the background.
    Install,
}

#[derive(Debug, Subcommand)]
enum SettingsAction {
    /// Set one or more settings using key=value pairs.
    Set {
        #[arg(required = true, num_args = 1..)]
        pairs: Vec<String>,
    },
}

#[derive(Debug, Subcommand)]
enum DevicesAction {
    /// Rename a device (or `self` for this computer).
    Rename { device: String, name: String },
    /// Remove another device from the account.
    Remove { device: String },
    /// Rotate a device's key (or `self` for this computer).
    RotateKey { device: String },
    /// Forget LAN pairing trust for another device.
    ForgetLan { device: String },
}

#[derive(Debug, Subcommand)]
enum PairAction {
    /// List discoverable LAN pairing candidates.
    Candidates,
    /// Generate a one-time pairing string for another device to scan or paste.
    Code,
    /// Start LAN pairing with a candidate.
    Start { candidate: String },
    /// List pending LAN pairing requests.
    Requests,
    /// Accept a pending LAN pairing request.
    Accept { request_id: String },
    /// Reject a pending LAN pairing request.
    Reject { request_id: String },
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

#[derive(Debug, Subcommand)]
enum FsAction {
    /// List filesystem roots on another device.
    Roots {
        /// Remote device id or name.
        #[arg(long)]
        device: String,
    },
    /// List a directory on another device.
    Ls {
        /// Remote device id or name.
        #[arg(long)]
        device: String,
        /// Absolute path of the directory on the remote device.
        path: String,
        /// Start listing from this entry index.
        #[arg(long, conflicts_with = "all")]
        offset: Option<i64>,
        /// Fetch every page and print the combined listing.
        #[arg(long, conflicts_with = "offset")]
        all: bool,
    },
    /// Download a file or directory from another device. Downloads are accepted
    /// automatically and saved into the receive folder configured in CoLink Desktop settings.
    Get {
        /// Remote device id or name.
        #[arg(long)]
        device: String,
        /// Absolute path of the file or directory on the remote device.
        remote_path: String,
        /// Wait for the download request and transfer to finish, showing progress on stderr.
        #[arg(long)]
        wait: bool,
        /// Stop waiting after this many seconds (covers both request and transfer).
        #[arg(long, requires = "wait")]
        timeout: Option<u64>,
    },
    /// Upload a local file or directory to another device.
    Put {
        /// Remote device id or name.
        #[arg(long)]
        device: String,
        /// Local file or directory path on the computer running CoLink Desktop.
        local_path: PathBuf,
        /// Full destination path on the remote device (not a parent directory; must not exist yet).
        remote_path: String,
        /// Wait for the upload request and transfer to finish, showing progress on stderr.
        #[arg(long)]
        wait: bool,
        /// Stop waiting after this many seconds (covers both request and transfer).
        #[arg(long, requires = "wait")]
        timeout: Option<u64>,
    },
    /// Wait for a remote file request (`fs get` / `fs put`) and its transfer to finish.
    Wait {
        id: String,
        /// Stop waiting after this many seconds (covers both request and transfer).
        #[arg(long)]
        timeout: Option<u64>,
    },
}

#[derive(Debug, Subcommand)]
enum NotesAction {
    /// Show one note with its markdown body.
    Show { id: String },
    /// Create a new note.
    #[command(group(ArgGroup::new("body_source").required(true).multiple(false).args(["body", "body_file"])))]
    Create {
        #[arg(long)]
        title: String,
        /// Existing tag name. Repeat for multiple tags.
        #[arg(long = "tag")]
        tags: Vec<String>,
        /// Markdown body text.
        #[arg(long)]
        body: Option<String>,
        /// Read markdown body from a UTF-8 file, or `-` for standard input.
        #[arg(long = "body-file")]
        body_file: Option<PathBuf>,
    },
    /// Update an existing note. Unset fields keep their current values.
    #[command(
        group(ArgGroup::new("body_source").multiple(false).args(["body", "body_file"])),
        group(ArgGroup::new("fields").required(true).multiple(true).args(["title", "tags", "body", "body_file"]))
    )]
    Update {
        id: String,
        #[arg(long)]
        title: Option<String>,
        /// Replace all tags with these existing tag names. Repeat for multiple tags.
        #[arg(long = "tag")]
        tags: Option<Vec<String>>,
        /// New markdown body text.
        #[arg(long)]
        body: Option<String>,
        /// Read new markdown body from a UTF-8 file, or `-` for standard input.
        #[arg(long = "body-file")]
        body_file: Option<PathBuf>,
    },
    /// List, create, rename, or delete note tags.
    Tags {
        #[command(subcommand)]
        action: Option<NotesTagsAction>,
    },
    /// List attachments on a note.
    Attachments { note_id: String },
    /// Attach a local file or image to a note.
    #[command(group(ArgGroup::new("kind").multiple(false).args(["image", "file"])))]
    Attach {
        note_id: String,
        path: PathBuf,
        /// Treat the attachment as an image.
        #[arg(long)]
        image: bool,
        /// Treat the attachment as a generic file.
        #[arg(long)]
        file: bool,
    },
    /// Download or locate a note attachment.
    Attachment {
        #[command(subcommand)]
        action: NotesAttachmentAction,
    },
    /// Remove an attachment from a note and delete it.
    Detach { note_id: String, attachment_id: String },
    /// Sync notes with the cloud now.
    Sync,
    /// Show notes cloud storage usage.
    Storage,
    /// Resolve a sync conflict on a note.
    #[command(group(ArgGroup::new("body_source").multiple(false).args(["body", "body_file"])))]
    Resolve {
        id: String,
        /// Which version to keep.
        #[arg(long, value_enum)]
        keep: ResolveKeepArg,
        /// Override title (used with `--keep merged`).
        #[arg(long)]
        title: Option<String>,
        /// Override markdown body (used with `--keep merged`).
        #[arg(long)]
        body: Option<String>,
        /// Read override markdown body from a UTF-8 file, or `-` for stdin.
        #[arg(long = "body-file")]
        body_file: Option<PathBuf>,
    },
    /// Delete a note.
    Delete { id: String },
}

#[derive(Debug, Subcommand)]
enum NotesTagsAction {
    /// Create a note tag.
    Create { name: String },
    /// Rename a note tag.
    Rename { name: String, new_name: String },
    /// Delete a note tag.
    Delete { name: String },
}

#[derive(Debug, Subcommand)]
enum NotesAttachmentAction {
    /// Get the local cache path of an attachment, or copy it into `--to-dir`.
    Get {
        attachment_id: String,
        /// Copy the attachment into this folder (refuses to overwrite existing files).
        #[arg(long = "to-dir")]
        to_dir: Option<PathBuf>,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum ResolveKeepArg {
    Local,
    Remote,
    Merged,
    ConfirmDelete,
    CancelDelete,
}

impl From<ResolveKeepArg> for NoteConflictResolution {
    fn from(value: ResolveKeepArg) -> Self {
        match value {
            ResolveKeepArg::Local => Self::Local,
            ResolveKeepArg::Remote => Self::Remote,
            ResolveKeepArg::Merged => Self::Merged,
            ResolveKeepArg::ConfirmDelete => Self::ConfirmDelete,
            ResolveKeepArg::CancelDelete => Self::CancelDelete,
        }
    }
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
        Command::Account => {
            let status: StatusResult = client.call(methods::STATUS, &serde_json::json!({}))?;
            let settings: Settings = client.call(methods::SETTINGS_GET, &serde_json::json!({}))?;
            let text = match &status.account {
                Some(account) => format!(
                    "Signed in as {} ({}).\nServer   {}\n",
                    account.username, account.user_id, settings.server_url
                ),
                None => format!("Not signed in.\nServer   {}\n", settings.server_url),
            };
            render(
                json,
                &serde_json::json!({ "account": status.account, "serverUrl": settings.server_url }),
                text,
            )
        }
        Command::Login { user, server, password_stdin } => {
            let password = read_password_input(*password_stdin, false)?;
            let params = AccountLoginParams {
                identifier: user.clone(),
                password,
                server: server.clone(),
            };
            let status: StatusResult = client.call(methods::ACCOUNT_LOGIN, &params)?;
            let name = status.account.as_ref().map_or(user.as_str(), |account| account.username.as_str());
            render(json, &status, format!("Signed in as {name}.\n"))
        }
        Command::Register { email, username, server, password_stdin } => {
            let password = read_password_input(*password_stdin, true)?;
            let params = AccountRegisterParams {
                email: email.clone(),
                username: username.clone(),
                password,
                server: server.clone(),
            };
            let status: StatusResult = client.call(methods::ACCOUNT_REGISTER, &params)?;
            let name = status.account.as_ref().map_or(username.as_str(), |account| account.username.as_str());
            render(json, &status, format!("Signed in as {name}.\n"))
        }
        Command::Logout => {
            let result: serde_json::Value = client.call(methods::ACCOUNT_LOGOUT, &serde_json::json!({}))?;
            render(json, &result, "Signed out.\n".to_string())
        }
        Command::Update { action: None } => {
            let info: UpdateInfo = client.call(methods::UPDATE_CHECK, &serde_json::json!({}))?;
            render(json, &info, format::update_info(&info))
        }
        Command::Update { action: Some(UpdateAction::Install) } => {
            let result: serde_json::Value = client.call(methods::UPDATE_INSTALL, &serde_json::json!({}))?;
            let version = result["version"].as_str().unwrap_or("update");
            render(
                json,
                &result,
                format!("Installing {version}; CoLink Desktop will restart when it finishes.\n"),
            )
        }
        Command::Settings { action: None } => {
            let settings: Settings = client.call(methods::SETTINGS_GET, &serde_json::json!({}))?;
            render(json, &settings, format::settings(&settings))
        }
        Command::Settings { action: Some(SettingsAction::Set { pairs }) } => {
            let values = parse_settings_pairs(pairs)?;
            let settings: Settings = client.call(methods::SETTINGS_SET, &SettingsSetParams { values })?;
            render(json, &settings, format::settings(&settings))
        }
        Command::Devices { refresh, action: None } => {
            let params = DevicesListParams { refresh: *refresh };
            let devices: Vec<Device> = client.call(methods::DEVICES_LIST, &params)?;
            render(json, &devices, format::devices(&devices))
        }
        Command::Devices { action: Some(DevicesAction::Rename { device, name }), .. } => {
            let result: serde_json::Value = client.call(
                methods::DEVICES_RENAME,
                &DeviceRenameParams { device: device.clone(), name: name.clone() },
            )?;
            let shown = result["name"].as_str().unwrap_or(name);
            render(json, &result, format!("Renamed device to {shown}.\n"))
        }
        Command::Devices { action: Some(DevicesAction::Remove { device }), .. } => {
            let result: serde_json::Value = client.call(
                methods::DEVICES_REMOVE,
                &DeviceParams { device: device.clone() },
            )?;
            let id = result["id"].as_str().unwrap_or(device);
            render(json, &result, format!("Removed device {id}.\n"))
        }
        Command::Devices { action: Some(DevicesAction::RotateKey { device }), .. } => {
            let result: serde_json::Value = client.call(
                methods::DEVICES_ROTATE_KEY,
                &DeviceParams { device: device.clone() },
            )?;
            let id = result["id"].as_str().unwrap_or(device);
            render(json, &result, format!("Rotated key for device {id}.\n"))
        }
        Command::Devices { action: Some(DevicesAction::ForgetLan { device }), .. } => {
            let result: serde_json::Value = client.call(
                methods::DEVICES_FORGET_LAN,
                &DeviceParams { device: device.clone() },
            )?;
            let id = result["id"].as_str().unwrap_or(device);
            render(json, &result, format!("Forgot LAN trust for device {id}.\n"))
        }
        Command::Pair { action: PairAction::Candidates } => {
            let candidates: Vec<PairingCandidate> =
                client.call(methods::PAIRING_CANDIDATES, &serde_json::json!({}))?;
            render(json, &candidates, format::pairing_candidates(&candidates))
        }
        Command::Pair { action: PairAction::Code } => {
            let result: serde_json::Value =
                client.call(methods::PAIRING_CODE, &serde_json::json!({}))?;
            let code = result["code"].as_str().unwrap_or_default();
            render(json, &result, format!("{code}\n"))
        }
        Command::Pair { action: PairAction::Start { candidate } } => {
            let result: serde_json::Value = client.call(
                methods::PAIRING_START,
                &DeviceParams { device: candidate.clone() },
            )?;
            let id = result["deviceId"].as_str().unwrap_or(candidate);
            render(json, &result, format!("Started pairing with {id}.\n"))
        }
        Command::Pair { action: PairAction::Requests } => {
            let requests: Vec<PairingRequest> =
                client.call(methods::PAIRING_REQUESTS, &serde_json::json!({}))?;
            render(json, &requests, format::pairing_requests(&requests))
        }
        Command::Pair { action: PairAction::Accept { request_id } } => {
            let result: serde_json::Value = client.call(
                methods::PAIRING_RESPOND,
                &PairingRespondParams { request_id: request_id.clone(), accept: true },
            )?;
            render(json, &result, format!("Accepted pairing request {request_id}.\n"))
        }
        Command::Pair { action: PairAction::Reject { request_id } } => {
            let result: serde_json::Value = client.call(
                methods::PAIRING_RESPOND,
                &PairingRespondParams { request_id: request_id.clone(), accept: false },
            )?;
            render(json, &result, format!("Rejected pairing request {request_id}.\n"))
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
        Command::Fs { action: FsAction::Roots { device } } => {
            let roots: Vec<FsRoot> = client.call(methods::FS_ROOTS, &DeviceParams { device: device.clone() })?;
            render(json, &roots, format::fs_roots(&roots))
        }
        Command::Fs { action: FsAction::Ls { device, path, offset, all } } => {
            let listing = if *all {
                list_fs_all(&client, device, path)?
            } else {
                client.call(
                    methods::FS_LIST,
                    &FsListParams { device: device.clone(), path: path.clone(), offset: *offset },
                )?
            };
            render(json, &listing, format::fs_listing(&listing))
        }
        Command::Fs { action: FsAction::Get { device, remote_path, wait, timeout } } => {
            let params = FsDownloadParams { device: device.clone(), path: remote_path.clone() };
            let request: FsRequest = client.call(methods::FS_DOWNLOAD, &params)?;
            if *wait {
                return wait_fs_and_report(&client, &request.id, *timeout, json);
            }
            let text = format!("Requested download {} ({}).\nFollow it with: colink fs wait {}\n", request.id, request.remote_path, request.id);
            render(json, &request, text)
        }
        Command::Fs { action: FsAction::Put { device, local_path, remote_path, wait, timeout } } => {
            let params = FsUploadParams {
                device: device.clone(),
                source: absolute_path(local_path)?,
                path: remote_path.clone(),
            };
            let request: FsRequest = client.call(methods::FS_UPLOAD, &params)?;
            if *wait {
                return wait_fs_and_report(&client, &request.id, *timeout, json);
            }
            let text = format!("Requested upload {} ({}).\nFollow it with: colink fs wait {}\n", request.id, request.remote_path, request.id);
            render(json, &request, text)
        }
        Command::Fs { action: FsAction::Wait { id, timeout } } => {
            wait_fs_and_report(&client, id, *timeout, json)
        }
        Command::Notes { tag, query, action: None } => {
            let params = NotesListParams { tag: tag.clone(), query: query.clone() };
            let notes: Vec<NoteSummary> = client.call(methods::NOTES_LIST, &params)?;
            render(json, &notes, format::notes(&notes))
        }
        Command::Notes { action: Some(NotesAction::Show { id }), .. } => {
            let note: Note = client.call(methods::NOTES_GET, &IdParams { id: id.clone() })?;
            render(json, &note, format::note(&note))
        }
        Command::Notes { action: Some(NotesAction::Create { title, tags, body, body_file }), .. } => {
            let markdown = read_note_body(body.as_deref(), body_file.as_ref())?.unwrap_or_default();
            let params = NotesCreateParams {
                title: title.clone(),
                markdown,
                tags: if tags.is_empty() { None } else { Some(tags.clone()) },
            };
            let note: Note = client.call(methods::NOTES_CREATE, &params)?;
            render(json, &note, format!("Saved note {}.\n", note.id))
        }
        Command::Notes { action: Some(NotesAction::Update { id, title, tags, body, body_file }), .. } => {
            let markdown = read_note_body(body.as_deref(), body_file.as_ref())?;
            let params = NotesUpdateParams {
                id: id.clone(),
                title: title.clone(),
                markdown,
                tags: tags.clone(),
            };
            let note: Note = client.call(methods::NOTES_UPDATE, &params)?;
            render(json, &note, format!("Saved note {}.\n", note.id))
        }
        Command::Notes { action: Some(NotesAction::Tags { action: None }), .. } => {
            let tags: Vec<NoteTag> = client.call(methods::NOTES_TAGS_LIST, &serde_json::json!({}))?;
            render(json, &tags, format::note_tags(&tags))
        }
        Command::Notes { action: Some(NotesAction::Tags { action: Some(NotesTagsAction::Create { name }) }), .. } => {
            let tag: NoteTag = client.call(methods::NOTES_TAGS_CREATE, &TagNameParams { name: name.clone() })?;
            render(json, &tag, format!("Created tag {}.\n", tag.name))
        }
        Command::Notes { action: Some(NotesAction::Tags { action: Some(NotesTagsAction::Rename { name, new_name }) }), .. } => {
            let tag: NoteTag = client.call(
                methods::NOTES_TAGS_RENAME,
                &TagRenameParams { name: name.clone(), new_name: new_name.clone() },
            )?;
            render(json, &tag, format!("Renamed tag to {}.\n", tag.name))
        }
        Command::Notes { action: Some(NotesAction::Tags { action: Some(NotesTagsAction::Delete { name }) }), .. } => {
            let result: serde_json::Value = client.call(methods::NOTES_TAGS_DELETE, &TagNameParams { name: name.clone() })?;
            render(json, &result, format!("Deleted tag {name}.\n"))
        }
        Command::Notes { action: Some(NotesAction::Attachments { note_id }), .. } => {
            let items: Vec<NoteAttachment> = client.call(
                methods::NOTES_ATTACHMENTS_LIST,
                &NoteIdParams { note_id: note_id.clone() },
            )?;
            render(json, &items, format::note_attachments(&items))
        }
        Command::Notes { action: Some(NotesAction::Attach { note_id, path, image, file }), .. } => {
            let kind = if *image {
                Some("image".to_string())
            } else if *file {
                Some("file".to_string())
            } else {
                None
            };
            let item: NoteAttachment = client.call(
                methods::NOTES_ATTACHMENTS_ADD,
                &NoteAttachmentAddParams {
                    note_id: note_id.clone(),
                    path: absolute_path(path)?,
                    kind,
                },
            )?;
            render(json, &item, format!("Attached {} ({}).\n", item.file_name, item.id))
        }
        Command::Notes { action: Some(NotesAction::Attachment { action: NotesAttachmentAction::Get { attachment_id, to_dir } }), .. } => {
            let result: serde_json::Value = client.call(
                methods::NOTES_ATTACHMENTS_GET,
                &IdParams { id: attachment_id.clone() },
            )?;
            let cached_path = result["path"]
                .as_str()
                .ok_or_else(|| CliError::Internal("attachment path missing in response".into()))?;
            let file_name = result["fileName"].as_str().unwrap_or(attachment_id);
            let final_path = if let Some(dir) = to_dir {
                copy_attachment_to_dir(cached_path, file_name, attachment_id, dir)?
            } else {
                cached_path.to_string()
            };
            let payload = serde_json::json!({ "id": attachment_id, "fileName": safe_export_name(file_name, attachment_id), "path": final_path });
            render(json, &payload, format!("{final_path}\n"))
        }
        Command::Notes { action: Some(NotesAction::Detach { note_id, attachment_id }), .. } => {
            let result: serde_json::Value = client.call(
                methods::NOTES_ATTACHMENTS_REMOVE,
                &NoteAttachmentRemoveParams { note_id: note_id.clone(), id: attachment_id.clone() },
            )?;
            render(json, &result, format!("Detached attachment {attachment_id}.\n"))
        }
        Command::Notes { action: Some(NotesAction::Sync), .. } => {
            let outcome: NotesSyncOutcome = client.call(methods::NOTES_SYNC, &serde_json::json!({}))?;
            let mut report = render(json, &outcome, format::notes_sync(&outcome))?;
            if outcome.status != "ok" {
                report.error = Some(CliError::App {
                    code: ErrorCode::Failed,
                    message: format!("notes sync ended with status `{}`", outcome.status),
                });
            }
            Ok(report)
        }
        Command::Notes { action: Some(NotesAction::Storage), .. } => {
            let info: NotesStorageInfo = client.call(methods::NOTES_STORAGE, &serde_json::json!({}))?;
            render(json, &info, format::notes_storage(&info))
        }
        Command::Notes { action: Some(NotesAction::Resolve { id, keep, title, body, body_file }), .. } => {
            let markdown = read_note_body(body.as_deref(), body_file.as_ref())?;
            let note: Note = client.call(
                methods::NOTES_RESOLVE,
                &NoteResolveParams {
                    id: id.clone(),
                    keep: (*keep).into(),
                    title: title.clone(),
                    markdown,
                },
            )?;
            render(json, &note, format!("Resolved conflict on note {}.\n", note.id))
        }
        Command::Notes { action: Some(NotesAction::Delete { id }), .. } => {
            let result: serde_json::Value = client.call(methods::NOTES_DELETE, &IdParams { id: id.clone() })?;
            render(json, &result, format!("Deleted note {id}.\n"))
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

fn parse_setting_pair(pair: &str) -> Result<(String, serde_json::Value), CliError> {
    let Some((key, raw)) = pair.split_once('=') else {
        return Err(CliError::Internal(format!(
            "invalid setting `{pair}`; expected key=value"
        )));
    };
    let key = key.trim();
    if key.is_empty() {
        return Err(CliError::Internal(format!(
            "invalid setting `{pair}`; key must not be empty"
        )));
    }
    let bool_keys = [
        "autoStart",
        "startMinimized",
        "autoAcceptFileOffers",
        "developerEnabled",
        "recordTraffic",
        "cliControlEnabled",
        "cliControlAllowBrowser",
        "cliControlAllowRemote",
    ];
    let value = if bool_keys.contains(&key) {
        match raw {
            "true" => serde_json::Value::Bool(true),
            "false" => serde_json::Value::Bool(false),
            other => {
                return Err(CliError::Internal(format!(
                    "setting `{key}` must be true or false, got `{other}`"
                )));
            }
        }
    } else if key == "downloadPath" {
        serde_json::Value::String(absolute_path(&PathBuf::from(raw))?)
    } else {
        serde_json::Value::String(raw.to_string())
    };
    Ok((key.to_string(), value))
}

fn parse_settings_pairs(
    pairs: &[String],
) -> Result<serde_json::Map<String, serde_json::Value>, CliError> {
    let mut map = serde_json::Map::new();
    for pair in pairs {
        let (key, value) = parse_setting_pair(pair)?;
        map.insert(key, value);
    }
    Ok(map)
}

fn read_password_from_reader(mut reader: impl BufRead) -> Result<String, CliError> {
    let mut line = String::new();
    reader
        .read_line(&mut line)
        .map_err(|error| CliError::Internal(format!("cannot read password from standard input: {error}")))?;
    Ok(line.trim_end_matches(['\r', '\n']).to_string())
}

fn read_password_input(from_stdin: bool, confirm: bool) -> Result<String, CliError> {
    if from_stdin {
        return read_password_from_reader(std::io::stdin().lock());
    }
    if !std::io::stdin().is_terminal() {
        return Err(CliError::Internal(
            "standard input is not a terminal; pass --password-stdin to read the password from stdin".into(),
        ));
    }
    let password = rpassword::prompt_password("Password: ")
        .map_err(|error| CliError::Internal(format!("cannot read password: {error}")))?;
    if confirm {
        let again = rpassword::prompt_password("Confirm password: ")
            .map_err(|error| CliError::Internal(format!("cannot read password: {error}")))?;
        if password != again {
            return Err(CliError::Internal("passwords do not match".into()));
        }
    }
    Ok(password)
}

fn safe_export_name(raw: &str, fallback_id: &str) -> String {
    let candidate = raw
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .trim();
    if candidate.is_empty() || candidate == "." || candidate == ".." {
        fallback_id.to_string()
    } else {
        candidate.to_string()
    }
}

fn copy_attachment_to_dir(
    source: &str,
    file_name: &str,
    fallback_id: &str,
    to_dir: &PathBuf,
) -> Result<String, CliError> {
    let source_path = PathBuf::from(source);
    let target_name = safe_export_name(file_name, fallback_id);
    let dir_abs = PathBuf::from(absolute_path(to_dir)?);
    std::fs::create_dir_all(&dir_abs)
        .map_err(|error| CliError::Internal(format!("cannot create {}: {error}", dir_abs.display())))?;
    let dest = dir_abs.join(target_name);
    if dest.exists() {
        return Err(CliError::Internal(format!(
            "destination already exists: {}",
            dest.display()
        )));
    }
    std::fs::copy(&source_path, &dest).map_err(|error| {
        CliError::Internal(format!("cannot copy {} to {}: {error}", source_path.display(), dest.display()))
    })?;
    dest.into_os_string()
        .into_string()
        .map_err(|path| CliError::Internal(format!("path is not valid Unicode: {}", PathBuf::from(path).display())))
}

fn read_note_body(body: Option<&str>, body_file: Option<&PathBuf>) -> Result<Option<String>, CliError> {
    if let Some(body) = body {
        return Ok(Some(body.to_string()));
    }
    let Some(path) = body_file else {
        return Ok(None);
    };
    if path.as_os_str() == "-" {
        let mut text = String::new();
        std::io::stdin()
            .read_to_string(&mut text)
            .map_err(|error| CliError::Internal(format!("cannot read standard input: {error}")))?;
        return Ok(Some(text));
    }
    let text = std::fs::read_to_string(path)
        .map_err(|error| CliError::Internal(format!("cannot read {}: {error}", path.display())))?;
    Ok(Some(text))
}

fn list_fs_all(client: &Client, device: &str, path: &str) -> Result<FsListing, CliError> {
    let mut offset = 0_i64;
    let mut entries = Vec::new();
    let total;
    let resolved_path;
    loop {
        let page: FsListing = client.call(
            methods::FS_LIST,
            &FsListParams { device: device.to_string(), path: path.to_string(), offset: Some(offset) },
        )?;
        let fetched = page.entries.len() as i64;
        entries.extend(page.entries);
        if !page.has_more || fetched == 0 {
            resolved_path = page.path;
            total = page.total;
            break;
        }
        offset = page.offset.saturating_add(fetched);
    }
    Ok(FsListing {
        path: resolved_path,
        entries,
        total,
        offset: 0,
        has_more: false,
    })
}

fn wait_fs_and_report(client: &Client, id: &str, timeout: Option<u64>, json: bool) -> Result<Report, CliError> {
    let deadline = timeout.map(|secs| Instant::now() + Duration::from_secs(secs));
    let transfer_id = wait_for_fs_request(
        id,
        deadline,
        |req_id| client.call(methods::FS_REQUESTS_GET, &IdParams { id: req_id.to_string() }),
        thread::sleep,
    )?;
    let remaining = deadline.map(|deadline| deadline.saturating_duration_since(Instant::now()));
    wait_and_report_duration(client, &[transfer_id], remaining, json)
}

/// Polls a remote file request until it gets a transfer id or fails.
fn wait_for_fs_request(
    id: &str,
    deadline: Option<Instant>,
    mut fetch: impl FnMut(&str) -> Result<FsRequest, CliError>,
    mut sleep: impl FnMut(Duration),
) -> Result<String, CliError> {
    loop {
        let request = fetch(id)?;
        if let Some(error) = request.error {
            return Err(CliError::RequestFailed { id: request.id, error });
        }
        if let Some(transfer_id) = request.transfer_id {
            return Ok(transfer_id);
        }
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            return Err(CliError::Timeout { id: id.to_string(), status: "waiting".to_string() });
        }
        sleep(POLL_INTERVAL);
    }
}

fn wait_and_report(client: &Client, ids: &[String], timeout: Option<u64>, json: bool) -> Result<Report, CliError> {
    wait_and_report_duration(client, ids, timeout.map(Duration::from_secs), json)
}

fn wait_and_report_duration(
    client: &Client,
    ids: &[String],
    timeout: Option<Duration>,
    json: bool,
) -> Result<Report, CliError> {
    let live = !json && std::io::stderr().is_terminal();
    let transfers = wait_for(
        ids,
        timeout,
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
        assert!(matches!(cli.command, Command::Devices { refresh: true, action: None }));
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

        // M3: fs & notes parsing constraints
        assert!(Cli::try_parse_from(["colink", "fs", "ls", "--device", "Pad", "/", "--all", "--offset", "5"]).is_err());
        assert!(Cli::try_parse_from(["colink", "fs", "get", "--device", "Pad", "/a", "--timeout", "3"]).is_err());
        assert!(Cli::try_parse_from(["colink", "notes", "create", "--title", "T"]).is_err());
        assert!(Cli::try_parse_from(["colink", "notes", "create", "--title", "T", "--body", "a", "--body-file", "b"]).is_err());
        assert!(Cli::try_parse_from(["colink", "notes", "update", "n1"]).is_err());
        assert!(Cli::try_parse_from(["colink", "notes", "update", "n1", "--title", "T"]).is_ok());
        assert!(Cli::try_parse_from(["colink", "notes", "update", "n1", "--tag", "a", "--tag", "b"]).is_ok());

        // M6 Part 2: account commands; --password flag must not exist
        assert!(Cli::try_parse_from(["colink", "login", "--user", "alice", "--password", "pw"]).is_err());
        assert!(Cli::try_parse_from(["colink", "register", "--email", "a@b.c", "--username", "a", "--password", "pw"]).is_err());
        assert!(Cli::try_parse_from(["colink", "login", "--user", "alice", "--password-stdin"]).is_ok());
        assert!(Cli::try_parse_from(["colink", "account"]).is_ok());
        assert!(Cli::try_parse_from(["colink", "logout"]).is_ok());
        assert!(Cli::try_parse_from(["colink", "update"]).is_ok());
        assert!(Cli::try_parse_from(["colink", "update", "install"]).is_ok());
        assert!(Cli::try_parse_from(["colink", "settings"]).is_ok());
        assert!(Cli::try_parse_from(["colink", "settings", "set", "language=en", "recordTraffic=true"]).is_ok());
        assert!(Cli::try_parse_from(["colink", "settings", "set"]).is_err());
        assert!(Cli::try_parse_from(["colink", "devices"]).is_ok());
        assert!(Cli::try_parse_from(["colink", "devices", "rename", "self", "Desk"]).is_ok());
        assert!(Cli::try_parse_from(["colink", "devices", "remove", "d1"]).is_ok());
        assert!(Cli::try_parse_from(["colink", "devices", "rotate-key", "self"]).is_ok());
        assert!(Cli::try_parse_from(["colink", "devices", "forget-lan", "d1"]).is_ok());
        assert!(Cli::try_parse_from(["colink", "pair", "candidates"]).is_ok());
        assert!(Cli::try_parse_from(["colink", "pair", "code"]).is_ok());
        assert!(Cli::try_parse_from(["colink", "pair", "start", "c1"]).is_ok());
        assert!(Cli::try_parse_from(["colink", "pair", "requests"]).is_ok());
        assert!(Cli::try_parse_from(["colink", "pair", "accept", "r1"]).is_ok());
        assert!(Cli::try_parse_from(["colink", "pair", "reject", "r1"]).is_ok());
        assert!(Cli::try_parse_from(["colink", "notes", "tags"]).is_ok());
        assert!(Cli::try_parse_from(["colink", "notes", "tags", "create", "work"]).is_ok());
        assert!(Cli::try_parse_from(["colink", "notes", "tags", "rename", "work", "job"]).is_ok());
        assert!(Cli::try_parse_from(["colink", "notes", "tags", "delete", "job"]).is_ok());
        assert!(Cli::try_parse_from(["colink", "notes", "attachments", "n1"]).is_ok());
        assert!(Cli::try_parse_from(["colink", "notes", "attach", "n1", "a.png", "--image"]).is_ok());
        assert!(Cli::try_parse_from(["colink", "notes", "attach", "n1", "a.png", "--image", "--file"]).is_err());
        assert!(Cli::try_parse_from(["colink", "notes", "attachment", "get", "a1", "--to-dir", "out"]).is_ok());
        assert!(Cli::try_parse_from(["colink", "notes", "detach", "n1", "a1"]).is_ok());
        assert!(Cli::try_parse_from(["colink", "notes", "sync"]).is_ok());
        assert!(Cli::try_parse_from(["colink", "notes", "storage"]).is_ok());
        assert!(Cli::try_parse_from(["colink", "notes", "resolve", "n1", "--keep", "remote"]).is_ok());
        assert!(Cli::try_parse_from(["colink", "notes", "resolve", "n1", "--keep", "confirm-delete"]).is_ok());
    }

    #[test]
    fn parses_setting_assignments() {
        assert_eq!(
            parse_setting_pair("recordTraffic=true").unwrap(),
            ("recordTraffic".into(), serde_json::json!(true))
        );
        assert_eq!(
            parse_setting_pair("language=zh-CN").unwrap(),
            ("language".into(), serde_json::json!("zh-CN"))
        );
        assert!(parse_setting_pair("no_equals").is_err());
        assert!(parse_setting_pair("=value").is_err());
        assert!(parse_setting_pair("autoAcceptFileOffers=maybe").is_err());
    }

    #[test]
    fn password_stdin_trims_trailing_newline() {
        assert_eq!(read_password_from_reader(&b"secret\n"[..]).unwrap(), "secret");
        assert_eq!(read_password_from_reader(&b"secret\r\n"[..]).unwrap(), "secret");
        assert_eq!(read_password_from_reader(&b"secret"[..]).unwrap(), "secret");
    }

    #[test]
    fn attachment_export_sanitizes_name_and_refuses_overwrite() {
        assert_eq!(safe_export_name("../x.txt", "a1"), "x.txt");
        assert_eq!(safe_export_name("a/b.txt", "a1"), "b.txt");
        assert_eq!(safe_export_name("a\\b.txt", "a1"), "b.txt");
        assert_eq!(safe_export_name("..", "a1"), "a1");
        assert_eq!(safe_export_name("", "a1"), "a1");

        let temp = tempfile::tempdir().unwrap();
        let src = temp.path().join("cached-uuid");
        std::fs::write(&src, b"hello").unwrap();
        let out_dir = temp.path().join("out");
        let exported = copy_attachment_to_dir(
            src.to_str().unwrap(),
            "../hello.txt",
            "a1",
            &out_dir,
        )
        .unwrap();
        assert!(exported.ends_with("hello.txt"), "{exported}");
        assert_eq!(std::fs::read(&exported).unwrap(), b"hello");
        assert!(copy_attachment_to_dir(src.to_str().unwrap(), "hello.txt", "a1", &out_dir).is_err());
    }

    fn fs_request(id: &str, transfer_id: Option<&str>, error: Option<&str>) -> FsRequest {
        FsRequest {
            id: id.into(),
            kind: colink_control::FsRequestKind::Download,
            device_id: "d1".into(),
            device_name: None,
            remote_path: "/a".into(),
            requested_at: 0,
            transfer_id: transfer_id.map(str::to_string),
            error: error.map(str::to_string),
        }
    }

    #[test]
    fn wait_for_fs_request_handles_ready_error_and_timeout() {
        let mut states = VecDeque::from([
            fs_request("r1", None, None),
            fs_request("r1", Some("t1"), None),
        ]);
        let mut sleeps = 0;
        let transfer_id = wait_for_fs_request(
            "r1",
            None,
            |_| Ok(states.pop_front().unwrap()),
            |_| sleeps += 1,
        )
        .unwrap();
        assert_eq!(transfer_id, "t1");
        assert_eq!(sleeps, 1);

        let err = wait_for_fs_request(
            "r2",
            None,
            |_| Ok(fs_request("r2", None, Some("denied"))),
            |_| panic!("must not sleep on error"),
        )
        .unwrap_err();
        assert!(matches!(err, CliError::RequestFailed { ref id, ref error } if id == "r2" && error == "denied"));

        let err = wait_for_fs_request(
            "r3",
            Some(Instant::now()),
            |_| Ok(fs_request("r3", None, None)),
            |_| panic!("must not sleep after deadline"),
        )
        .unwrap_err();
        assert!(matches!(err, CliError::Timeout { ref id, .. } if id == "r3"));
    }
}
