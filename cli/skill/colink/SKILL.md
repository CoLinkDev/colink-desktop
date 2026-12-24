---
name: colink
description: Control a running CoLink Desktop app from the command line to manage accounts/settings/devices/pairing, check updates, send messages or files, browse remote files, and manage synced notes. Use when the user asks to interact with CoLink Desktop.
---

# Using `colink`

`colink` talks to the local CoLink Desktop control service. See [cli/README.md](../../README.md) for installation, full command reference, settings table, and security details.

## Core rules

1. **Check status first:** Run `colink status --json` before acting.
2. **Always pass `--json`:** Read stdout as JSON and stderr errors as `{"error":{"code","message"}}`.
3. **Use device IDs:** Call `colink devices --json` and use `id` rather than display names. Use `self` for `devices rename` / `devices rotate-key` on this computer.
4. **Wait for file transfers:** Pass `--wait` (and `--timeout <secs>` as needed) on `send file`, `fs get`, and `fs put`.
5. **Passwords & loopback rules:** Never pass passwords as CLI flags (no `--password` exists); `login` and `register` accept only interactive input or `--password-stdin` and work only from the local loopback address. Do not try to sign in/out or install updates unless the user explicitly asks.
6. **Read-only control settings:** `cliControlEnabled`, `cliControlAllowBrowser`, and `cliControlAllowRemote` cannot be changed from the CLI (returns exit `4` `forbidden`). Tell the user to change them in CoLink Desktop Settings.

## Handling exit codes

- `0`: Success (`update` returns `0` even when no update is available — inspect `available`).
- `2`: Invalid CLI flags — fix arguments.
- `3`: CoLink Desktop is not running — ask the user to start it.
- `4`: Refused (`disabled` / `unauthorized` / `forbidden`) — ask the user to enable command-line control or change the relevant toggle in Settings.
- `5`: Operation failed (`bad_request`, `not_found`, `failed`, `request_failed`, `transfer_not_completed`, `timeout`) — report `error.message` and follow any suggested next step.

## Workflow hints

- **Remote files (`fs`):** Remote paths refer to the peer; local paths refer to the CoLink Desktop host. `fs put` requires a full destination path that does not exist yet. `fs get` auto-accepts into the configured receive folder.
- **Notes:** Create tags with `notes tags create <name>` before tagging notes (`notes create`/`update` require existing tag names). For conflicted notes (`conflict: true`), run `notes show <id>` to inspect both local and remote versions, then `notes resolve <id> --keep <local|remote|merged|confirm-delete|cancel-delete>`. `notes delete <id>` deletes immediately. `notes sync` exits `5` when `status != "ok"` while still printing the outcome JSON.
- **Multiline note text:** Prefer `--body-file -` or a UTF-8 file.
