<!-- SPDX-License-Identifier: MIT -->

# anima-stt

Speech-to-text clients: OpenAI-compatible, Deepgram, and Aliyun NLS
streaming, plus local whisper transcription (pure tokio / reqwest; no
toolkit dependencies).

The crate contract — module map, per-provider status, and the test story —
lives in the rustdoc for [`src/lib.rs`](src/lib.rs),
[`src/stt.rs`](src/stt.rs) and [`src/stt/`](src/stt/)
(`cargo doc -p anima-stt --open`).
