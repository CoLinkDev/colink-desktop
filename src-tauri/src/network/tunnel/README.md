# Desktop tunnel transport

This module implements the server tunnel REST endpoints, the `/tunnel/v1` node
connection, and ordinary TLS 1.3 + HTTP/1.1 directly over the resulting byte
stream. It is infrastructure for future business protocols. It does not enable
or change any business feature or existing LAN/cloud transport.

The node tunnel is intentionally a dumb byte stream. Device identity is used only
for the signed REST control requests; the node transport has no trust store,
custom secure channel, application framing, tunnel generation, replacement
registry, or pre-pairing reconnect policy.

## Public API

REST:

- `TunnelRestClient::availability()` calls
  `GET /api/v1/tunnels/availability` and reports only whether tunnels are
  available. Unknown response fields are ignored for compatibility.
- `AllocateTunnelRequest::new(peer_device_id)` creates a UUID v4 `requestId`.
  Allocation requests contain only `peerDeviceId` and `requestId`; the caller's
  device ID comes from the signed request header.
- `TunnelRestClient::allocate(&request)` retries only transport/timeout failures,
  rebuilding the request with the same body and `requestId` but a fresh timestamp,
  nonce, and signature, so a lost response is idempotent.
- `TunnelRestClient::ticket(tunnel_id)` obtains the caller's own side's ticket.
  Its response model contains only the connection fields.
- `TunnelRestClient::cancel(tunnel_id)` cancels an unpaired tunnel with
  `DELETE /api/v1/tunnels/{tunnelId}`.
- All four REST methods sign the exact request target and transmitted body with
  the logged-in account's device Ed25519 key. `2021` triggers one public-key sync
  and retry, `2022` updates an in-memory server-time offset shared by client
  clones and retries once, and `2020` is not retried.
- Allocation and ticket deadlines are parsed from `ticketExpiresInMs` and
  `exchangeExpiresInMs` as relative durations.
- `TunnelError` maps the shared REST errors and the current tunnel errors
  `7001` and `7003`-`7009`. `7007` remains a distinct typed error for business
  protocol quota backoff. Removed or future error codes, including `7002`,
  remain generic protocol errors. A plain `404` or `405` without a CoLink
  envelope maps to `TunnelError::Unsupported`.

Node transport:

- `NodeConnector::connect(node_url, ticket)` sends the ticket only as
  `Authorization: Bearer ...`, waits for `{"type":"paired"}`, and returns a
  `TunnelStream`.
- `TunnelStream` implements Tokio `AsyncRead + AsyncWrite`. WebSocket message
  boundaries are hidden; writes are emitted as binary messages no larger than
  64 KiB. Incoming messages and internal queues are bounded.
- `TunnelStream::closer()` returns a `TunnelCloser`. Retain it before moving the
  stream into TLS. `TunnelCloser::close_normal()` sends WebSocket close `1000`,
  and `wait_ended()` reports the typed terminal result.
- `NodeClose` covers `1000`, `1003`, `1008`, `1009`, `4001`-`4009`, unknown
  private `4xxx`, and other abnormal codes. `NodeRejection` covers HTTP `401`,
  `409`, and `503` upgrade rejections. `4008` is an abnormal tunnel end;
  `4009` reports cancellation. Business code that initiated cancellation does
  not start another recovery action for that close. This module does not
  reconnect.

TLS and HTTP/1.1:

- `TunnelHttpServerConfig::new(cert_chain, private_key)` builds a TLS 1.3-only
  server config. `generate_ephemeral()` uses the same P-256 self-signed
  certificate generator as the existing LAN HTTPS path.
- `serve_http1(stream, config, service)` accepts TLS and serves a Hyper
  HTTP/1.1 service directly on the supplied stream.
- `connect_http1(stream, lowercase_sha256_fingerprint)` performs TLS 1.3 with
  the shared LAN certificate-pin verifier (no CA validation and no dependency
  on SNI), then returns a `TunnelHttpClient`.
- `TunnelHttpClient::request(...)` sends HTTP/1.1 requests. `finish()` sends TLS
  `close_notify` and returns the original tunnel stream. `serve_http1` likewise
  returns its original stream after TLS shutdown. Keep that returned stream
  alive until the `TunnelCloser` has observed or sent WebSocket close `1000`.
- Certificate mismatches and truncated TLS streams have distinct typed errors.

The HTTP helpers use `http_body_util::Full<bytes::Bytes>` for request and response
bodies. A business protocol that needs different body streaming can build on the
same TLS config and pinning primitives when that protocol is specified.

## Tests

From `src-tauri`:

```powershell
cargo test network::tunnel::
```

The default suite uses in-process REST and node fixtures. It covers the shared
signature vectors, all four signed REST methods, retry recovery and bounds,
relative deadline parsing, all REST error mappings, unsupported detection,
same-`requestId` retry after a lost allocation response, authorization header
handling, pairing gates, binary-only forwarding, all node close/rejection
mappings, odd WebSocket chunk boundaries, bounded multi-MiB transfer, ping/pong,
clean close, abnormal disconnect, TLS pin success/failure, bearer rejection,
4 MiB HTTP bodies in both directions, and TLS truncation.

## Cross-implementation interop (opt-in)

The ignored `network::tunnel::interop_tests::tunnel_interop` test implements
`Docs.local/tunnel-impl/interop.md`. Its data path uses the production
`NodeConnector`, `serve_http1`, and `connect_http1`; the fixture supplies the
real node URL and single-use ticket.

Set these variables for each process:

- `COLINK_TUNNEL_INTEROP_FIXTURE=<fixture path>`
- `COLINK_TUNNEL_INTEROP_DEVICE=<deviceId played by this process>`
- optionally `COLINK_TUNNEL_INTEROP_EXPECT=fingerprint-mismatch` for both
  processes in the negative run; the client flips the pin and the server verifies
  that no HTTP request arrived

PowerShell example, from `src-tauri`:

```powershell
$env:COLINK_TUNNEL_INTEROP_FIXTURE = 'C:\FileRepo\Projects\CoLink\Docs.local\tunnel-impl\interop-fixture.json'
$env:COLINK_TUNNEL_INTEROP_DEVICE = '660e8400-e29b-41d4-a716-446655440001'
cargo test network::tunnel::interop_tests::tunnel_interop -- --exact --ignored --nocapture
```

Run the peer process with the other device ID against the same fresh fixture.
Tickets are single use, so every run needs a new fixture. The `tlsRole: server`
process
atomically writes `<fixture>.fingerprint`; the client waits up to 60 seconds for
a lowercase-hex fingerprint at least as new as the fixture, rejecting stale or
malformed files before consuming its single-use ticket. Success prints exactly:

```text
INTEROP OK side=<side> tlsRole=<tlsRole> sent=<bytes> received=<bytes>
```

Failure prints `INTEROP FAIL side=<side> tlsRole=<tlsRole> error=<typed error>` before the test
fails. Selecting the ignored test without the required variables prints
`INTEROP SKIP` and performs no network activity.
