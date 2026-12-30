//! Deterministic integration tests for `anima-speech` public type exports.
//!
//! Covers `AudioFormat` and `SynthesizeOptions` serde round-trips, defaults,
//! enum parsing, and invalid-enum rejection. No network, no clock, no randomness.

use anima_speech::{AudioFormat, SynthesizeOptions};
use serde_json::json;

#[test]
fn audio_format_serde_round_trips_all_variants() {
    let variants = [
        (AudioFormat::Mp3, "mp3"),
        (AudioFormat::Opus, "opus"),
        (AudioFormat::Aac, "aac"),
        (AudioFormat::Flac, "flac"),
        (AudioFormat::Wav, "wav"),
        (AudioFormat::Pcm, "pcm"),
    ];
    for (format, tag) in variants {
        let json = serde_json::to_string(&format).unwrap();
        assert_eq!(json, format!("\"{tag}\""));
        let back: AudioFormat = serde_json::from_str(&json).unwrap();
        assert_eq!(back, format);
    }
}

#[test]
fn audio_format_serde_rejects_invalid_tags() {
    for bad in [
        "\"mp4\"",
        "\"\"",
        "\"MP3\"",
        "\"Mp3\"",
        "\"MPEG\"",
        "\"wave\"",
        "\"pcm16\"",
        "null",
        "42",
    ] {
        let err = serde_json::from_str::<AudioFormat>(bad).unwrap_err();
        assert!(
            err.is_data() || err.is_syntax() || err.is_eof(),
            "{bad}: {err}"
        );
    }
}

#[test]
fn audio_format_serde_rejects_numeric() {
    assert!(serde_json::from_str::<AudioFormat>("1").is_err());
}

#[test]
fn audio_format_parse_accepts_canonical_and_alias_tags_case_insensitively() {
    assert_eq!(AudioFormat::parse("mp3"), Some(AudioFormat::Mp3));
    assert_eq!(AudioFormat::parse("mpeg"), Some(AudioFormat::Mp3));
    assert_eq!(AudioFormat::parse("MP3"), Some(AudioFormat::Mp3));
    assert_eq!(AudioFormat::parse("MpEg"), Some(AudioFormat::Mp3));

    assert_eq!(AudioFormat::parse("opus"), Some(AudioFormat::Opus));
    assert_eq!(AudioFormat::parse("OPUS"), Some(AudioFormat::Opus));

    assert_eq!(AudioFormat::parse("aac"), Some(AudioFormat::Aac));
    assert_eq!(AudioFormat::parse("AAC"), Some(AudioFormat::Aac));

    assert_eq!(AudioFormat::parse("flac"), Some(AudioFormat::Flac));
    assert_eq!(AudioFormat::parse("FLAC"), Some(AudioFormat::Flac));

    assert_eq!(AudioFormat::parse("wav"), Some(AudioFormat::Wav));
    assert_eq!(AudioFormat::parse("wave"), Some(AudioFormat::Wav));
    assert_eq!(AudioFormat::parse("WAV"), Some(AudioFormat::Wav));
    assert_eq!(AudioFormat::parse("WaVe"), Some(AudioFormat::Wav));

    assert_eq!(AudioFormat::parse("pcm"), Some(AudioFormat::Pcm));
    assert_eq!(AudioFormat::parse("pcm16"), Some(AudioFormat::Pcm));
    assert_eq!(AudioFormat::parse("lpcm"), Some(AudioFormat::Pcm));
    assert_eq!(AudioFormat::parse("PCM"), Some(AudioFormat::Pcm));
    assert_eq!(AudioFormat::parse("PcM16"), Some(AudioFormat::Pcm));
}

#[test]
fn audio_format_parse_rejects_unknown_and_padded_input() {
    assert_eq!(AudioFormat::parse("mp4"), None);
    assert_eq!(AudioFormat::parse("ogg"), None);
    assert_eq!(AudioFormat::parse("mpeg3"), None);
    assert_eq!(AudioFormat::parse("pcm24"), None);
    assert_eq!(AudioFormat::parse("audio/mpeg"), None);
    assert_eq!(AudioFormat::parse(""), None);
    assert_eq!(AudioFormat::parse(" "), None);
    assert_eq!(AudioFormat::parse(" mp3"), None);
    assert_eq!(AudioFormat::parse("mp3 "), None);
    assert_eq!(AudioFormat::parse("\tmp3"), None);
}

#[test]
fn audio_format_as_str_and_parse_round_trip() {
    for format in [
        AudioFormat::Mp3,
        AudioFormat::Opus,
        AudioFormat::Aac,
        AudioFormat::Flac,
        AudioFormat::Wav,
        AudioFormat::Pcm,
    ] {
        assert_eq!(AudioFormat::parse(format.as_str()), Some(format));
    }
}

#[test]
fn audio_format_copy_clone_eq_hash_debug() {
    let a = AudioFormat::Flac;
    let b = a; // Copy
    assert_eq!(b, AudioFormat::Flac);
    assert_eq!(a, AudioFormat::Flac); // still usable after copy

    use std::collections::HashSet;
    let set: HashSet<AudioFormat> = [
        AudioFormat::Mp3,
        AudioFormat::Opus,
        AudioFormat::Aac,
        AudioFormat::Flac,
        AudioFormat::Wav,
        AudioFormat::Pcm,
    ]
    .into_iter()
    .collect();
    assert_eq!(set.len(), 6);
    assert!(set.contains(&AudioFormat::Pcm));
    assert_ne!(AudioFormat::Mp3, AudioFormat::Opus);
    assert_ne!(AudioFormat::Wav, AudioFormat::Pcm);

    assert_eq!(format!("{:?}", AudioFormat::Mp3), "Mp3");
    assert_eq!(format!("{:?}", AudioFormat::Pcm), "Pcm");
}

#[test]
fn synthesize_options_default_is_all_none_empty_extra() {
    let opts = SynthesizeOptions::default();
    assert_eq!(opts.model, None);
    assert_eq!(opts.speed, None);
    assert_eq!(opts.pitch, None);
    assert_eq!(opts.response_format, None);
    assert_eq!(opts.intonation, None);
    assert_eq!(opts.volume, None);
    assert!(opts.extra.is_empty());
    assert!(format!("{opts:?}").contains("response_format: None"));
}

#[test]
fn synthesize_options_preserves_all_fields_including_extra() {
    let mut extra = serde_json::Map::new();
    extra.insert("region".into(), json!("us-east-1"));
    extra.insert("sample_rate".into(), json!(44100));
    let opts = SynthesizeOptions {
        model: Some("tts-1-hd".into()),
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
    assert_eq!(opts.extra.get("region"), Some(&json!("us-east-1")));
    assert_eq!(opts.extra.get("sample_rate"), Some(&json!(44100)));
    assert_eq!(opts.extra.len(), 2);
}

#[test]
fn synthesize_options_clone_is_deep_and_independent() {
    let original = SynthesizeOptions {
        model: Some("m".into()),
        speed: Some(1.0),
        intonation: Some(0.5),
        ..SynthesizeOptions::default()
    };
    let mut cloned = original.clone();
    cloned.model = Some("other".into());
    cloned.speed = Some(2.0);
    cloned.extra.insert("k".into(), json!(1));

    assert_eq!(original.model.as_deref(), Some("m"));
    assert_eq!(original.speed, Some(1.0));
    assert_eq!(original.intonation, Some(0.5));
    assert!(original.extra.is_empty());
    assert_eq!(cloned.model.as_deref(), Some("other"));
    assert_eq!(cloned.extra.len(), 1);

    let mut populated = original;
    populated.extra.insert(
        "prosody".into(),
        json!({"style": "calm", "pauses": [100, 200]}),
    );
    let mut edited = populated.clone();
    let prosody = edited.extra.get_mut("prosody").unwrap();
    prosody["style"] = json!("bright");
    prosody["pauses"][1] = json!(350);

    assert_eq!(
        serde_json::Value::Object(populated.extra),
        json!({"prosody": {"style": "calm", "pauses": [100, 200]}})
    );
    assert_eq!(
        serde_json::Value::Object(edited.extra),
        json!({"prosody": {"style": "bright", "pauses": [100, 350]}})
    );
}

#[test]
fn synthesize_options_response_format_from_string_round_trips() {
    let opts = SynthesizeOptions {
        response_format: AudioFormat::parse("WAve"),
        ..SynthesizeOptions::default()
    };
    assert_eq!(opts.response_format, Some(AudioFormat::Wav));
    assert_eq!(opts.response_format.unwrap().as_str(), "wav");
}
