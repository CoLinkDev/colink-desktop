# File Transfer v4 interop

The production-session interop runner is the ignored-by-configuration Rust test
`runtime::file_v4::interop_tests::production_session_engine_interop`. With no
`COLINK_FILE_V4_INTEROP_ROLE`, it returns immediately so ordinary test runs are
unaffected.

Run one test process for each role with a shared bus and private work directory:

```bash
cargo test --manifest-path src-tauri/Cargo.toml \
  production_session_engine_interop -- --nocapture
```

Set these variables on both processes:

- `COLINK_FILE_V4_INTEROP_ROLE`: `sender` or `receiver`
- `COLINK_FILE_V4_INTEROP_DEVICE`: this process's device UUID
- `COLINK_FILE_V4_INTEROP_PEER`: the other process's device UUID
- `COLINK_FILE_V4_INTEROP_BUS`: shared directory-message-bus path
- `COLINK_FILE_V4_INTEROP_WORK`: private process work path
- `COLINK_FILE_V4_INTEROP_SCENARIO`: `lan`, `tunnel`, or `lan-fail`
- `COLINK_FILE_V4_INTEROP_FAULTS`: `none`, `lossy`, or `cut-once`
- `COLINK_FILE_V4_INTEROP_TUNNEL_FIXTURE`: Go fixture path for tunnel scenarios

For tunnel and LAN-fallback runs, keep the fixture node's stdin open:

```bash
tail -f /dev/null | go run ./cmd/tunnel-interop \
  -fixture /tmp/file-v4/tunnel.json -requester-tls-role client
```

The tunnel fixture uses tunnel `side` (`requester` or `peer`) separately from
business `tlsRole` (`client` or `server`). File v4 always uses the receiver as
the requester/TLS client and the sender as the peer/TLS server.

The `route=` field in each success line is observation-based. A sender reports LAN
connections and paired tunnel streams it actually served; a receiver reports the
routes it attempted. Supplying a tunnel fixture does not by itself add `tunnel` to
the result.

Use the fixture requester device as the receiver and fixture peer device as the
sender. For `cut-once`, provide the fixture while selecting `lan`; the runner
cuts `big.bin` after exactly 8 MiB on LAN and verifies that recovery over the
tunnel sends `Range` and `If-Range`. A passing tunnel run must also show
`clientCloseCode=1000 serverCloseCode=1000` in the Go node output.
