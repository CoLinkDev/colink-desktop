# `colink` CLI

Command-line interface for a running CoLink Desktop instance. It lets scripts and AI agents inspect status and devices, send messages and files, browse remote filesystems, and manage notes.

## Installation and PATH

`colink` is bundled alongside the main CoLink Desktop executable using Tauri's sidecar mechanism (`bundle.externalBin`).

- **Windows (NSIS installer):** `colink.exe` is installed in the same directory as `CoLink Desktop.exe`. The installer appends that directory to the current user's `PATH` (`HKCU\Environment\Path`), skips duplicates, and removes only its own entry on uninstall. Open a new terminal to pick up the updated `PATH`.
- **macOS:** Tauri places sidecars beside the main executable inside the app bundle (`/Applications/CoLink Desktop.app/Contents/MacOS/colink`). Create a symlink manually if you want it on `PATH`:
  ```sh
  sudo ln -sf "/Applications/CoLink Desktop.app/Contents/MacOS/colink" /usr/local/bin/colink
  ```
- **Linux:** Tauri places sidecars beside the main executable in the installation directory. Symlink `colink` into a directory on your `PATH`, for example:
  ```sh
  ln -sf "<install-dir>/colink" ~/.local/bin/colink
  ```

See the Tauri sidecar documentation for details: https://v2.tauri.app/develop/sidecar/

## Settings

In CoLink Desktop Settings:

| Setting | Default | Meaning |
| --- | --- | --- |
| Allow command-line control (`cli_control_enabled`) | `true` | Starts the local control HTTP server and publishes its discovery file. |
| Allow requests from web pages (`cli_control_allow_browser`) | `false` | Allows browser origins (CORS). A valid bearer token is still required. |
| Allow access from other addresses (`cli_control_allow_remote`) | `false` | Binds to `0.0.0.0` instead of `127.0.0.1`. Tokens travel unencrypted over the network. |

## Commands

Global flags: `--instance <release|debug>`, `--json`.

Devices can be specified by id or name (exact match, then case-insensitive). Prefer ids from `colink devices --json` in automation.

### Status and devices
- `colink status` — App version, variant, account, local device, and cloud state.
- `colink devices [--refresh]` — Other devices on the account and their routes.

### Messages, transfers, and offers
- `colink send text --to <device> <text...>` — Send text (`-` reads stdin).
- `colink send file --to <device> <paths...> [--wait] [--timeout <secs>]` — Send files or folders.
- `colink messages [--device <d>] [--since <unix-ms>] [--limit <1-500>]` — Recent messages, oldest first.
- `colink transfers [--device <d>] [--limit <1-500>]` — Recent transfers, newest updated first.
- `colink transfer show <id>` / `wait <id> [--timeout <secs>]` / `cancel <id>`.
- `colink offers` / `offers accept <id> [--to-dir <path>]` / `offers reject <id>`.

### Remote files (`fs`)
Remote paths refer to the other device's filesystem; local paths refer to the computer running CoLink Desktop.
- `colink fs roots --device <d>` — List root directories or drives.
- `colink fs ls --device <d> <path> [--offset N | --all]` — List a remote directory.
- `colink fs get --device <d> <remote-path> [--wait] [--timeout <secs>]` — Download a remote file or directory. Downloads are auto-accepted into the app's configured receive folder.
- `colink fs put --device <d> <local-path> <remote-path> [--wait] [--timeout <secs>]` — Upload to a full destination path on the remote device (must not exist yet).
- `colink fs wait <id> [--timeout <secs>]` — Wait for a `get`/`put` request and its transfer.

### Notes
- `colink notes [--tag <name>] [--query <text>]` — List notes, most recently updated first.
- `colink notes show <id>` — Print metadata and raw markdown body.
- `colink notes create --title <t> [--tag <name>]... (--body <text> | --body-file <path|->)` — Create a note (`--tag` requires existing tag names).
- `colink notes update <id> [--title <t>] [--tag <name>]... [--body <text> | --body-file <path|->]` — Update one or more fields (`--tag` replaces all tags; conflicted notes are rejected).
- `colink notes tags` — List existing tags.
- `colink notes delete <id>` — Request note deletion; requires confirmation in the CoLink Desktop window.

## JSON output and exit codes

Pass `--json` for machine-readable output on stdout. Errors go to stderr as `{"error":{"code":"...","message":"..."}}`.

| Code | Meaning |
| --- | --- |
| `0` | Success |
| `1` | Other error (incompatible API version, internal error) |
| `2` | Invalid command line |
| `3` | CoLink Desktop is not running (or no discovery file) |
| `4` | Refused: control disabled, unauthorized/forbidden, or declined in CoLink Desktop |
| `5` | Operation failed, bad request, not found, request/transfer did not complete, or `--timeout` passed |

## Environment variables

- `COLINK_INSTANCE` — Default for `--instance` (`release` or `debug`).
- `COLINK_CONTROL_FILE` — Explicit path to the `control.json` discovery file.
- `COLINK_CONTROL_HOST` — Connect to another host instead of `127.0.0.1` (requires `cli_control_allow_remote`).

## Security model

- While enabled, the app generates a fresh 256-bit random bearer token on start and writes it to `control.json` in its user-private app data directory (`0600` on Unix).
- Requests bind to `127.0.0.1` and reject browser origins and non-loopback `Host` headers unless explicitly enabled in Settings.
- Destructive actions (currently `notes.delete`) cannot be approved by the CLI or token alone. They bring CoLink Desktop to the foreground and wait up to 100 seconds for a human click (otherwise returning exit code `4`, JSON code `declined`).
- Note edits and deletes update the local database immediately, emit `notes-updated` to refresh the UI, and enter the normal cloud sync queue.
