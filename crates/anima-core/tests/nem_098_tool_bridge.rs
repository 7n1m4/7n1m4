// SPDX-License-Identifier: MIT
//! Deterministic integration tests for the public exports of
//! `crates/anima-core/src/tool_bridge.rs`.
//!
//! `#[path]` pulls the real module (with `#[cfg(test)]` items active) into
//! this integration-test crate so we test `tool_bridge.rs` itself, not a copy.

#[path = "../src/tool_bridge.rs"]
mod tool_bridge;

use tool_bridge::parse_bridge_arguments;
use serde_json::json;

#[test]
fn empty_and_blank_arguments_yield_empty_map() {
    assert!(parse_bridge_arguments("").is_empty());
    assert!(parse_bridge_arguments("   \n\t\r ").is_empty());
}

#[test]
fn json_fast_path_decodes_intact_object() {
    let args = parse_bridge_arguments("{\"sql\": \"SELECT 1\"}");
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
fn nested_json_object_values_are_decoded_intact() {
    let args = parse_bridge_arguments(r#"filter={"category": "books", "inStock": true}"#);
    assert_eq!(
        args["filter"],
        json!({"category": "books", "inStock": true})
    );
    assert_eq!(args.len(), 1);
}

#[test]
fn unclosed_quote_truncates_gracefully_to_eof() {
    let args = parse_bridge_arguments("query=\"how to parse json in type");
    assert_eq!(args["query"].as_str(), Some("how to parse json in type"));
    assert_eq!(args.len(), 1);
}
