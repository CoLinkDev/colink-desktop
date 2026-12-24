---
name: colink
description: Control a running CoLink Desktop app from the command line to send messages or files between devices, browse/transfer remote files, and read or edit synced notes. Use when the user asks to interact with CoLink devices, transfers, remote files, or notes.
---

# Using `colink`

`colink` talks to the local CoLink Desktop control service. See [cli/README.md](../../README.md) for installation, settings, full command flags, and security details.

## Core rules

1. **Always check status first:** Run `colink status --json` before doing anything else.
2. **Always pass `--json`:** Parse stdout as JSON and errors on stderr as `{"error":{"code","message"}}`.
3. **Use device IDs:** Call `colink devices --json` and pass the returned `id` rather than display names (names can collide or change).
4. **Wait for file transfers:** Use `--wait` (and `--timeout <secs>` when appropriate) on `send file`, `fs get`, and `fs put` so you know the final status and saved path.
5. **Respect desktop confirmation:** `notes delete` prompts the user inside the CoLink Desktop window (100 s timeout). Tell the user to confirm in the app. **Do not retry** if it returns `declined`.

## Handling exit codes

- `0`: Success.
- `2`: Invalid CLI arguments — fix your command flags.
- `3`: CoLink Desktop is not running — ask the user to start it and try again.
- `4`: Refused — check `error.code`:
  - `disabled` / `unauthorized` / `forbidden`: ask the user to turn on "Allow command-line control" (or the relevant access toggle) in CoLink Desktop Settings.
  - `declined`: the user rejected the confirmation or did not answer within 100 seconds. Stop and report; do not retry automatically.
- `5`: Operation failed (`bad_request`, `not_found`, `failed`, `request_failed`, `transfer_not_completed`, `timeout`) — inspect `error.message`, report it, and follow any suggested next step.

## Quick workflow hints

- Remote files (`fs`): paths are on the remote device; local paths are on the computer running CoLink Desktop. `fs put` requires a **full destination file/folder path** that does not exist yet (not a parent directory). `fs get` auto-accepts downloads into the configured receive folder.
- Notes: `notes create` and `notes update` accept only existing tag names from `colink notes tags --json`. Do not attempt to edit notes whose `conflict` is `true`; tell the user to resolve the conflict in CoLink Desktop first.
- Use `--body-file -` or a UTF-8 file for multiline note content to avoid shell quoting issues.
