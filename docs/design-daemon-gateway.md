# Design: Daemon-Hosted Gateway

**Status:** implemented (Rust side); kept in sync with the daemon source · **Owner:** project lead

## Topology

The gateway (`anima-channel`, WS on 6121) moves from the desktop app into the
always-on user-session daemon. The app becomes another thin WS client.

```text
external clients (Flutter app, VS Code, scripts)
        │ ws://[host]:6121   wss://[host]:6121 (TLS flag)
        ▼
   anima-daemon          org.moeru.airi.Daemon1 (D-Bus control)
        │                 GetGatewayConfig / ApplyGatewayConfig /
        │                 RegenerateGatewayToken
        ▼
   anima-channel         rustls acceptor, Session state machine,
        │                typed wire frames (see crates/anima-channel/src/wire.rs)
        ▼
   TCP 6121             loopback default; LAN/VPN/tailnet via 0.0.0.0 + TLS
```

## Decisions

- **Single binder.** The daemon is the preferred binder of port 6121; the
  Flutter app (`apps/flutter`) binds only when the daemon does not answer on the session bus (the deleted Electrobun app is no longer a fallback binder). Port contention during
  transition: the daemon retries periodically and reports
  `bound: false` + `lastError`; awareness is unaffected either way.
- **Config adoption.** The desktop app's `<userData>/server-channel-config.json`
  (Electrobun/Electron `createConfig`) is adopted by *copying* into the
  daemon-owned path on first run, **preserving `authToken` and `tlsConfig`**,
  so paired devices and TLS settings survive the migration. The copy is
  authoritative afterwards; `AIRI_SERVER_CHANNEL_CONFIG` overrides everything
  and is used write-through.
- **TLS is always available; loopback `ws://` is the local default.** `ws://`
  for local is good, wss stays mandatory beyond
  loopback. **Transport policy is enforced in code:** `tlsConfig` on / flag
  off binds plaintext only when the hostname is loopback; any non-loopback
  hostname (`0.0.0.0`, LAN IP, mDNS/tailnet DNS) is **wss-only regardless of
  the flag** (forced, logged, audited via the D-Bus apply path). The forced
  value never rewrites the stored flag, so switching back to loopback
  restores plaintext. `tlsConfig` remains an opaque flag: absent/`null` =
  plaintext (loopback-only); present (`{}`) = `wss://` with a locally minted
  CA + SAN-covered leaf (SANs: localhost, loopback IPs, host LAN IPs,
  configured hostname). The CA lives next to the config (`certs/`) and is
  reused; only the leaf re-mints on SAN drift. Client trust of the local CA
  is a deliberate, user-visible step (same model as mkcert).
- **No public relay.** Internet exposure would need per-client tokens,
  revocation and rate limiting — none of which exist. LAN/VPN/tailnet only.

## Security posture (threat model)

"Is `ws://` on loopback open?" No — connection is gated by the mandatory
first-message auth handshake with the `authToken` (random 122-bit UUID,
close 1008 on failure) in both `ws://` and `wss://` modes. What differs is
what an attacker can *learn* before that gate:

- **Same-uid processes (local malware)**: no difference between `ws` and
  `wss` — same-uid can read `config.json` (0600, owner-only) or the CA key
  (0600) directly and authenticate as a client.
  Transport crypto does not help against an attacker who already owns the
  user's files. The mitigations here are OS sandboxing of other processes,
  not transport.
- **Other-uid local users**: mitigated by the **0600** token/config file
  (previously world-readable — fixed), and by loopback binding (no LAN
  exposure). `wss` on loopback adds only defense-in-depth here.
- **LAN/VPN peers (non-loopback bind)**: `ws://` would let anyone on the
  segment sniff the token in flight; this is why **non-loopback is forced
  `wss://`**. Private CA mint + client-side trust is the entry cost.
- **Remote internet**: unsupported. Token-only auth is not revocation- or
  rate-limit-capable for hostile networks.
- Treat the local CA private key exactly like the token: 0600, never leaves
  the host except via the client-trust install step (also 0600 handling).
- **Same-uid session access is accepted.** Any process running in the user's
  session can call the token-bearing verbs on `org.moeru.airi.Daemon1` —
  `GetGatewayConfig` (returns the auth token), `ApplyGatewayConfig` (rebind /
  rotate TLS flag), `RegenerateGatewayToken` (evicts every paired client).
  No sender authorization is enforced (no polkit, no caller allowlist); the
  session bus is treated as same-user-trusted, exactly as `config.json` (0600)
  is. Protection is OS sandboxing of other processes, not the bus. This is a
  deliberate decision; if you want it enforced, it is a policy change, not a
  code fix.
- **D-Bus is the control plane.** `GetGatewayConfig` (read; audited nothing —
  read-only), `ApplyGatewayConfig` (Electron-handler payload shape:
  `{ websocketTlsConfig?, authToken?, hostname? }`; empty token keeps,
  `null` disables TLS, `{}` enables; audited), `RegenerateGatewayToken`
  (audited; affects new connections; live sessions keep their already-
  authenticated state — same as the in-app server today).
- **Protocol stays 1** — everything is additive.

## Implementation notes

- `crates/anima-channel`: `certs` module (rcgen local-CA + leaf minting,
  sidecar staleness detection, `0600` key storage), rustls accept loop
  (`wss://`), `tlsConfig` round-trips in `ChannelConfig`.
- `crates/anima-daemon`: `gateway` module — config adoption, listener
  lifecycle, periodic bind retry, D-Bus methods, audit of mutations,
  `--no-gateway` escape hatch.
- `packaging/systemd/airi-daemon.service`: `AF_INET`/`AF_INET6` allowed,
  `ReadWritePaths` += server-channel dir, `MemoryMax=256M`.
- Verification: Rust round-trip TLS test (mint → bind → upgrade → auth →
  `rpc runtime.ping` over `wss://`); D-Bus smoke against a
  `dbus-run-session` bus (Get/Apply/Regenerate/bad-payload);
  `openssl s_client` against the minted CA. Unit + integration suites in
  `cargo test --workspace --locked` cover the CA/leaf consistency check,
  atomic writes, lockdown reason set, and apply/rotation paths.

## Transport alternatives (considered, parked)

**Unix Domain Sockets (Linux/macOS) / named pipes (Windows) for local clients.**
Real advantages: kernel-enforced peer identity (`SO_PEERCRED` / `getpeereid` /
pipe ACLs) instead of the shared auth token on disk, no port to contend for
(6121 contention vanishes), marginally lower latency.

Why it's not the data plane:

- **The largest consumer at the time couldn't use it.** The then Electrobun/CEF renderer (since deleted)
  is a browser context: no raw sockets, no named pipes. A local-socket design
  either leaves the renderer on WS (the abstraction buys nothing) or adds a
  main-process WS↔socket proxy (strictly worse than loopback WS).
- **Remote/mobile clients can't use it at all.** The unified Rust native app
  (Android/iOS/desktop) and any LAN/VPN/tailnet client need a network
  transport; maintaining two data-plane transports (UDS + WS+TLS) means two
  implementations, two auth stories, two test matrices — and the browser
  path forces WS to exist anyway.
- **The kernel-auth benefit already exists for the control plane on Linux:**
  D-Bus/session-bus policy + bus-name ownership gives `org.moeru.airi.Daemon1`
  exactly what UDS 0600 grants, for exactly the privileged verbs that need
  it (config apply, token rotation, kill switch).
- Windows named pipes are first-class but not source-compatible with UDS
  code, and the daemon's data path is hand-rolled threads (no tokio in
  `anima-channel`), so "both" means platform `cfg` + duplicated accept loops.
- Performance is not a reason here: message rate is human-cadence, payloads
  are KBs. TCP loopback overhead is unmeasurable in this profile.

**gRPC.** Would buy protobuf schema evolution, deadlines, codegen, streaming,
health checks. Costs: browsers/CEF cannot speak native gRPC (grpc-web needs a
proxy hop — we have none), every TS/Python client gains a codegen step, the
existing eventa/plugin-protocol/JSON stack *and* the D2 Rust-canonical wire
types would be duplicated or thrown away, tonic/prost build weight lands in a
workspace with deliberately hand-rolled hot paths, and the message profile
(tiny, human-cadence) makes HTTP/2 multiplexing worthless. Already rejected
once in the library recon (no jsonrpsee/tarpc/tonic/socketioxide); unchanged.

**What we do instead (recorded):** control plane = D-Bus session bus on
Linux (kernel-authenticated, local-only privileged verbs; the renderer/native
apps re-back to it). Data plane = WS everywhere, `wss://` with
the minted local CA for anything beyond loopback. Window/Unix paths: parked.

**A cheap future option, not taken now:** `anima-channel` already wraps every
connection in a `ConnectionStream` enum (plain or TLS) over the same
`Read`+`Write` handler. A `cfg(unix)` UnixListener variant for *native-only*
hot paths (e.g. if the daemon ever pipes high-rate mic/TTS audio) is a small
additive change — never for the webview or mobile. Revisit if profiling ever
says otherwise.

## Pending / known gaps

- **Increment 2 (app side): implemented.** The Flutter gateway path talks to the
  D-Bus verbs via `busctl --user --json=short` (no new deps; `apps/flutter/lib/connection/linux_gateway_discovery.dart`); the app binds
  6121 only when the daemon does not answer on the session bus; the renderer
  derives `ws://` / `wss://` from the daemon-reported flag. Rust serde types
  define the gateway wire format. CI checks shared golden JSON for drift with
  `export-golden-fixtures --check` and tests the Dart codec against those fixtures.
- Token rotation does not force-close live connections. If we want
  kill-on-rotate, the server needs tracked connection handles.
- LAN clients need the CA (`websocket-ca-cert.pem`) installed/trusted —
  distribution is a UX step not yet designed (show path/fingerprint in
  settings UI?). The former `AIRI_DEVTOOLS_PEERS` / `packages/server-runtime` devtools knob was deleted with the JS toolchain and has no live equivalent.
- `renderer.*` handlers: `Gateway::renderer_handlers` (`crates/anima-daemon/src/gateway.rs:978`) registers **110** RPC handler insertions (110 literal `m.insert("...")` names, all distinct; `mcp.tools_call` is a literal insert at `gateway.rs:3962`). The feature set includes `core.status`, `providers.*`, `settings.get`/`.set`, `display-model.resolve`, `vault.*`, `sessions.media.scrub`, `chat.send`/`.cancel`/`.history`, `stmm.*`, `journal.*`, `retrieval.status`, `cards.*`, `sessions.*`, `discord.status`/`.start`/`.stop`, 7 `mcp.*` names (`config.get`/`config.set`/`list_servers`/`status`/`test`/`tools_call`/`tools_list`), 13 `acp.*` names (`answer_permission`/`cancel`/`close_session`/`create_session`/`delete_session`/`list_agents`/`list_sessions`/`load_session`/`prompt`/`resume_session`/`run`/`set_config_option`/`set_mode`), 4 `dating_sim.*` verbs, 3 `echo.*` verbs, `speech.synthesize`, `stt.transcribe`, 3 `live_session.*` verbs (`connect`/`send`/`close`), 3 `stt_session.*` verbs (`connect`/`send`/`close`), `llm.complete` and `vision.describe`. `acp.list_agents` (registry read), `sessions.auto_title` (auto-title runs in core after the first reply) and `providers.models` (saved + unsaved probe) are implemented, not stubs. Six channel built-ins (`dispatch.rs`: `runtime.ping`/`runtime.status`, `gateway.config`/`gateway.auth`, `event.subscribe`/`event.unsubscribe`) are separate from the 110 insertions. `core.status` (backed by `CoreService::status_reply()`, `crates/anima-daemon/src/core.rs`) returns sanitized `CoreStatusReply` JSON on healthy or sanitized `Err("core unavailable: ...")` on unavailable. No embedder progress callbacks are registered in the daemon. Gateway control verbs remain on D-Bus (`GetGatewayConfig`/`ApplyGatewayConfig`/`RegenerateGatewayToken`). **Mutating and process-spawning WS verbs are gated behind a strict `"allowActions": true` opt-in in `server-channel/config.json`, plus `"allowRemoteActions": true` on any non-loopback bind** (airi-f03; the gate is re-read per call and uses the effective bind hostname `is_loopback_hostname`): `settings.set`, `providers.save`/`.delete`, `vault.archive.apply`, `sessions.media.scrub`, `chat.send`/`.cancel`, `stmm.upsert`/`.rebuild`, `journal.append`, `cards.import`/`.create`/`.update`/`.delete`/`.metadata.set`, `sessions.import`/`.delete`, every `mcp.*` name (network egress + subprocess) and all subprocess-spawning `acp.*` verbs (`acp.run`, `acp.prompt`, `acp.list_sessions`). Anything other than literal JSON `true` — missing file, missing key, wrong type, invalid JSON — denies with `rpc_actions_disabled`; a non-loopback bind (LAN/VPN/tailnet, `0.0.0.0`, tailnet DNS) additionally requires `"allowRemoteActions": true`. The error text names the flag/path or the hostname requirement, never the config contents or auth token. **Provisioning:** the healed default config (`ChannelConfig::healed()`, `crates/anima-channel/src/config.rs`) writes `"allowActions": true` because the default deployment is the single-user loopback daemon whose thin clients need the mutating verbs out of the box; upgrading to a non-loopback hostname does NOT keep mutating verbs enabled — the operator must move back to loopback or the gate stays closed (fail-closed). The flag survives D-Bus config rewrites (`Gateway::persist` re-injects it) and config reloads (`parse_config` preserves literal `true`), but config *healing* (unparseable config → fresh token) drops it — fail-closed. Read-only verbs (`core.status`, `providers.list`/`.models`, `settings.get`, `vault.status`/`.secret_key_policy`/`.archive.collect`/`.archive.inspect`, `chat.history`, `stmm.list`, `journal.search`, `retrieval.status`, `cards.list`/`.get`/`.metadata`, `sessions.list`/`.export`/`.auto_title`, `acp.list_agents`) stay ungated. All other `renderer.<method>` still reply `rpc_not_implemented`.
