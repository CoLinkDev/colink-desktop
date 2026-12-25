# CoLink Desktop

Desktop client for CoLink — file transfer, text messaging, remote access, now-playing display, and CastBoard.

**Tech stack:** Tauri 2 · Rust · React 19 · TypeScript · Vite · Tailwind CSS · SQLite (rusqlite) · i18next

## Requirements

- [Rust toolchain](https://rustup.rs/)
- Node.js 20+ and [pnpm](https://pnpm.io/)
- Tauri prerequisites for your platform: https://tauri.app/start/prerequisites/

## Development

```sh
pnpm install
pnpm tauri:debug-dev
```

Vite serves the frontend on port 1420; Tauri connects to it automatically. In dev mode, CastBoard loads from an external dev server (default `http://127.0.0.1:5173`). Start the CastBoard dev server separately:

```sh
cd ../colink-castboard
pnpm install
pnpm dev
```

Override the CastBoard dev URL with `COLINK_CASTBOARD_DEV_URL` environment variable if needed.

## Build and release

```sh
# Unpackaged debug binary
pnpm tauri:debug-build

# Production installers
pnpm tauri build
```

- Windows: NSIS installer (`.exe`). When updater signing is configured, Tauri also creates a signed update archive (`.nsis.zip`) and its signature (`.nsis.zip.sig`).
- Ubuntu and Debian: Debian package (`.deb`), installed through the system package manager.
- macOS 13 or later: disk image (`.dmg`) for Apple silicon (`aarch64`) and Intel (`x64`). The app is ad-hoc signed and not notarized, so macOS blocks the first launch; approve it once with **Open Anyway** in System Settings → Privacy & Security, confirm **Open Anyway** again, and authenticate with Touch ID or an administrator password. Updates are downloaded manually from the update dialog. Because the ad-hoc signature changes with every build, macOS may ask again for local network, camera, and keychain access after an update.

On a Mac with only the Command Line Tools installed, set `CARGO_PROFILE_RELEASE_STRIP=false` for local release builds: their `strip` corrupts procedural macro libraries and the build fails with `can't find crate`.

Production builds download the immutable CastBoard release declared by `castboardVersion` in `package.json` and cache it under `node_modules/.cache/colink/castboard/`. To test an unreleased local CastBoard build, run `pnpm build` in that project and set `COLINK_CASTBOARD_LOCAL_PATH` to either its project root or its `dist/` directory before building Desktop.

### Windows update signing

The updater public key is committed in `src-tauri/tauri.conf.json`. Its corresponding private key must remain outside the repository and must never be replaced after a release has been distributed.

For a local signed Windows build, set the private key and password only for the current PowerShell session:

```powershell
$env:TAURI_SIGNING_PRIVATE_KEY = Get-Content -Raw "path\to\colink-desktop-updater.key"
$env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = Read-Host 'Tauri signing key password'
pnpm tauri build --bundles nsis
Remove-Item Env:TAURI_SIGNING_PRIVATE_KEY
Remove-Item Env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD
```

Do not commit the private key or its password. The local build outputs are under `src-tauri/target/release/bundle/nsis/`.

## Command-line tool

`colink` controls a running CoLink Desktop from scripts and AI agents through a local control service. Its source is in `cli/`, with the shared wire types in `control/`. `scripts/build-cli-sidecar.mjs` builds it before `tauri dev` and `tauri build`, and the installer ships it next to the app. See [cli/README.md](cli/README.md) for commands, exit codes, and the security model.

## Architecture

| Layer | Tech | Responsibilities |
|---|---|---|
| Frontend | React + Vite | UI, routing (hash router), server API calls |
| Backend | Rust (Tauri) | LAN networking, crypto, SQLite storage, system tray, IPC |

- **LAN discovery**: mdns-sd
- **LAN crypto**: ed25519-dalek (identity), x25519-dalek + hkdf + sha2 (session key), aes-gcm / chacha20poly1305
- **Music sync** (Now Playing / CastBoard): NetEase Cloud Music, QQ Music, Spotify
- **Local storage**: SQLite (device trust store, settings, logs)
- **Credentials**: system keyring
