---
name: airi-attention-ecology-vision
description: >-
  Keep daemon AT-SPI screen metadata and bounded vision.describe separate; debug opt-in focus lines, exclusions, image bounds, and provider resolution. Awareness state uses airi-proactivity-sensory-telemetry.
---
# Attention Ecology Vision: Two Live Parts
No continuous cascade in current source: no live pHash/CLIP/OCR salience pipeline in Rust daemon or Flutter app. Keep independent: daemon AT-SPI **metadata** and one-shot image description. (The former third part, the Flutter GPU probe, is retired; see §3.)
## 1. Daemon screen metadata (`crates/anima-daemon/src/screen.rs`)
- Intent vs initial state: `screen.rs` calls the source "strictly opt-in", but
  it is **not default-off**. `Awareness::new()` in `crates/anima-daemon/src/state.rs`
  starts `armed: [true; 7]`, `user_paused: false`, no lockdown reasons, so
  `effective_armed(Source::Screen)` is true at startup whenever the a11y client
  is present. At startup `init_screen_awareness` in `crates/anima-daemon/src/main.rs`
  probes the accessibility bus (`anima_a11y::probe`) and sets
  `availability[Source::Screen] = a11y_client.is_some()`; there is no user toggle
  gating that probe. Do not promise default-off; describe it as armed-by-default
  when AT-SPI is reachable. Caller still gates every focus event on
  `effective_armed(Source::Screen)` (armed && !paused && !lockdown).
- `resolve_focus_event` emits app name + window title only, never content. Unresolvable or excluded app returns `None`: nothing ring/audit logged.
- `BUILTIN_EXCLUSIONS` (`keepass`, `1password`, `bitwarden`, `secret-service`)
  always applies, in code, never persisted. User exclusions are case-insensitive
  app-name substrings, validated by `validate_exclusions`/`parse_exclusions_json`,
  persisted to `<data_dir>/airi-slint/awareness-exclusions.json` via `exclusions_path()`.
- `digest_json` backs `GetFocusDigest` (`crates/anima-daemon/src/control.rs`): computed on demand, exclusions before return, never cached to disk.
- Symptom `availability[Source::Screen] == false`: no AT-SPI client in `crates/anima-daemon/src/main.rs`; check daemon log note, not UI.
- Verify (repo root): `cargo test -p anima-daemon --locked -- builtin_denylist_is_case_insensitive_and_always_on`
  and `-- exclusions_persist_and_reload_roundtrip`; expect both pass.
## 2. One-shot `vision.describe` (gateway -> core -> cloud provider)
- Wire: `VisionDescribeRequest`/`VisionDescribeReply` in `crates/anima-channel/src/wire.rs` (camelCase). No session, persona, tools, or persistence.
- Gateway `crates/anima-daemon/src/gateway.rs` (`vision.describe`, gated):
  rejects `apiKey`/`api_key`/`baseUrl`/`base_url`; MIME allowlist
  `CHAT_ATTACHMENT_MIME_TYPES`; decoded image non-empty, <=384 KiB
  (`CHAT_ATTACHMENT_MAX_TOTAL_BYTES`); prompt <=2 KiB; timeout 30s default, <=120s clamp.
  Match failures against verbatim `vision.describe: ...` strings.
- Provider resolution daemon-side only: `providerId`/`model` hints, else `chat-provider` settings, else `resolve_provider` over stored rows. Empty: `vision.describe: no provider configured`.
- Core: `ChatService::describe_vision` (`impl ChatService`, `crates/anima-core/src/chat.rs`)
  rejects `llama-cpp-local` before load, sends one `ImagePart`
  (`max_tokens: 1024`, no tools), caps caption 4 KiB via `cap_text`.
- Flutter: `DaemonClient.visionDescribe` in `apps/flutter/lib/daemon_client/daemon_client.dart`; bare base64 (no data-URL prefix), `mimeType` required.
- Verify (repo root): `cargo test -p anima-daemon --locked -- vision_describe` matches
  `vision_describe_is_registered_and_gated`, `vision_describe_rejects_credentials_and_bad_shapes`;
  `cargo test -p anima-core --locked -- describe_vision` matches
  `describe_vision_sends_image_part_and_caps_caption`, `describe_vision_rejects_llama_cpp_local_before_load`.
  Flutter (`apps/flutter`): `flutter test test/e2e_vision_describe_test.dart`.
## 3. Flutter GPU probe (retired)
- `apps/flutter/lib/features/vision/gpu_vision_probe.dart` (`GpuVisionProbe`, MethodChannel `org.moeru.airi/anima/gpu_vision`) was deleted in w7378 D1: it was UNREACHED with zero consumers. There is no live GPU probe to debug; an `unknown`/`gpu_vision` result from a stale build is expected residue, not a missing native handler to fix. Do not re-add the probe without a production caller.
## Troubleshooting Order
1. Metadata missing: armed gate, then exclusions, then AT-SPI availability.
2. `vision.describe` error: credentials, MIME, missing/invalid/oversized image,
   prompt size, no provider, or `llama-cpp-local`. Fix payload or daemon provider
   rows, never gateway bounds.
3. GPU probe: retired (§3); do not chase a native handler for it.
Related: [airi-proactivity-sensory-telemetry](../airi-proactivity-sensory-telemetry/SKILL.md) for awareness arm/pause/lockdown state behind `effective_armed`.

## Verification

Red→Green first: any bug fix or behavior change here starts with the smallest failing scoped test (`cargo test -p anima-daemon --locked -- vision_describe` for the gateway verb, `flutter test test/e2e_vision_describe_test.dart` for the end-to-end path) → minimal fix → re-run green. Full contract: [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md); hold the Dart diff-coverage ratchet (`scripts/check-diff-coverage.py`, `.github/coverage-floor.json`).
