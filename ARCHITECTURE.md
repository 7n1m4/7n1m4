# ARCHITECTURE.md — Local Rust/Rune Migration Blueprint

> **Status: approved migration contract, not a claim of shipped parity.** At baseline `dd22d8a3a5464ece82f954a0d4b7d5b56bfcb70c`, Flutter and the separate Rust daemon/gateway remain the default implementation and regression reference; no Rune renderer exists there. §§1–3 govern the new local app and coexistence. §4 preserves the legacy transport contract, and §5 retains implementation guidance subject to the new ownership boundaries below. Existing gateway trust gates and Flutter checks remain mandatory until their implementations retire. Record actual capability owners, view actions, evidence and per-target status in [`docs/feature-parity-checklist.md`](./docs/feature-parity-checklist.md); preserve historical designs rather than presenting planned work as shipped.

## 1. Core philosophy, security & licensing

- **One product process, one local profile owner per device.** The approved replacement is one Rust application using [anomalyco/Rune at `080b6271e3f0d3e15b2d7c0a718265217a6a8084`](https://github.com/anomalyco/rune/tree/080b6271e3f0d3e15b2d7c0a718265217a6a8084), not the unrelated scripting crate. Pin every Rune git dependency to that revision. Target native Wayland Linux, macOS, Windows, Android and iOS from the same runtime and views, with minimal native host glue.
- **AIRI compatibility by default.** Treat [upstream AIRI’s Vue layouts at `e4874f8f8ac9860989603f1d9c50fb84931270bb`](https://github.com/moeru-ai/airi/tree/e4874f8f8ac9860989603f1d9c50fb84931270bb) as the GUI specification. Match screen hierarchy, navigation, control grouping, responsive layouts and interaction flows in native Rust/Rune. Target full compatibility with AIRI’s user-visible behavior and supported data formats. Keep Anima features additive: use the nearest upstream pattern without replacing familiar actions or breaking round trips. Preserve retained Anima behavior explicitly; never silently discard existing features. Preserve native responsiveness and local privacy boundaries; Vue is a read-only reference, not a runtime dependency.
- **Provider compatibility exception.** Retain local engines and services, and remote inference through OpenAI-compatible APIs. Judge each operation by its protocol, not a vendor or model name: OpenRouter audio over Chat Completions qualifies. Gemini Live, proprietary remote adapters and their proxy routes (including MiMo TTS) are retired, not parity gaps. Preserve existing profile data and account identities. An unavailable selection requires an explicit new choice; never repurpose its credentials or silently route the request elsewhere.
- **No Anima-internal IPC.** No listener, socket, loopback RPC, D-Bus control service, pairing, child runtime, single-instance forwarding, inspector server, remote control or WebView — including between windows, rendering and speech. Use direct typed Rust calls, modules, threads and in-process native libraries. Do not invoke the daemon bootstrap or embed Flutter as a fallback. Rune is a separately selectable preview until cutover; Flutter remains the default and regression oracle in the meantime, not a permanent sole-renderer rule.
- **External boundaries remain explicit.** Outbound provider APIs, opt-in third-party MCP/ACP programs, Piper, optional eSpeak and OS facilities such as Wayland, portals and audio are permitted, but none is a required Anima component or startup dependency. Missing permission, bus, plugin, model or program disables the affected capability with an actionable state, not startup. Godot and the Capacitor runtime remain retired; pinned Vue sources are design references only.
- **Independent device data.** Preserve existing manual secret-free transfers only; no automatic discovery, upload, sync, desktop control or implicit migration from a previously paired device. First launch offers local setup or explicit import. Do not present an empty local transcript as a successful remote migration.

### Security survives removal of the transport

Explicit user actions replace remote action gates, never a global `allowActions` bypass. Preserve settings whitelists, redacted projections, write-only credentials, masked-field preservation, destructive-action confirmation, tool allowlists and permission prompts. No silent downloads, tool execution or default microphone/screen sensing. Cards, models, imports and generated widgets cannot grant authority. Secrets must not appear in view models, logs, events or manual transfers. Keep outbound TLS validation; preserve the old gateway's authentication, authorization, limits and secret projections unchanged for its remaining life (§4).

### Licensing (strict)

| Scope | License | Required action |
| --- | --- | --- |
| Anima code and documentation, including new Rust app/runtime code and surviving Flutter code | [MIT](./LICENSE) | Start new source files with `SPDX-License-Identifier: MIT` using the language's comment syntax. Set `license = "MIT"` in each crate manifest. |
| Upstream-derived and other third-party code, assets, fonts, icons and model runtimes | Their original licenses | Preserve headers, attribution and distribution obligations; verify redistribution rights before bundling. Never relicense upstream code or strip notices. See [`LICENSES/`](./LICENSES) and [`THIRD_PARTY_NOTICES.md`](./THIRD_PARTY_NOTICES.md). |
| Golden JSON fixtures | Same license as their source | Regenerate with source changes and commit together; never hand-edit. Keep legacy wire goldens until the last consumer retires and durable file-format samples afterward. |

Keep `packaging/LICENSE.txt` and `packages/flutter_anima_render/LICENSE` identical to the root license, and Flutter's bundled notices/license copies synchronized while that package survives. Native packages must carry required licenses and notices too. Preserve Spine obligations; Live2D remains explicitly unavailable without user-provided Cubism Core. Do not fetch or redistribute that SDK, accept licenses, install, publish or mutate real user profiles/services as development side effects.

### Profile ownership and upgrade safety (required before adoption)

- The host passes `ProfilePaths { data, support, cache }` to the runtime. Desktop preview requires `--profile <absolute-directory>` with all roots beneath it; reject production roots, symlink escapes and a missing argument. Mobile preview uses a distinct `.preview` identity/sandbox. Tests use temporary roots and injected external access, never ambient credentials, model caches or hardware. Preview and production must never write the same profile concurrently or silently merge data.
- Preserve existing production paths, formats, bundle IDs, signing identities and sandboxes at cutover, not paths derived from the new executable name. Desktop DB/config remain under `dirs::data_dir()/airi-slint`; mobile data remains `support/airi-slint`. Preserve Flutter support/cache mappings, drafts, scenes and model-cache identities; confirm exact old-host paths on disposable installations before adoption. Follow [`docs/data-catalog.md`](./docs/data-catalog.md) for persisted keys. Never scan for profiles, read old server-channel credentials/certificates, reseed on an error or fall back to temporary user data.
- Require the operator to close Flutter and stop/disable old Linux service and D-Bus activation before adoption; explain conflicts without manipulating installed services. Hold an OS-exclusive `std::fs::File::try_lock` on stable `data/anima.lock`, opened read/write without truncation and never unlinked; also hold the legacy Linux PID guard so older daemons respect ownership. Busy, unsupported or ambiguous ownership fails closed; contention offers “Profile already in use”, Retry and Quit, never forwarding or a second writer.
- Read and validate the existing schema version before WAL or migration; unreadable/future schemas are errors (baseline schema: 15), not empty profiles. Preserve existing transactional migrations and SQLite settings. Before first adoption and later upgrades, take a private, verified SQLite backup including WAL contents through the backup API, plus consistent ACP/draft/scene files and absence records. Publish completion atomically; retain the last complete backup and leave originals untouched on failure. These potentially secret-bearing rollback images are excluded from transfer/cloud backup. Rehearse restore on a disposable clone; never auto-restore over newer data or change schema solely for the UI port.

### Startup objective — actual Linux presentation

Process start to **both a first usable character presented and an actual runtime subscription must be <200 ms** on the reference Linux development host. For the planned Rune app, use process-age/launch marks, `App::on_frame_presented` for the first real displayed character, and a timestamp at subscription. Measure a release build in the user's native Wayland session with a provisioned disposable profile and fixed local VRM; report initial and repeat launches separately, including UI-first, subscription and model-ready times. Skeletons, onboarding pages, black captures, unpresented frames and CLI snapshot time do not count. No timing proof is claimed here: instrumentation/presentation timestamps and results remain unverified until observed; a miss or unavailable timestamp blocks cutover, not an invented pass.

Keep model loading, network, audio, inference, indexing and migrations off the interactive-frame path. Open the runtime on a worker; subscribe before reading initial state and reconcile newer invalidations. Heavy services initialize lazily with visible status. A storage failure is an error, never first-run success; an unavailable model is explicit, never a fabricated avatar. Profile actual marks and reuse buffers rather than weakening the launch objective.

### Cutover and release gates

Keep each slice buildable, reversible and separately selectable. Before switching a feature require its retained behavior inventory to have zero pending cases, real runtime ownership and Rune actions, passing scoped tests and observed states; classify intentionally removed transport behavior separately from unsupported/unimplemented features. Preserve legacy checks, wire conformance and Flutter coverage gates during coexistence. Port assertions by behavior, not file/test counts, and measure the Rust coverage baseline independently.

Make Rune the default only after **all five targets** pass native builds/packages, behavior parity, real stage/audio, accessibility/visual review, profile upgrade and rollback rehearsals, and lifecycle/security checks; Linux also requires the launch measurement above. Toolchain, signing, hardware or dependency gaps remain blocked, not emulator or build-only passes. Automated checks stay inside the runtime/production views; live E2E is manual by the operator, on the user's compositor, with no cursor/focus injection, global captures or scripted live harness. Preserve original install identities and record the last working Flutter revision/artifacts. Do not install or publish as part of this migration step.

Retire Flutter, its plugin, the daemon/channel, service/activation packaging and transport-only CI only after zero pending behaviors overall, no legacy-only production capability, relocated durable assets/tests and a verified single-host artifact without internal listeners/services or Flutter/transport dependencies. No fallback feature or shim may bring the old stack back. Preserve historical records and user-owned data/services.

## 2. Repository and dependency direction

The workspace contains the following native preview packages. This is the intended dependency direction, not a claim that every capability has moved:

```text
apps/anima/                    # anima-app: binary anima, shared Rust library anima_app; Rune views/hosts
        │                      # also links anima-render directly as an rlib
        ▼
crates/anima-runtime/          # typed services; rune-audio for decoding, no Rune UI
        ▼
crates/anima-core/             # existing domain behavior and SettingsSection/CharacterCard
crates/anima-store/            # existing SQLite repositories and authoritative stored values
crates/anima-{llm,speech,stt,render,mcp,acp,...}/  # existing reusable libraries
crates/anima-types/            # shared values without another neutral owner
```

Register new packages in the existing root workspace; no second repository or client package. Move portable orchestration from daemon services **and gateway closures** domain by domain, retaining validation, transactions, scope, ordering, cancellation, permissions and error semantics. Keep the legacy host consuming shared behavior during coexistence, not a fork. Break `anima-core → anima-channel` by moving shared values to neutral ownership; the new app/runtime must not depend on `anima-daemon`, `anima-channel`, the Flutter plugin or a browser stack. Leave transport adaptation and authorization in the legacy host until retirement.

Use existing `StoredSession`, `StoredMessage`, memory rows, `CardMetadata`, `CharacterCard`, `SettingsSection`, `CoreEvent`, `ChatEvent` and `ChatProvider` directly for their existing meanings. No duplicate UI domain models, re-export shims, generic JSON command bus, method-name dispatch or internal base64 media. Shared decoded bytes can use `Arc<[u8]>`; JSON/encoding belongs at storage, import/export, extensible-document and third-party boundaries. Views receive sanitized projections for secret-bearing records and never DB handles. Focus, selection, layout, unsaved edits and revision-keyed caches are view state, not another domain reducer.

**Existing stack retained during migration:** `apps/flutter`, `packages/flutter_anima_render`, `crates/anima-daemon` and `crates/anima-channel` remain the regression/default path until the gates above pass. [`docs/README.md`](./docs/README.md), [`docs/design-daemon-gateway.md`](./docs/design-daemon-gateway.md), [`docs/design-flutter-godot-pivot.md`](./docs/design-flutter-godot-pivot.md) and [`docs/decision-bridge-scope.md`](./docs/decision-bridge-scope.md) document that baseline and its history, not a mandate to recreate its transport. Older `airi-protocol`/`airi-core`/`flutter-client` template aliases are not new crate names.

## 3. Runtime ownership, concurrency and service lifetimes

One runtime owns one profile: one `AppCore::new(Database)`, chat service, provider registry and core subscription. The host opens `Runtime::open(ProfilePaths)` on a worker, shares cloneable `RuntimeHandle`s with all windows, and owns async `Runtime::shutdown`. Feature operations are direct async Rust methods with typed errors, not a local server/router or generic request enum. Runtime subscriptions carry typed invalidations, status and cues around existing events, not a second generated model.

1. **One executor off the Rune thread.** The host owns Tokio and the native OS event loop; views perform neither SQLite nor network work. Use blocking workers for SQLite's existing mutex, CPU-heavy audio/model work and native loading. Never `block_on` in Tokio/rendering or hold a lock across `.await`. No new shared mutable character-state mutex or competing owner; use bounded operation queues only where ordering/backpressure needs them.
2. **Cancellation is not queued behind work.** Interrupts bypass inference and queued writes, invalidate the active generation and stop pending speech/capture promptly. Preserve session/message identity and stale-result fencing; old Stop/completion/media must not affect a newer turn. Audio/lip-sync follows real played samples, never elapsed-time fabrication. Lower-priority meters, idle/proactivity and module status must not starve interrupts, text or terminal outcomes.
3. **State is authoritative, events are not history.** Keep ordered text/terminal records lossless with revisioned authoritative snapshots; meters/frames may be latest-only. Subscribe before snapshot, discard duplicates/older revisions and refresh on lag/resume instead of replaying commands. Preserve bounded split-marker parsing and exactly one terminal outcome per accepted turn. Test cancellation, failed generations and every new turn-state transition; do not claim the baseline already implements an explicit state machine.
4. **Windows share services, not lifetimes.** Closing a secondary desktop window does not stop shared work. Last close or Quit rejects new commands, flushes drafts (retain the window for Retry/explicit discard on failure), cancels turns, stops capture, closes external sessions/owned children, denies pending permissions, drains accepted writes, releases renderer handles and stops workers; release profile locks last and exit. No tray/daemon remains. Register shutdown handling before permitting edits.
5. **Mobile durability cannot depend on exit.** Flush on edit/pause, suspend capture/textures, invalidate stale work and rehydrate authoritative state on resume. Rotation/surface loss must not duplicate the runtime, writes or audio owner. Respect OS background/termination limits; test process recreation and permission/interruption paths.

## 4. Legacy client–server protocol (`anima-channel`)

> **Scope: surviving daemon/Flutter only, until retirement.** The following trust gates and wire history remain intact for legacy consumers; none authorizes a listener, D-Bus control service or binary media relay in the new local app. Future-transport proposals below are legacy-scoped, not approved Rune work.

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
- File new source with the correct SPDX header (§1). Match the nearest pattern in `apps/anima` for Rune views and hosts and `crates/` for runtime and domain work. Do not port the transport into the app.
- Follow the [peer protocol](./AGENTS.md#11-peer-led-execution) and [coordinator checks](./AGENTS.md#8-proportional-validation). Distinguish fixture PNGs, named Rust assertions, and manual live observations. Record substantiated behavior changes in the parity checklist; an audit alone cannot establish parity.
