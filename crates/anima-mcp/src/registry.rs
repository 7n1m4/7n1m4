// SPDX-License-Identifier: MIT

//! MCP registry discovery against the official MCP Registry.
//!
//! Defaults to `https://registry.modelcontextprotocol.io/v0.1/servers`,
//! the unauthenticated official registry endpoint. This is documented
//! in-repo (`docs/research-open-apis-and-mcp-servers.md`) as the
//! recommended directory listing API. The former AIRI settings UI
//! (`packages/stage-pages/.../mcp.vue`, deleted web-death C1) queried the same URL with
//! `version=latest`. The response envelope used by the UI is
//! `{ "servers": [ { "server": { … }, … } ] }`, i.e. each listed entry
//! wraps the actual server record in a `server` key (bare server objects
//! are also tolerated). **The exact registry response schema is taken
//! from those in-repo consumers, not from a spec copy shipped in this
//! repository, so the query/response mapping below is best-effort and
//! marked unverified** — see the phase note.
//!
//! [`list_registry_servers`] performs a single blocking `GET` with
//! `version=latest`, `limit=<limit>` and (when `query` is non-empty)
//! `search=<query>`. It is never called against the network by the test
//! suite — `base_url` is always a parameter and tests use a mock server.

use serde_json::Value;

use crate::error::McpError;

/// Base URL of the official MCP Registry's server-list endpoint.
///
/// Verified only against in-repo consumers (see the module docs); not
/// verified against a live registry from this crate's test suite.
pub const DEFAULT_REGISTRY_BASE_URL: &str = "https://registry.modelcontextprotocol.io/v0.1/servers";

const REGISTRY_CONTENT_TYPE: &str = "application/json";

/// One server entry as advertised by an MCP registry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryEntry {
    /// Canonical registry name, e.g. `io.github.acme/widgets-mcp`.
    pub name: String,
    /// Human-readable description; empty when the registry omits it.
    pub description: String,
    /// Best-effort URL for the server: `websiteUrl` when present, else the
    /// repository URL, else the first advertised remote's URL, else empty.
    pub url: String,
    /// Advertised version string, when the registry lists one.
    pub version: Option<String>,
}

/// Lists servers from an MCP registry.
///
/// * `base_url` — the registry's server-list endpoint. Pass
///   [`DEFAULT_REGISTRY_BASE_URL`] for the official registry.
/// * `query` — optional substring search passed as `search=…`; empty or
///   whitespace-only values omit the parameter.
/// * `limit` — page size passed as `limit=…`; `0` is sent verbatim (the
///   server decides how to handle it).
///
/// Entries whose `server` record lacks a string `name` are skipped. A
/// response whose `servers` member is missing or not an array is a
/// [`McpError::Protocol`]; an empty (or entirely absent) `servers` array
/// yields an empty `Vec`.
///
/// Authentication is out of scope: the official endpoint is
/// unauthenticated. Registries requiring credentials can be reached by
/// pointing `base_url` at an authenticating proxy; this client does not
/// send an `Authorization` header.
pub fn list_registry_servers(
    base_url: &str,
    query: &str,
    limit: usize,
) -> Result<Vec<RegistryEntry>, McpError> {
    let mut url = reqwest::Url::parse(base_url)
        .map_err(|e| McpError::Transport(format!("invalid registry base URL `{base_url}`: {e}")))?;

    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("version", "latest");
        pairs.append_pair("limit", &limit.to_string());
        let trimmed = query.trim();
        if !trimmed.is_empty() {
            pairs.append_pair("search", trimmed);
        }
    }

    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(crate::types::DEFAULT_REQUEST_TIMEOUT)
        .timeout(crate::types::DEFAULT_REQUEST_TIMEOUT)
        .build()
        .map_err(|e| McpError::Transport(format!("failed to build HTTP client: {e}")))?;

    let response = client
        .get(url)
        .header("Accept", REGISTRY_CONTENT_TYPE)
        .send()
        .map_err(|e| {
            if e.is_timeout() {
                McpError::Timeout {
                    method: "registry/list".to_string(),
                    timeout: crate::types::DEFAULT_REQUEST_TIMEOUT,
                }
            } else {
                McpError::Transport(format!("registry request to `{base_url}` failed: {e}"))
            }
        })?;

    let status = response.status();
    if !status.is_success() {
        let body = response.text().unwrap_or_default();
        return Err(McpError::HttpStatus {
            status: status.as_u16(),
            body,
        });
    }

    let body = response
        .text()
        .map_err(|e| McpError::Transport(format!("failed to read registry response body: {e}")))?;

    let parsed: Value = serde_json::from_str(body.trim())
        .map_err(|e| McpError::Protocol(format!("registry response is not valid JSON: {e}")))?;

    let servers = parsed
        .get("servers")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            McpError::Protocol("registry response is missing a `servers` array".to_string())
        })?;

    Ok(servers.iter().filter_map(parse_entry).collect())
}

/// Parses one `servers[]` item. Tolerates both the `{ "server": { … } }`
/// wrapper used by the official registry (and by the AIRI settings UI) and
/// a bare server object.
fn parse_entry(item: &Value) -> Option<RegistryEntry> {
    let record = item.get("server").unwrap_or(item);

    let name = record.get("name").and_then(Value::as_str)?.to_string();
    let description = record
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();

    let url = record
        .get("websiteUrl")
        .or_else(|| record.get("website_url"))
        .and_then(Value::as_str)
        .or_else(|| {
            record
                .get("repository")
                .and_then(|repo| repo.get("url"))
                .and_then(Value::as_str)
        })
        .or_else(|| {
            record
                .get("remotes")
                .and_then(Value::as_array)
                .and_then(|remotes| remotes.first())
                .and_then(|remote| remote.get("url"))
                .and_then(Value::as_str)
        })
        .unwrap_or_default()
        .to_string();

    let version = record
        .get("version")
        .and_then(Value::as_str)
        .map(str::to_string);

    Some(RegistryEntry {
        name,
        description,
        url,
        version,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parse_entry_reads_wrapped_server_records() {
        let item = json!({
            "server": {
                "name": "io.github.acme/widgets-mcp",
                "description": "Widgets for everything",
                "websiteUrl": "https://widgets.example.com",
                "version": "1.2.3",
                "repository": {"url": "https://github.com/acme/widgets-mcp"},
                "remotes": [{"type": "streamable-http", "url": "https://mcp.widgets.example.com"}]
            },
            "_meta": {"published": true}
        });
        let entry = parse_entry(&item).unwrap();
        assert_eq!(entry.name, "io.github.acme/widgets-mcp");
        assert_eq!(entry.description, "Widgets for everything");
        assert_eq!(entry.url, "https://widgets.example.com");
        assert_eq!(entry.version.as_deref(), Some("1.2.3"));
    }

    #[test]
    fn parse_entry_falls_back_to_repository_then_remotes() {
        let repo_only = json!({
            "server": {
                "name": "a",
                "repository": {"url": "https://github.com/a/b"},
                "remotes": [{"type": "streamable-http", "url": "https://mcp.a.example.com"}]
            }
        });
        assert_eq!(
            parse_entry(&repo_only).unwrap().url,
            "https://github.com/a/b"
        );

        let remotes_only = json!({
            "server": {
                "name": "b",
                "remotes": [{"type": "streamable-http", "url": "https://mcp.b.example.com"}]
            }
        });
        assert_eq!(
            parse_entry(&remotes_only).unwrap().url,
            "https://mcp.b.example.com"
        );

        let bare = json!({"name": "c"});
        let entry = parse_entry(&bare).unwrap();
        assert_eq!(entry.url, "");
        assert_eq!(entry.description, "");
        assert_eq!(entry.version, None);
    }

    #[test]
    fn parse_entry_skips_records_without_name() {
        assert!(parse_entry(&json!({"server": {"description": "no name"}})).is_none());
        assert!(parse_entry(&json!(42)).is_none());
    }
}

#[cfg(test)]
mod tdd_w114_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn website_url_snake_case_used_when_camel_absent() {
        let e = parse_entry(&json!({"name":"a","website_url":"https://snake.example.com","repository":{"url":"https://repo.example.com"}})).unwrap();
        assert_eq!(e.url, "https://snake.example.com");
    }

    #[test]
    fn camel_website_url_wins_over_snake() {
        let e = parse_entry(&json!({"name":"a","websiteUrl":"https://camel.example.com","website_url":"https://snake.example.com"})).unwrap();
        assert_eq!(e.url, "https://camel.example.com");
    }

    #[test]
    fn non_string_website_urls_fall_through_to_repository() {
        let e = parse_entry(&json!({"name":"a","websiteUrl":42,"website_url":true,"repository":{"url":"https://repo.example.com"}})).unwrap();
        assert_eq!(e.url, "https://repo.example.com");
    }

    #[test]
    fn non_string_repository_url_falls_through_to_first_remote() {
        let e = parse_entry(&json!({"name":"a","repository":{"url":7},"remotes":[{"url":"https://remote.example.com"}]})).unwrap();
        assert_eq!(e.url, "https://remote.example.com");
    }

    #[test]
    fn only_first_remote_considered_even_if_its_url_invalid() {
        let e = parse_entry(
            &json!({"name":"a","remotes":[{"type":"stdio"},{"url":"https://second.example.com"}]}),
        )
        .unwrap();
        assert_eq!(e.url, "");
        let e2 = parse_entry(&json!({"name":"a","remotes":[]})).unwrap();
        assert_eq!(e2.url, "");
        let e3 = parse_entry(&json!({"name":"a","remotes":"not-array"})).unwrap();
        assert_eq!(e3.url, "");
    }

    #[test]
    fn non_string_description_and_version_default() {
        let e = parse_entry(&json!({"name":"a","description":123,"version":1.5})).unwrap();
        assert_eq!(e.description, "");
        assert_eq!(e.version, None);
    }

    #[test]
    fn non_string_name_skipped_and_server_null_skipped() {
        assert!(parse_entry(&json!({"name":42})).is_none());
        assert!(parse_entry(&json!({"server":null,"name":"outer"})).is_none());
        assert!(parse_entry(&json!({"server":"bare","name":"outer"})).is_none());
    }

    #[test]
    fn empty_string_name_preserved() {
        let e = parse_entry(&json!({"name":""})).unwrap();
        assert_eq!(e.name, "");
    }

    #[test]
    fn bare_record_full_fields() {
        let e =
            parse_entry(&json!({"name":"bare/name","description":"d","version":"0.1"})).unwrap();
        assert_eq!(e.name, "bare/name");
        assert_eq!(e.description, "d");
        assert_eq!(e.version.as_deref(), Some("0.1"));
        assert_eq!(e.url, "");
    }
}

#[cfg(test)]
mod tdd_w114_step2_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn step2_non_string_name_types_all_skipped() {
        for bad in [
            json!(42),
            json!(true),
            json!({"n":1}),
            json!(["a"]),
            json!(null),
        ] {
            assert!(parse_entry(&json!({"name": bad})).is_none(), "name={bad}");
            assert!(
                parse_entry(&json!({"server": {"name": bad}})).is_none(),
                "wrapped name={bad}"
            );
        }

        let mut registry = mockito::Server::new();
        let listing = registry
            .mock("GET", "/v0.1/servers?version=latest&limit=12")
            .expect(1)
            .with_header("content-type", "application/json")
            .with_body(
                json!({"servers": [
                    {"name": 42},
                    {"name": "outer/number", "server": {"name": 42}},
                    {"name": "zeta/bare", "description": "Bare entry",
                     "websiteUrl": "https://zeta.example", "version": "1.0"},
                    {"name": true},
                    {"name": "outer/bool", "server": {"name": true}},
                    {"name": {"n": 1}},
                    {"name": "outer/object", "server": {"name": {"n": 1}}},
                    {"name": ["a"]},
                    {"name": "outer/array", "server": {"name": ["a"]}},
                    {"server": {"name": "alpha/wrapped", "description": "Wrapped entry",
                                "websiteUrl": "https://alpha.example", "version": "2.0"}},
                    {"name": null},
                    {"name": "outer/null", "server": {"name": null}}
                ]})
                .to_string(),
            )
            .create();
        let url = format!("{}/v0.1/servers", registry.url());
        let entries = list_registry_servers(&url, "", 12).unwrap();
        listing.assert();
        assert_eq!(
            entries,
            [
                RegistryEntry {
                    name: "zeta/bare".into(),
                    description: "Bare entry".into(),
                    url: "https://zeta.example".into(),
                    version: Some("1.0".into()),
                },
                RegistryEntry {
                    name: "alpha/wrapped".into(),
                    description: "Wrapped entry".into(),
                    url: "https://alpha.example".into(),
                    version: Some("2.0".into()),
                },
            ]
        );
    }

    #[test]
    fn step2_empty_and_whitespace_names_preserved_verbatim() {
        assert_eq!(parse_entry(&json!({"name":""})).unwrap().name, "");
        assert_eq!(parse_entry(&json!({"name":"   "})).unwrap().name, "   ");
        assert_eq!(parse_entry(&json!({"name":"\t\n"})).unwrap().name, "\t\n");
    }

    #[test]
    fn step2_remotes_url_wrong_type_empty_and_missing_url() {
        for item in [
            json!({"name":"a","remotes":[{"url":42}]}),
            json!({"name":"a","remotes":[]}),
            json!({"name":"a","remotes":[{"type":"stdio"}]}),
            json!({"name":"a","remotes":[{"url":null},{"url":"https://second.example.com"}]}),
            json!({"name":"a","remotes":[42]}),
        ] {
            let e = parse_entry(&item).unwrap();
            assert_eq!(e.url, "", "item={item}");
        }
    }

    #[test]
    fn step2_wrong_type_optional_fields_do_not_sink_entry() {
        let e = parse_entry(&json!({
            "name":"ok",
            "description":["not","a","string"],
            "title":{"bad":true},
            "version":false,
            "packages":123,
            "websiteUrl":12.5
        }))
        .unwrap();
        assert_eq!(e.name, "ok");
        assert_eq!(e.description, "");
        assert_eq!(e.version, None);
        assert_eq!(e.url, "");
    }

    #[test]
    fn step2_top_level_without_wrapper_parsed() {
        let e = parse_entry(&json!({
            "name":"top/level",
            "description":"top desc",
            "websiteUrl":"https://top.example.com",
            "version":"2.0"
        }))
        .unwrap();
        assert_eq!(e.name, "top/level");
        assert_eq!(e.description, "top desc");
        assert_eq!(e.url, "https://top.example.com");
        assert_eq!(e.version.as_deref(), Some("2.0"));
    }

    #[test]
    fn step2_extra_unknown_keys_ignored_wrapped_and_bare() {
        let wrapped = json!({"server":{"name":"w","unknown":[1,2],"title":"T","packages":[{"x":1}]},"_meta":{},"extra":true});
        let e = parse_entry(&wrapped).unwrap();
        assert_eq!(e.name, "w");
        assert_eq!(e.description, "");
        assert_eq!(e.version, None);

        let bare = json!({"name":"b","unknown":{"deep":1},"icons":[{"src":"x"}]});
        assert_eq!(parse_entry(&bare).unwrap().name, "b");
    }
}
