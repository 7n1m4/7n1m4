// SPDX-License-Identifier: MIT
//! Deterministic integration tests for `anima_core`'s tool bridge argument
//! parsing, `allowedTools` gating data, and tool-dispatch status/error
//! serialization.
//!
//! `#[path]` pulls the real `tool_bridge.rs` module (with `#[cfg(test)]`
//! items active) into this integration-test crate so we test `tool_bridge.rs`
//! itself, not a copy.

#[path = "../src/tool_bridge.rs"]
mod tool_bridge;

use tool_bridge::parse_bridge_arguments;
use anima_core::cards::AiriGenerationKnown;
use anima_core::ChatStatus;
use serde_json::{Map, Value};

#[test]
fn empty_and_blank_arguments_yield_empty_map() {
    assert!(parse_bridge_arguments("").is_empty());
    assert!(parse_bridge_arguments("   \n\t\r ").is_empty());
}

#[test]
fn json_fast_path_decodes_intact_object() {
    let args: Map<String, Value> = parse_bridge_arguments("{\"sql\": \"SELECT 1\"}");
    assert_eq!(args.len(), 1);
    assert_eq!(args["sql"].as_str(), Some("SELECT 1"));
}

#[test]
fn key_value_pairs_with_double_and_single_quotes() {
    let args = parse_bridge_arguments("name=\"Alice\", nickname='Ally'");
    assert_eq!(args["name"].as_str(), Some("Alice"));
    assert_eq!(args["nickname"].as_str(), Some("Ally"));
    assert_eq!(args.len(), 2);
}

#[test]
fn numeric_and_boolean_arguments() {
    let args = parse_bridge_arguments("count=5, price=19.99, available=true, archived=false");
    assert_eq!(args["count"].as_f64(), Some(5.0));
    assert_eq!(args["price"].as_f64(), Some(19.99));
    assert_eq!(args["available"].as_bool(), Some(true));
    assert_eq!(args["archived"].as_bool(), Some(false));
    assert_eq!(args.len(), 4);
}

#[test]
fn nested_json_object_values_decoded_intact() {
    let args = parse_bridge_arguments(r#"filter={"category": "books", "inStock": true}"#);
    assert_eq!(
        args["filter"],
        serde_json::json!({"category": "books", "inStock": true})
    );
    assert_eq!(args.len(), 1);
}

#[test]
fn unclosed_quote_truncates_gracefully_to_eof() {
    let args = parse_bridge_arguments("query=\"how to parse json in type");
    assert_eq!(args["query"].as_str(), Some("how to parse json in type"));
    assert_eq!(args.len(), 1);
}

#[test]
fn object_literal_fallback_decodes_word_keys() {
    let args = parse_bridge_arguments(r#"{ query: "test query", limit: 10 }"#);
    assert_eq!(
        Value::Object(args),
        serde_json::json!({"query": "test query", "limit": 10.0})
    );
}

#[test]
fn duplicate_keys_last_wins() {
    let args = parse_bridge_arguments("user-id=42, field_1='x', user-id=43");
    assert_eq!(args["user-id"].as_f64(), Some(43.0));
    assert_eq!(args["field_1"].as_str(), Some("x"));
    assert_eq!(args.len(), 2);
}

#[test]
fn hyphen_and_underscore_keys_and_whitespace_separators() {
    let args = parse_bridge_arguments("name: \"Alice\",\ncount = 5,\tavailable:true");
    assert_eq!(args["name"].as_str(), Some("Alice"));
    assert_eq!(args["count"].as_f64(), Some(5.0));
    assert_eq!(args["available"].as_bool(), Some(true));
    assert_eq!(args.len(), 3);
}

#[test]
fn unparseable_input_returns_empty_map() {
    for input in ["", "{invalid}", "hello world", "===="] {
        assert!(
            parse_bridge_arguments(input).is_empty(),
            "expected empty object for {input:?}"
        );
    }
}

#[test]
fn allowed_tools_serde_round_trip_preserves_web_search_acl() {
    let known = AiriGenerationKnown {
        allowed_tools: Some(vec![
            "web_search".to_string(),
            "mcp_web_search".to_string(),
        ]),
        ..Default::default()
    };
    let json = serde_json::to_string(&known).unwrap();
    assert_eq!(json, r#"{"allowedTools":["web_search","mcp_web_search"]}"#);
    let fixture: AiriGenerationKnown =
        serde_json::from_str(r#"{"allowedTools":["web_search","mcp_web_search"]}"#).unwrap();
    assert_eq!(
        fixture.allowed_tools,
        Some(vec!["web_search".to_string(), "mcp_web_search".to_string()])
    );
    let back: AiriGenerationKnown = serde_json::from_str(&json).unwrap();
    assert_eq!(known, back);
    assert!(
        back.allowed_tools
            .as_ref()
            .unwrap()
            .contains(&"web_search".to_string())
    );
    assert!(
        back.allowed_tools
            .as_ref()
            .unwrap()
            .contains(&"mcp_web_search".to_string())
    );
}

#[test]
fn chat_status_serializes_in_kebab_case() {
    assert_eq!(
        serde_json::to_string(&ChatStatus::WaitingOnTool).unwrap(),
        "\"waiting-on-tool\""
    );
    assert_eq!(serde_json::to_string(&ChatStatus::Error).unwrap(), "\"error\"");
    assert_eq!(serde_json::to_string(&ChatStatus::Idle).unwrap(), "\"idle\"");
    assert_eq!(
        serde_json::to_string(&ChatStatus::Streaming).unwrap(),
        "\"streaming\""
    );
}
