//! Deterministic integration tests for the OpenAI-compatible speech client
//! (`client_openai.rs`) exercising only the publicly re-exported surface:
//! `build_tts_client`, `find_tts_provider`, `TtsProviderConfig`,
//! `TtsProviderKind`, `TTS_PROVIDER_DEFS`, `AudioFormat`, `SynthesizeOptions`
//! and the `SpeechSynthesizer` trait methods on the resulting client.
//!
//! `MockHttpServer` and `OpenAiSpeechClient` are `pub(crate)`, so HTTP-level
//! behaviour (auth headers, request body, status-code mapping) is covered by
//! the in-crate unit tests in `src/client_openai.rs`. These integration tests
//! cover the public config/validation/URL/error paths: build-time credential
//! and base_url rejection, synthesize-time empty-text rejection before any
//! network call, catalogue metadata for the OpenAI-compatible family, and
//! transport errors on an unreachable loopback port. No external network.

use anima_speech::{
    build_tts_client, find_tts_provider, SynthesizeOptions, TtsProviderConfig, TtsProviderKind,
    TTS_PROVIDER_DEFS,
};

fn openai_cfg() -> TtsProviderConfig {
    TtsProviderConfig {
        id: "openai-audio-speech".to_owned(),
        api_key: Some("sk-test".to_owned()),
        ..Default::default()
    }
}

fn compatible_cfg() -> TtsProviderConfig {
    TtsProviderConfig {
        id: "openai-compatible-audio-speech".to_owned(),
        api_key: Some("sk-test".to_owned()),
        ..Default::default()
    }
}

#[test]
fn openai_audio_speech_rejects_missing_api_key() {
    for key in [None, Some(String::new()), Some("   ".to_owned())] {
        let mut cfg = openai_cfg();
        cfg.api_key = key.clone();
        match build_tts_client(cfg) {
            Err(e) => {
                let msg = e.to_string();
                assert!(
                    msg.contains("API key required for speech provider openai-audio-speech"),
                    "unexpected error for key={key:?}: {msg}"
                );
            }
            Ok(_) => panic!("expected InvalidConfig for missing API key, got Ok"),
        }
    }
}

#[test]
fn openai_audio_speech_builds_with_catalog_defaults() {
    let client = build_tts_client(openai_cfg()).expect("openai client must build");
    assert_eq!(client.id(), "openai-audio-speech");
    assert_eq!(client.degraded_reason(), None);

    let def = find_tts_provider("openai-audio-speech").expect("catalog row exists");
    assert_eq!(def.kind, TtsProviderKind::OpenAiCompatible);
    assert_eq!(def.default_base_url, "https://api.openai.com/v1/");
    assert_eq!(def.default_model, "tts-1");
    assert_eq!(def.default_voice, "alloy");
    assert!(def.requires_api_key);
}

#[test]
fn openai_compatible_rejects_missing_base_url() {
    let cfg = compatible_cfg(); // no base_url; catalog default is empty
    match build_tts_client(cfg) {
        Err(e) => {
            let msg = e.to_string();
            assert!(
                msg.contains("base_url required for openai-compatible-audio-speech"),
                "unexpected error: {msg}"
            );
        }
        Ok(_) => panic!("expected InvalidConfig for missing base_url, got Ok"),
    }
}

#[test]
fn openai_compatible_rejects_blank_base_url() {
    for base_url in ["", "   ", "\t\n"] {
        let mut cfg = compatible_cfg();
        cfg.base_url = Some(base_url.to_owned());
        match build_tts_client(cfg) {
            Err(e) => {
                let msg = e.to_string();
                assert!(
                    msg.contains("base_url required for openai-compatible-audio-speech"),
                    "unexpected error for base_url={base_url:?}: {msg}"
                );
            }
            Ok(_) => panic!("expected InvalidConfig for blank base_url, got Ok"),
        }
    }
}

#[tokio::test]
async fn openai_compatible_builds_with_explicit_base_url() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind loopback server");
    let base_url = format!(
        "http://127.0.0.1:{}/v1/",
        listener.local_addr().expect("local addr").port()
    );

    let mut cfg = compatible_cfg();
    cfg.base_url = Some(base_url);
    let client = build_tts_client(cfg).expect("builds once base_url supplied");
    assert_eq!(client.id(), "openai-compatible-audio-speech");
    assert_eq!(client.degraded_reason(), None);

    // Construction and id alone do not prove the explicit base_url is used:
    // synthesize against the loopback endpoint and inspect the request path.
    let server = tokio::spawn(async move {
        let (mut stream, _peer) = listener.accept().await.expect("accept");
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        let header_end = loop {
            let n = stream.read(&mut chunk).await.expect("read request");
            assert!(n > 0, "client closed before sending headers");
            buf.extend_from_slice(&chunk[..n]);
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos;
            }
        };
        let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
        let path = head
            .split_whitespace()
            .nth(1)
            .expect("request target present")
            .to_string();
        let content_length = head
            .split("\r\n")
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().ok())
                    .flatten()
            })
            .unwrap_or(0);
        let mut body_seen = buf.len() - (header_end + 4);
        while body_seen < content_length {
            let n = stream.read(&mut chunk).await.expect("read body");
            if n == 0 {
                break;
            }
            body_seen += n;
        }
        stream
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: audio/mpeg\r\nContent-Length: 3\r\nConnection: close\r\n\r\n",
            )
            .await
            .expect("write response head");
        stream
            .write_all(&[9, 8, 7])
            .await
            .expect("write response body");
        stream.shutdown().await.expect("close response");
        path
    });

    let stream = client
        .synthesize("hello", "", &SynthesizeOptions::default())
        .await
        .expect("synthesize against explicit base_url");
    let audio: Vec<u8> = {
        use futures_util::StreamExt as _;
        let mut out = Vec::new();
        let mut stream = stream;
        while let Some(chunk) = stream.next().await {
            out.extend_from_slice(&chunk.expect("audio chunk ok"));
        }
        out
    };
    assert_eq!(audio, vec![9, 8, 7]);

    let path = server.await.expect("loopback task");
    assert_eq!(
        path, "/v1/audio/speech",
        "explicit base_url must be used verbatim for the speech endpoint"
    );
}

#[tokio::test]
async fn openai_empty_text_rejected_at_synthesize_before_network() {
    let client = build_tts_client(openai_cfg()).expect("build openai client");

    for text in ["", "   ", "\n\t "] {
        match client
            .synthesize(text, "", &SynthesizeOptions::default())
            .await
        {
            Ok(_) => panic!("expected error for empty text {text:?}, got Ok"),
            Err(e) => {
                let msg = e.to_string();
                assert!(
                    msg.contains("empty text"),
                    "unexpected error for text={text:?}: {msg}"
                );
            }
        }
    }
}

#[test]
fn catalog_openai_compatible_rows_metadata() {
    let expected: &[(&str, &str, &str, &str, bool)] = &[
        (
            "openai-audio-speech",
            "https://api.openai.com/v1/",
            "tts-1",
            "alloy",
            true,
        ),
        (
            "openai-compatible-audio-speech",
            "",
            "tts-1",
            "alloy",
            false,
        ),
        (
            "comet-api-speech",
            "https://api.cometapi.com/v1/",
            "tts-1",
            "alloy",
            true,
        ),
        (
            "xai-audio-speech",
            "https://api.x.ai/v1/",
            "grok-2-tts",
            "Ara",
            true,
        ),
        (
            "airi-audio-server",
            "http://127.0.0.1:8095/v1/",
            "omnivoice-tts",
            "",
            false,
        ),
        (
            "chatterbox",
            "http://127.0.0.1:8095/v1/",
            "omnivoice-tts",
            "",
            false,
        ),
        (
            "index-tts-vllm",
            "http://localhost:11996/tts/",
            "IndexTTS-1.5",
            "",
            false,
        ),
    ];

    for (id, base_url, model, voice, requires_key) in expected {
        let def = find_tts_provider(id).unwrap_or_else(|| panic!("catalog row {id} missing"));
        assert_eq!(def.kind, TtsProviderKind::OpenAiCompatible, "{id} kind");
        assert_eq!(def.default_base_url, *base_url, "{id} base_url");
        assert_eq!(def.default_model, *model, "{id} model");
        assert_eq!(def.default_voice, *voice, "{id} voice");
        assert_eq!(def.requires_api_key, *requires_key, "{id} requires_api_key");
        assert!(!def.note.is_empty(), "{id} note must be non-empty");
    }

    // All 7 OpenAI-compatible ids are present and unique.
    let openai_ids: Vec<&str> = TTS_PROVIDER_DEFS
        .iter()
        .filter(|d| matches!(d.kind, TtsProviderKind::OpenAiCompatible))
        .map(|d| d.id)
        .collect();
    assert_eq!(
        openai_ids.len(),
        7,
        "expected 7 OpenAI-compatible ids, got {openai_ids:?}"
    );
    let mut seen = std::collections::HashSet::new();
    for id in &openai_ids {
        assert!(seen.insert(*id), "duplicate OpenAI-compatible id {id}");
    }
}

#[test]
fn explicit_unsupported_kind_on_openai_id_returns_unsupported_provider() {
    let mut cfg = openai_cfg();
    cfg.kind = Some(TtsProviderKind::Unsupported);
    match build_tts_client(cfg) {
        Err(e) => {
            let msg = e.to_string();
            assert!(
                msg.contains("openai-audio-speech: "),
                "unexpected error: {msg}"
            );
            let def = find_tts_provider("openai-audio-speech").expect("catalog row");
            assert!(
                msg.contains(def.note),
                "error must carry the row note: {msg}"
            );
        }
        Ok(_) => panic!("expected UnsupportedProvider, got Ok"),
    }
}

#[tokio::test]
async fn transport_error_on_unreachable_loopback_port() {
    let mut cfg = openai_cfg();
    cfg.base_url = Some("http://127.0.0.1:1/v1/".to_owned()); // tcpmux, almost never listening
    let client = build_tts_client(cfg).expect("client builds regardless of reachability");

    match client
        .synthesize("hello", "", &SynthesizeOptions::default())
        .await
    {
        Ok(_) => panic!("expected transport error on unreachable port, got Ok"),
        Err(e) => {
            let msg = e.to_string();
            assert!(
                msg.contains("transport error"),
                "expected transport error, got: {msg}"
            );
        }
    }
}
