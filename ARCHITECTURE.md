# ARCHITECTURE.md — Project Blueprint (Rust Core + Flutter Client)

> **Status: normative.** This document states the rules agents must follow. When code and this blueprint disagree, the code wins and this file must be corrected in the same change. Detail lives in [`docs/README.md`](./docs/README.md), [`docs/design-daemon-gateway.md`](./docs/design-daemon-gateway.md), [`docs/design-flutter-godot-pivot.md`](./docs/design-flutter-godot-pivot.md), [`docs/decision-bridge-scope.md`](./docs/decision-bridge-scope.md), and the parity ledger [`docs/feature-parity-checklist.md`](./docs/feature-parity-checklist.md). Names below use the repository's real crates; the `airi-protocol` / `airi-core` / `flutter-client` names in older proposals are reference-only aliases, not crates to create.

## 1. Core philosophy & licensing

- **One owner of truth.** `crates/anima-daemon` is the long-lived agent runtime. All state-changing business logic lives in Rust. `apps/flutter` is the primary and only active renderer on desktop and mobile. The Vue web UI and Electrobun desktop app were deleted 2026-12-13 (web-death C1–C3); git history is the sole behaviour reference, not a second authority. "Thin client" means no competing state writer — never a reduced feature surface.
- **Do not start** gateway trust-gate changes, the gated `airi-3cp` retirement, or a second state writer without explicit authorization. Godot and the Capacitor stage-pocket are purged; do not reintroduce them.

### Licensing (strict)

| Scope | License | Required action |
| --- | --- | --- |
| Anima code and documentation, including `crates/**`, `apps/flutter/**` and `packages/flutter_anima_render/**` | [MIT](./LICENSE) | Start new source files with `// SPDX-License-Identifier: MIT` using the language's comment syntax. Set `license = "MIT"` in each crate manifest. |
| Upstream-derived and other third-party code | Its original license | Preserve upstream headers and attribution. Never relicense upstream code or strip its notices. See [`LICENSES/`](./LICENSES) for license texts. |
| Golden JSON fixtures | Same license as their source | Regenerate fixtures with the source change and commit them together. Never edit fixtures by hand. |

Keep `packaging/LICENSE.txt` and `packages/flutter_anima_render/LICENSE` identical to the root [`LICENSE`](./LICENSE). Keep the Flutter copies of [`THIRD_PARTY_NOTICES.md`](./THIRD_PARTY_NOTICES.md) and `LICENSES/` in sync with the originals.

### Zero-lag startup (hard requirement)

- Time from process launch to a usable first character frame **plus gateway subscription must be < 200 ms** on the reference Linux development machine.
- Heavy subsystems (STT, TTS, local inference, vector DB, external gateways) initialize **lazily in background tasks** and attach through hot-plug module-status events. No eager model load, network call, or database migration may sit on the startup or first-frame path.
- Never block the UI isolate on I/O, model loading, or synthesis. A missing worker produces a degraded-but-live avatar, never a blank or frozen one.
- **Current status:** this budget is not yet instrumented. Any change that adds startup work must include a before/after timing measurement or an equivalent bounded-work argument in its bead evidence.

## 2. Repository structure

```text
/
├── Cargo.toml                  # Workspace root
├── ARCHITECTURE.md             # This blueprint
├── LICENSE                     # MIT license for Anima
├── LICENSES/                   # Project and third-party license texts
├── crates/                     # MIT — the Rust runtime core
│   ├── anima-channel/          # WS/wss :6121, auth handshake, wire DTOs + events (no heavy deps)
│   ├── anima-core/             # AppCore: settings, chat, cards, memory, grounding (state owner)
│   ├── anima-store/            # SQLite repositories and transactions
│   ├── anima-llm/              # LLM streaming clients, emotion-tag parsing
│   ├── anima-local-llm/        # Native GGUF/llama.cpp local inference (`llama-cpp-2` bindings, in-process)
│   ├── anima-speech/           # TTS clients, viseme/RMS seams, local audio cache
│   ├── anima-stt/              # Transcription workers
│   ├── anima-render/           # VRM/MMD/Spine native backends (Live2D gated)
│   ├── anima-mcp/              # MCP (Model Context Protocol) client (JSON-RPC 2.0 over stdio/HTTP)
│   ├── anima-mmd/              # MMD/PMX model and VMD motion parsers for the renderer
│   ├── anima-acp/              # ACP (Agent Client Protocol) agent client (stdio)
│   ├── anima-jsonrpc/          # Shared JSON-RPC 2.0 envelope helpers for stdio clients
│   ├── anima-a11y/             # AT-SPI2 accessibility-bus awareness (screen focus metadata)
│   └── anima-daemon/           # Session daemon: gateway host, D-Bus control, privileged integrations
├── apps/
│   └── flutter/                # MIT — sole active renderer (desktop + mobile)
├── packages/                   # MIT — flutter_anima_render (native render plugin)
└── docs/                       # Canonical design, parity ledger, ADRs
```

Reference-template mapping: `airi-protocol` → `anima-channel` + `wire.rs`; `airi-core` → `anima-core` / `AppCore`; `airi-modules` → daemon module lifecycle; `airi-llm` → `anima-llm`; `airi-audio` → `anima-speech` + `anima-stt` (client-local seams); `airi-server` → `anima-daemon` + `anima-channel`; `flutter-client` → `apps/flutter`.

## 3. Concurrency model: one state owner, message passing, strict priority

All mutable character/session state has exactly one owner: the daemon's `AppCore`/`CoreService`. Clients hold view state and client-local audio/render state only.

### Rules for agents writing Rust

1. **No new `Arc<Mutex<CharacterState>>`.** Do not share mutable character state across threads. Use `tokio::sync::mpsc` for work queues and `tokio::sync::broadcast` for events. The existing `CoreService` (`crates/anima-daemon/src/core.rs`) is the transitional owner — never widen it with hot-path mutable fields, and route new state through the daemon's repositories and event bus instead.
2. **Strict priority in the main loop.** Process in this order and never let a lower priority starve a higher one:

   | Priority | Event | Wire / source | Non-negotiable behaviour |
   | --- | --- | --- | --- |
   | 1 — highest | `CharacterEvent::UserInterrupt` | `chat.cancel` / VAD semantic | Immediately bump the turn/utterance id, drop the pending TTS queue, publish a terminal cue, and notify every client. |
   | 2 | `CharacterEvent::AudioFrameReady` | `lip_sync.rms` (~15–40 Hz, 20 ms target) | Keep audio and lip-sync smooth; never fabricate a frame from elapsed time; stale utterance/turn ids are dropped by clients. |
   | 3 | `CharacterEvent::UserMessage` / `CharacterEvent::LlmToken` | `chat.send` / `token.delta` (with `session_id`, `message_id`, `seq`) | Filter foreign sessions per the `token.delta` session guard in `chat_screen.dart` (`_composer.sessionId` vs `data['session_id']`, ~543-552) / `stage_overlay_state.dart`; cancelled/error finals are terminal even without `final: true`. |
   | 4 — lowest | `CharacterEvent::ModuleStatus` / `CharacterEvent::IdleTick` | module status, heartbeat, idle/proactivity | Best-effort only; may be skipped under load and must never block priorities 1–3. |

3. **CPU-bound work is off the async runtime.** Audio resampling, Opus encoding, and FFT/viseme math run in `tokio::task::spawn_blocking` or dedicated OS threads and report results through `mpsc`. Existing precedent: `crates/anima-speech/src/client_kokoro.rs` (`spawn_blocking` model download ~372, synthesis ~624).
4. **State transitions are a test contract.** `Idle → Listening → Thinking → Speaking → Interrupted → Listening` must have unit tests for every edge, including barge-in and failed/cancelled generations. *Current status:* the explicit state machine is not yet landed; turn state is expressed by streaming flags in `anima-core::chat` and the Flutter speech bridge. New turn-state code must add the transition tests as part of the change.

## 4. Client–server protocol (`anima-channel`)

One authenticated WebSocket/wss connection on port **6121**, loopback by default; **wss is mandatory beyond loopback** regardless of the config flag. The gateway config, token regeneration and bind state are controlled over the session D-Bus interface `org.moeru.airi.Daemon1` — never over an untrusted RPC.

### A. Control frames — UTF-8 JSON text

`GatewayClientFrame` / `GatewayServerFrame` in `crates/anima-channel/src/wire.rs` are internally tagged on `type`: `auth`, `module:authenticate`, `ping`/`pong`, `transport:connection:heartbeat`, and `rpc` with `{ action, payload?, id? }`. Replies echo `id` verbatim and carry either `data` or `error`. Server-initiated events use `GatewayEventFrame { topic, rawTopic, data, id? }`; the topic is validated against `EventTopic` (`token.delta`, `emotion.tag`, `lip_sync.rms`, …) and payload shapes are chosen by topic. Control frames carry state transitions, subtitles, module status and interrupt commands (`chat.cancel`); never bulk binary media.

### B. Realtime media frames — binary, when introduced

Audio and viseme data are **client-local today** (`decision-bridge-scope.md`; `lip_sync.rms` is a JSON event carrying `{ actor_id, level, seq }`). Any future binary media transport must use this compact layout, 20 ms cadence, and no JSON serialization on the hot path:

| Offset | Width | Field | Rule |
| --- | --- | --- | --- |
| 0 | `u8` | packet type | `0x01` = audio + lip-sync frame; unknown types are ignored |
| 1..5 | `u32` BE | `utterance_id` | Clients drop frames where `frame.utterance_id != current_utterance_id` |
| 5 | `u8` | `viseme_id` | `0` closed, `1` A, `2` O, `3` U, `4` E, `5` I |
| 6 | `u8` | `mouth_open` | Normalized amplitude `0..=255` |
| 7..N | bytes | audio payload | Opus or raw PCM 16-bit 24 kHz mono; size bounded by the WS frame cap |

Utterance ids are monotonically increasing per character; an interrupt publishes a new id before any further media frame. Introducing a daemon-side PCM relay requires a new ADR — do not duplicate the client-local audio ownership.

### Protocol invariants

- Every **mutating** verb must be registered through the `gated()` wrapper (local `fn gated` inside `Gateway::renderer_handlers`, `crates/anima-daemon/src/gateway.rs` ~1022): `allowActions: true`, plus `allowRemoteActions: true` beyond loopback. Mutating verbs are denied by default and the denial is tested.
- Read-only verbs may be ungated only when their reply is a scrubbed projection. `settings.get("mcp")` masks `env`/`headers`/`token`; `settings.get("discord")` exposes `hasToken` instead of `token` via `core.discord_settings_get()` (discord branch of the `settings.get` handler in `crates/anima-daemon/src/gateway.rs` ~1361-1368, `crates/anima-core/src/settings.rs`, commit `1bbe6942`). Both are the mandatory precedents: a new credential-bearing section needs the same treatment, and a mask-echo PATCH must preserve the stored secret.
- `wire.rs` defines the protocol. Regenerate `crates/anima-channel/fixtures/golden/` with `cargo run -p anima-channel --example export-golden-fixtures --locked` and commit the fixtures with the wire changes. [Conformance CI](.github/workflows/ci-wire-conformance.yml) checks that Rust round-trips the same JSON fixtures that the Dart codec parses. Raw `serde_json::Value` verbs are allowed only when no client codegen is needed. Document the choice at the handler.
- Auth tokens, API keys and secret configuration never appear in logs, event payloads, backups or unmasked reads.

## 5. Agent implementation guidelines

- Use `thiserror` for library crates (`anima-core`, `anima-channel`, etc.); reserve `anyhow` for binary entry points. `anima-core::lib.rs` currently uses `anyhow::Result` — legacy debt, not a pattern to copy into new modules.
- Target `#![deny(clippy::unwrap_used)]` in `anima-core`. Until the attribute can be enabled, production code must have no `unwrap`/`expect` on untrusted input; tests may use them. Panics in a worker must never take down the character brain.
- File new source with the correct SPDX header (§1), follow the nearest existing module pattern, and keep the diff scoped to the owning lane: `apps/flutter/**` only for Flutter work; `crates/**` and `packages/flutter_anima_render/**` for Rust work. Never stage another lane's paths.
- Run `cargo test --workspace --locked`, `cargo fmt` and `cargo clippy` for Rust changes. For wire changes, check fixture drift with `cargo run -p anima-channel --example export-golden-fixtures --locked -- --check` and run the [Rust and Dart conformance tests](.github/CONTRIBUTING.md#before-commit). For Dart changes, run `flutter test` and `flutter analyze` on changed files. Only new analyzer errors and warnings matter.
- Record non-obvious decisions in Beads evidence and in the parity ledger when a capability lands; do not claim parity without a passing assertion.
