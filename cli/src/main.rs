//! `colink`: control a running CoLink Desktop from the command line.

mod client;
mod error;

use std::{io::Write, process::ExitCode};

use clap::{Parser, Subcommand};
use colink_control::{methods, BuildVariant, Device, DevicesListParams, StatusResult};
use serde::Serialize;
use unicode_width::UnicodeWidthStr;

use client::{Client, Instance};
use error::CliError;

const AFTER_HELP: &str = "\
CoLink Desktop must be running with \"Allow command-line control\" turned on in Settings.

Exit codes:
  0  success
  1  other error
  2  invalid command line
  3  CoLink Desktop is not running
  4  refused: command-line control is off, or the request was rejected
  5  CoLink Desktop could not complete the operation

Environment:
  COLINK_INSTANCE      default for --instance
  COLINK_CONTROL_FILE  path of the discovery file, instead of the instance's default
  COLINK_CONTROL_HOST  address to connect to instead of 127.0.0.1; needs \"Allow access
                       from other addresses\" in CoLink Desktop settings";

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
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(&cli) {
        Ok(output) => {
            print_stdout(&output);
            ExitCode::SUCCESS
        }
        Err(error) => {
            if cli.json {
                let body = serde_json::json!({"error": {"code": error.code(), "message": error.message()}});
                eprintln!("{body}");
            } else {
                eprintln!("colink: {}", error.message());
            }
            ExitCode::from(error.exit_code())
        }
    }
}

fn run(cli: &Cli) -> Result<String, CliError> {
    let client = Client::connect(&client::discovery_path(cli.instance)?, client::control_host())?;
    match &cli.command {
        Command::Status => {
            let status: StatusResult = client.call(methods::STATUS, &serde_json::json!({}))?;
            render(cli.json, &status, format_status)
        }
        Command::Devices { refresh } => {
            let params = DevicesListParams { refresh: *refresh };
            let devices: Vec<Device> = client.call(methods::DEVICES_LIST, &params)?;
            render(cli.json, &devices, |devices| format_devices(devices))
        }
    }
}

fn render<T: Serialize>(json: bool, value: &T, text: impl Fn(&T) -> String) -> Result<String, CliError> {
    if json {
        serde_json::to_string_pretty(value)
            .map(|mut output| {
                output.push('\n');
                output
            })
            .map_err(|error| CliError::Internal(error.to_string()))
    } else {
        Ok(text(value))
    }
}

fn print_stdout(output: &str) {
    let mut stdout = std::io::stdout().lock();
    // A closed pipe (`colink devices | head -1`) is not an error worth reporting.
    let _ = stdout.write_all(output.as_bytes()).and_then(|()| stdout.flush());
}

fn format_status(status: &StatusResult) -> String {
    let variant = match status.app.variant {
        BuildVariant::Release => "release",
        BuildVariant::Debug => "debug",
    };
    let account = status
        .account
        .as_ref()
        .map_or_else(|| "not signed in".to_string(), |account| account.username.clone());
    let device = status.device.as_ref().map_or_else(
        || "not set up".to_string(),
        |device| format!("{} ({}, {})", device.name, device.device_type, device.id),
    );
    let cloud = match (&status.cloud.last_error, status.cloud.connected) {
        (Some(error), false) => format!("{} ({error})", status.cloud.state),
        _ => status.cloud.state.clone(),
    };
    format!(
        "CoLink Desktop {} ({variant} build, pid {})\nAccount  {account}\nDevice   {device}\nCloud    {cloud}\n",
        status.app.version, status.app.pid
    )
}

fn format_devices(devices: &[Device]) -> String {
    if devices.is_empty() {
        return "No devices.\n".to_string();
    }
    let rows: Vec<[String; 5]> = devices
        .iter()
        .map(|device| {
            [
                device.name.clone(),
                device.device_type.clone(),
                if device.online { "online" } else { "offline" }.to_string(),
                device.active_route.clone().unwrap_or_else(|| "-".to_string()),
                device.id.clone(),
            ]
        })
        .collect();
    table(&["NAME", "TYPE", "STATUS", "ROUTE", "ID"], &rows)
}

/// Left-aligned columns padded by display width, so CJK names line up.
fn table<const N: usize>(header: &[&str; N], rows: &[[String; N]]) -> String {
    let mut widths = header.map(UnicodeWidthStr::width);
    for row in rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.width());
        }
    }
    let mut output = String::new();
    let mut push_row = |cells: [&str; N]| {
        let mut line = String::new();
        for (index, cell) in cells.iter().enumerate() {
            line.push_str(cell);
            if index + 1 < N {
                line.push_str(&" ".repeat(widths[index] - cell.width() + 2));
            }
        }
        output.push_str(line.trim_end());
        output.push('\n');
    };
    push_row(*header);
    for row in rows {
        push_row(row.each_ref().map(String::as_str));
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use colink_control::{Account, AppInfo, CloudInfo, LocalDevice};

    fn device(name: &str, online: bool, route: Option<&str>) -> Device {
        Device {
            id: format!("id-{name}"),
            name: name.to_string(),
            device_type: "android".to_string(),
            online,
            active_route: route.map(str::to_string),
            lan_available: route == Some("lan"),
            cloud_available: true,
            last_seen: None,
            verified: true,
        }
    }

    #[test]
    fn devices_table_aligns_wide_characters() {
        let output = format_devices(&[device("小米手机", true, Some("lan")), device("Pad", false, None)]);
        assert_eq!(
            output,
            "NAME      TYPE     STATUS   ROUTE  ID\n\
             小米手机  android  online   lan    id-小米手机\n\
             Pad       android  offline  -      id-Pad\n"
        );
    }

    #[test]
    fn empty_device_list_says_so() {
        assert_eq!(format_devices(&[]), "No devices.\n");
    }

    fn status(account: Option<&str>, connected: bool, last_error: Option<&str>) -> StatusResult {
        StatusResult {
            app: AppInfo { version: "1.2.3".into(), variant: BuildVariant::Debug, pid: 42 },
            account: account.map(|name| Account { user_id: "u1".into(), username: name.into() }),
            device: Some(LocalDevice { id: "d1".into(), name: "Desk".into(), device_type: "windows".into() }),
            cloud: CloudInfo {
                state: if connected { "connected" } else { "disconnected" }.into(),
                connected,
                last_error: last_error.map(str::to_string),
            },
        }
    }

    #[test]
    fn status_text_lists_each_part() {
        assert_eq!(
            format_status(&status(Some("alice"), true, None)),
            "CoLink Desktop 1.2.3 (debug build, pid 42)\nAccount  alice\nDevice   Desk (windows, d1)\nCloud    connected\n"
        );
        let signed_out = format_status(&status(None, false, Some("timeout")));
        assert!(signed_out.contains("Account  not signed in\n"));
        assert!(signed_out.contains("Cloud    disconnected (timeout)\n"));
    }

    #[test]
    fn json_output_uses_wire_field_names() {
        let output = render(true, &vec![device("Pad", true, Some("cloud"))], |_| String::new()).unwrap();
        let value: serde_json::Value = serde_json::from_str(&output).unwrap();
        assert_eq!(value[0]["type"], "android");
        assert_eq!(value[0]["activeRoute"], "cloud");
        assert!(output.ends_with('\n'));
    }

    #[test]
    fn command_line_parses() {
        let cli = Cli::try_parse_from(["colink", "devices", "--refresh", "--json", "--instance", "debug"]).unwrap();
        assert!(cli.json);
        assert_eq!(cli.instance, Instance::Debug);
        assert!(matches!(cli.command, Command::Devices { refresh: true }));
        assert!(Cli::try_parse_from(["colink"]).is_err());
        assert!(Cli::try_parse_from(["colink", "--instance", "beta", "status"]).is_err());
    }
}
