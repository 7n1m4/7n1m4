// SPDX-License-Identifier: MIT

//! Shared HTTP helpers for the provider clients.

use futures_util::StreamExt;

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

/// Shared HTTP client for the provider clients: one stored
/// [`reqwest::Client`] per client instance (connection pooling), built
/// once in `config::build_tts_client` instead of per `synthesize` call.
pub fn http_client(timeout_secs: u64) -> Result<reqwest::Client, SpeechError> {
    Ok(reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(timeout_secs))
        .build()?)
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
