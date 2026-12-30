// SPDX-License-Identifier: MIT

//! Shared HTTP helpers for the provider clients.

use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};

use futures_util::StreamExt;
use serde_json::{Map, Value};

use crate::error::SpeechError;
use crate::types::AudioStream;

/// Join `path` onto `base` with `new URL(path, base)` semantics (WHATWG):
/// a trailing slash is ensured on `base`, then the relative path is resolved.
/// `path` must not start with `/` (that would drop `base`'s prefix, matching `new URL`).
#[must_use]
pub fn url_join(base: &str, path: &str) -> String {
    let base = base.trim();
    let with_slash = if base.ends_with('/') {
        base.to_string()
    } else {
        format!("{base}/")
    };
    // WHATWG drops the last segment of base for relative paths unless base ends with '/'.
    format!("{with_slash}{path}")
}

// A redirect can replay the utterance and provider-specific headers at another host.
fn client_builder(timeout_secs: u64) -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(timeout_secs))
}

pub(crate) fn http_client(timeout_secs: u64) -> Result<reqwest::Client, SpeechError> {
    Ok(client_builder(timeout_secs).build()?)
}

/// Do not send local-engine requests through ambient proxies or external DNS.
pub(crate) fn local_http_client(base: &str) -> Result<reqwest::Client, SpeechError> {
    let local = reqwest::Url::parse(base).is_ok_and(|url| {
        matches!(url.scheme(), "http" | "https")
            && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
    });
    if !local {
        return Err(SpeechError::InvalidConfig(
            "local speech engines require a loopback HTTP(S) base URL".into(),
        ));
    }
    Ok(client_builder(120)
        .no_proxy()
        .resolve_to_addrs(
            "localhost",
            &[
                SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
                SocketAddr::from((Ipv6Addr::LOCALHOST, 0)),
            ],
        )
        .build()?)
}

// Match stored, camel-case and header spellings without allocating per field.
fn credential_field(key: &str, normalized: &mut String) -> bool {
    normalized.clear();
    normalized.extend(
        key.bytes()
            .filter(u8::is_ascii_alphanumeric)
            .map(|byte| char::from(byte.to_ascii_lowercase())),
    );
    matches!(
        normalized.as_str(),
        "auth" | "cookie" | "setcookie" | "accesskeyid"
    ) || normalized.ends_with("key")
        || normalized.ends_with("token")
        || [
            "apikey",
            "awsaccesskeyid",
            "authheader",
            "authorization",
            "secret",
            "password",
            "credential",
            "bearer",
        ]
        .iter()
        .any(|word| normalized.contains(*word))
}

// Project directly into the request: never clone a secret subtree before discarding it.
fn remote_option(value: &Value, normalized: &mut String) -> Value {
    match value {
        Value::Object(fields) => {
            let mut result = Map::new();
            for (key, value) in fields {
                if !credential_field(key, normalized) {
                    result.insert(key.clone(), remote_option(value, normalized));
                }
            }
            Value::Object(result)
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| remote_option(item, normalized))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// Preserve custom wire options, not credentials from other account types.
pub(crate) fn merge_remote_extra(body: &mut Map<String, Value>, extra: &Map<String, Value>) {
    let mut normalized = String::new();
    for (key, value) in extra {
        if matches!(key.as_str(), "extra" | "region" | "app_id" | "appId")
            || body.contains_key(key)
            || credential_field(key, &mut normalized)
        {
            continue;
        }
        body.insert(key.clone(), remote_option(value, &mut normalized));
    }
}

/// Wrap a single in-memory buffer as a one-shot [`AudioStream`].
pub fn one_shot(bytes: bytes::Bytes) -> AudioStream {
    Box::pin(futures_util::stream::once(async move { Ok(bytes) }))
}

/// Convert a reqwest byte stream into an [`AudioStream`].
pub fn byte_stream(
    stream: impl futures_util::Stream<Item = reqwest::Result<bytes::Bytes>> + Send + 'static,
) -> AudioStream {
    Box::pin(stream.map(|chunk| chunk.map_err(SpeechError::from)))
}

/// Read an error body, truncated for inclusion in [`SpeechError::Provider`].
pub async fn error_body(resp: reqwest::Response) -> String {
    match resp.text().await {
        Ok(text) => truncate(text.trim(), 512),
        Err(_) => "<unreadable body>".to_string(),
    }
}

/// Truncate to `max` chars (not bytes) on a char boundary.
#[must_use]
pub fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    text.chars().take(max).collect::<String>() + "…"
}

#[cfg(test)]
mod tdd_w007_tests {
    use futures_util::StreamExt as _;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::{byte_stream, error_body, http_client, one_shot, truncate, url_join, Map};
    use crate::error::SpeechError;
    use crate::test_http::{MockHttpServer, MockResponse};

    // ---- url_join -------------------------------------------------------

    #[test]
    fn url_join_adds_slash_when_base_has_no_trailing_slash() {
        assert_eq!(
            url_join("https://api.example.com", "v1/audio/speech"),
            "https://api.example.com/v1/audio/speech"
        );
    }

    #[test]
    fn url_join_keeps_single_slash_when_base_ends_with_slash() {
        assert_eq!(
            url_join("https://api.example.com/api/", "v1/audio"),
            "https://api.example.com/api/v1/audio"
        );
    }

    #[test]
    fn url_join_preserves_leading_slash_of_path_producing_double_slash() {
        // Documented WHATWG-like note in the source: a leading '/' in `path`
        // is NOT stripped, so it simply concatenates after the ensured
        // trailing slash of `base`.
        assert_eq!(
            url_join("https://api.example.com", "/v1/audio"),
            "https://api.example.com//v1/audio"
        );
        assert_eq!(
            url_join("https://api.example.com/api/", "/v1/audio"),
            "https://api.example.com/api//v1/audio"
        );
    }

    #[test]
    fn url_join_neither_slash_exactly_one_separator() {
        assert_eq!(
            url_join("http://127.0.0.1:9000", "health"),
            "http://127.0.0.1:9000/health"
        );
    }

    #[test]
    fn url_join_both_slashes_join_without_triple_slash() {
        // Base already ends with '/' and path starts with '/' -> exactly two.
        assert_eq!(
            url_join("http://host/base/", "/path"),
            "http://host/base//path"
        );
    }

    #[test]
    fn url_join_empty_path_returns_base_with_trailing_slash() {
        assert_eq!(url_join("https://host/api", ""), "https://host/api/");
        assert_eq!(url_join("https://host/api/", ""), "https://host/api/");
    }

    #[test]
    fn url_join_preserves_query_string_on_path() {
        assert_eq!(
            url_join("https://host/v1", "audio/speech?model=tts-1&voice=alloy"),
            "https://host/v1/audio/speech?model=tts-1&voice=alloy"
        );
        assert_eq!(
            url_join("https://host/v1/", "audio?x=1"),
            "https://host/v1/audio?x=1"
        );
    }

    #[test]
    fn url_join_trims_surrounding_whitespace_from_base() {
        assert_eq!(
            url_join("  https://host/api  ", "v1/audio"),
            "https://host/api/v1/audio"
        );
        assert_eq!(
            url_join("\thttps://host/api/\n", "v1/audio"),
            "https://host/api/v1/audio"
        );
    }

    #[test]
    fn url_join_root_only_base_and_empty_base() {
        assert_eq!(url_join("/", "a/b"), "/a/b");
        assert_eq!(url_join("", "a/b"), "/a/b");
        assert_eq!(url_join("https://host", "a"), "https://host/a");
    }

    // ---- truncate -------------------------------------------------------

    #[test]
    fn truncate_shorter_than_max_is_unchanged() {
        assert_eq!(truncate("hello", 10), "hello");
        assert_eq!(truncate("hello", 5), "hello");
    }

    #[test]
    fn truncate_exact_max_is_unchanged_without_ellipsis() {
        assert_eq!(truncate("abcde", 5), "abcde");
        assert_eq!(truncate("ééé", 3), "ééé");
    }

    #[test]
    fn truncate_longer_than_max_takes_max_chars_and_appends_ellipsis() {
        let out = truncate("abcdefghij", 4);
        assert_eq!(out, "abcd…");
        assert_eq!(out.chars().count(), 5);
    }

    #[test]
    fn truncate_max_zero_with_nonempty_text_is_only_ellipsis() {
        assert_eq!(truncate("abc", 0), "…");
        assert_eq!(truncate("é", 0), "…");
    }

    #[test]
    fn truncate_max_zero_with_empty_text_is_empty() {
        assert_eq!(truncate("", 0), "");
    }

    #[test]
    fn truncate_empty_text_with_positive_max_is_empty() {
        assert_eq!(truncate("", 5), "");
        assert_eq!(truncate("", 1), "");
    }

    #[test]
    fn truncate_counts_chars_not_bytes_on_multibyte_boundaries() {
        // 'é' is 2 bytes / 1 char; '😀' is 4 bytes / 1 char; '語' is 3 bytes / 1 char.
        assert_eq!(truncate("héllo", 2), "hé…");
        assert_eq!(truncate("a😀b😀c", 3), "a😀b…");
        assert_eq!(truncate("語語語語", 2), "語語…");
        // Exact char count must not truncate even though byte length > max.
        assert_eq!(truncate("😀😀", 2), "😀😀");
        assert_eq!(truncate("éé", 2), "éé");
        // One char over the limit triggers the ellipsis even for wide chars.
        assert_eq!(truncate("😀😀😀", 2), "😀😀…");
    }

    #[test]
    fn truncate_max_one() {
        assert_eq!(truncate("ab", 1), "a…");
        assert_eq!(truncate("a", 1), "a");
    }

    // ---- http_client ----------------------------------------------------

    #[tokio::test]
    async fn http_client_builds_for_various_timeouts() {
        async fn accept_request(
            listener: &tokio::net::TcpListener,
            expected_line: &[u8],
        ) -> tokio::net::TcpStream {
            let (mut stream, _) = listener.accept().await.expect("accept timeout request");
            let mut headers = [0_u8; 4096];
            let mut len = 0;
            loop {
                assert!(len < headers.len(), "fixture request headers exceed limit");
                let read = stream
                    .read(&mut headers[len..])
                    .await
                    .expect("read timeout request");
                assert_ne!(read, 0, "request closed before headers arrived");
                len += read;
                if headers[..len].windows(4).any(|part| part == b"\r\n\r\n") {
                    break;
                }
            }
            assert!(headers[..len].starts_with(expected_line));
            stream
        }

        for secs in [0_u64, 1, 30, 3600] {
            let _client = http_client(secs).expect("http_client should build");
        }

        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
                .await
                .expect("bind timeout fixture");
            let base = format!("http://{}", listener.local_addr().expect("fixture address"));
            let short_client = http_client(1).expect("short-deadline client builds");
            let long_client = http_client(30).expect("long-deadline client builds");
            let (long_arrived_tx, long_arrived_rx) = tokio::sync::oneshot::channel();
            let (short_arrived_tx, short_arrived_rx) = tokio::sync::oneshot::channel();
            let (release_tx, release_rx) = tokio::sync::oneshot::channel();

            let fixture = async {
                let mut long_stream =
                    accept_request(&listener, b"GET /long HTTP/1.1\r\n").await;
                long_arrived_tx.send(()).expect("signal long request arrival");
                let short_stream =
                    accept_request(&listener, b"GET /short HTTP/1.1\r\n").await;
                short_arrived_tx
                    .send(())
                    .expect("signal short request arrival");
                // Neither request gets a response until the short deadline fires.
                release_rx.await.expect("release delayed response");
                long_stream
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\ndelayed-ok")
                    .await
                    .expect("write delayed response");
                long_stream.shutdown().await.expect("close delayed response");
                drop(short_stream);
            };
            let long_request = async {
                let response = long_client
                    .get(format!("{base}/long"))
                    .send()
                    .await
                    .expect("long deadline permits the delayed response");
                assert_eq!(response.status(), reqwest::StatusCode::OK);
                assert_eq!(response.text().await.expect("delayed body"), "delayed-ok");
            };
            let short_request = async {
                // Start the short budget only after the long request is waiting,
                // so the successful response outlasts the entire short budget.
                long_arrived_rx.await.expect("long request reached fixture");
                let (result, arrived) = tokio::join!(
                    short_client.get(format!("{base}/short")).send(),
                    short_arrived_rx,
                );
                arrived.expect("short request reached fixture");
                let error = result.expect_err("withheld response must hit the short deadline");
                assert!(error.is_timeout(), "expected a request timeout, got {error}");
                release_tx.send(()).expect("release longer-budget request");
            };
            tokio::join!(fixture, long_request, short_request);
        })
        .await
        .expect("timeout fixture completes within its finite guard");
    }

    #[tokio::test]
    async fn http_client_performs_real_loopback_request() {
        let server = MockHttpServer::start([MockResponse::text(200, "hello-http")]).await;
        let client = http_client(5).expect("http_client builds");
        let resp = client
            .get(server.url("/v1/ping?x=1"))
            .send()
            .await
            .expect("loopback GET succeeds");
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        assert_eq!(resp.text().await.expect("body reads"), "hello-http");

        let recorded = server.requests();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].method, "GET");
        assert_eq!(recorded[0].path, "/v1/ping?x=1");
    }

    #[tokio::test]
    async fn speech_redirects_never_replay_text_or_game_key() {
        use crate::{build_tts_client, SynthesizeOptions, TtsProviderConfig};

        let target = MockHttpServer::start([MockResponse::empty(200)]).await;
        for id in ["player2-speech", "openai-compatible-audio-speech"] {
            let server = MockHttpServer::start([
                MockResponse::empty(307).with_header("Location", target.url("/other-host"))
            ])
            .await;
            let client = build_tts_client(TtsProviderConfig {
                id: id.into(),
                base_url: Some(server.base_url()),
                extra: Map::from_iter([("game_key".into(), serde_json::json!("private"))]),
                ..Default::default()
            })
            .expect("speech client");
            let result = client
                .synthesize("private utterance", "v", &SynthesizeOptions::default())
                .await;
            assert!(
                matches!(result, Err(SpeechError::Provider(message)) if message.contains("307"))
            );
            assert_eq!(server.requests().len(), 1);
            assert!(target.requests().is_empty());
        }
    }

    // ---- one_shot -------------------------------------------------------

    #[tokio::test]
    async fn one_shot_yields_exact_bytes_once_then_terminates() {
        let mut stream = one_shot(bytes::Bytes::from_static(b"\x00\x01audio-bytes\xff"));
        let first = stream.next().await.expect("one item");
        assert_eq!(
            first.expect("ok chunk"),
            bytes::Bytes::from_static(b"\x00\x01audio-bytes\xff")
        );
        assert!(
            stream.next().await.is_none(),
            "stream must terminate after one item"
        );
    }

    #[tokio::test]
    async fn one_shot_empty_bytes_still_yields_one_empty_item() {
        let mut stream = one_shot(bytes::Bytes::new());
        let first = stream.next().await.expect("one (empty) item");
        assert!(first.expect("ok chunk").is_empty());
        assert!(stream.next().await.is_none());
    }

    #[tokio::test]
    async fn one_shot_large_payload_is_preserved_verbatim() {
        let payload: Vec<u8> = (0..70_000_u32).map(|i| (i % 251) as u8).collect();
        let mut stream = one_shot(bytes::Bytes::from(payload.clone()));
        let first = stream.next().await.expect("one item").expect("ok chunk");
        assert_eq!(first.as_ref(), payload.as_slice());
        assert!(stream.next().await.is_none());
    }

    // ---- byte_stream ----------------------------------------------------

    #[tokio::test]
    async fn byte_stream_streams_full_http_payload_in_order() {
        let payload: Vec<u8> = (0..5000_u32).map(|i| (i % 253) as u8).collect();
        let server = MockHttpServer::start([MockResponse::bytes(
            200,
            "application/octet-stream",
            payload.clone(),
        )])
        .await;
        let client = http_client(5).expect("http_client builds");
        let resp = client
            .get(server.url("/audio"))
            .send()
            .await
            .expect("GET succeeds");
        assert_eq!(resp.status(), reqwest::StatusCode::OK);

        let mut stream = byte_stream(resp.bytes_stream());
        let mut collected: Vec<u8> = Vec::new();
        while let Some(chunk) = stream.next().await {
            collected.extend_from_slice(&chunk.expect("chunk ok"));
        }
        assert_eq!(collected, payload);
        let recorded = server.requests();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].path, "/audio");
    }

    #[tokio::test]
    async fn byte_stream_preserves_synthetic_chunk_order_and_termination() {
        let chunks: Vec<Result<bytes::Bytes, reqwest::Error>> = vec![
            Ok(bytes::Bytes::from_static(b"ab")),
            Ok(bytes::Bytes::from_static(b"")),
            Ok(bytes::Bytes::from_static(b"cd")),
        ];
        let mut stream = byte_stream(futures_util::stream::iter(chunks));
        assert_eq!(
            stream.next().await.expect("item").expect("ok"),
            bytes::Bytes::from_static(b"ab")
        );
        assert_eq!(
            stream.next().await.expect("item").expect("ok"),
            bytes::Bytes::new()
        );
        assert_eq!(
            stream.next().await.expect("item").expect("ok"),
            bytes::Bytes::from_static(b"cd")
        );
        assert!(stream.next().await.is_none());
    }

    #[tokio::test]
    async fn byte_stream_empty_stream_terminates_immediately() {
        let mut stream = byte_stream(futures_util::stream::empty());
        assert!(stream.next().await.is_none());
    }

    /// Raw loopback server that promises `Content-Length: 100` but sends only
    /// 5 bytes and closes -- the classic truncated-body transport failure.
    async fn start_truncated_body_server() -> (String, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind truncated-body server");
        let addr = listener.local_addr().expect("local addr");
        let handle = tokio::spawn(async move {
            if let Ok((mut socket, _peer)) = listener.accept().await {
                let mut buf = [0_u8; 1024];
                let _ = socket.read(&mut buf).await;
                let _ = socket
                    .write_all(
                        b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 100\r\nConnection: close\r\n\r\nshort",
                    )
                    .await;
                let _ = socket.shutdown().await;
            }
        });
        (format!("http://{addr}"), handle)
    }

    #[tokio::test]
    async fn byte_stream_maps_truncated_body_error_to_transport() {
        let (url, server_task) = start_truncated_body_server().await;
        let client = http_client(5).expect("http_client builds");
        let resp = client.get(&url).send().await.expect("headers arrive");
        let mut stream = byte_stream(resp.bytes_stream());
        let mut saw_transport_error = false;
        while let Some(item) = stream.next().await {
            if let Err(err) = item {
                assert!(
                    matches!(err, SpeechError::Transport(_)),
                    "truncated body must map to Transport, got: {err:?}"
                );
                saw_transport_error = true;
            }
        }
        assert!(
            saw_transport_error,
            "expected a transport error item from truncated body"
        );
        server_task.await.expect("truncated-body server task");
    }

    // ---- error_body -----------------------------------------------------

    #[tokio::test]
    async fn error_body_reads_and_trims_normal_text() {
        let server =
            MockHttpServer::start([MockResponse::text(500, "  provider exploded  \n")]).await;
        let client = http_client(5).expect("http_client builds");
        let resp = client
            .get(server.url("/err"))
            .send()
            .await
            .expect("GET succeeds");
        assert_eq!(error_body(resp).await, "provider exploded");
    }

    #[tokio::test]
    async fn error_body_empty_body_is_empty_string() {
        let server = MockHttpServer::start([MockResponse::empty(502)]).await;
        let client = http_client(5).expect("http_client builds");
        let resp = client
            .get(server.url("/err"))
            .send()
            .await
            .expect("GET succeeds");
        assert_eq!(error_body(resp).await, "");
    }

    #[tokio::test]
    async fn error_body_whitespace_only_body_trims_to_empty() {
        let server = MockHttpServer::start([MockResponse::text(500, "   \n\t  ")]).await;
        let client = http_client(5).expect("http_client builds");
        let resp = client
            .get(server.url("/err"))
            .send()
            .await
            .expect("GET succeeds");
        assert_eq!(error_body(resp).await, "");
    }

    #[tokio::test]
    async fn error_body_long_text_is_truncated_to_512_chars_plus_ellipsis() {
        let long = "x".repeat(600);
        let server = MockHttpServer::start([MockResponse::text(500, long)]).await;
        let client = http_client(5).expect("http_client builds");
        let resp = client
            .get(server.url("/err"))
            .send()
            .await
            .expect("GET succeeds");
        let body = error_body(resp).await;
        assert_eq!(body, format!("{}…", "x".repeat(512)));
        assert_eq!(body.chars().count(), 513);
        assert!(body.ends_with('…'));
    }

    #[tokio::test]
    async fn error_body_exactly_512_chars_is_not_truncated() {
        let exact = "y".repeat(512);
        let server = MockHttpServer::start([MockResponse::text(400, exact.clone())]).await;
        let client = http_client(5).expect("http_client builds");
        let resp = client
            .get(server.url("/err"))
            .send()
            .await
            .expect("GET succeeds");
        assert_eq!(error_body(resp).await, exact);
    }

    #[tokio::test]
    async fn error_body_long_multibyte_text_truncates_by_chars_not_bytes() {
        let long = "é".repeat(600); // 600 chars, 1200 bytes
        let server = MockHttpServer::start([MockResponse::text(500, long)]).await;
        let client = http_client(5).expect("http_client builds");
        let resp = client
            .get(server.url("/err"))
            .send()
            .await
            .expect("GET succeeds");
        let body = error_body(resp).await;
        assert_eq!(body, format!("{}…", "é".repeat(512)));
        assert_eq!(body.chars().count(), 513);
        assert_eq!(body.len(), 512 * 2 + "…".len());
    }

    #[tokio::test]
    async fn error_body_unreadable_truncated_body_yields_placeholder() {
        let (url, server_task) = start_truncated_body_server().await;
        let client = http_client(5).expect("http_client builds");
        let resp = client.get(&url).send().await.expect("headers arrive");
        assert_eq!(error_body(resp).await, "<unreadable body>");
        server_task.await.expect("truncated-body server task");
    }
}
