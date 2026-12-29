<!-- SPDX-License-Identifier: MIT -->

# anima-stt

Transcribe complete utterances with an OpenAI-compatible endpoint (including
Groq) or on-device Whisper. Disable the default `whisper-local` feature to
build without the native Whisper engine.

The crate contract — module map, per-provider status, and the test story —
lives in the rustdoc for [`src/lib.rs`](src/lib.rs),
[`src/stt.rs`](src/stt.rs) and [`src/stt/`](src/stt/)
(`cargo doc -p anima-stt --open`).
