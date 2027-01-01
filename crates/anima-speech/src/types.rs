// SPDX-License-Identifier: MIT

//! Shared typed shapes for the speech pipeline: options, formats and events.

use std::pin::Pin;

use bytes::Bytes;
use futures_util::Stream;
use serde::{Deserialize, Serialize};

use crate::error::SpeechError;

/// Container format of the audio bytes produced by a synthesizer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AudioFormat {
    /// MPEG layer-3 (`audio/mpeg`), the OpenAI default.
    Mp3,
    /// Opus in Ogg or CAF container (`audio/opus`).
    Opus,
    /// AAC (`audio/aac`).
    Aac,
    /// FLAC (`audio/flac`).
    Flac,
    /// WAV / RIFF (`audio/wav`). Raw PCM16 producers are wrapped to WAV by the clients.
    Wav,
    /// `.pcm` / raw s16le stream. Clients that produce raw PCM wrap it into WAV instead;
    /// this variant exists for completeness of the format negotiation.
    Pcm,
}

impl AudioFormat {
    /// Lowercase file/extension tag used for cache entries and format reporting.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            AudioFormat::Mp3 => "mp3",
            AudioFormat::Opus => "opus",
            AudioFormat::Aac => "aac",
            AudioFormat::Flac => "flac",
            AudioFormat::Wav => "wav",
            AudioFormat::Pcm => "pcm",
        }
    }

    /// Parse a `response_format` style string. Unknown values yield `None`.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "mp3" | "mpeg" => Some(Self::Mp3),
            "opus" => Some(Self::Opus),
            "aac" => Some(Self::Aac),
            "flac" => Some(Self::Flac),
            "wav" | "wave" => Some(Self::Wav),
            "pcm" | "pcm16" | "lpcm" => Some(Self::Pcm),
            _ => None,
        }
    }
}

/// Per-call synthesis options. Provider support varies; unsupported fields are ignored
/// (each client documents what it maps).
#[derive(Debug, Clone, Default)]
pub struct SynthesizeOptions {
    /// Model id override. Falls back to the provider config's model, then the provider default.
    pub model: Option<String>,
    /// Speaking rate (1.0 = normal). Honored by OpenAI-compatible `speed`, VOICEVOX family,
    /// and Player2.
    pub speed: Option<f32>,
    /// Pitch. Honored by VOICEVOX family (`pitchScale`); OpenAI has no pitch parameter.
    pub pitch: Option<f32>,
    /// Desired response format. OpenAI-compatible clients send it as `response_format`.
    pub response_format: Option<AudioFormat>,
    /// Voice `intonation` for the VOICEVOX family (`intonationScale`).
    pub intonation: Option<f32>,
    /// Voice `volume` for the VOICEVOX family (`volumeScale`).
    pub volume: Option<f32>,
    /// Extra JSON fields for compatible speech endpoints and Player2. Typed fields
    /// take precedence. Credentials belong in the provider configuration.
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// A byte stream of (usually encoded) audio, as produced by a synthesizer.
///
/// The pipeline collects the whole stream before decoding (the output format is
/// only reliably known once the body is in hand, and the lip-sync tap needs the
/// decoded samples anyway). A 64 MiB cap guards against abusive providers.
pub type AudioStream = Pin<Box<dyn Stream<Item = Result<Bytes, SpeechError>> + Send>>;

#[cfg(test)]
mod tdd_w004_tests {
    use super::*;
    use std::collections::HashSet;

    use futures_util::StreamExt;

    const ALL: [(AudioFormat, &str); 6] = [
        (AudioFormat::Mp3, "mp3"),
        (AudioFormat::Opus, "opus"),
        (AudioFormat::Aac, "aac"),
        (AudioFormat::Flac, "flac"),
        (AudioFormat::Wav, "wav"),
        (AudioFormat::Pcm, "pcm"),
    ];

    #[test]
    fn as_str_each_variant_is_expected_lowercase_tag() {
        for (format, expected) in ALL {
            assert_eq!(format.as_str(), expected);
        }
    }

    #[test]
    fn parse_accepts_each_canonical_tag() {
        for (format, tag) in ALL {
            assert_eq!(AudioFormat::parse(tag), Some(format));
        }
    }

    #[test]
    fn parse_mpeg_is_alias_for_mp3() {
        assert_eq!(AudioFormat::parse("mpeg"), Some(AudioFormat::Mp3));
    }

    #[test]
    fn parse_wave_is_alias_for_wav() {
        assert_eq!(AudioFormat::parse("wave"), Some(AudioFormat::Wav));
    }

    #[test]
    fn parse_pcm16_and_lpcm_are_aliases_for_pcm() {
        assert_eq!(AudioFormat::parse("pcm16"), Some(AudioFormat::Pcm));
        assert_eq!(AudioFormat::parse("lpcm"), Some(AudioFormat::Pcm));
    }

    #[test]
    fn parse_is_ascii_case_insensitive_for_all_canonical_and_alias_tags() {
        assert_eq!(AudioFormat::parse("MP3"), Some(AudioFormat::Mp3));
        assert_eq!(AudioFormat::parse("MpEg"), Some(AudioFormat::Mp3));
        assert_eq!(AudioFormat::parse("OPUS"), Some(AudioFormat::Opus));
        assert_eq!(AudioFormat::parse("OpUs"), Some(AudioFormat::Opus));
        assert_eq!(AudioFormat::parse("AAC"), Some(AudioFormat::Aac));
        assert_eq!(AudioFormat::parse("AaC"), Some(AudioFormat::Aac));
        assert_eq!(AudioFormat::parse("FLAC"), Some(AudioFormat::Flac));
        assert_eq!(AudioFormat::parse("FlAc"), Some(AudioFormat::Flac));
        assert_eq!(AudioFormat::parse("WAV"), Some(AudioFormat::Wav));
        assert_eq!(AudioFormat::parse("WaVe"), Some(AudioFormat::Wav));
        assert_eq!(AudioFormat::parse("PCM"), Some(AudioFormat::Pcm));
        assert_eq!(AudioFormat::parse("PcM16"), Some(AudioFormat::Pcm));
        assert_eq!(AudioFormat::parse("LPCM"), Some(AudioFormat::Pcm));
    }

    #[test]
    fn parse_unknown_and_inexact_values_return_none() {
        for unknown in [
            "mp4",
            "ogg",
            "mpeg3",
            "mp",
            "opus2",
            "aiff",
            "wave2",
            "pc",
            "pcm24",
            "audio/mpeg",
            "mp3opus",
            "-",
            "123",
        ] {
            assert_eq!(AudioFormat::parse(unknown), None, "input {unknown:?}");
        }
    }

    #[test]
    fn parse_empty_and_whitespace_padded_values_return_none() {
        // parse lowercases but does not trim, so padding makes the tag unknown.
        for input in [
            "", " ", "  ", " mp3", "mp3 ", " mp3 ", "\tmp3", "mp3\n", "\n",
        ] {
            assert_eq!(AudioFormat::parse(input), None, "input {input:?}");
        }
    }

    #[test]
    fn as_str_parse_round_trip_for_every_variant() {
        // Each canonical tag is the documented distinct serialized name, not an
        // arbitrary re-parse of itself.
        let tags: Vec<&str> = ALL.iter().map(|(_, tag)| *tag).collect();
        let unique: HashSet<&str> = tags.iter().copied().collect();
        assert_eq!(unique.len(), 6);
        for (format, tag) in ALL {
            assert_eq!(format.as_str(), tag);
            assert_eq!(AudioFormat::parse(tag), Some(format));
            assert_eq!(
                serde_json::to_string(&format).unwrap(),
                format!("\"{tag}\"")
            );
            assert_eq!(
                serde_json::from_str::<AudioFormat>(&format!("\"{tag}\"")).unwrap(),
                format
            );
        }
    }

    #[test]
    fn serde_serializes_each_variant_as_lowercase_tag() {
        for (format, tag) in ALL {
            let json = serde_json::to_string(&format).expect("serialize AudioFormat");
            assert_eq!(json, format!("\"{tag}\""));
        }
    }

    #[test]
    fn serde_deserializes_each_lowercase_tag() {
        for (format, tag) in ALL {
            let parsed: AudioFormat =
                serde_json::from_str(&format!("\"{tag}\"")).expect("deserialize AudioFormat");
            assert_eq!(parsed, format);
        }
    }

    #[test]
    fn serde_round_trip_for_every_variant() {
        // The JSON tag is the provider-facing name: each must independently match
        // the documented external format, not merely survive a round trip.
        let documented = [
            (AudioFormat::Mp3, "\"mp3\""),
            (AudioFormat::Opus, "\"opus\""),
            (AudioFormat::Aac, "\"aac\""),
            (AudioFormat::Flac, "\"flac\""),
            (AudioFormat::Wav, "\"wav\""),
            (AudioFormat::Pcm, "\"pcm\""),
        ];
        for (format, tag) in documented {
            let json = serde_json::to_string(&format).expect("serialize AudioFormat");
            assert_eq!(json, tag);
            let back: AudioFormat = serde_json::from_str(tag).expect("deserialize AudioFormat");
            assert_eq!(back, format);
            assert_eq!(AudioFormat::parse(format.as_str()), Some(format));
        }
        let values: HashSet<String> = documented
            .iter()
            .map(|(_, tag)| serde_json::from_str::<String>(tag).unwrap())
            .collect();
        assert_eq!(values.len(), 6, "every format keeps a distinct JSON tag");
    }

    #[test]
    fn serde_deserialize_rejects_unknown_empty_and_non_lowercase_tags() {
        for bad in [
            "\"mp4\"",
            "\"\"",
            "\"MP3\"",
            "\"Mp3\"",
            "\"MPEG\"",
            "\"wave\"",
            "\"pcm16\"",
        ] {
            assert!(
                serde_json::from_str::<AudioFormat>(bad).is_err(),
                "input {bad} must fail (serde is exact lowercase, no parse aliases)"
            );
        }
    }

    #[test]
    fn audio_format_is_copy_clone_and_eq() {
        fn clone_generic<T: Clone>(v: &T) -> T {
            v.clone()
        }
        let original = AudioFormat::Flac;
        let copied = original;
        let cloned = clone_generic(&original);
        assert_eq!(copied, AudioFormat::Flac);
        assert_eq!(cloned, AudioFormat::Flac);
        // Copy left the source usable.
        assert_eq!(original.as_str(), "flac");
        assert_ne!(AudioFormat::Mp3, AudioFormat::Opus);
        assert_ne!(AudioFormat::Wav, AudioFormat::Pcm);
    }

    #[test]
    fn audio_format_variants_are_distinct_and_hashable() {
        let set: HashSet<AudioFormat> = ALL.iter().map(|(format, _)| *format).collect();
        assert_eq!(set.len(), 6);
        let mut with_dup = set.clone();
        with_dup.insert(AudioFormat::Mp3);
        with_dup.insert(AudioFormat::Mp3);
        assert_eq!(with_dup.len(), 6);
        assert!(with_dup.contains(&AudioFormat::Pcm));
    }

    #[test]
    fn audio_format_debug_names_match_variant_names() {
        assert_eq!(format!("{:?}", AudioFormat::Mp3), "Mp3");
        assert_eq!(format!("{:?}", AudioFormat::Opus), "Opus");
        assert_eq!(format!("{:?}", AudioFormat::Aac), "Aac");
        assert_eq!(format!("{:?}", AudioFormat::Flac), "Flac");
        assert_eq!(format!("{:?}", AudioFormat::Wav), "Wav");
        assert_eq!(format!("{:?}", AudioFormat::Pcm), "Pcm");

        // Debug is incidental; callers depend on the lower-case wire tag.
        for (format, tag) in ALL {
            assert_eq!(format.as_str(), tag);
            assert_eq!(
                serde_json::to_value(format).unwrap(),
                serde_json::Value::String(tag.to_owned())
            );
        }
    }

    #[test]
    fn synthesize_options_default_has_all_none_and_empty_extra() {
        let opts = SynthesizeOptions::default();
        assert_eq!(opts.model, None);
        assert_eq!(opts.speed, None);
        assert_eq!(opts.pitch, None);
        assert_eq!(opts.response_format, None);
        assert_eq!(opts.intonation, None);
        assert_eq!(opts.volume, None);
        assert!(opts.extra.is_empty());
        let debug = format!("{opts:?}");
        assert!(debug.contains("model: None"), "debug was {debug}");
        assert!(debug.contains("response_format: None"), "debug was {debug}");
        assert!(debug.contains("extra: {}"), "debug was {debug}");
    }

    #[test]
    fn synthesize_options_preserves_every_field() {
        let mut extra = serde_json::Map::new();
        extra.insert("region".to_string(), serde_json::json!("us-east"));
        extra.insert("sample_rate".to_string(), serde_json::json!(44100));
        let opts = SynthesizeOptions {
            model: Some("tts-1-hd".to_string()),
            speed: Some(1.25),
            pitch: Some(-0.5),
            response_format: Some(AudioFormat::Opus),
            intonation: Some(1.1),
            volume: Some(0.8),
            extra,
        };
        assert_eq!(opts.model.as_deref(), Some("tts-1-hd"));
        assert_eq!(opts.speed, Some(1.25));
        assert_eq!(opts.pitch, Some(-0.5));
        assert_eq!(opts.response_format, Some(AudioFormat::Opus));
        assert_eq!(opts.response_format.map(|f| f.as_str()), Some("opus"));
        assert_eq!(opts.intonation, Some(1.1));
        assert_eq!(opts.volume, Some(0.8));
        assert_eq!(
            opts.extra.get("region"),
            Some(&serde_json::json!("us-east"))
        );
        assert_eq!(
            opts.extra.get("sample_rate"),
            Some(&serde_json::json!(44100))
        );
        assert_eq!(opts.extra.len(), 2);
    }

    #[test]
    fn synthesize_options_clone_is_independent_of_original() {
        let original = SynthesizeOptions {
            model: Some("m".to_string()),
            speed: Some(1.0),
            intonation: Some(0.5),
            ..SynthesizeOptions::default()
        };
        let mut cloned = original.clone();
        cloned.model = Some("other".to_string());
        cloned.speed = Some(2.0);
        cloned.extra.insert("k".to_string(), serde_json::json!(1));
        assert_eq!(original.model.as_deref(), Some("m"));
        assert_eq!(original.speed, Some(1.0));
        assert_eq!(original.intonation, Some(0.5));
        assert!(original.extra.is_empty());
        assert_eq!(cloned.model.as_deref(), Some("other"));
        assert_eq!(cloned.extra.len(), 1);
    }

    #[test]
    fn synthesize_options_response_format_parsed_from_string_round_trips() {
        let opts = SynthesizeOptions {
            response_format: AudioFormat::parse("WAve"),
            ..SynthesizeOptions::default()
        };
        assert_eq!(opts.response_format, Some(AudioFormat::Wav));
        match opts.response_format {
            Some(format) => assert_eq!(format.as_str(), "wav"),
            None => panic!("expected Wav response format"),
        }
    }

    #[tokio::test]
    async fn audio_stream_collects_byte_chunks_in_order() {
        let stream: AudioStream = Box::pin(futures_util::stream::iter(vec![
            Ok::<Bytes, SpeechError>(Bytes::from_static(b"ab")),
            Ok::<Bytes, SpeechError>(Bytes::from_static(b"cd")),
            Ok::<Bytes, SpeechError>(Bytes::from_static(b"")),
        ]));
        let chunks: Vec<Bytes> = stream
            .collect::<Vec<_>>()
            .await
            .into_iter()
            .map(Result::unwrap)
            .collect();
        assert_eq!(chunks.len(), 3);
        let joined: Vec<u8> = chunks.iter().flat_map(|c| c.iter().copied()).collect();
        assert_eq!(joined, b"abcd");

        // Real provider output keeps the announced order through the same type.
        let server = crate::test_http::MockHttpServer::start([
            crate::test_http::MockResponse::bytes(200, "audio/mpeg", [1, 2]),
            crate::test_http::MockResponse::empty(200),
        ])
        .await;
        let client = crate::build_tts_client(crate::TtsProviderConfig {
            id: "openai-audio-speech".into(),
            api_key: Some("test-key".into()),
            base_url: Some(server.base_url()),
            ..Default::default()
        })
        .expect("build loopback speech client");
        let stream = client
            .synthesize("spoken", "alloy", &SynthesizeOptions::default())
            .await
            .expect("loopback synthesize");
        let chunks: Vec<Bytes> = stream
            .collect::<Vec<_>>()
            .await
            .into_iter()
            .map(Result::unwrap)
            .collect();
        assert_eq!(chunks.concat(), vec![1, 2]);

        // A provider that answers 200 with no bytes yields an empty AudioStream.
        let stream = client
            .synthesize("silent", "alloy", &SynthesizeOptions::default())
            .await
            .expect("empty 200 still yields a stream");
        let chunks: Vec<Bytes> = stream
            .collect::<Vec<_>>()
            .await
            .into_iter()
            .map(Result::unwrap)
            .collect();
        assert_eq!(chunks.concat(), Vec::<u8>::new());
    }

    #[tokio::test]
    async fn audio_stream_empty_yields_no_chunks() {
        let stream: AudioStream = Box::pin(futures_util::stream::iter(Vec::<
            Result<Bytes, SpeechError>,
        >::new()));
        let chunks: Vec<Result<Bytes, SpeechError>> = stream.collect().await;
        assert!(chunks.is_empty());
    }
}
