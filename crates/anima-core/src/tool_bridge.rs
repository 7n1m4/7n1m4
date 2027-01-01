// SPDX-License-Identifier: MIT
//! Pure parsing seams ported from the TypeScript `tool-bridge` module.
//!
//! Deliberately no tool registry, daemon verb, wire type, IPC, SSE, or
//! MCP/ACP caller: this module only decodes key/value argument strings.

#[cfg(test)]
use serde_json::{Map, Value};

#[cfg(test)]
fn is_ascii_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

#[cfg(test)]
fn is_key_char(c: char) -> bool {
    is_ascii_word(c) || c == '-'
}

/// The JavaScript `\s` character class (used by the ported regexes).
#[cfg(test)]
fn is_js_space(c: char) -> bool {
    matches!(
        c,
        ' ' | '\t' | '\n' | '\r' | '\u{000b}' | '\u{000c}' | '\u{00a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

#[cfg(test)]
fn skip_js_space(s: &str, mut i: usize) -> usize {
    while i < s.len() {
        let c = s[i..].chars().next().expect("char boundary");
        if is_js_space(c) {
            i += c.len_utf8();
        } else {
            break;
        }
    }
    i
}

/// Consume one or more `[\w-]` chars (JS `\w` is ASCII-only here).
#[cfg(test)]
fn take_key(s: &str, mut i: usize) -> Option<(String, usize)> {
    let start = i;
    while i < s.len() {
        let c = s[i..].chars().next().expect("char boundary");
        if is_key_char(c) {
            i += c.len_utf8();
        } else {
            break;
        }
    }
    if i == start {
        None
    } else {
        Some((s[start..i].to_string(), i))
    }
}

/// Content and end offset of a `(?:"([^"]*)(?:"|$)|'([^']*)(?:'|$))` capture.
#[cfg(test)]
fn quoted_content(s: &str, quote_at: usize, quote: char) -> (&str, usize) {
    let content_start = quote_at + 1;
    let mut p = content_start;
    while p < s.len() {
        let c = s[p..].chars().next().expect("char boundary");
        if c == quote {
            return (&s[content_start..p], p + 1);
        }
        p += c.len_utf8();
    }
    (&s[content_start..], s.len())
}

#[cfg(test)]
fn parse_complex(raw: &str) -> Value {
    let sanitized = raw.replace('\'', "\"");
    let trimmed = sanitized.trim();
    let mut to_parse = trimmed.to_string();
    if to_parse.starts_with('{') && !to_parse.ends_with('}') {
        to_parse.push('}');
    }
    if to_parse.starts_with('[') && !to_parse.ends_with(']') {
        to_parse.push(']');
    }
    serde_json::from_str::<Value>(&to_parse).unwrap_or_else(|_| Value::String(raw.to_string()))
}

#[cfg(test)]
struct KvMatch {
    end: usize,
    key: String,
    value: Value,
}

/// Next match of the key/value regex at or after byte offset `from`.
#[cfg(test)]
fn next_kv(input: &str, from: usize) -> Option<KvMatch> {
    let bytes = input.as_bytes();
    for (offset, _) in input[from..].char_indices() {
        let start = from + offset;
        let mut p;
        if start == 0 {
            // The `^` alternative of `(?:^|[, \n\t]+)`.
            p = 0;
        } else {
            if !matches!(bytes[start], b',' | b' ' | b'\n' | b'\t') {
                continue;
            }
            p = start;
            while p < bytes.len() && matches!(bytes[p], b',' | b' ' | b'\n' | b'\t') {
                p += 1;
            }
        }

        let Some((key, after_key)) = take_key(input, p) else {
            continue;
        };
        p = skip_js_space(input, after_key);
        if !input[p..].starts_with(':') && !input[p..].starts_with('=') {
            continue;
        }
        p += 1;
        p = skip_js_space(input, p);

        if input[p..].starts_with('"') {
            let (content, end) = quoted_content(input, p, '"');
            return Some(KvMatch {
                end,
                key,
                value: Value::String(content.to_string()),
            });
        }
        if input[p..].starts_with('\'') {
            let (content, end) = quoted_content(input, p, '\'');
            return Some(KvMatch {
                end,
                key,
                value: Value::String(content.to_string()),
            });
        }

        let mut q = p;
        while q < bytes.len() && bytes[q].is_ascii_digit() {
            q += 1;
        }
        if q > p {
            let mut end = q;
            if bytes.get(q) == Some(&b'.') {
                let mut r = q + 1;
                while r < bytes.len() && bytes[r].is_ascii_digit() {
                    r += 1;
                }
                if r > q + 1 {
                    end = r;
                }
            }
            let number = input[p..end].parse::<f64>().unwrap_or(0.0);
            return Some(KvMatch {
                end,
                key,
                value: Value::from(number),
            });
        }

        if input[p..].starts_with("true") {
            return Some(KvMatch {
                end: p + 4,
                key,
                value: Value::Bool(true),
            });
        }
        if input[p..].starts_with("false") {
            return Some(KvMatch {
                end: p + 5,
                key,
                value: Value::Bool(false),
            });
        }

        if input[p..].starts_with('{') || input[p..].starts_with('[') {
            let mut end = p + 1;
            while end < bytes.len() && bytes[end] != b'\n' {
                end += 1;
            }
            return Some(KvMatch {
                end,
                key,
                value: parse_complex(&input[p..end]),
            });
        }
    }
    None
}

/// Equivalent of `.replace(/(\w+):/g, '"$1":')`.
#[cfg(test)]
fn quote_word_keys(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < bytes.len() {
        if is_ascii_word(bytes[i] as char) {
            let start = i;
            while i < bytes.len() && is_ascii_word(bytes[i] as char) {
                i += 1;
            }
            let run = &s[start..i];
            if bytes.get(i) == Some(&b':') {
                out.push('"');
                out.push_str(run);
                out.push_str("\":");
                i += 1;
            } else {
                out.push_str(run);
            }
        } else {
            let c = s[i..].chars().next().expect("char boundary");
            out.push(c);
            i += c.len_utf8();
        }
    }
    out
}

#[cfg(test)]
fn object_literal_fallback(arguments_text: &str, args: &mut Map<String, Value>) {
    let trimmed = arguments_text.trim();
    let inner = trimmed.strip_prefix('{').unwrap_or(trimmed);
    let inner = inner.strip_suffix('}').unwrap_or(inner);
    let cleaned = quote_word_keys(inner).replace('\'', "\"");
    let wrapped = format!("{{{cleaned}}}");
    if let Ok(Value::Object(parsed)) = serde_json::from_str::<Value>(&wrapped) {
        for (k, v) in parsed {
            args.insert(k, v);
        }
    }
}

/// Decode JSON objects intact before trying loose key/value and object literals.
#[cfg(test)]
pub fn parse_bridge_arguments(arguments_text: &str) -> Map<String, Value> {
    if arguments_text.trim_start().starts_with('{') {
        if let Ok(args) = serde_json::from_str(arguments_text) {
            return args;
        }
    }
    let mut args = Map::new();
    let mut from = 0;
    while let Some(m) = next_kv(arguments_text, from) {
        args.insert(m.key, m.value);
        from = m.end;
    }
    if args.is_empty() {
        object_literal_fallback(arguments_text, &mut args);
    }
    args
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn json_tag_arguments_decode_via_bridge_arguments() {
        let arguments_text = "{\"sql\": \"SELECT 1\"}";
        assert_eq!(
            Value::Object(parse_bridge_arguments(arguments_text)),
            json!({"sql": "SELECT 1"})
        );
    }

    #[test]
    fn parses_key_value_pairs_with_double_and_single_quotes() {
        let args = parse_bridge_arguments("name=\"Alice\", nickname='Ally'");
        assert_eq!(
            Value::Object(args),
            json!({"name": "Alice", "nickname": "Ally"})
        );
    }

    #[test]
    fn preserves_assignments_inside_json_strings_and_nested_values() {
        let args = json!({"sql": "SELECT * WHERE id=1", "params": [{"id": 1}]});
        assert_eq!(
            Value::Object(parse_bridge_arguments(&args.to_string())),
            args
        );
    }

    #[test]
    fn parses_numeric_and_boolean_arguments() {
        let args = parse_bridge_arguments("count=5, price=19.99, available=true, archived=false");
        assert_eq!(args["count"].as_f64(), Some(5.0));
        assert_eq!(args["price"].as_f64(), Some(19.99));
        assert_eq!(args["available"].as_bool(), Some(true));
        assert_eq!(args["archived"].as_bool(), Some(false));
    }

    #[test]
    fn parses_nested_json_object_arguments() {
        let args = parse_bridge_arguments(r#"filter={"category": "books", "inStock": true}"#);
        assert_eq!(
            Value::Object(args),
            json!({"filter": {"category": "books", "inStock": true}})
        );
    }

    #[test]
    fn handles_unclosed_quote_truncation_gracefully() {
        let args = parse_bridge_arguments("query=\"how to parse json in type");
        assert_eq!(args["query"].as_str(), Some("how to parse json in type"));
    }

    #[test]
    fn falls_back_to_json_object_parser_for_object_literal_arguments() {
        let args = parse_bridge_arguments(r#"{ query: "test query", limit: 10 }"#);
        assert_eq!(
            Value::Object(args),
            json!({"query": "test query", "limit": 10.0})
        );
    }

    #[test]
    fn fragmented_escaped_braces_in_arguments() {
        let args = parse_bridge_arguments(r#"{"payload": "before \" } after"}"#);
        assert_eq!(Value::Object(args), json!({"payload": "before \" } after"}));
    }

    #[test]
    fn returns_empty_object_when_arguments_cannot_be_parsed_or_are_empty() {
        assert!(parse_bridge_arguments("").is_empty());
        assert!(parse_bridge_arguments("   ").is_empty());
    }
}

#[cfg(test)]
mod tdd_w085_tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn colon_separator_spaced_equals_and_newline_tab_separators() {
        let args = parse_bridge_arguments("name: \"Alice\",\ncount = 5,\tavailable:true");
        assert_eq!(args["name"].as_str(), Some("Alice"));
        assert_eq!(args["count"].as_f64(), Some(5.0));
        assert_eq!(args["available"].as_bool(), Some(true));
        assert_eq!(args.len(), 3);
    }

    #[test]
    fn hyphen_and_underscore_keys_and_duplicate_last_wins() {
        let args = parse_bridge_arguments("user-id=42, field_1='x', user-id=43");
        assert_eq!(args["user-id"].as_f64(), Some(43.0));
        assert_eq!(args["field_1"].as_str(), Some("x"));
        assert_eq!(args.len(), 2);
    }

    #[test]
    fn array_and_single_quoted_complex_values_via_parse_complex() {
        assert_eq!(
            parse_bridge_arguments("tags=['a', 'b']")["tags"],
            json!(["a", "b"])
        );
        assert_eq!(
            parse_bridge_arguments("ids=[1, 2, 3]")["ids"],
            json!([1, 2, 3])
        );
        // A lone complex value is consumed to end-of-line, so a trailing
        // pair after it parses as a raw string fallback in parse_complex.
        let args = parse_bridge_arguments("tags=['a', 'b'], ids=[1, 2, 3]");
        assert_eq!(args["tags"], Value::String("['a', 'b'], ids=[1, 2, 3]".to_string()));
        assert!(!args.contains_key("ids"));
    }

    #[test]
    fn unclosed_object_and_array_values_are_completed() {
        let args = parse_bridge_arguments("filter={\"category\": \"books\"\nids=[1, 2, 3");
        assert_eq!(args["filter"], json!({"category": "books"}));
        assert_eq!(args["ids"], json!([1, 2, 3]));
    }

    #[test]
    fn quoted_values_preserve_commas_equals_unicode_and_empty() {
        let args = parse_bridge_arguments("sql=\"WHERE a=1, b=2\", name=\"José\", empty=\"\"");
        assert_eq!(args["sql"].as_str(), Some("WHERE a=1, b=2"));
        assert_eq!(args["name"].as_str(), Some("José"));
        assert_eq!(args["empty"].as_str(), Some(""));
    }

    #[test]
    fn empty_and_unparseable_inputs_return_empty_object() {
        for input in ["", "   \n\t\r ", "{}", "{ }", "[]", "{invalid}", "hello world", "===="] {
            assert!(
                parse_bridge_arguments(input).is_empty(),
                "expected empty object for {input:?}"
            );
        }
    }

    #[test]
    fn leading_whitespace_json_fast_path_preserves_types_and_nesting() {
        let args = parse_bridge_arguments("  \n {\"count\": 3, \"nested\": {\"ok\": true}}");
        assert_eq!(
            Value::Object(args),
            json!({"count": 3, "nested": {"ok": true}})
        );
    }

    #[test]
    fn unclosed_single_quoted_value_runs_to_eof() {
        let args = parse_bridge_arguments("nickname='Ally");
        assert_eq!(args["nickname"].as_str(), Some("Ally"));
        assert_eq!(args.len(), 1);
    }
}
