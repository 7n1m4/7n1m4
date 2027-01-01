// SPDX-License-Identifier: MIT

//! Tiny embeddings client for the OpenAI-compatible `/embeddings` endpoint.
//!
//! Built on the `airi-llm` provider-config path ([`ProviderConfig`]) rather than
//! a new provider registry. Only what memory retrieval needs: POST
//! `{base_url}/embeddings` with `{"model": model, "input": texts}` and parse
//! `data[].embedding` back into `Vec<Vec<f32>>`.
//!
//! Error taxonomy mirrors `airi-llm`: [`EmbeddingError::Transport`] (reqwest /
//! I/O), [`EmbeddingError::Empty`] (provider returned no embedding rows), and
//! [`EmbeddingError::Decode`] (response shape mismatch). An
//! [`EmbeddingError::InvalidConfig`] is added for the missing-base_url case,
//! matching `airi-llm`'s config error.
//!
//! The selected account owns both the endpoint and the optional key. A
//! partial configuration must not acquire credentials from another source.

use anima_llm::ProviderConfig;
use async_trait::async_trait;
use thiserror::Error;

/// Default embedding model, used when the caller passes an empty `model`.
pub const DEFAULT_EMBEDDING_MODEL: &str = "text-embedding-3-small";

/// Errors returned by [`EmbeddingClient::embed`].
#[derive(Debug, Error)]
pub enum EmbeddingError {
    /// I/O or transport failure talking to the provider.
    #[error("transport error: {0}")]
    Transport(#[from] reqwest::Error),
    /// The provider returned no embedding data.
    #[error("empty embeddings response")]
    Empty,
    /// The response body did not match the expected shape.
    #[error("decode error: {0}")]
    Decode(String),
    /// Invalid client configuration (e.g. missing base URL).
    #[error("invalid config: {0}")]
    InvalidConfig(String),
}

/// Injectable embeddings backend.
///
/// [`EmbeddingClient`] implements this against the network; tests inject a
/// mock instead of standing up HTTP. Keeps the retrieval pipeline testable
/// without touching any live provider.
#[async_trait]
pub trait Embedder: Send + Sync {
    /// Embed a batch of texts. Implementations MUST return one vector per
    /// input text, in order.
    async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, EmbeddingError>;
}

/// Minimal OpenAI-compatible embeddings client.
#[derive(Clone)]
pub struct EmbeddingClient {
    base_url: String,
    api_key: Option<String>,
    model: String,
    http: reqwest::Client,
}

impl EmbeddingClient {
    /// Build a client from a resolved provider config. An empty embedding
    /// model selects [`DEFAULT_EMBEDDING_MODEL`]. A missing endpoint is
    /// [`EmbeddingError::InvalidConfig`]; a missing key stays absent.
    pub fn from_provider_config(
        config: &ProviderConfig,
        model: &str,
    ) -> Result<Self, EmbeddingError> {
        let base_url = config
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|url| !url.is_empty())
            .ok_or_else(|| EmbeddingError::InvalidConfig("base_url is required".to_owned()))?;
        if crate::providers::provider_endpoint(base_url).is_none() {
            return Err(EmbeddingError::InvalidConfig(
                "invalid HTTP(S) base_url".into(),
            ));
        }
        let api_key = config
            .api_key
            .as_ref()
            .filter(|k| !k.trim().is_empty())
            .cloned();
        Ok(Self::new(base_url.to_owned(), api_key, model))
    }

    /// Build a client directly from explicit parts.
    pub fn new(base_url: String, api_key: Option<String>, model: &str) -> Self {
        let model = if model.trim().is_empty() {
            DEFAULT_EMBEDDING_MODEL.to_owned()
        } else {
            model.trim().to_owned()
        };
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(std::time::Duration::from_secs(30))
            .timeout(std::time::Duration::from_secs(60))
            .build()
            .expect("reqwest client builder must not fail with static config");
        let mut base_url = base_url;
        base_url.truncate(base_url.trim_end_matches('/').len());
        Self {
            base_url,
            api_key,
            model,
            http,
        }
    }

    /// The model this client requests.
    pub fn model(&self) -> &str {
        &self.model
    }
}

#[async_trait]
impl Embedder for EmbeddingClient {
    async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, EmbeddingError> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        let mut req = self.http.post(format!("{}/embeddings", self.base_url));
        if let Some(key) = &self.api_key {
            req = req.bearer_auth(key);
        }
        let resp = req
            .json(&serde_json::json!({ "model": self.model, "input": texts }))
            .send()
            .await
            .map_err(EmbeddingError::Transport)?;
        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            return Err(EmbeddingError::Decode(format!(
                "embeddings endpoint returned HTTP {status}: {body}"
            )));
        }
        let body: serde_json::Value = resp.json().await.map_err(EmbeddingError::Transport)?;
        parse_embeddings_response(&body, texts.len())
    }
}

fn parse_embeddings_response(
    body: &serde_json::Value,
    expected: usize,
) -> Result<Vec<Vec<f32>>, EmbeddingError> {
    let data = body
        .get("data")
        .and_then(|d| d.as_array())
        .ok_or_else(|| EmbeddingError::Decode("response missing `data` array".into()))?;
    if data.is_empty() {
        return Err(EmbeddingError::Empty);
    }
    // OpenAI-compatible APIs return one row per input with an `index` field;
    // sort by it when present so order matches the request even if the
    // provider reorders rows.
    let mut rows: Vec<(u64, Vec<f32>)> = Vec::with_capacity(data.len());
    for (position, row) in data.iter().enumerate() {
        let index = row
            .get("index")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(position as u64);
        let embedding = row
            .get("embedding")
            .and_then(|e| e.as_array())
            .ok_or_else(|| {
                EmbeddingError::Decode(format!("row {position} missing `embedding` array"))
            })?;
        let mut vector = Vec::with_capacity(embedding.len());
        for value in embedding {
            vector.push(
                value
                    .as_f64()
                    .map(|f| f as f32)
                    .filter(|f| f.is_finite())
                    .ok_or_else(|| {
                        EmbeddingError::Decode(format!(
                            "row {position} has a non-numeric embedding value"
                        ))
                    })?,
            );
        }
        if vector.is_empty() {
            return Err(EmbeddingError::Decode(format!(
                "row {position} embedding is empty"
            )));
        }
        rows.push((index, vector));
    }
    rows.sort_by_key(|(index, _)| *index);
    if rows.len() != expected {
        return Err(EmbeddingError::Decode(format!(
            "expected {expected} embedding rows, got {}",
            rows.len()
        )));
    }
    let dim = rows[0].1.len();
    if rows.iter().any(|(_, v)| v.len() != dim) {
        return Err(EmbeddingError::Decode(
            "embedding rows have inconsistent dimensions".into(),
        ));
    }
    Ok(rows.into_iter().map(|(_, v)| v).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_sorts_by_index() {
        let body = serde_json::json!({
            "data": [
                { "index": 1, "embedding": [0.5, 0.25] },
                { "index": 0, "embedding": [1.0, 0.0] },
            ]
        });
        let vectors = parse_embeddings_response(&body, 2).unwrap();
        assert_eq!(vectors, vec![vec![1.0, 0.0], vec![0.5, 0.25]]);

        // Reversed rows carrying negative three-component vectors keep the
        // request order and the signed values intact.
        let reversed = serde_json::json!({
            "data": [
                { "index": 1, "embedding": [7.0, 8.0, 9.0] },
                { "index": 0, "embedding": [-1.0, -2.0, -3.0] },
            ]
        });
        let vectors = parse_embeddings_response(&reversed, 2).unwrap();
        assert_eq!(vectors[0], vec![-1.0, -2.0, -3.0]);
        assert_eq!(vectors[1], vec![7.0, 8.0, 9.0]);
    }

    #[test]
    fn parse_out_of_order_row_without_index_uses_position() {
        let body = serde_json::json!({
            "data": [
                { "index": 2, "embedding": [3.0, 3.0] },
                { "embedding": [2.0, 2.0] },
                { "index": 0, "embedding": [1.0, 1.0] },
            ]
        });
        let vectors = parse_embeddings_response(&body, 3).unwrap();
        assert_eq!(
            vectors,
            vec![vec![1.0, 1.0], vec![2.0, 2.0], vec![3.0, 3.0]]
        );
    }

    #[test]
    fn parse_rejects_missing_data() {
        let body = serde_json::json!({ "unexpected": true });
        assert!(matches!(
            parse_embeddings_response(&body, 1),
            Err(EmbeddingError::Decode(_))
        ));
    }

    #[test]
    fn parse_rejects_empty_data() {
        let body = serde_json::json!({ "data": [] });
        assert!(matches!(
            parse_embeddings_response(&body, 1),
            Err(EmbeddingError::Empty)
        ));
    }

    #[test]
    fn parse_rejects_row_count_mismatch() {
        let body = serde_json::json!({
            "data": [{ "index": 0, "embedding": [1.0, 0.0] }]
        });
        assert!(matches!(
            parse_embeddings_response(&body, 2),
            Err(EmbeddingError::Decode(_))
        ));
    }

    #[test]
    fn parse_rejects_dimension_mismatch() {
        let body = serde_json::json!({
            "data": [
                { "index": 0, "embedding": [1.0] },
                { "index": 1, "embedding": [1.0, 2.0] },
            ]
        });
        assert!(matches!(
            parse_embeddings_response(&body, 2),
            Err(EmbeddingError::Decode(_))
        ));
    }

    #[tokio::test]
    async fn default_model_selected_when_empty() {
        let client = EmbeddingClient::new("http://127.0.0.1:1".into(), None, "");
        assert_eq!(client.model(), DEFAULT_EMBEDDING_MODEL);

        // An empty model must reach the provider request body as the default.
        let mut server = mockito::Server::new_async().await;
        let mock = server
            .mock("POST", "/v1/embeddings")
            .match_body(mockito::Matcher::Json(serde_json::json!({
                "model": DEFAULT_EMBEDDING_MODEL,
                "input": ["default model query"],
            })))
            .expect(1)
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(r#"{"data":[{"index":0,"embedding":[0.5,0.25]}]}"#)
            .create_async()
            .await;
        let client = EmbeddingClient::new(format!("{}/v1", server.url()), None, "");
        let vectors = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            client.embed(&["default model query".to_owned()]),
        )
        .await
        .expect("local embedding request must finish")
        .unwrap();
        assert_eq!(vectors, vec![vec![0.5, 0.25]]);
        mock.assert_async().await;
    }

    #[tokio::test]
    async fn embedding_redirect_does_not_forward_the_query() {
        let mut server = mockito::Server::new_async().await;
        let destination = server
            .mock("POST", "/other/embeddings")
            .expect(0)
            .with_body(r#"{"data":[{"index":0,"embedding":[1.0]}]}"#)
            .create_async()
            .await;
        let endpoint = server
            .mock("POST", "/embeddings")
            .with_status(307)
            .with_header("location", "/other/embeddings")
            .create_async()
            .await;
        let client = EmbeddingClient::new(server.url(), Some("account-key".into()), "m");
        let result = client.embed(&["private query".into()]).await;
        assert!(matches!(result, Err(EmbeddingError::Decode(reason)) if reason.contains("307")));
        endpoint.assert_async().await;
        destination.assert_async().await;
    }

    #[tokio::test]
    async fn embed_posts_expected_wire_shape() {
        let mut server = mockito::Server::new_async().await;
        let mock = server
            .mock("POST", "/v1/embeddings")
            .match_header("authorization", "Bearer sk-test")
            .match_body(mockito::Matcher::PartialJson(serde_json::json!({
                "model": "text-embedding-3-small",
                "input": ["hello"],
            })))
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(r#"{"data":[{"index":0,"embedding":[0.125,0.25]}]}"#)
            .create_async()
            .await;
        let config = ProviderConfig {
            api_key: Some("sk-test".into()),
            base_url: Some(format!("{}/v1", server.url())),
            model: None,
            extra_json: serde_json::Map::new(),
        };
        let client = EmbeddingClient::from_provider_config(&config, "").unwrap();
        let vectors = client.embed(&["hello".to_string()]).await.unwrap();
        assert_eq!(vectors, vec![vec![0.125, 0.25]]);
        mock.assert_async().await;
    }
}

#[cfg(test)]
mod tdd_w073_tests {
    use super::*;

    fn decode_message(result: Result<Vec<Vec<f32>>, EmbeddingError>) -> String {
        match result {
            Err(EmbeddingError::Decode(msg)) => msg,
            Err(other) => panic!("expected Decode, got {other:?}"),
            Ok(v) => panic!("expected Decode, got Ok({v:?})"),
        }
    }

    #[test]
    fn parse_rejects_non_array_data_variants() {
        for body in [
            serde_json::json!({ "data": "nope" }),
            serde_json::json!({ "data": null }),
            serde_json::json!({ "data": 42 }),
            serde_json::json!(["not", "an", "object"]),
            serde_json::json!(null),
        ] {
            let msg = decode_message(parse_embeddings_response(&body, 1));
            assert!(
                msg.contains("missing `data` array"),
                "body={body} msg={msg}"
            );
        }
    }

    #[test]
    fn parse_rejects_row_missing_embedding() {
        let body = serde_json::json!({
            "data": [
                { "index": 0, "embedding": [1.0] },
                { "index": 1 }
            ]
        });
        let msg = decode_message(parse_embeddings_response(&body, 2));
        assert!(msg.contains("row 1"), "msg={msg}");
        assert!(msg.contains("missing `embedding` array"), "msg={msg}");
    }

    #[test]
    fn parse_rejects_embedding_that_is_not_an_array() {
        for bad in [
            serde_json::json!({ "data": [{ "index": 0, "embedding": 1.0 }] }),
            serde_json::json!({ "data": [{ "index": 0, "embedding": "x" }] }),
            serde_json::json!({ "data": [{ "index": 0, "embedding": null }] }),
        ] {
            assert!(matches!(
                parse_embeddings_response(&bad, 1),
                Err(EmbeddingError::Decode(_))
            ));
        }
    }

    #[test]
    fn parse_rejects_non_numeric_embedding_values() {
        for bad_value in [
            serde_json::json!("1.0"),
            serde_json::json!(true),
            serde_json::json!(null),
            serde_json::json!([1.0]),
            serde_json::json!({ "v": 1.0 }),
        ] {
            let body = serde_json::json!({
                "data": [
                    { "index": 0, "embedding": [1.0] },
                    { "index": 1, "embedding": [bad_value] }
                ]
            });
            let msg = decode_message(parse_embeddings_response(&body, 2));
            assert!(msg.contains("row 1"), "msg={msg}");
            assert!(msg.contains("non-numeric"), "msg={msg}");
        }
    }

    #[test]
    fn parse_rejects_empty_embedding_row() {
        let body = serde_json::json!({ "data": [{ "index": 0, "embedding": [] }] });
        let msg = decode_message(parse_embeddings_response(&body, 1));
        assert!(msg.contains("row 0"), "msg={msg}");
        assert!(msg.contains("embedding is empty"), "msg={msg}");
    }

    #[test]
    fn parse_rejects_more_rows_than_expected_with_counts_in_message() {
        let body = serde_json::json!({
            "data": [
                { "index": 0, "embedding": [1.0] },
                { "index": 1, "embedding": [2.0] }
            ]
        });
        let msg = decode_message(parse_embeddings_response(&body, 1));
        assert!(msg.contains("expected 1"), "msg={msg}");
        assert!(msg.contains("got 2"), "msg={msg}");
    }

    #[test]
    fn parse_expected_zero_semantics() {
        // Non-empty data with expected=0 is a count mismatch, not Empty:
        // the Empty check fires only for a literally empty `data` array.
        let body = serde_json::json!({ "data": [{ "index": 0, "embedding": [1.0] }] });
        let msg = decode_message(parse_embeddings_response(&body, 0));
        assert!(msg.contains("expected 0"), "msg={msg}");
        let empty = serde_json::json!({ "data": [] });
        assert!(matches!(
            parse_embeddings_response(&empty, 0),
            Err(EmbeddingError::Empty)
        ));
    }

    #[test]
    fn parse_non_u64_index_falls_back_to_position() {
        let body = serde_json::json!({
            "data": [
                { "index": -1, "embedding": [10.0] },
                { "index": "0", "embedding": [20.0] },
                { "index": 1.5, "embedding": [30.0] }
            ]
        });
        let vectors = parse_embeddings_response(&body, 3).unwrap();
        assert_eq!(vectors, vec![vec![10.0], vec![20.0], vec![30.0]]);
    }

    #[test]
    fn parse_duplicate_indices_keep_original_order() {
        let body = serde_json::json!({
            "data": [
                { "index": 0, "embedding": [1.0] },
                { "index": 0, "embedding": [2.0] },
                { "index": 0, "embedding": [3.0] }
            ]
        });
        let vectors = parse_embeddings_response(&body, 3).unwrap();
        assert_eq!(vectors, vec![vec![1.0], vec![2.0], vec![3.0]]);
    }

    #[test]
    fn parse_integer_and_negative_values_convert_to_f32() {
        let body = serde_json::json!({
            "data": [{ "index": 0, "embedding": [1, -2, 0] }]
        });
        let vectors = parse_embeddings_response(&body, 1).unwrap();
        assert_eq!(vectors, vec![vec![1.0, -2.0, 0.0]]);
    }

    #[test]
    fn parse_single_zero_vector_is_accepted() {
        let body = serde_json::json!({ "data": [{ "index": 0, "embedding": [0.0] }] });
        assert_eq!(
            parse_embeddings_response(&body, 1).unwrap(),
            vec![vec![0.0]]
        );
    }

    #[tokio::test]
    async fn new_trims_model_and_strips_all_trailing_slashes_from_base_url() {
        let client = EmbeddingClient::new(
            "http://127.0.0.1:9999/v1///".to_owned(),
            Some("sk-x".to_owned()),
            "  custom-model  ",
        );
        assert_eq!(client.model(), "custom-model");
        assert_eq!(client.base_url, "http://127.0.0.1:9999/v1");
        assert_eq!(client.api_key.as_deref(), Some("sk-x"));

        let mut server = mockito::Server::new_async().await;
        let mock = server
            .mock("POST", "/v1/embeddings")
            .match_header("authorization", "Bearer sk-x")
            .match_body(mockito::Matcher::PartialJson(serde_json::json!({
                "model": "custom-model",
                "input": ["normalization query"],
            })))
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(r#"{"data":[{"index":0,"embedding":[0.125,0.25]}]}"#)
            .create_async()
            .await;
        let client = EmbeddingClient::new(
            format!("{}/v1///", server.url()),
            Some("sk-x".to_owned()),
            "  custom-model  ",
        );
        let vectors = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            client.embed(&["normalization query".to_owned()]),
        )
        .await
        .expect("local embedding request must finish")
        .unwrap();
        assert_eq!(vectors, vec![vec![0.125, 0.25]]);
        mock.assert_async().await;
    }

    #[tokio::test]
    async fn new_whitespace_only_model_uses_default() {
        let mut server = mockito::Server::new_async().await;
        let mock = server
            .mock("POST", "/v1/embeddings")
            .match_header("authorization", mockito::Matcher::Missing)
            .match_body(mockito::Matcher::Json(serde_json::json!({
                "model": "text-embedding-3-small",
                "input": ["fallback query"],
            })))
            .expect(1)
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(r#"{"data":[{"index":0,"embedding":[0.375,-0.5]}]}"#)
            .create_async()
            .await;
        let client = EmbeddingClient::new(format!("{}/v1", server.url()), None, "   \t  ");
        assert_eq!(client.model(), DEFAULT_EMBEDDING_MODEL);
        assert_eq!(client.api_key, None);

        let vectors = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            client.embed(&["fallback query".to_owned()]),
        )
        .await
        .expect("local embedding request must finish")
        .unwrap();
        assert_eq!(vectors, vec![vec![0.375, -0.5]]);
        mock.assert_async().await;
    }

    #[tokio::test]
    async fn from_provider_config_trims_url_and_drops_whitespace_api_key() {
        let config = ProviderConfig {
            api_key: Some("   ".into()),
            base_url: Some("http://127.0.0.1:9999/v1//".into()),
            model: None,
            extra_json: serde_json::Map::new(),
        };
        let client = EmbeddingClient::from_provider_config(&config, "  m-1 ").unwrap();
        assert_eq!(client.base_url, "http://127.0.0.1:9999/v1");
        assert_eq!(client.api_key, None);
        assert_eq!(client.model(), "m-1");

        let mut server = mockito::Server::new_async().await;
        let mock = server
            .mock("POST", "/v1/embeddings")
            .match_header("authorization", mockito::Matcher::Missing)
            .match_body(mockito::Matcher::Json(serde_json::json!({
                "model": "m-1",
                "input": ["memory query"],
            })))
            .expect(1)
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(r#"{"data":[{"index":0,"embedding":[0.25,-0.5]}]}"#)
            .create_async()
            .await;
        let config = ProviderConfig {
            base_url: Some(format!("{}/v1//", server.url())),
            ..config
        };
        let client = EmbeddingClient::from_provider_config(&config, "  m-1 ").unwrap();
        let vectors = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            client.embed(&["memory query".to_owned()]),
        )
        .await
        .expect("local embedding request must finish")
        .unwrap();
        assert_eq!(vectors, vec![vec![0.25, -0.5]]);
        mock.assert_async().await;
    }

    #[test]
    fn from_provider_config_preserves_api_key() {
        let config = ProviderConfig {
            api_key: Some("sk-live".into()),
            base_url: Some("http://127.0.0.1:9999/v1".into()),
            model: None,
            extra_json: serde_json::Map::new(),
        };
        let client = EmbeddingClient::from_provider_config(&config, "").unwrap();
        assert_eq!(client.api_key.as_deref(), Some("sk-live"));
        assert_eq!(client.model(), DEFAULT_EMBEDDING_MODEL);

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                let mut server = mockito::Server::new_async().await;
                let one = server
                    .mock("POST", "/one/v1/embeddings")
                    .match_header("authorization", "Bearer synthetic-one")
                    .match_body(mockito::Matcher::Json(serde_json::json!({
                        "model": "text-embedding-3-small",
                        "input": ["first query"],
                    })))
                    .expect(1)
                    .with_header("content-type", "application/json")
                    .with_body(r#"{"data":[{"index":0,"embedding":[0.25,-0.5]}]}"#)
                    .create_async()
                    .await;
                let two = server
                    .mock("POST", "/two/v1/embeddings")
                    .match_header("authorization", "Bearer synthetic-two")
                    .match_body(mockito::Matcher::Json(serde_json::json!({
                        "model": "text-embedding-3-small",
                        "input": ["second query"],
                    })))
                    .expect(1)
                    .with_header("content-type", "application/json")
                    .with_body(r#"{"data":[{"index":0,"embedding":[-0.75,0.125]}]}"#)
                    .create_async()
                    .await;

                let mut cfg = ProviderConfig {
                    base_url: Some(format!("{}/one/v1", server.url())),
                    api_key: Some("synthetic-one".into()),
                    model: Some("chat-only-one".into()),
                    ..ProviderConfig::default()
                };
                let first = EmbeddingClient::from_provider_config(&cfg, "").unwrap();
                cfg.base_url = Some(format!("{}/two/v1", server.url()));
                cfg.api_key = Some("synthetic-two".into());
                cfg.model = Some("chat-only-two".into());
                let second = EmbeddingClient::from_provider_config(&cfg, "").unwrap();

                assert_eq!(
                    second.embed(&["second query".into()]).await.unwrap(),
                    vec![vec![-0.75, 0.125]]
                );
                assert_eq!(
                    first.embed(&["first query".into()]).await.unwrap(),
                    vec![vec![0.25, -0.5]]
                );
                two.assert_async().await;
                one.assert_async().await;
            })
            .await
            .expect("both local embedding requests must finish");
        });
    }

    #[test]
    fn from_provider_config_whitespace_base_url_is_invalid_config() {
        let config = ProviderConfig {
            api_key: None,
            base_url: Some("   ".into()),
            model: None,
            extra_json: serde_json::Map::new(),
        };
        match EmbeddingClient::from_provider_config(&config, "m") {
            Err(EmbeddingError::InvalidConfig(msg)) => {
                assert!(msg.contains("base_url is required"), "msg={msg}");
            }
            Err(other) => panic!("expected InvalidConfig, got Err({other})"),
            Ok(_) => panic!("expected InvalidConfig, got Ok"),
        }
    }

    #[test]
    fn error_display_strings_are_stable() {
        assert_eq!(
            EmbeddingError::Empty.to_string(),
            "empty embeddings response"
        );
        assert_eq!(
            EmbeddingError::InvalidConfig("nope".into()).to_string(),
            "invalid config: nope"
        );
        assert_eq!(
            EmbeddingError::Decode("bad shape".into()).to_string(),
            "decode error: bad shape"
        );
    }

    #[tokio::test]
    async fn embed_empty_texts_returns_empty_without_network() {
        // Port 1 refuses connections; a network attempt would error, not Ok.
        let client = EmbeddingClient::new("http://127.0.0.1:1".into(), None, "m");
        let vectors = client.embed(&[]).await.unwrap();
        assert!(vectors.is_empty());
    }

    #[tokio::test]
    async fn embed_connection_refused_is_transport_error() {
        let client = EmbeddingClient::new("http://127.0.0.1:1".into(), None, "m");
        let result = client.embed(&["hello".to_string()]).await;
        assert!(matches!(result, Err(EmbeddingError::Transport(_))));
    }

    #[tokio::test]
    async fn embed_http_error_status_is_decode_with_status_and_body() {
        let mut server = mockito::Server::new_async().await;
        let mock = server
            .mock("POST", "/embeddings")
            .with_status(503)
            .with_body("upstream exploded")
            .create_async()
            .await;
        let client = EmbeddingClient::new(server.url(), None, "m");
        let result = client.embed(&["hello".to_string()]).await;
        let msg = decode_message(result);
        assert!(msg.contains("503"), "msg={msg}");
        assert!(msg.contains("upstream exploded"), "msg={msg}");
        mock.assert_async().await;
    }

    #[tokio::test]
    async fn embed_malformed_success_body_is_transport_error() {
        let mut server = mockito::Server::new_async().await;
        let _mock = server
            .mock("POST", "/embeddings")
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body("this is not json")
            .create_async()
            .await;
        let client = EmbeddingClient::new(server.url(), None, "m");
        let result = client.embed(&["hello".to_string()]).await;
        assert!(matches!(result, Err(EmbeddingError::Transport(_))));
    }

    #[tokio::test]
    async fn embed_success_body_missing_data_key_surfaces_decode() {
        let mut server = mockito::Server::new_async().await;
        let _mock = server
            .mock("POST", "/embeddings")
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(r#"{"unexpected":true}"#)
            .create_async()
            .await;
        let client = EmbeddingClient::new(server.url(), None, "m");
        let result = client.embed(&["hello".to_string()]).await;
        let msg = decode_message(result);
        assert!(msg.contains("missing `data` array"), "msg={msg}");
    }

    #[tokio::test]
    async fn embed_without_api_key_sends_no_authorization_header() {
        use std::io::{Read, Write};

        // std loopback server: avoids depending on tokio's `net`/`io-util`
        // features, which anima-core does not enable explicitly.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(2)))
                .unwrap();
            let mut buf: Vec<u8> = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                match stream.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        buf.extend_from_slice(&chunk[..n]);
                        if String::from_utf8_lossy(&buf).contains("\"hello\"") {
                            break;
                        }
                    }
                }
            }
            let request = String::from_utf8_lossy(&buf).into_owned();
            let body = r#"{"data":[{"index":0,"embedding":[0.5]}]}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).unwrap();
            let _ = stream.flush();
            request
        });

        // Trailing slash on base_url must not produce `//embeddings`.
        let client = EmbeddingClient::new(format!("http://127.0.0.1:{port}/"), None, "m-tcp-model");
        let vectors = client.embed(&["hello".to_string()]).await.unwrap();
        assert_eq!(vectors, vec![vec![0.5]]);

        let request = server.join().unwrap();
        let first_line = request.lines().next().unwrap_or_default();
        assert!(
            first_line.starts_with("POST /embeddings "),
            "request line: {first_line}"
        );
        assert!(
            !request.to_lowercase().contains("authorization:"),
            "unexpected authorization header in request:\n{request}"
        );
        assert!(request.contains("m-tcp-model"), "request:\n{request}");
        assert!(request.contains("\"hello\""), "request:\n{request}");
    }
}
