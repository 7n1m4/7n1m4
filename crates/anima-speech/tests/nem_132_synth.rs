// SPDX-License-Identifier: MIT
//! Deterministic integration tests for `SpeechSynthesizer` trait dispatch
//! through `build_tts_client`.
//!
//! Covers noop client integration. Unknown-id, missing-key, missing base_url,
//! unsupported catalog-row and empty-text coverage lives in `nem_115_error.rs`,
//! `nem_146_tts_clients_edge.rs` and `nem_131_client_common.rs`.
//! Uses only public exports; no live network calls.

use anima_speech::{build_tts_client, SynthesizeOptions, TtsProviderConfig};
use bytes::Bytes;
use futures_util::StreamExt as _;

fn cfg_for(id: &str) -> TtsProviderConfig {
    TtsProviderConfig {
        id: id.to_owned(),
        ..Default::default()
    }
}

#[tokio::test]
async fn noop_client_integration_synthesizes_silent_wav() {
    let client = build_tts_client(cfg_for("speech-noop")).expect("build noop");
    assert_eq!(client.id(), "speech-noop");
    assert_eq!(client.degraded_reason(), None);

    let stream = client
        .synthesize(
            "anything at all",
            "ignored-voice",
            &SynthesizeOptions::default(),
        )
        .await
        .expect("noop synthesize");
    let chunks: Vec<Result<Bytes, _>> = stream.collect().await;
    let wav: Vec<u8> = chunks.into_iter().flat_map(|c| c.unwrap()).collect();

    assert_eq!(wav.len(), 44);
    assert_eq!(&wav[0..4], b"RIFF");
    assert_eq!(&wav[8..12], b"WAVE");
    assert_eq!(
        u32::from_le_bytes(wav[40..44].try_into().expect("data size")),
        0
    );
}
