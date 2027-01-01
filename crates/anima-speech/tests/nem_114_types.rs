//! Deterministic integration tests for `anima-speech` public type exports.
//!
//! Covers `AudioFormat` and `SynthesizeOptions` serde round-trips, defaults,
//! enum parsing, and invalid-enum rejection. One test drives a one-shot
//! loopback server to prove default options add no keys to a provider request.
//! No external network, no clock, no randomness.

use std::sync::{Arc, Mutex};

use anima_speech::{build_tts_client, AudioFormat, SynthesizeOptions, TtsProviderConfig};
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
        assert_eq!(AudioFormat::parse(format.as_str()), Some(format));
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
        "1",
    ] {
        let err = serde_json::from_str::<AudioFormat>(bad).unwrap_err();
        assert!(
            err.is_data() || err.is_syntax() || err.is_eof(),
            "{bad}: {err}"
        );
    }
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

    // Every canonical tag parses back to the variant it came from.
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

    // A mixed-case WAV alias resolves to the canonical `wav` tag for requests.
    let resolved = SynthesizeOptions {
        response_format: AudioFormat::parse("WAve"),
        ..SynthesizeOptions::default()
    }
    .response_format
    .expect("WAve must resolve to a format");
    assert_eq!(resolved, AudioFormat::Wav);
    assert_eq!(resolved.as_str(), "wav");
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

    // Distinct formats map to distinct, stable public serialized and parsed values.
    let mut tags = HashSet::new();
    for format in [
        AudioFormat::Mp3,
        AudioFormat::Opus,
        AudioFormat::Aac,
        AudioFormat::Flac,
        AudioFormat::Wav,
        AudioFormat::Pcm,
    ] {
        let json = serde_json::to_string(&format).unwrap();
        assert!(tags.insert(json.clone()), "duplicate tag {json}");
        let back: AudioFormat = serde_json::from_str(&json).unwrap();
        assert_eq!(back, format);
        assert_eq!(AudioFormat::parse(format.as_str()), Some(format));
    }
}

#[tokio::test]
async fn synthesize_options_default_is_all_none_empty_extra() {
    let opts = SynthesizeOptions::default();
    assert_eq!(opts.model, None);
    assert_eq!(opts.speed, None);
    assert_eq!(opts.pitch, None);
    assert_eq!(opts.response_format, None);
    assert_eq!(opts.intonation, None);
    assert_eq!(opts.volume, None);
    assert!(opts.extra.is_empty());
    assert!(format!("{opts:?}").contains("response_format: None"));

    // Default options add no keys to a real provider request body.
    let (base_url, captured) = spawn_capture_server().await;
    let client = build_tts_client(TtsProviderConfig {
        id: "openai-audio-speech".to_owned(),
        api_key: Some("sk-test".to_owned()),
        base_url: Some(base_url),
        ..Default::default()
    })
    .expect("openai client must build");
    let audio = collect_bytes(
        client
            .synthesize("hello", "v", &SynthesizeOptions::default())
            .await
            .expect("synthesize"),
    )
    .await;
    assert_eq!(audio, b"ok");

    let body: serde_json::Value = serde_json::from_slice(&captured.lock().expect("capture mutex"))
        .expect("request body must be JSON");
    assert_eq!(body["input"], "hello");
    assert_eq!(body["model"], "tts-1");
    assert_eq!(body["voice"], "v");
    assert!(body.get("speed").is_none(), "{body}");
    assert!(body.get("response_format").is_none(), "{body}");
    assert!(body.get("pitch").is_none(), "{body}");
    assert!(body.get("intonation").is_none(), "{body}");
    assert!(body.get("volume").is_none(), "{body}");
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

/// Start a one-shot loopback HTTP server that captures the request body and
/// replies with fixed audio bytes. Binds `127.0.0.1:0`; no external network.
async fn spawn_capture_server() -> (String, Arc<Mutex<Vec<u8>>>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind loopback capture server");
    let addr = listener.local_addr().expect("loopback capture addr");
    let captured = Arc::new(Mutex::new(Vec::new()));
    let store = Arc::clone(&captured);
    tokio::spawn(async move {
        let Ok((mut stream, _)) = listener.accept().await else {
            return;
        };
        let mut buf = Vec::new();
        let mut chunk = [0u8; 1024];
        let header_end = loop {
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos;
            }
            match stream.read(&mut chunk).await {
                Ok(0) | Err(_) => return,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
            }
        };
        let head = String::from_utf8_lossy(&buf[..header_end]).to_ascii_lowercase();
        let len = head
            .lines()
            .find_map(|line| line.strip_prefix("content-length:"))
            .and_then(|value| value.trim().parse::<usize>().ok())
            .unwrap_or(0);
        let mut body = buf[header_end + 4..].to_vec();
        while body.len() < len {
            match stream.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(n) => body.extend_from_slice(&chunk[..n]),
            }
        }
        body.truncate(len);
        store
            .lock()
            .expect("capture mutex")
            .extend_from_slice(&body);
        let _ = stream
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: audio/mpeg\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
            )
            .await;
        let _ = stream.shutdown().await;
    });
    (format!("http://127.0.0.1:{}/", addr.port()), captured)
}

/// Collect every chunk of an audio stream into one `Vec<u8>`.
async fn collect_bytes<S, Item, E>(mut stream: S) -> Vec<u8>
where
    S: futures_util::Stream<Item = Result<Item, E>> + Unpin,
    Item: std::ops::Deref<Target = [u8]>,
    E: std::fmt::Debug,
{
    use futures_util::StreamExt as _;
    let mut out = Vec::new();
    while let Some(chunk) = stream.next().await {
        out.extend_from_slice(&chunk.expect("audio chunk"));
    }
    out
}
