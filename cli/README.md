# `colink` CLI

Command-line interface for a running CoLink Desktop instance. It lets scripts and AI agents inspect status, manage accounts/settings/devices/pairing, check and install updates, send messages and files, browse remote filesystems, and manage synced notes.

## Installation and PATH

`colink` is bundled alongside the main CoLink Desktop executable using Tauri's sidecar mechanism (`bundle.externalBin`).

- **Windows (NSIS installer):** `colink.exe` is installed beside `CoLink Desktop.exe`. The installer appends the install directory to `HKCU\Environment\Path`, skips duplicates, and removes only its own entry on uninstall. Open a new terminal to pick up the updated `PATH`.
- **macOS:** Symlink from the app bundle:
  ```sh
  sudo ln -sf "/Applications/CoLink Desktop.app/Contents/MacOS/colink" /usr/local/bin/colink
  ```
- **Linux:** Symlink from beside the main executable in the install directory:
  ```sh
  ln -sf "<install-dir>/colink" ~/.local/bin/colink
  ```

See https://v2.tauri.app/develop/sidecar/ for Tauri's sidecar placement rules.

## Settings

In CoLink Desktop Settings (and via `colink settings`):

| Setting | Default | CLI Access | Meaning |
| --- | --- | --- | --- |
| `serverUrl` | app default | writable | Sync server URL (`http://` or `https://`; changing while signed in logs out). |
| `autoStart` | `false` | writable | Start CoLink Desktop on sign-in. |
| `startMinimized` | `false` | writable | Start minimized to tray. |
| `downloadPath` | user Downloads | writable | Local receive folder (must be absolute and writable). |
| `autoAcceptFileOffers` | `false` | writable | Accept incoming transfers automatically. |
| `developerEnabled` | `false` | writable | Enable developer tools. |
| `recordTraffic` | `false` | writable | Record traffic events when developer tools are on. |
| `language` | system locale | writable | UI language code (`en`, `zh-CN`, `zh-TW`, `ja`, `ko`, `es`, `de`, `ru`). |
| `cliControlEnabled` | `true` | **read-only** | Enables the local control service and writes `control.json`. |
| `cliControlAllowBrowser` | `false` | **read-only** | Allows browser origins (CORS); token still required. |
| `cliControlAllowRemote` | `false` | **read-only** | Binds to `0.0.0.0` instead of `127.0.0.1`; token travels unencrypted. |

The three `cliControl*` keys can only be changed inside the CoLink Desktop UI; attempting to set them from the CLI returns exit code `4` (`forbidden`).

## Commands

Global flags: `--instance <release|debug>`, `--json`.

Devices are matched by id or name (exact, then case-insensitive). Prefer ids from `colink devices --json` in automation.

### Status, account, updates, and settings
- `colink status` — App version, variant, account, local device, and cloud state.
- `colink account` — Signed-in user and configured server URL.
- `colink login --user <email|name> [--server <url>] [--password-stdin]` — Sign in (loopback only).
- `colink register --email <e> --username <u> [--server <url>] [--password-stdin]` — Register and sign in (loopback only).
- `colink logout` — Sign out.
- `colink update` — Check for updates (exit code `0` whether available or not; check `available` in JSON).
- `colink update install` — Start automatic installation in the background (Windows only; app restarts when done).
- `colink settings` — List all settings (`cliControl*` marked `(read-only)`).
- `colink settings set <key>=<value> [<key>=<value>...]` — Update writable settings (`downloadPath` resolved to absolute).

### Devices and LAN pairing
- `colink devices [--refresh]` — List other devices on the account.
- `colink devices rename <device|self> <new-name>` — Rename a device or this computer.
- `colink devices remove <device>` — Remove another device from the account.
- `colink devices rotate-key <device|self>` — Rotate a device's or this computer's key.
- `colink devices forget-lan <device>` — Forget LAN pairing trust for another device.
- `colink pair candidates` — List discoverable LAN pairing candidates.
- `colink pair code` — Generate a one-time pairing string (`colink://pair/v2?...`).
- `colink pair start <candidate>` — Start pairing with a candidate (id or name).
- `colink pair requests` — List pending pairing requests.
- `colink pair accept <request-id>` / `reject <request-id>` — Answer a pending request.

### Messages, transfers, and offers
- `colink send text --to <device> <text...>` (`-` reads stdin)
- `colink send file --to <device> <paths...> [--wait] [--timeout <secs>]`
- `colink messages [--device <d>] [--since <unix-ms>] [--limit <1-500>]`
- `colink transfers [--device <d>] [--limit <1-500>]`
- `colink transfer show <id>` / `wait <id> [--timeout <secs>]` / `cancel <id>`
- `colink offers` / `offers accept <id> [--to-dir <path>]` / `offers reject <id>`

### Remote files (`fs`)
Remote paths refer to the peer device; local paths refer to the computer running CoLink Desktop.
- `colink fs roots --device <d>`
- `colink fs ls --device <d> <path> [--offset N | --all]`
- `colink fs get --device <d> <remote-path> [--wait] [--timeout <secs>]` (auto-accepted into receive folder)
- `colink fs put --device <d> <local-path> <remote-path> [--wait] [--timeout <secs>]` (full absent destination path)
- `colink fs wait <id> [--timeout <secs>]`

### Notes
- `colink notes [--tag <name>] [--query <text>]` — List notes (newest updated first).
- `colink notes show <id>` — Print metadata, markdown, and remote version when conflicted.
- `colink notes create --title <t> [--tag <name>]... (--body <text> | --body-file <path|->)`
- `colink notes update <id> [--title <t>] [--tag <name>]... [--body <text> | --body-file <path|->]`
- `colink notes delete <id>` — Delete a note immediately.
- `colink notes tags [create <name> | rename <name> <new-name> | delete <name>]`
- `colink notes attachments <note-id>` — List attachments on a note.
- `colink notes attach <note-id> <path> [--image|--file]` — Stage attachment, add to note, and append markdown link.
- `colink notes attachment get <attachment-id> [--to-dir <dir>]` — Locate cached file or copy without overwriting.
- `colink notes detach <note-id> <attachment-id>` — Remove reference from note and delete attachment.
- `colink notes sync` — Sync notes now (exits `5` if `status` is not `"ok"`, still printing JSON/text).
- `colink notes storage` — Show cloud note storage usage and limits.
- `colink notes resolve <id> --keep <local|remote|merged|confirm-delete|cancel-delete> [--title ...] [--body ... | --body-file ...]`

## JSON output and exit codes

Pass `--json` for JSON on stdout; errors go to stderr as `{"error":{"code":"...","message":"..."}}`.

| Code | Meaning |
| --- | --- |
| `0` | Success |
| `1` | Other error (incompatible API version, internal error) |
| `2` | Invalid command line |
| `3` | CoLink Desktop is not running (or no discovery file) |
| `4` | Refused: control disabled, unauthorized, or forbidden |
| `5` | Operation failed, bad request, not found, transfer/request did not complete, or `--timeout` passed |

## Environment variables

- `COLINK_INSTANCE` — Default for `--instance` (`release` or `debug`).
- `COLINK_CONTROL_FILE` — Explicit path to `control.json`.
- `COLINK_CONTROL_HOST` — Connect to another host instead of `127.0.0.1` (requires `cliControlAllowRemote`).

## Security model

- While enabled, CoLink Desktop generates a fresh 256-bit bearer token on start and writes `control.json` inside its user-private app data directory (`0600` on Unix).
- Requests bind to `127.0.0.1` and reject browser origins and non-loopback `Host` headers unless enabled in Settings.
- `account.login` and `account.register` only accept connections from loopback addresses even when `cliControlAllowRemote` is enabled.
- Passwords are never accepted as CLI flags; use interactive hidden input or `--password-stdin`. Passwords are redacted from debug formatting and never logged.
- `cliControl*` settings cannot be modified through the control API.
