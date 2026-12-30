// SPDX-License-Identifier: MIT

//! OpenAI-compatible whole-blob transcription:
//! `POST {base_url}/audio/transcriptions` (multipart/form-data).
//!
//! Works against any OpenAI-compatible endpoint — notably:
//!
//! - `https://api.openai.com/v1` (default for Whisper)
//! - `https://api.groq.com/openai/v1` (Groq, models like `whisper-large-v3-turbo`)
//!
//! The PCM blob is encoded to WAV in memory and uploaded as `file=audio.wav`
//! with `response_format=json`. Language and prompt are forwarded when set.

use async_trait::async_trait;

use super::{wav_bytes, SttClient, SttError, SttRequest};

pub const OPENAI_DEFAULT_MODEL: &str = "whisper-1";
/// Deprecated alias; use [`OPENAI_DEFAULT_MODEL`].
#[deprecated(note = "use OPENAI_DEFAULT_MODEL")]
pub const DEFAULT_MODEL: &str = OPENAI_DEFAULT_MODEL;

/// Identifies local model paths that must not be sent to a transcription endpoint.
/// Recognize paths from other platforms too: a saved selection may have moved
/// between devices. A hosted ID such as `org/model.gguf` is not a path by itself.
#[must_use]
pub fn is_local_model_path(model: &str) -> bool {
    let model = model.trim();
    model.starts_with('/')
        || model.starts_with("./")
        || model.starts_with("../")
        || model.starts_with("~/")
        || model.contains('\\')
        || model
            .get(..5)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("file:"))
        || matches!(model.as_bytes(), [drive, b':', b'/', ..] if drive.is_ascii_alphabetic())
}

/// OpenAI-compatible transcription client.
pub struct OpenAiTranscribeClient {
    http: reqwest::Client,
    base_url: String,
    api_key: Option<String>,
    model: String,
}

impl std::fmt::Debug for OpenAiTranscribeClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenAiTranscribeClient")
            .field("base_url", &self.base_url)
            .field("model", &self.model)
            .field("api_key_configured", &self.api_key.is_some())
            .finish_non_exhaustive()
    }
}

impl OpenAiTranscribeClient {
    /// `base_url` — e.g. `https://api.openai.com/v1` or `https://api.groq.com/openai/v1`.
    /// Trailing slashes are trimmed. `api_key` — bearer token (`None` only works
    /// for keyless proxies).
    #[must_use]
    pub fn new(base_url: impl Into<String>, api_key: Option<String>) -> Self {
        Self {
            http: reqwest::Client::new(),
            base_url: base_url.into().trim_end_matches('/').to_string(),
            api_key: api_key.filter(|k| !k.trim().is_empty()),
            model: OPENAI_DEFAULT_MODEL.to_string(),
        }
    }

    /// Override the model (default `whisper-1`).
    #[must_use]
    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = model.into();
        self
    }

    /// Base URL this client posts to (for diagnostics).
    #[must_use]
    pub fn base_url(&self) -> &str {
        &self.base_url
    }
}

#[async_trait]
impl SttClient for OpenAiTranscribeClient {
    fn id(&self) -> &str {
        "openai-compatible"
    }

    async fn transcribe_pcm(&self, req: SttRequest) -> Result<String, SttError> {
        if req.pcm_s16le.is_empty() {
            return Err(SttError::Config(
                "cannot transcribe an empty PCM blob".into(),
            ));
        }
        if is_local_model_path(req.model.as_deref().unwrap_or(&self.model)) {
            return Err(SttError::Config(
                "a local model path cannot be used for remote transcription".into(),
            ));
        }
        let wav = wav_bytes(&req.pcm_s16le, req.sample_rate);
        let file_part = reqwest::multipart::Part::bytes(wav)
            .file_name("audio.wav")
            .mime_str("audio/wav")
            .map_err(|e| SttError::Config(format!("invalid wav mime: {e}")))?;

        let model = req.model.unwrap_or_else(|| self.model.clone());
        let mut form = reqwest::multipart::Form::new()
            .part("file", file_part)
            .text("model", model)
            .text("response_format", "json");
        if let Some(language) = &req.language {
            form = form.text("language", language.clone());
        }
        if let Some(prompt) = &req.prompt {
            form = form.text("prompt", prompt.clone());
        }

        let url = format!("{}/audio/transcriptions", self.base_url);
        let mut builder = self.http.post(&url).multipart(form);
        if let Some(key) = &self.api_key {
            builder = builder.bearer_auth(key);
        }

        let response = builder.send().await?;
        let status = response.status();
        let body = response.text().await?;
        if !status.is_success() {
            return Err(SttError::Provider {
                status: status.as_u16(),
                body: truncate(&body, 512),
            });
        }
        let parsed: serde_json::Value = serde_json::from_str(&body)
            .map_err(|e| SttError::Protocol(format!("response is not JSON: {e}")))?;
        parsed
            .get("text")
            .and_then(|t| t.as_str())
            .map(str::to_string)
            .ok_or_else(|| {
                SttError::Protocol("response JSON is missing a string \"text\" field".into())
            })
    }
}

fn truncate(body: &str, max: usize) -> String {
    if body.chars().count() <= max {
        body.to_string()
    } else {
        body.chars().take(max).collect::<String>() + "…"
    }
}

// Keep the module's public surface honest: wav_bytes is re-exported at the stt root,
// not here, but tests within this module assert the wire shape of the file part.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_wav_has_exact_rate_and_count() {
        let samples = [-12_345i16, 0, 23_456];
        let wav = wav_bytes(&samples, 16_000);
        let rate = u32::from_le_bytes(wav[24..28].try_into().unwrap());
        assert_eq!(rate, 16_000);
        let data_len = u32::from_le_bytes(wav[40..44].try_into().unwrap()) as usize;
        assert_eq!(data_len / 2, samples.len());
        let decoded: Vec<i16> = wav[44..44 + data_len]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes(*b))
            .collect();
        assert_eq!(decoded, samples);
        let mut odd_data = wav[44..44 + data_len].to_vec();
        odd_data.push(0xFF);
        let decoded_odd: Vec<i16> = odd_data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes(*b))
            .collect();
        assert_eq!(decoded_odd, samples);
    }

    #[tokio::test]
    async fn wav_blob_is_uploaded_as_audio_wav() {
        use std::time::Duration;
        use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
        use tokio::net::TcpListener;

        fn split_at_marker<'a>(bytes: &'a [u8], marker: &[u8]) -> (&'a [u8], &'a [u8]) {
            let at = bytes
                .windows(marker.len())
                .position(|window| window == marker)
                .expect("multipart separator");
            (&bytes[..at], &bytes[at + marker.len()..])
        }

        let samples = vec![0i16; 1600];
        let wav = wav_bytes(&samples, crate::SAMPLE_RATE_HZ);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(wav.len(), 44 + samples.len() * 2);
        assert!(wav[44..].iter().all(|&byte| byte == 0));

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let client = OpenAiTranscribeClient {
            http: reqwest::Client::builder().no_proxy().build().unwrap(),
            ..OpenAiTranscribeClient::new(url, None)
        };
        let upload = client.transcribe_pcm(SttRequest {
            pcm_s16le: samples,
            sample_rate: crate::SAMPLE_RATE_HZ,
            language: None,
            model: None,
            prompt: None,
        });
        let capture =
            async {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut reader = BufReader::new((&mut stream).take(16 * 1024));
                let mut headers = String::new();
                while !headers.ends_with("\r\n\r\n") {
                    assert_ne!(reader.read_line(&mut headers).await.unwrap(), 0);
                }
                let header = |key: &str| {
                    headers
                        .lines()
                        .filter_map(|line| line.split_once(':'))
                        .find(|(name, _)| name.eq_ignore_ascii_case(key))
                        .expect("request header")
                        .1
                        .trim()
                };
                let boundary = header("content-type")
                    .strip_prefix("multipart/form-data; boundary=")
                    .expect("multipart boundary");
                let length: usize = header("content-length").parse().unwrap();
                assert!(length <= 16 * 1024);
                let mut body = vec![0; length];
                reader.read_exact(&mut body).await.unwrap();

                let delimiter = format!("\r\n--{boundary}");
                let mut rest = body.strip_prefix(&delimiter.as_bytes()[2..]).unwrap();
                let mut file = None;
                while rest != b"--\r\n" {
                    let part = rest.strip_prefix(b"\r\n").expect("part start");
                    let (part, next) = split_at_marker(part, delimiter.as_bytes());
                    rest = next;
                    let (metadata, payload) = split_at_marker(part, b"\r\n\r\n");
                    let metadata = std::str::from_utf8(metadata).unwrap();
                    if metadata.lines().any(|line| {
                    line == r#"Content-Disposition: form-data; name="file"; filename="audio.wav""#
                }) {
                    assert!(metadata.lines().any(|line| line == "Content-Type: audio/wav"));
                    assert!(file.replace(payload).is_none(), "duplicate file part");
                }
                }
                let file = file.expect("audio.wav file part");
                assert_eq!(file.len(), 44 + 3200);
                assert_eq!(&file[..4], b"RIFF");
                assert_eq!(&file[4..8], &3236u32.to_le_bytes());
                assert_eq!(&file[8..16], b"WAVEfmt ");
                assert_eq!(&file[16..20], &16u32.to_le_bytes());
                assert_eq!(&file[20..22], &1u16.to_le_bytes()); // PCM
                assert_eq!(&file[22..24], &1u16.to_le_bytes()); // mono
                assert_eq!(&file[24..28], &16_000u32.to_le_bytes());
                assert_eq!(&file[28..32], &32_000u32.to_le_bytes());
                assert_eq!(&file[32..34], &2u16.to_le_bytes()); // block alignment
                assert_eq!(&file[34..36], &16u16.to_le_bytes()); // bits per sample
                assert_eq!(&file[36..40], b"data");
                assert_eq!(&file[40..44], &3200u32.to_le_bytes());
                assert!(file[44..].iter().all(|&byte| byte == 0));

                let reply = r#"{"text":"recording received"}"#;
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                );
                stream.write_all(response.as_bytes()).await.unwrap();
            };
        let (transcript, ()) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(upload, capture)
        })
        .await
        .expect("loopback transcription timed out");
        assert_eq!(transcript.unwrap(), "recording received");
    }

    #[test]
    fn base_url_trailing_slash_is_trimmed() {
        let client = OpenAiTranscribeClient::new("https://example.test/v1/", None);
        assert_eq!(client.base_url(), "https://example.test/v1");
    }

    #[test]
    fn empty_api_key_becomes_none() {
        let client = OpenAiTranscribeClient::new("https://example.test", Some("   ".to_string()));
        assert!(client.api_key.is_none());
    }

    #[tokio::test]
    async fn truncate_respects_utf8_char_boundary_at_max() {
        use std::time::Duration;
        use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
        use tokio::net::TcpListener;

        assert_eq!(truncate("é🎧é", 2), "é🎧…");
        assert_eq!(truncate("é🎧", 2), "é🎧");

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let client = OpenAiTranscribeClient {
            http: reqwest::Client::builder().no_proxy().build().unwrap(),
            ..OpenAiTranscribeClient::new(url, None)
        };
        let prefix = format!("{}é🎧", "x".repeat(510));
        for (suffix, expected_suffix) in [("", ""), ("é", "…")] {
            let upload = client.transcribe_pcm(SttRequest {
                pcm_s16le: vec![123],
                sample_rate: crate::SAMPLE_RATE_HZ,
                language: None,
                model: None,
                prompt: None,
            });
            let respond = async {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut reader = BufReader::new((&mut stream).take(16 * 1024));
                let mut headers = String::new();
                while !headers.ends_with("\r\n\r\n") {
                    assert_ne!(reader.read_line(&mut headers).await.unwrap(), 0);
                }
                let length: u64 = headers
                    .lines()
                    .filter_map(|line| line.split_once(':'))
                    .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                    .expect("multipart content length")
                    .1
                    .trim()
                    .parse()
                    .unwrap();
                assert!((1..=16 * 1024).contains(&length));
                let drained = tokio::io::copy(&mut reader.take(length), &mut tokio::io::sink())
                    .await
                    .unwrap();
                assert_eq!(drained, length);
                let response = format!(
                    "HTTP/1.1 422 Unprocessable Entity\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{prefix}{suffix}",
                    prefix.len() + suffix.len()
                );
                stream.write_all(response.as_bytes()).await.unwrap();
            };
            let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
                tokio::join!(upload, respond)
            })
            .await
            .expect("loopback transcription timed out");
            let SttError::Provider { status, body } = result.unwrap_err() else {
                panic!("expected a provider error");
            };
            assert_eq!(status, 422);
            assert_eq!(body, format!("{prefix}{expected_suffix}"));
        }
    }
}

#[cfg(test)]
mod tdd_w039_tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;
    use std::time::Duration;

    fn sample_request() -> SttRequest {
        SttRequest {
            pcm_s16le: vec![0, 100, -100],
            sample_rate: 16_000,
            language: None,
            model: None,
            prompt: None,
        }
    }

    /// Loopback address whose listener has already been dropped, so a
    /// connection attempt fails fast as refused rather than hanging.
    fn closed_loopback_url() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind probe listener");
        let addr = listener.local_addr().expect("probe addr");
        drop(listener);
        format!("http://{addr}")
    }

    #[derive(Debug)]
    struct Captured {
        request_line: String,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    }

    impl Captured {
        fn header(&self, name: &str) -> Option<&str> {
            self.headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| v.as_str())
        }

        fn body_contains(&self, needle: &[u8]) -> bool {
            self.body.windows(needle.len()).any(|w| w == needle)
        }

        fn raw_lowercase(&self) -> String {
            let mut raw = self.request_line.clone();
            raw.push('\n');
            for (k, v) in &self.headers {
                raw.push_str(k);
                raw.push_str(": ");
                raw.push_str(v);
                raw.push('\n');
            }
            raw.to_lowercase()
        }
    }

    fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        haystack.windows(needle.len()).position(|w| w == needle)
    }

    fn read_captured(stream: &std::net::TcpStream) -> std::io::Result<Captured> {
        let mut buf: Vec<u8> = Vec::with_capacity(8192);
        let mut chunk = [0u8; 8192];
        let header_end = loop {
            if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
                break pos;
            }
            let mut stream = stream;
            let n = stream.read(&mut chunk)?;
            if n == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "client closed before headers",
                ));
            }
            buf.extend_from_slice(&chunk[..n]);
        };
        let header_text = String::from_utf8_lossy(&buf[..header_end]).into_owned();
        let mut lines = header_text.split("\r\n");
        let request_line = lines.next().unwrap_or_default().to_string();
        let mut headers = Vec::new();
        let mut content_length = 0usize;
        for line in lines {
            if let Some((name, value)) = line.split_once(':') {
                let name = name.trim().to_string();
                let value = value.trim().to_string();
                if name.eq_ignore_ascii_case("content-length") {
                    content_length = value.parse().unwrap_or(0);
                }
                headers.push((name, value));
            }
        }
        let mut body = buf.split_off(header_end + 4);
        while body.len() < content_length {
            let mut stream = stream;
            let n = stream.read(&mut chunk)?;
            if n == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "client closed before body",
                ));
            }
            body.extend_from_slice(&chunk[..n]);
        }
        body.truncate(content_length);
        Ok(Captured {
            request_line,
            headers,
            body,
        })
    }

    /// One-shot loopback HTTP server: captures the request, replies with
    /// the given status/body, then closes. No external network involved.
    fn serve_once(
        status: u16,
        reason: &'static str,
        body: String,
    ) -> (String, mpsc::Receiver<Captured>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock server");
        let addr = listener.local_addr().expect("mock server addr");
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let Ok((stream, _)) = listener.accept() else {
                return;
            };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            if let Ok(captured) = read_captured(&stream) {
                let response = format!(
                    "HTTP/1.1 {status} {reason}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    body.len()
                );
                let mut stream = stream;
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.write_all(body.as_bytes());
                let _ = stream.flush();
                let _ = tx.send(captured);
            }
        });
        (format!("http://{addr}"), rx)
    }

    fn recv(captured: &mpsc::Receiver<Captured>) -> Captured {
        captured
            .recv_timeout(Duration::from_secs(10))
            .expect("mock server must receive the request")
    }

    #[test]
    #[allow(deprecated)]
    fn default_model_and_deprecated_alias() {
        assert_eq!(OPENAI_DEFAULT_MODEL, "whisper-1");
        assert_eq!(DEFAULT_MODEL, OPENAI_DEFAULT_MODEL);
        let client = OpenAiTranscribeClient::new("https://example.test/v1", None);
        assert_eq!(client.model, OPENAI_DEFAULT_MODEL);
    }

    #[test]
    fn new_trims_all_trailing_slashes_and_preserves_path_and_port() {
        let client = OpenAiTranscribeClient::new("http://127.0.0.1:8080/openai/v1///", None);
        assert_eq!(client.base_url(), "http://127.0.0.1:8080/openai/v1");
        let bare = OpenAiTranscribeClient::new("https://api.groq.com/openai/v1/", None);
        assert_eq!(bare.base_url(), "https://api.groq.com/openai/v1");

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        for (prefix, target, transcript) in [
            (
                "/openai/v1",
                "/openai/v1/audio/transcriptions",
                "service recording",
            ),
            (
                "/tenant/team%2Fblue/openai/v1",
                "/tenant/team%2Fblue/openai/v1/audio/transcriptions",
                "tenant recording",
            ),
        ] {
            let (peer, captured) = serve_once(200, "OK", format!(r#"{{"text":"{transcript}"}}"#));
            let base = format!("{peer}{prefix}");
            let client = OpenAiTranscribeClient {
                http: reqwest::Client::builder().no_proxy().build().unwrap(),
                ..OpenAiTranscribeClient::new(format!("{base}///"), None)
            };
            assert_eq!(client.base_url(), base);
            let result = runtime.block_on(async {
                tokio::time::timeout(
                    Duration::from_secs(5),
                    client.transcribe_pcm(sample_request()),
                )
                .await
                .expect("loopback transcription timed out")
            });
            assert_eq!(result.unwrap(), transcript);

            let upload = recv(&captured);
            let mut request_line = upload.request_line.split_ascii_whitespace();
            assert_eq!(request_line.next(), Some("POST"));
            assert_eq!(request_line.next(), Some(target));
            let host = peer.strip_prefix("http://").unwrap();
            assert_eq!(upload.header("host"), Some(host));
            let boundary = upload
                .header("content-type")
                .unwrap()
                .strip_prefix("multipart/form-data; boundary=")
                .expect("multipart upload boundary");
            assert!(!boundary.is_empty());
            assert!(upload
                .body
                .starts_with(format!("--{boundary}\r\n").as_bytes()));
        }
    }

    #[test]
    fn new_filters_blank_api_keys_but_preserves_real_key() {
        for blank in ["", "   ", "\t\n ", "\r"] {
            let client =
                OpenAiTranscribeClient::new("https://example.test", Some(blank.to_string()));
            assert!(
                client.api_key.is_none(),
                "blank key {blank:?} must become None"
            );
        }
        let client =
            OpenAiTranscribeClient::new("https://example.test", Some("sk-real".to_string()));
        assert_eq!(client.api_key.as_deref(), Some("sk-real"));
        let none = OpenAiTranscribeClient::new("https://example.test", None);
        assert!(none.api_key.is_none());

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        for (key, expected_auth, transcript) in [
            ("\t\n ", None, "anonymous newline"),
            ("sk-real", Some("Bearer sk-real"), "authenticated recording"),
            ("\r", None, "anonymous carriage return"),
        ] {
            let (peer, captured) = serve_once(200, "OK", format!(r#"{{"text":"{transcript}"}}"#));
            let client = OpenAiTranscribeClient {
                http: http.clone(),
                ..OpenAiTranscribeClient::new(peer, Some(key.to_string()))
            };
            let result = runtime.block_on(async {
                tokio::time::timeout(
                    Duration::from_secs(5),
                    client.transcribe_pcm(sample_request()),
                )
                .await
                .expect("loopback transcription timed out")
            });
            assert_eq!(result.unwrap(), transcript);

            let upload = recv(&captured);
            let mut request_line = upload.request_line.split_ascii_whitespace();
            assert_eq!(request_line.next(), Some("POST"));
            assert_eq!(request_line.next(), Some("/audio/transcriptions"));
            assert!(!upload.request_line.contains("sk-real"));
            assert!(!upload.body_contains(b"sk-real"));
            assert!(upload
                .header("content-type")
                .unwrap()
                .starts_with("multipart/form-data; boundary="));
            assert!(upload.body_contains(br#"name="file"; filename="audio.wav""#));
            assert!(upload.body_contains(b"\r\n\r\nRIFF"));

            let mut authorization = upload
                .headers
                .iter()
                .filter(|(name, _)| name.eq_ignore_ascii_case("authorization"))
                .map(|(_, value)| value.as_str());
            assert_eq!(authorization.next(), expected_auth);
            assert_eq!(authorization.next(), None);
        }
    }

    #[tokio::test]
    async fn new_accepts_string_base_url_and_empty_base_url() {
        let client = OpenAiTranscribeClient::new(String::from("https://example.test/v2/"), None);
        assert_eq!(client.base_url(), "https://example.test/v2");
        let empty = OpenAiTranscribeClient::new("", None);
        assert_eq!(empty.base_url(), "");
        let slashes = OpenAiTranscribeClient::new("///", None);
        assert_eq!(slashes.base_url(), "");

        for invalid in [empty, slashes] {
            let result = invalid.transcribe_pcm(sample_request()).await;
            assert!(matches!(result, Err(SttError::Http(err)) if err.is_builder()));
        }
    }

    #[tokio::test]
    async fn with_model_overrides_default_and_preserves_base_and_key() {
        use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
        use tokio::net::TcpListener;

        fn model_field<'a>(body: &'a [u8], boundary: &str) -> &'a [u8] {
            let delimiter = format!("\r\n--{boundary}");
            let delimiter = delimiter.as_bytes();
            let mut rest = body
                .strip_prefix(&delimiter[2..])
                .expect("initial boundary");
            let mut model = None;
            while rest != b"--\r\n" {
                let part = rest.strip_prefix(b"\r\n").expect("part start");
                let end = find_subslice(part, delimiter).expect("next boundary");
                rest = &part[end + delimiter.len()..];
                let part = &part[..end];
                let split = find_subslice(part, b"\r\n\r\n").expect("part headers");
                let headers = std::str::from_utf8(&part[..split]).unwrap();
                if headers.lines().any(|line| {
                    line.strip_prefix("Content-Disposition: form-data;")
                        .is_some_and(|params| {
                            params.split(';').any(|p| p.trim() == r#"name="model""#)
                        })
                }) {
                    assert!(
                        model.replace(&part[split + 4..]).is_none(),
                        "duplicate model"
                    );
                }
            }
            model.expect("missing model part")
        }

        let client = OpenAiTranscribeClient::new("https://example.test/v1/", Some("k".to_string()))
            .with_model("whisper-large-v3-turbo");
        assert_eq!(client.model, "whisper-large-v3-turbo");
        assert_eq!(client.base_url(), "https://example.test/v1");
        assert_eq!(client.api_key.as_deref(), Some("k"));
        // Chaining a second override replaces rather than appends.
        let client = client.with_model(String::from("other-model"));
        assert_eq!(client.model, "other-model");

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1/", listener.local_addr().unwrap());
        let client = OpenAiTranscribeClient {
            http: reqwest::Client::builder().no_proxy().build().unwrap(),
            ..OpenAiTranscribeClient::new(base, Some("synthetic-key".to_string()))
        }
        .with_model("whisper-large-v3-turbo")
        .with_model(String::from("other-model"));

        for (requested, expected, transcript) in [
            (Some("request-model"), "request-model", "first recording"),
            (None, "other-model", "second recording"),
        ] {
            let mut request = sample_request();
            request.model = requested.map(str::to_owned);
            let upload = client.transcribe_pcm(request);
            let capture = async {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut reader = BufReader::new((&mut stream).take(16 * 1024));
                let mut headers = String::new();
                while !headers.ends_with("\r\n\r\n") {
                    assert_ne!(reader.read_line(&mut headers).await.unwrap(), 0);
                }
                assert!(headers.starts_with("POST /v1/audio/transcriptions HTTP/"));
                let header = |key: &str| {
                    headers
                        .lines()
                        .filter_map(|line| line.split_once(':'))
                        .find(|(name, _)| name.eq_ignore_ascii_case(key))
                        .expect("request header")
                        .1
                        .trim()
                };
                assert_eq!(header("authorization"), "Bearer synthetic-key");
                let boundary = header("content-type")
                    .strip_prefix("multipart/form-data; boundary=")
                    .expect("multipart boundary");
                let length: usize = header("content-length").parse().unwrap();
                assert!((1..=16 * 1024).contains(&length));
                let mut body = vec![0; length];
                reader.read_exact(&mut body).await.unwrap();
                assert_eq!(model_field(&body, boundary), expected.as_bytes());

                let reply = format!(r#"{{"text":"{transcript}"}}"#);
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                );
                stream.write_all(response.as_bytes()).await.unwrap();
            };
            let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
                tokio::join!(upload, capture)
            })
            .await
            .expect("loopback transcription timed out");
            assert_eq!(result.unwrap(), transcript);
        }
    }

    #[test]
    fn client_id_is_openai_compatible() {
        let client = OpenAiTranscribeClient::new("https://example.test", None);
        assert_eq!(client.id(), "openai-compatible");
    }

    #[test]
    fn debug_output_shows_config_without_leaking_key() {
        let with_key = OpenAiTranscribeClient::new(
            "https://example.test/v1",
            Some("sk-super-secret-value".to_string()),
        )
        .with_model("custom-model");
        let debug = format!("{with_key:?}");
        assert!(debug.contains("OpenAiTranscribeClient"), "got: {debug}");
        assert!(debug.contains("https://example.test/v1"), "got: {debug}");
        assert!(debug.contains("custom-model"), "got: {debug}");
        assert!(debug.contains("api_key_configured: true"), "got: {debug}");
        assert!(
            !debug.contains("sk-super-secret-value"),
            "key leaked: {debug}"
        );

        let without_key = OpenAiTranscribeClient::new("https://example.test", None);
        let debug = format!("{without_key:?}");
        assert!(debug.contains("api_key_configured: false"), "got: {debug}");
        assert!(debug.contains(OPENAI_DEFAULT_MODEL), "got: {debug}");
    }

    #[test]
    fn truncate_edge_cases() {
        // Short / empty inputs are returned unchanged (no ellipsis).
        assert_eq!(truncate("abc", 10), "abc");
        assert_eq!(truncate("", 0), "");
        assert_eq!(truncate("", 5), "");
        // Exact-length input is not truncated.
        assert_eq!(truncate("abc", 3), "abc");
        assert_eq!(truncate("é🎧é", 3), "é🎧é");
        // Zero max on non-empty input yields just the ellipsis.
        assert_eq!(truncate("abc", 0), "…");
        assert_eq!(truncate("a", 0), "…");
        // Counting is by char, not byte: multi-byte sequences survive whole.
        assert_eq!(truncate("abc", 1), "a…");
        assert_eq!(truncate("é🎧é🎧", 3), "é🎧é…");
        let exact = "a".repeat(512);
        assert_eq!(truncate(&exact, 512), exact);
        let over = "a".repeat(513);
        let out = truncate(&over, 512);
        assert_eq!(out.chars().count(), 513);
        assert!(out.ends_with('…'));
        assert!(out.starts_with("aaaa"));
    }

    #[tokio::test]
    async fn empty_pcm_rejected_as_config_before_network() {
        // Point at a dead loopback port: getting a Config (not Http) error
        // proves the rejection happens before any network attempt.
        let client = OpenAiTranscribeClient::new(closed_loopback_url(), None);
        let err = client
            .transcribe_pcm(SttRequest {
                pcm_s16le: Vec::new(),
                sample_rate: 16_000,
                language: None,
                model: None,
                prompt: None,
            })
            .await
            .expect_err("empty PCM must be rejected");
        match err {
            SttError::Config(msg) => {
                assert_eq!(msg, "cannot transcribe an empty PCM blob");
            }
            other => panic!("expected SttError::Config, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn local_model_paths_rejected_before_upload() {
        let endpoint = closed_loopback_url();
        let client = OpenAiTranscribeClient::new(&endpoint, None);
        for path in [
            " /private/whisper.bin ",
            "./private",
            "../private",
            "~/private",
            r"C:\private\model",
            r"models\private",
            "z:/private",
            "FiLe:///private",
            "file:anima-managed/whisper",
        ] {
            let mut request = sample_request();
            request.model = Some(path.into());
            let err = client.transcribe_pcm(request).await.unwrap_err();
            assert!(matches!(err, SttError::Config(msg) if !msg.contains(path.trim())));
        }

        let configured = client.with_model("/private/saved-model");
        let err = configured
            .transcribe_pcm(sample_request())
            .await
            .unwrap_err();
        assert!(matches!(err, SttError::Config(msg) if !msg.contains("private")));
    }

    #[tokio::test]
    async fn hosted_model_ids_remain_usable_verbatim() {
        for model in ["org/model", "org/model.bin", "org/model.gguf", "model.bin"] {
            let (url, captured) = serve_once(200, "OK", r#"{"text":"ok"}"#.to_string());
            let client = OpenAiTranscribeClient::new(url, None).with_model("/private/unused");
            let mut request = sample_request();
            request.model = Some(model.into());
            assert_eq!(client.transcribe_pcm(request).await.unwrap(), "ok");
            let upload = recv(&captured);
            assert!(upload.body_contains(format!("\r\n\r\n{model}\r\n").as_bytes()));
            assert!(!upload.body_contains(b"/private/unused"));
        }
    }

    #[tokio::test]
    async fn transcribe_success_returns_unicode_and_empty_text() {
        for (body, expected) in [
            (r#"{"text":"héllo 🎧"}"#.to_string(), "héllo 🎧"),
            (r#"{"text":""}"#.to_string(), ""),
            (
                r#"{"text":"line1\nline2 \"quoted\""}"#.to_string(),
                "line1\nline2 \"quoted\"",
            ),
        ] {
            let (base_url, _captured) = serve_once(200, "OK", body);
            let client = OpenAiTranscribeClient::new(&base_url, None);
            let text = client
                .transcribe_pcm(sample_request())
                .await
                .expect("valid JSON text field must succeed");
            assert_eq!(text, expected);
        }
    }

    #[tokio::test]
    async fn transcribe_success_on_201_created() {
        let (base_url, _captured) =
            serve_once(201, "Created", r#"{"text":"created ok"}"#.to_string());
        let client = OpenAiTranscribeClient::new(&base_url, None);
        let text = client
            .transcribe_pcm(sample_request())
            .await
            .expect("201 is a success status and must be parsed");
        assert_eq!(text, "created ok");
    }

    #[tokio::test]
    async fn non_json_success_body_is_protocol_error() {
        for body in [
            "not json at all".to_string(),
            "".to_string(),
            "{oops".to_string(),
        ] {
            let (base_url, _captured) = serve_once(200, "OK", body);
            let client = OpenAiTranscribeClient::new(&base_url, None);
            let err = client
                .transcribe_pcm(sample_request())
                .await
                .expect_err("non-JSON 200 body must fail");
            match err {
                SttError::Protocol(msg) => {
                    assert!(msg.starts_with("response is not JSON"), "got: {msg}");
                }
                other => panic!("expected SttError::Protocol, got {other:?}"),
            }
        }
    }

    #[tokio::test]
    async fn non_string_or_missing_text_fields_are_protocol_errors() {
        for body in [
            r#"{"unexpected":true}"#.to_string(),
            r#"{"text":null}"#.to_string(),
            r#"{"text":42}"#.to_string(),
            r#"{"text":true}"#.to_string(),
            r#"{"text":{"nested":"x"}}"#.to_string(),
            r#"{"text":["x"]}"#.to_string(),
            r#"["top","level"]"#.to_string(),
            r#""just a string""#.to_string(),
            r#"{}"#.to_string(),
        ] {
            let (base_url, _captured) = serve_once(200, "OK", body.clone());
            let client = OpenAiTranscribeClient::new(&base_url, None);
            let err = client
                .transcribe_pcm(sample_request())
                .await
                .expect_err("missing/non-string text must fail");
            match err {
                SttError::Protocol(msg) => {
                    assert!(
                        msg.contains("missing a string \"text\" field"),
                        "body {body} got: {msg}"
                    );
                }
                other => panic!("expected SttError::Protocol for {body}, got {other:?}"),
            }
        }
    }

    #[tokio::test]
    async fn http_error_statuses_map_to_provider_error() {
        for (status, reason) in [
            (400u16, "Bad Request"),
            (401, "Unauthorized"),
            (403, "Forbidden"),
            (404, "Not Found"),
            (429, "Too Many Requests"),
            (500, "Internal Server Error"),
            (503, "Service Unavailable"),
        ] {
            let (base_url, _captured) =
                serve_once(status, reason, r#"{"error":"boom"}"#.to_string());
            let client = OpenAiTranscribeClient::new(&base_url, Some("k".to_string()));
            let err = client
                .transcribe_pcm(sample_request())
                .await
                .expect_err("non-2xx status must fail");
            match err {
                SttError::Provider { status: got, body } => {
                    assert_eq!(got, status);
                    assert_eq!(body, r#"{"error":"boom"}"#);
                }
                other => panic!("expected SttError::Provider for {status}, got {other:?}"),
            }
        }
    }

    #[tokio::test]
    async fn http_error_body_is_truncated_to_512_chars_with_ellipsis() {
        let (base_url, _captured) = serve_once(500, "ISE", "x".repeat(600));
        let client = OpenAiTranscribeClient::new(&base_url, None);
        let err = client
            .transcribe_pcm(sample_request())
            .await
            .expect_err("500 must fail");
        match err {
            SttError::Provider { status, body } => {
                assert_eq!(status, 500);
                assert_eq!(body.chars().count(), 513);
                assert!(body.ends_with('…'));
                assert!(body.chars().take(512).all(|c| c == 'x'));
            }
            other => panic!("expected SttError::Provider, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn no_authorization_header_when_key_absent_or_blank() {
        for key in [None, Some(String::new()), Some("   ".to_string())] {
            let (base_url, captured) = serve_once(200, "OK", r#"{"text":"ok"}"#.to_string());
            let client = OpenAiTranscribeClient::new(&base_url, key);
            let _ = client
                .transcribe_pcm(sample_request())
                .await
                .expect("keyless transcription must succeed against mock");
            let captured = recv(&captured);
            assert!(
                !captured.raw_lowercase().contains("authorization:"),
                "no Authorization header expected, got: {}",
                captured.request_line
            );
            assert_eq!(captured.header("authorization"), None);
        }
    }

    #[tokio::test]
    async fn bearer_auth_and_optional_parts_forwarded_including_empty_strings() {
        let (base_url, captured) = serve_once(200, "OK", r#"{"text":"ok"}"#.to_string());
        let client = OpenAiTranscribeClient::new(&base_url, Some("sekrit".to_string()))
            .with_model("client-model");
        let mut request = sample_request();
        request.model = Some("request-model".to_string());
        // Some("") is still Some: empty language/prompt parts are forwarded.
        request.language = Some(String::new());
        request.prompt = Some(String::new());
        let _ = client
            .transcribe_pcm(request)
            .await
            .expect("transcription must succeed");
        let captured = recv(&captured);
        assert_eq!(captured.header("authorization"), Some("Bearer sekrit"));
        assert!(captured.body_contains(b"name=\"model\""));
        assert!(captured.body_contains(b"request-model"));
        assert!(!captured.body_contains(b"client-model"));
        assert!(captured.body_contains(b"name=\"language\""));
        assert!(captured.body_contains(b"name=\"prompt\""));
        assert!(captured.body_contains(b"name=\"response_format\""));
        assert!(captured.body_contains(b"name=\"file\"; filename=\"audio.wav\""));
        assert!(captured.body_contains(b"Content-Type: audio/wav"));
    }

    #[tokio::test]
    async fn language_and_prompt_absent_means_no_parts_sent() {
        let (base_url, captured) = serve_once(200, "OK", r#"{"text":"ok"}"#.to_string());
        let client = OpenAiTranscribeClient::new(&base_url, None);
        let _ = client
            .transcribe_pcm(sample_request())
            .await
            .expect("transcription must succeed");
        let captured = recv(&captured);
        assert!(!captured.body_contains(b"name=\"language\""));
        assert!(!captured.body_contains(b"name=\"prompt\""));
        // Defaults still present.
        assert!(captured.body_contains(b"whisper-1"));
        assert!(captured.body_contains(b"name=\"response_format\""));
    }

    #[tokio::test]
    async fn request_sample_rate_forwarded_verbatim_to_wav_header() {
        let (base_url, captured) = serve_once(200, "OK", r#"{"text":"ok"}"#.to_string());
        let client = OpenAiTranscribeClient::new(&base_url, None);
        let mut request = sample_request();
        request.pcm_s16le = vec![-32768, 32767, 0];
        request.sample_rate = 0;
        let _ = client
            .transcribe_pcm(request)
            .await
            .expect("transcription must succeed");
        let captured = recv(&captured);
        let riff_start = captured
            .body
            .windows(4)
            .position(|w| w == b"RIFF")
            .expect("multipart body must contain a RIFF/WAV file part");
        let wav = &captured.body[riff_start..];
        assert!(wav.len() >= 44 + 6, "WAV must contain header + 3 samples");
        assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), 0);
        assert_eq!(u32::from_le_bytes(wav[28..32].try_into().unwrap()), 0);
        assert_eq!(
            u32::from_le_bytes(wav[40..44].try_into().unwrap()) as usize,
            6
        );
        assert_eq!(&wav[44..50], [0x00, 0x80, 0xff, 0x7f, 0x00, 0x00]);
    }

    #[tokio::test]
    async fn multiple_trailing_slashes_produce_clean_transcriptions_path() {
        let (base_url, captured) = serve_once(200, "OK", r#"{"text":"ok"}"#.to_string());
        let client = OpenAiTranscribeClient::new(format!("{base_url}///"), None);
        assert_eq!(client.base_url(), base_url);
        let _ = client
            .transcribe_pcm(sample_request())
            .await
            .expect("transcription must succeed");
        let captured = recv(&captured);
        assert!(
            captured
                .request_line
                .starts_with("POST /audio/transcriptions "),
            "unexpected request line: {}",
            captured.request_line
        );
        assert!(!captured.request_line.contains("//audio"));
    }

    #[tokio::test]
    async fn connection_refused_maps_to_http_error() {
        let client = OpenAiTranscribeClient::new(closed_loopback_url(), None);
        let err = client
            .transcribe_pcm(sample_request())
            .await
            .expect_err("connection to a dead port must fail");
        assert!(
            matches!(err, SttError::Http(_)),
            "expected SttError::Http, got {err:?}"
        );
    }
}
