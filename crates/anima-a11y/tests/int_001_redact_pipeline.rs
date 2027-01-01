//! Deterministic integration tests for `anima_a11y::redact`.
//! Exercised via the public API; no live D-Bus, no #[allow], no dbg!.

use anima_a11y::redact::redact;

#[test]
fn password_secret_and_api_key_patterns_are_redacted() {
    let cases = [
        ("password=hunter2 rest", "*** rest"),
        ("PASSWORD=s3cr3t rest", "*** rest"),
        ("passwd=hunter2 rest", "*** rest"),
        ("PASSWD=s3cr3t rest", "*** rest"),
        ("api_key=abc123 rest", "*** rest"),
        ("API_KEY=abc123 rest", "*** rest"),
        ("apiKey=abc123 rest", "*** rest"),
        ("APIKEY=abc123 rest", "*** rest"),
        ("token=abc123 rest", "*** rest"),
        ("TOKEN=abc123 rest", "*** rest"),
        ("sk-ant-api03-AAAA rest", "*** rest"),
        ("sk-AAAABBBB rest", "*** rest"),
        ("ghp_AAAAAAAAAAAA rest", "*** rest"),
        ("xoxb-AAAA-BBBB rest", "*** rest"),
        ("AIzaSyAAAA rest", "*** rest"),
        ("ya29.a0AfH6AAA rest", "*** rest"),
        ("gsk_AAAAAAAAAAAA rest", "*** rest"),
    ];
    for (input, want) in cases {
        let out = redact(input);
        assert_eq!(out, want, "input: {input:?}");
        assert!(
            !out.contains("hunter2"),
            "secret leaked: {input:?} -> {out:?}"
        );
        assert!(
            !out.contains("s3cr3t"),
            "secret leaked: {input:?} -> {out:?}"
        );
        assert!(
            !out.contains("abc123"),
            "secret leaked: {input:?} -> {out:?}"
        );
    }
}

#[test]
fn quoted_json_credential_shapes_leave_no_value_bytes() {
    let cases = [
        "{\"authToken\":\"secret-value-1\"}",
        "{\"authToken\": \"secret-value-1\"}",
        "{\"token\":\"secret-value-2\"}",
        "{\"api_key\":\"secret-value-3\"}",
        "{\"apiKey\":\"secret-value-4\"}",
        "{\"password\":\"secret-5\"}",
        "{\"passwd\":\"secret-6\"}",
    ];
    for input in cases {
        let out = redact(input);
        assert!(
            !out.contains("secret"),
            "credential leaked: {input:?} -> {out:?}"
        );
        assert!(!out.contains("value"), "value leaked: {input:?} -> {out:?}");
    }
}

#[test]
fn bearer_and_basic_auth_schemes_are_redacted() {
    assert_eq!(redact("Bearer abc123 def"), "*** def");
    assert_eq!(redact("BEARER abc def"), "*** def");
    assert_eq!(redact("Basic dXNlcjpwYXNz end"), "*** end");
    assert_eq!(redact("bAsIc dXNlcg== end"), "*** end");
}

#[test]
fn unicode_and_multibyte_boundaries_are_preserved_around_redacted_spans() {
    assert_eq!(redact("café—sk-aaa…ghp_bbb✔"), "café—***…***✔");
    assert_eq!(redact("🔑 sk-abc123 🔑"), "🔑 *** 🔑");
    assert_eq!(redact("café sk-aaa✔"), "café ***✔");
    assert_eq!(redact("✔ghp_bbb end"), "✔*** end");
    // A non-ASCII byte is not ASCII-alphanumeric, so it is a valid left
    // boundary: `sk-` after `語` matches.
    assert_eq!(redact("日本語sk-abc123"), "日本語***");
    assert_eq!(redact("日本語 sk-abc123"), "日本語 ***");
}

#[test]
fn empty_and_clean_strings_pass_through_byte_identical() {
    assert_eq!(redact(""), "");
    assert_eq!(
        redact("media: Playing — track title (100%) [café] ✔ 1234"),
        "media: Playing — track title (100%) [café] ✔ 1234"
    );
    assert_eq!(redact("network: state 70"), "network: state 70");
    assert_eq!(redact("disk-3 is full"), "disk-3 is full");
    assert_eq!(redact("task-list"), "task-list");
    assert_eq!(
        redact("Enter your password to continue"),
        "Enter your password to continue"
    );
    assert_eq!(redact("cat /etc/passwd"), "cat /etc/passwd");
    assert_eq!(redact("mypassword=hunter2"), "mypassword=hunter2");
}

#[test]
fn overlapping_and_prefix_patterns_redact_once() {
    // `sk-ant-` is a prefix-of-`sk-` relationship covered by longest-first;
    // the left-boundary rule handles overlap, and only one `***` is emitted.
    assert_eq!(redact("sk-ant-api03-AAAA rest"), "*** rest");
    assert_eq!(redact("sk-AAAABBBB rest"), "*** rest");
    assert_eq!(redact("sk-ant-api03-AAAA sk-AAAABBBB"), "*** ***");
    assert_eq!(redact("github_pat_AAAAAAAA rest"), "*** rest");
    assert_eq!(redact("GITHUB_PAT_abc123 end"), "*** end");
    assert_eq!(redact("GitHub_Pat_abc123 end"), "*** end");
}

#[test]
fn idempotent_redaction_is_stable_across_repeated_application() {
    let inputs = [
        "user said Bearer aaa then sk-ant-bbb123, finally ghp_ccc end",
        "{\"authToken\":\"secret-value-1\"}",
        "password=s3cr3t rest",
        "sk-AAAABBBB rest",
        "media: Playing — track title (100%) [café] ✔ 1234",
        "cat /etc/passwd",
        "",
    ];
    for input in inputs {
        let once = redact(input);
        let twice = redact(&once);
        let thrice = redact(&twice);
        assert_eq!(once, twice, "idempotency failed (once vs twice): {input:?}");
        assert_eq!(
            twice, thrice,
            "idempotency failed (twice vs thrice): {input:?}"
        );
    }
}

#[test]
fn token_alphabet_and_terminator_boundaries_are_respected() {
    assert_eq!(redact("sk-Aa09-._~+/=Zz rest"), "*** rest");
    assert_eq!(redact("Bearer abcDEF012-._~+/= end"), "*** end");
    assert_eq!(redact("token=abc== rest"), "*** rest");
    assert_eq!(redact("sk-abc,rest"), "***,rest");
    assert_eq!(redact("sk-abc:rest"), "***:rest");
    assert_eq!(redact("sk-abc;rest"), "***;rest");
    assert_eq!(redact("sk-abc@rest"), "***@rest");
    assert_eq!(redact("sk-abc\\nhidden"), "***\\nhidden");
    assert_eq!(redact("sk-abc\tTabbed"), "***\tTabbed");
    assert_eq!(redact("sk-abc\ndef"), "***\ndef");
    assert_eq!(redact("sk-abc\r\ndef"), "***\r\ndef");
}

#[test]
fn left_boundary_blocks_alnum_prefix_but_allows_non_alnum() {
    assert_eq!(redact("disk-3 is full"), "disk-3 is full");
    assert_eq!(redact("xsk-abcdef"), "xsk-abcdef");
    assert_eq!(redact("_sk-abcdef"), "_***");
    assert_eq!(redact("x-sk-abcdef"), "x-***");
    assert_eq!(redact("-sk-abcdef"), "-***");
    assert_eq!(redact("key=sk-abc123 tail"), "key=*** tail");
    assert_eq!(redact("(sk-abc123)"), "(***)");
    assert_eq!(redact("/sk-abc123"), "/***");
    assert_eq!(redact("\"sk-abc123\""), "\"***\"");
}

#[test]
fn adjacent_and_adjacent_punctuation_secrets_each_redacted() {
    assert_eq!(redact("sk-aaa sk-bbb"), "*** ***");
    assert_eq!(redact("sk-aaa,sk-bbb"), "***,***");
    assert_eq!(redact("ghp_aaa;ghp_bbb"), "***;***");
    assert_eq!(redact("(sk-aa)(sk-bb)"), "(***)(***)");
    assert_eq!(redact("ghp_x. sk-y"), "*** ***");
}

#[test]
fn bare_pattern_at_end_of_input_collapses_to_marker() {
    assert_eq!(redact("api_key"), "***");
    assert_eq!(redact("pre api_key"), "pre ***");
    assert_eq!(redact("token="), "***");
    assert_eq!(redact("lead token="), "lead ***");
    assert_eq!(redact("Bearer "), "***");
    assert_eq!(redact("Basic "), "***");
    assert_eq!(redact("sk-"), "***");
    assert_eq!(redact("authtoken"), "***");
}
