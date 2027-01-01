// SPDX-License-Identifier: MIT

//! `speech-noop` synthesizer ("None"). Emits a valid empty WAV instead of touching
//! the network, mirroring the Vue provider's "no speech output" semantics.

use crate::synth::SpeechSynthesizer;
use crate::types::{AudioStream, SynthesizeOptions};
use crate::wav::wav_from_pcm16;

/// No-op synthesizer for the `speech-noop` registry id.
pub struct NoopSynthesizer {
    id: String,
}

impl NoopSynthesizer {
    /// Create a noop synthesizer for `id`.
    #[must_use]
    pub fn new(id: String) -> Self {
        Self { id }
    }
}

#[async_trait::async_trait]
impl SpeechSynthesizer for NoopSynthesizer {
    fn id(&self) -> &str {
        &self.id
    }

    async fn synthesize(
        &self,
        _text: &str,
        _voice: &str,
        _options: &SynthesizeOptions,
    ) -> Result<AudioStream, crate::error::SpeechError> {
        // 44-byte WAV header, zero PCM data — decodes to an empty source which
        // completes playback immediately.
        let wav = wav_from_pcm16(&[], 24_000, 1);
        Ok(crate::client_common::one_shot(bytes::Bytes::from(wav)))
    }
}

#[cfg(test)]
mod tdd_w008_tests {
    use super::*;
    use futures_util::{StreamExt, TryStreamExt};

    async fn drain(
        synth: &dyn SpeechSynthesizer,
        text: &str,
        voice: &str,
        options: &SynthesizeOptions,
    ) -> Vec<u8> {
        let stream = synth
            .synthesize(text, voice, options)
            .await
            .expect("noop synthesize must succeed");
        let chunks: Vec<bytes::Bytes> = stream
            .try_collect()
            .await
            .expect("noop stream must not error");
        chunks.into_iter().flatten().collect()
    }

    fn u16_at(bytes: &[u8], offset: usize) -> u16 {
        u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
    }

    fn u32_at(bytes: &[u8], offset: usize) -> u32 {
        u32::from_le_bytes([
            bytes[offset],
            bytes[offset + 1],
            bytes[offset + 2],
            bytes[offset + 3],
        ])
    }

    #[tokio::test]
    async fn new_preserves_nonempty_id() {
        let synth = crate::build_tts_client(crate::TtsProviderConfig {
            id: "speech-noop".to_string(),
            ..Default::default()
        })
        .expect("catalog speech-noop registers");
        assert_eq!(synth.id(), "speech-noop");
        let bytes = drain(synth.as_ref(), "hello", "", &SynthesizeOptions::default()).await;
        assert_eq!(bytes.len(), 44);
        assert_eq!(&bytes[0..4], b"RIFF");

        let synth = NoopSynthesizer::new("speech-noop".to_string());
        assert_eq!(synth.id(), "speech-noop");
    }

    #[tokio::test]
    async fn new_preserves_empty_id() {
        // An empty id is only accepted when the family is stated explicitly.
        let err = crate::build_tts_client(crate::TtsProviderConfig::default())
            .err()
            .expect("empty id without a kind is unknown");
        assert!(
            matches!(&err, crate::SpeechError::InvalidConfig(m) if m == "unknown speech provider id: "),
            "{err:?}"
        );
        let synth = crate::build_tts_client(crate::TtsProviderConfig {
            kind: Some(crate::TtsProviderKind::Noop),
            ..Default::default()
        })
        .expect("explicit noop kind with empty id registers");
        assert_eq!(synth.id(), "");
        let bytes = drain(synth.as_ref(), "hello", "", &SynthesizeOptions::default()).await;
        assert_eq!(bytes.len(), 44);

        let synth = NoopSynthesizer::new(String::new());
        assert_eq!(synth.id(), "");
    }

    #[tokio::test]
    async fn new_preserves_arbitrary_id_verbatim() {
        for id in ["x", "  padded  ", "Speech-Noop/V2", "noop-🎧"] {
            let synth = crate::build_tts_client(crate::TtsProviderConfig {
                id: id.to_string(),
                kind: Some(crate::TtsProviderKind::Noop),
                ..Default::default()
            })
            .expect("explicit noop kind selects any id verbatim");
            assert_eq!(synth.id(), id);
            let bytes = drain(synth.as_ref(), "hello", "", &SynthesizeOptions::default()).await;
            assert_eq!(bytes.len(), 44, "noop synthesis for {id:?}");

            let synth = NoopSynthesizer::new(id.to_string());
            assert_eq!(synth.id(), id);
        }
    }

    #[tokio::test]
    async fn degraded_reason_defaults_to_none() {
        let synth = crate::build_tts_client(crate::TtsProviderConfig {
            id: "speech-noop".to_string(),
            ..Default::default()
        })
        .expect("catalog speech-noop registers");
        assert_eq!(synth.degraded_reason(), None);
        let bytes = drain(synth.as_ref(), "hello", "", &SynthesizeOptions::default()).await;
        assert_eq!(bytes.len(), 44);
        assert_eq!(
            synth.degraded_reason(),
            None,
            "successful noop stays healthy"
        );

        let synth = NoopSynthesizer::new("speech-noop".to_string());
        assert_eq!(synth.degraded_reason(), None);
    }

    #[tokio::test]
    async fn synthesize_yields_valid_empty_wav_header() {
        let synth = NoopSynthesizer::new("speech-noop".to_string());
        let bytes = drain(&synth, "hello", "voice", &SynthesizeOptions::default()).await;
        assert_eq!(bytes.len(), 44);
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(&bytes[8..12], b"WAVE");
        assert_eq!(&bytes[12..16], b"fmt ");
        assert_eq!(&bytes[36..40], b"data");
    }

    #[tokio::test]
    async fn synthesize_wav_header_is_24khz_mono_pcm16_with_no_data() {
        let synth = NoopSynthesizer::new("speech-noop".to_string());
        let bytes = drain(&synth, "hello", "", &SynthesizeOptions::default()).await;
        assert_eq!(u32_at(&bytes, 4), 36, "RIFF chunk size for header-only WAV");
        assert_eq!(u32_at(&bytes, 16), 16, "fmt chunk size");
        assert_eq!(u16_at(&bytes, 20), 1, "PCM audio format tag");
        assert_eq!(u16_at(&bytes, 22), 1, "mono channel count");
        assert_eq!(u32_at(&bytes, 24), 24_000, "sample rate");
        assert_eq!(u32_at(&bytes, 28), 48_000, "byte rate = 24000 * 1 * 2");
        assert_eq!(u16_at(&bytes, 32), 2, "block align = 1 channel * 2 bytes");
        assert_eq!(u16_at(&bytes, 34), 16, "bits per sample");
        assert_eq!(u32_at(&bytes, 40), 0, "data chunk must be empty");
    }

    #[tokio::test]
    async fn synthesize_yields_exactly_one_chunk_then_terminates() {
        let synth = NoopSynthesizer::new("speech-noop".to_string());
        let mut stream = synth
            .synthesize("hi", "", &SynthesizeOptions::default())
            .await
            .expect("noop synthesize must succeed");
        let first = stream.next().await.expect("exactly one chunk expected");
        let first = first.expect("chunk must not be an error");
        assert_eq!(first.len(), 44);
        assert!(stream.next().await.is_none(), "stream must terminate");
        assert!(
            stream.next().await.is_none(),
            "terminated stream stays ended"
        );
    }

    #[tokio::test]
    async fn synthesize_ignores_text_and_voice() {
        let synth = NoopSynthesizer::new("speech-noop".to_string());
        let baseline = drain(
            &synth,
            "hello world",
            "af_heart",
            &SynthesizeOptions::default(),
        )
        .await;
        for (text, voice) in [
            ("", ""),
            ("hello world", ""),
            ("", "some-voice"),
            (
                "completely different 🎧 text\nwith newlines",
                "other/voice-42",
            ),
            ("hello world", "af_heart"),
        ] {
            let bytes = drain(&synth, text, voice, &SynthesizeOptions::default()).await;
            assert_eq!(bytes, baseline, "text/voice must not affect noop output");
        }
    }

    #[tokio::test]
    async fn synthesize_ignores_nondefault_options() {
        let synth = NoopSynthesizer::new("speech-noop".to_string());
        let mut extra = serde_json::Map::new();
        extra.insert("whatever".to_string(), serde_json::Value::Bool(true));
        let noisy = SynthesizeOptions {
            model: Some("some-model".to_string()),
            speed: Some(2.5),
            pitch: Some(-0.5),
            response_format: Some(crate::types::AudioFormat::Mp3),
            intonation: Some(1.5),
            volume: Some(0.25),
            extra,
        };
        let plain = drain(&synth, "hi", "v", &SynthesizeOptions::default()).await;
        let with_options = drain(&synth, "hi", "v", &noisy).await;
        assert_eq!(with_options, plain);
        assert_eq!(with_options.len(), 44);
    }

    #[tokio::test]
    async fn synthesize_is_deterministic_across_calls_and_keeps_id() {
        let synth = NoopSynthesizer::new("my-noop-id".to_string());
        let first = drain(&synth, "a", "b", &SynthesizeOptions::default()).await;
        let second = drain(&synth, "a", "b", &SynthesizeOptions::default()).await;
        assert_eq!(first, second);
        assert_eq!(synth.id(), "my-noop-id");
        assert_eq!(synth.degraded_reason(), None);
    }

    #[tokio::test]
    async fn dropped_unpolled_stream_and_future_do_not_break_next_call() {
        let synth = NoopSynthesizer::new("speech-noop".to_string());
        // Drop the synthesize future before it is ever polled (cancellation).
        {
            let opts = SynthesizeOptions::default();
            let _pending = synth.synthesize("hello", "v", &opts);
            assert_eq!(synth.id(), "speech-noop");
        }
        // Drop a returned stream without polling it.
        let stream = synth
            .synthesize("hello", "v", &SynthesizeOptions::default())
            .await
            .expect("noop synthesize must succeed");
        drop(stream);
        // The synthesizer is stateless, so a fresh call still works.
        let bytes = drain(&synth, "hello", "v", &SynthesizeOptions::default()).await;
        assert_eq!(bytes.len(), 44);
        assert_eq!(&bytes[0..4], b"RIFF");
    }

    #[tokio::test]
    async fn synthesizes_through_trait_object() {
        let synth: Box<dyn SpeechSynthesizer> =
            Box::new(NoopSynthesizer::new("speech-noop".to_string()));
        assert_eq!(synth.id(), "speech-noop");
        assert_eq!(synth.degraded_reason(), None);
        let stream = synth
            .synthesize("hello", "", &SynthesizeOptions::default())
            .await
            .expect("noop synthesize must succeed");
        let chunks: Vec<bytes::Bytes> = stream
            .try_collect()
            .await
            .expect("noop stream must not error");
        assert_eq!(chunks.len(), 1);
        let wav = &chunks[0];
        assert_eq!(wav.len(), 44);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(u32_at(wav, 4), 36, "RIFF size covers the header only");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[12..16], b"fmt ");
        assert_eq!(u16_at(wav, 22), 1, "mono");
        assert_eq!(u32_at(wav, 24), 24_000, "sample rate");
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(u32_at(wav, 40), 0, "no PCM payload");
    }
}
