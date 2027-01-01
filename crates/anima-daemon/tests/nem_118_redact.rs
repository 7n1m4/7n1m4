// SPDX-License-Identifier: MIT
//! Deterministic integration tests for the credential redactor in
//! `crates/anima-daemon/src/redact.rs`.
//!
//! Exercises: API key / Bearer token / nested JSON secret redaction,
//! non-secret preservation, and empty/malformed inputs.

#[path = "../src/redact.rs"]
mod redact;
use redact::redact;

#[test]
fn api_keys_and_bearer_tokens_are_redacted_to_end_of_token() {
    let cases = [
        ("Bearer abc123 def", "*** def"),
        ("Basic dXNlcjpwYXNz end", "*** end"),
        ("sk-ant-api03-AAAA rest", "*** rest"),
        ("sk-AAAABBBB rest", "*** rest"),
        ("ghp_AAAAAAAAAAAA rest", "*** rest"),
        ("gho_AAAAAAAAAAAA rest", "*** rest"),
        ("github_pat_AAAAAAAA rest", "*** rest"),
        ("xoxb-AAAA-BBBB rest", "*** rest"),
        ("xoxp-AAAA-BBBB rest", "*** rest"),
        ("AIzaSyAAAA rest", "*** rest"),
        ("ya29.a0AfH6AAA rest", "*** rest"),
        ("gsk_AAAAAAAAAAAA rest", "*** rest"),
        ("sk-abc+/=~._DEF rest", "*** rest"),
    ];
    for (input, want) in cases {
        assert_eq!(redact(input), want, "input: {input}");
    }
}

#[test]
fn nested_json_secret_values_are_redacted() {
    let cases = [
        ("{\"authToken\":\"secret-value-1\"}", "{***\"}"),
        ("{\"authToken\": \"secret-value-1\"}", "{***\"}"),
        ("{\"AUTHTOKEN\":\"secret\"}", "{***\"}"),
        ("{\"token\":\"secret-value-2\"}", "{***\"}"),
        ("{\"Token\": \"secret-value-2\"}", "{***\"}"),
        ("{\"api_key\":\"secret-value-3\"}", "{***\"}"),
        ("{\"API_KEY\": \"secret-value-3\"}", "{***\"}"),
        ("{\"apiKey\":\"secret-value-4\"}", "{***\"}"),
        ("{\"apiKey\": \"secret-value-4\"}", "{***\"}"),
        ("{\"APIKEY\":\"secret-value-5\"}", "{***\"}"),
    ];
    for (input, want) in cases {
        let out = redact(input);
        assert_eq!(out, want, "input: {input}");
        assert!(
            !out.contains("secret"),
            "credential leaked: {input} -> {out}"
        );
    }
}

#[test]
fn clean_strings_pass_through_byte_identical() {
    let clean = "media: Playing — track title (100%) [café] ✔ 1234";
    assert_eq!(redact(clean), clean);
    assert_eq!(redact(""), "");
    assert_eq!(redact("network: state 70"), "network: state 70");
    // Looks secret-ish but is not a recognized pattern.
    assert_eq!(redact("secret-ish-value"), "secret-ish-value");
    // `disk-` contains `sk-` but is preceded by an alphanumeric — not a match.
    assert_eq!(redact("disk-3 is full"), "disk-3 is full");
    assert_eq!(redact("task-list"), "task-list");
    // `bearerx`, `token` alone, `api-keys` are not recognized patterns.
    assert_eq!(redact("bearerx abc"), "bearerx abc");
    assert_eq!(redact("token abc"), "token abc");
    assert_eq!(redact("api-keys abc"), "api-keys abc");
}

#[test]
fn empty_and_pattern_only_inputs_redact_cleanly() {
    assert_eq!(redact(""), "");
    assert_eq!(redact("sk-"), "***");
    assert_eq!(redact("token="), "***");
    assert_eq!(redact("Bearer "), "***");
    assert_eq!(redact("api_key"), "***");
    assert_eq!(redact("   "), "   ");
}

#[test]
fn malformed_and_boundary_inputs_do_not_leak_or_panic() {
    assert_eq!(redact("\u{0}\u{1f}\u{7f}sk-abc"), "\u{0}\u{1f}\u{7f}***");
    assert_eq!(redact("sk-abc\nnext line"), "***\nnext line");
    assert_eq!(redact("sk-abc\"quoted"), "***\"quoted");
    assert_eq!(redact("sk-abc'quoted"), "***'quoted");
    assert_eq!(redact("sk-abc\\nhidden"), "***\\nhidden");
    // Left boundary: non-alphanumeric before the pattern allows a match.
    assert_eq!(redact("key=sk-abc123 tail"), "key=*** tail");
    assert_eq!(redact("(sk-abc123)"), "(***)");
    // Alphanumeric directly against the pattern: no match at all.
    assert_eq!(redact("xsk-abc rest"), "xsk-abc rest");
    assert_eq!(redact("9sk-abc rest"), "9sk-abc rest");
    assert_eq!(redact("xauthtoken=abc123"), "xauthtoken=abc123");
    // Multi-byte UTF-8 boundary before a pattern is a match (non-alnum).
    assert_eq!(redact("ésk-abc"), "é***");
    // Adjacent secrets are each redacted; surrounding bytes preserved.
    assert_eq!(redact("sk-aaa sk-bbb"), "*** ***");
    assert_eq!(redact("sk-aaa,token=bbb"), "***,***");
    assert_eq!(redact("(sk-aaa)(token=bbb)"), "(***)(***)");
    assert_eq!(
        redact("user said Bearer aaa then sk-ant-bbb123, finally ghp_ccc end"),
        "user said *** then ***, finally *** end"
    );
}

#[test]
fn case_insensitive_matching_preserves_surrounding_bytes() {
    assert_eq!(redact("BEARER abc def"), "*** def");
    assert_eq!(redact("Token=abc def"), "*** def");
    assert_eq!(redact("API_KEY=abc def"), "*** def");
    assert_eq!(redact("SK-ABCdef rest"), "*** rest");
    assert_eq!(redact("GiThUb_PaT_XYZ rest"), "*** rest");
    assert_eq!(redact("XOXB-AAAA rest"), "*** rest");
    assert_eq!(redact("aIzAxyz rest"), "*** rest");
    assert_eq!(redact("bAsIc dXNl rest"), "*** rest");
    assert_eq!(redact("café sk-abc fin"), "café *** fin");
}
