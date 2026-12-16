---
name: airi-gemini-live-api
description: >-
  Implement/debug daemon Gemini Live Bidi relay sessions: live_session connect/send/close, Flutter LiveSessionRelayClient and LiveSessionController, AUDIO setup, grounding, PCM playback, transcripts and unavailable states. Conventional TTS/STT uses airi-audio-pipeline; speech queues use airi-speech-runtime.
---

# AIRI Gemini Live API

Rust daemon owns the upstream Bidi WebSocket and Google key. Flutter is the sole UI and client leg; it never sends a key.

## Owners

- `crates/anima-daemon/src/live_relay.rs` — `LiveRelayRegistry::connect/send/close`, `LIVE_WS_BASE`, `MAX_LIVE_SESSIONS=8`, `SESSION_TTL=15m`, `CONNECT_TIMEOUT=15s`. Reader forwards upstream text verbatim as `live_session.frame`; errors become scrubbed JSON frames.
- Gateway verbs in `crates/anima-daemon/src/gateway.rs`, wire shapes in `crates/anima-channel/src/wire.rs` (`LiveSessionConnectRequest`/`LiveSessionConnectReply`, `LiveSessionSendRequest`/`LiveSessionSendReply`, `LiveSessionCloseRequest`/`LiveSessionCloseReply`, `LiveSessionFrameData`), publisher in `crates/anima-daemon/src/events.rs` (`live_session_frame`). `live_relay` is declared in the binary crate (`crates/anima-daemon/src/main.rs: mod live_relay`), not exported from `lib.rs`.
- `apps/flutter/lib/daemon_client/live_session_client.dart` — `LiveSessionRelayClient`, `LiveSessionState`, `LiveSessionFrame`, `LivePcmChunk`, `buildLiveSetupMessage`, `kGeminiLiveModel`, `kGeminiLiveSampleRate`.
- `apps/flutter/lib/features/speech/live_session_controller.dart` — `LiveSessionController`, `buildTextPayload`, `buildAudioPayload`, `buildAudioStreamEndPayload`, `parseLiveFrame`, `LiveTranscriptLine`.
- Settings/playground surface wired via `apps/flutter/lib/features/speech/speech_playground_screen.dart` live section (covered by `live_session_section_test.dart`).

## Invariants

1. Setup must keep `generationConfig.responseModalities: ['AUDIO']` in `buildLiveSetupMessage`; dropping it causes upstream 1007/1011 disconnects. Voice defaults to `Puck`, model to `models/gemini-3.1-flash-live-preview`.
2. Grounding is opt-in: only add tool `{'google_search': {}}` when `isGroundingEnabled` is true. Never use `google_search_retrieval`.
3. Daemon reads key from saved `google-generative-ai` provider (`providers.save` with `apiKey`); blank key fails `connect` with `no Google API key` and creates no session. Scrub `key=`/`apikey=`/`api_key=`/`token=`/`access_token=` from errors via `scrub_key`.
4. Client mints `sessionId` (`_mintSessionId`, fresh per `connect` unless injected) and subscribes to `live_session.frame` before `live_session.connect`; daemon only keys state by that client-chosen id (rejects blank, rejects client `apiKey`/`api_key`, requires `setup` be a JSON object), echoes it in `LiveSessionConnectReply`, and stamps it on every `LiveSessionFrameData`. Client filters frames by it and fails soft to `LiveSessionState.unavailable` with `unavailableReason` instead of throwing.
5. Setup placement: optional `setup` (from `LiveSessionConnectRequest.setup`, serialized verbatim) is sent by daemon as first upstream text frame before the session is inserted into the registry, so a failed setup leaves no half-open session. `send` before connect is rejected daemon-side (`unknown session`); reconnecting same id removes/replaces old session then closes its writer/reader via `Notify` inlet (restored only if cap `MAX_LIVE_SESSIONS` then rejects). `close` is idempotent (`LiveSessionCloseReply.existed`).
6. PCM rates: input `audio/pcm;rate=16000` base64 (`buildAudioPayload`); output `inlineData` decoded on `pcmChunks` at 24 kHz unless mime says otherwise. Controller enqueues PCM in order; turn completion must not reorder interleaved audio.
7. Generation guards: client and controller bump `_generation` on start/stop/unavailable so stale frames, queued PCM, and mic chunks from a dead session are discarded; restart after stop is awaited, not raced.
8. Mic lifecycle: capture starts only on `connected` when a `MicInput` is injected; `stop()` sends `audioStreamEnd` first, then stops capture, clears player, closes client. Denied permission surfaces `micUnavailableReason`, never fake capture.
9. Transcripts come only from `parseLiveFrame`: `serverContent.outputTranscription.text` (assistant), `inputTranscription.text` (user), `turnComplete`. Malformed/audio-only frames parse empty.

## Symptoms

- 1007/1011 on connect: check `responseModalities`, model string, and setup sent before session is visible in daemon registry.
- `unavailable` immediately: missing/gated `live_session.*` verb, no saved Google provider key, subscribe failure, or daemon absent. Read `unavailableReason`, not just state.
- Silence with connected state: frames filtered by wrong `sessionId`, PCM not reaching `pcmChunks`, or controller generation mismatch dropping chunks.
- Double/cut playback: do not route streamed chunks through stop-on-play paths in `apps/flutter/lib/speech/pcm_player.dart`; controller uses queue-mode `enqueue`.
- Session leaks: rely on explicit `live_session.close`; disconnected clients die only by 15-min TTL sweep on next mutating call, and cap is 8 sessions.

## Verify

**Red→Green (required):** any bug fix or behavior change starts with the smallest failing scoped test below (`cargo test -p anima-daemon --bin anima-daemon live_relay::tests` shows red → minimal fix → re-run shows green). Full contract: [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md); Dart changes must also clear the diff-coverage ratchet (`scripts/check-diff-coverage.py`, `.github/coverage-floor.json`).

- From repo root: `cargo test -p anima-daemon --bin anima-daemon live_relay::tests` — expect blank-key connect fails with no session, send-before-connect rejected, close idempotent, `scrub_key_hides_url_query_credentials` passes.
- From `apps/flutter`: `flutter test test/live_session_client_test.dart test/live_session_controller_test.dart test/live_session_section_test.dart` — expect AUDIO setup shape, grounding tool only when enabled, sessionId filtering, 24 kHz PCM decode, ordered turn playback, restart discarding old events, and playground start/send/stop widget flow.

## Boundaries

- Conventional synthesis/transcription: `airi-audio-pipeline`. Queue/interrupt/playback ordering: `airi-speech-runtime`.
- Daemon RPC/wire contracts: `airi-daemon-rpc`; gateway transport: `airi-gateway-websocket-protocol`.
