// SPDX-License-Identifier: MIT
//! Hand-rolled credential redactor. Applied to every digest line before it
//! leaves memory (and by the daemon before anything reaches its audit log).
//!
//! Deliberate copy of the pattern list in `airi-daemon::redact` (P2 lane note:
//! `airi-a11y` stays self-contained; the daemon does not re-export its
//! redactor). Keep the two in sync when adding patterns.
//!
//! Matching rules (spec §F rail 4, hand-rolled, no regex):
//!   * patterns are matched case-insensitively (ASCII);
//!   * a pattern must start at the beginning of the string or right after a
//!     non-alphanumeric byte — this keeps `disk-3` / `task-list` clean while
//!     still catching `sk-...` after a space, quote, slash, `=`, etc.;
//!   * from the end of the matched pattern, the token extends over the
//!     maximal run of credential-token bytes (alphanumerics and `-._~+/=`);
//!     anything else — whitespace, quotes, parens, commas, backslashes, eol —
//!     ends the token;
//!   * the pattern plus that token run is replaced with `***`.
//!     "match to end of token (whitespace/quote/eol)" from the spec falls out
//!     of this; the alphabet rule is a strict superset of those boundaries;
//!   * whatever the token was, it is replaced with `***`;
//!   * a clean string passes through byte-identical (we only ever rewrite
//!     matched spans; every other byte is copied verbatim).
//!
//! Notable consequence (documented honestly): `"api_key"` with no separating
//! value, or a token that ends at a boundary we don't recognize as part of
//! the alphabet, stops at the first whitespace/quote/backslash — matching the
//! spec's "match to end of token (whitespace/quote/eol)".

/// Patterns in longest-first order where one is a prefix of another
/// (`sk-ant-` before `sk-`). The left-boundary rule already handles overlap,
/// but longest-first keeps the intent obvious to a reader.
/// Quoted JSON shapes are matched with their opening quote and colon/space
/// included so the value run is actually redacted — the quote itself is not
/// a token byte, so a bare `"authToken":` pattern would leave `abc` visible.
/// Only a single space after the colon is recognized; tabs/newlines are
/// not (compact JSON is the assumed shape). Matching is case-insensitive,
/// so `"AUTHTOKEN":"…"` and friends are covered by the same patterns.
/// Superset of `crates/anima-daemon/src/redact.rs` plus key-value password
/// patterns (`password`/`passwd` with `=`, `:`, or JSON-quoted shapes so
/// ordinary prose like "Enter your password" and paths like `/etc/passwd`
/// remain untouched). The `patterns_match_daemon_list` test below pins that
/// every daemon pattern stays present.
const PATTERNS: &[&str] = &[
    "sk-ant-",
    "github_pat_",
    "Bearer ",
    "Basic ",
    "\"authToken\":\"",
    "\"authToken\": \"",
    "\"token\":\"",
    "\"token\": \"",
    "\"api_key\":\"",
    "\"api_key\": \"",
    "\"apiKey\":\"",
    "\"apiKey\": \"",
    "\"password\":\"",
    "\"password\": \"",
    "\"passwd\":\"",
    "\"passwd\": \"",
    "password: \"",
    "password: '",
    "password: ",
    "password:\"",
    "password:'",
    "password:",
    "password=\"",
    "password='",
    "password=",
    "passwd: \"",
    "passwd: '",
    "passwd: ",
    "passwd:\"",
    "passwd:'",
    "passwd:",
    "passwd=\"",
    "passwd='",
    "passwd=",
    "authtoken",
    "token=",
    "api_key",
    "apiKey",
    "sk-",
    "ghp_",
    "gho_",
    "xoxb-",
    "xoxp-",
    "AIza",
    "ya29.",
    "gsk_",
];

fn is_boundary_before(bytes: &[u8], at: usize) -> bool {
    if at == 0 {
        return true;
    }
    let prev = bytes[at - 1];
    !prev.is_ascii_alphanumeric()
}

fn match_pattern_at(bytes: &[u8], at: usize) -> Option<usize> {
    for pat in PATTERNS {
        let plen = pat.len();
        if at + plen > bytes.len() {
            continue;
        }
        if !bytes[at..at + plen].eq_ignore_ascii_case(pat.as_bytes()) {
            continue;
        }
        if !is_boundary_before(bytes, at) {
            continue;
        }
        return Some(plen);
    }
    None
}

/// Index just past the end of the token that starts at `from`. The token
/// alphabet is alphanumerics plus `-._~+/=` (what real credential tokens use);
/// every other byte — whitespace, quotes, parens, commas, eol — ends the token.
fn token_end(bytes: &[u8], from: usize) -> usize {
    let mut i = from;
    while i < bytes.len() {
        let b = bytes[i];
        let token_byte = b.is_ascii_alphanumeric()
            || matches!(b, b'-' | b'.' | b'_' | b'~' | b'+' | b'/' | b'=');
        if !token_byte {
            break;
        }
        i += 1;
    }
    i
}

pub fn redact(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if let Some(plen) = match_pattern_at(bytes, i) {
            out.extend_from_slice(b"***");
            i = token_end(bytes, i + plen);
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    // Only matched ASCII spans were replaced with ASCII `***`, so the result
    // is always valid UTF-8. Fall back to the (already validated) input if
    // that invariant is ever broken — never panic on bus paths.
    String::from_utf8(out).unwrap_or_else(|_| input.to_string())
}

#[cfg(test)]
mod tests {
    use super::{redact, PATTERNS};

    /// The 10 patterns copied from `crates/anima-daemon/src/redact.rs` (H2)
    /// must stay in sync with the daemon list. This inline copy IS the
    /// daemon list as of the wave60 copy; if this test fails, diff against
    /// that file and re-copy. A11y must not depend on the daemon crate, so
    /// parity is pinned by value, not by import.
    #[test]
    fn patterns_match_daemon_list() {
        const DAEMON_PATTERNS: &[&str] = &[
            "sk-ant-",
            "github_pat_",
            "Bearer ",
            "Basic ",
            "\"authToken\":\"",
            "\"authToken\": \"",
            "\"token\":\"",
            "\"token\": \"",
            "\"api_key\":\"",
            "\"api_key\": \"",
            "\"apiKey\":\"",
            "\"apiKey\": \"",
            "authtoken",
            "token=",
            "api_key",
            "apiKey",
            "sk-",
            "ghp_",
            "gho_",
            "xoxb-",
            "xoxp-",
            "AIza",
            "ya29.",
            "gsk_",
        ];
        for pat in DAEMON_PATTERNS {
            assert!(
                PATTERNS.contains(pat),
                "missing daemon redaction pattern: {pat:?}"
            );
        }
    }

    #[test]
    fn quoted_credentials_leave_no_value_bytes() {
        let cases = [
            "{\"authToken\":\"secret-value-1\"}",
            "{\"authToken\": \"secret-value-1\"}",
            "{\"token\":\"secret-value-2\"}",
            "{\"token\": \"secret-value-2\"}",
            "{\"api_key\":\"secret-value-3\"}",
            "{\"api_key\": \"secret-value-3\"}",
            "{\"apiKey\":\"secret-value-4\"}",
            "{\"apiKey\": \"secret-value-4\"}",
        ];
        for input in cases {
            let out = redact(input);
            assert!(
                !out.contains("secret"),
                "credential leaked: {input} -> {out}"
            );
        }
    }

    #[test]
    fn token_equals_respects_alphanumeric_boundary() {
        assert_eq!(redact("\"token=abc123\""), "\"***\"");
        assert_eq!(redact("my_authtoken=abc123"), "my_***");
        assert_eq!(redact("xauthtoken=abc123"), "xauthtoken=abc123");
        assert_eq!(redact("authtoken=abc123"), "***");
    }

    #[test]
    fn each_pattern_is_redacted_to_end_of_token() {
        let cases = [
            ("Bearer abc123 def", "*** def"),
            ("Basic dXNlcjpwYXNz end", "*** end"),
            ("token=abc123 rest", "*** rest"),
            ("api_key=abc123 rest", "*** rest"),
            ("api_key rest", "*** rest"),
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
            ("{\"authToken\":\"abc123\"}", "{***\"}"),
            ("{\"authToken\": \"abc123\"}", "{***\"}"),
            ("{\"AUTHTOKEN\":\"abc123\"}", "{***\"}"),
            ("{\"token\":\"abc123\"}", "{***\"}"),
            ("{\"Token\": \"abc123\"}", "{***\"}"),
            ("{\"api_key\":\"abc123\"}", "{***\"}"),
            ("{\"API_KEY\": \"abc123\"}", "{***\"}"),
            ("apiKey=abc123 rest", "*** rest"),
            ("apiKey rest", "*** rest"),
            ("{\"apiKey\":\"abc123\"}", "{***\"}"),
            ("{\"apiKey\": \"abc123\"}", "{***\"}"),
            ("{\"APIKEY\":\"abc123\"}", "{***\"}"),
            ("authtoken=abc123 end", "*** end"),
            ("authToken=abc123 end", "*** end"),
        ];
        for (input, want) in cases {
            assert_eq!(redact(input), want, "input: {input}");
        }
    }

    #[test]
    fn token_ends_at_whitespace_quote_and_eol() {
        assert_eq!(redact("sk-abc\nnext line"), "***\nnext line");
        assert_eq!(redact("sk-abc\"quoted"), "***\"quoted");
        assert_eq!(redact("sk-abc'quoted"), "***'quoted");
        assert_eq!(redact("sk-abc"), "***");
        assert_eq!(redact("sk-abc\tTabbed"), "***\tTabbed");
    }

    #[test]
    fn clean_string_is_byte_identical() {
        let clean = "media: Playing — track title (100%) [café] ✔ 1234";
        assert_eq!(redact(clean), clean);
        assert_eq!(redact(""), "");
        assert_eq!(redact("network: state 70"), "network: state 70");
        // Looks secret-ish but the "token" is not a recognized pattern.
        assert_eq!(redact("secret-ish-value"), "secret-ish-value");
        // `disk-` contains `sk-` but is preceded by an alphanumeric.
        assert_eq!(redact("disk-3 is full"), "disk-3 is full");
        assert_eq!(redact("task-list"), "task-list");
    }

    #[test]
    fn left_boundary_allows_prefix_after_non_alnum() {
        assert_eq!(redact("key=sk-abc123 tail"), "key=*** tail");
        assert_eq!(redact("(sk-abc123)"), "(***)");
        assert_eq!(redact("/sk-abc123"), "/***");
        assert_eq!(redact("\"sk-abc123\""), "\"***\"");
    }

    #[test]
    fn case_insensitive_match_preserves_surrounding_bytes() {
        assert_eq!(redact("BEARER abc def"), "*** def");
        assert_eq!(redact("Token=abc def"), "*** def");
        assert_eq!(redact("API_KEY=abc def"), "*** def");
    }

    #[test]
    fn mixed_string_redacts_every_secret_and_keeps_the_rest() {
        let input = "user said Bearer aaa then sk-ant-bbb123, finally ghp_ccc end";
        assert_eq!(redact(input), "user said *** then ***, finally *** end");
    }

    #[test]
    fn adjacent_secrets_are_each_redacted() {
        assert_eq!(redact("sk-aaa sk-bbb"), "*** ***");
    }

    #[test]
    fn pattern_at_very_start_and_very_end() {
        assert_eq!(redact("sk-abc"), "***");
        assert_eq!(redact("sk-abc "), "*** ");
        assert_eq!(redact("pre sk-abc"), "pre ***");
    }

    #[test]
    fn token_with_backslash_boundary() {
        assert_eq!(redact("sk-abc\\nhidden"), "***\\nhidden");
    }

    #[test]
    fn garbage_bytes_do_not_panic() {
        // Invalid-looking but valid UTF-8; must not panic.
        assert_eq!(redact("\u{0}\u{1f}\u{7f}sk-abc"), "\u{0}\u{1f}\u{7f}***");
    }

    #[test]
    fn multibyte_text_adjacent_to_two_redaction_spans() {
        assert_eq!(redact("café—sk-aaa…ghp_bbb✔"), "café—***…***✔");
    }
}

#[cfg(test)]
mod tdd_w120_tests {
    use super::redact;

    #[test]
    fn bare_pattern_at_eof_without_token_is_replaced() {
        assert_eq!(redact("api_key"), "***");
        assert_eq!(redact("pre api_key"), "pre ***");
        assert_eq!(redact("token="), "***");
        assert_eq!(redact("Bearer "), "***");
        assert_eq!(redact("Basic "), "***");
        assert_eq!(redact("sk-"), "***");
        assert_eq!(redact("authtoken"), "***");
    }

    #[test]
    fn pattern_followed_immediately_by_terminator_has_empty_token() {
        assert_eq!(redact("sk- rest"), "*** rest");
        assert_eq!(redact("token= rest"), "*** rest");
        assert_eq!(redact("api_key: rest"), "***: rest");
        assert_eq!(redact("(api_key)"), "(***)");
    }

    #[test]
    fn token_alphabet_bytes_are_all_consumed() {
        // Every documented token byte: alnum plus - . _ ~ + / =
        assert_eq!(redact("sk-Aa09-._~+/=Zz rest"), "*** rest");
        assert_eq!(redact("Bearer abcDEF012-._~+/= end"), "*** end");
        assert_eq!(redact("token=abc== rest"), "*** rest");
    }

    #[test]
    fn token_stops_at_each_non_token_punctuation() {
        for (input, want) in [
            ("sk-abc,rest", "***,rest"),
            ("sk-abc:rest", "***:rest"),
            ("sk-abc;rest", "***;rest"),
            ("sk-abc]rest", "***]rest"),
            ("sk-abc}rest", "***}rest"),
            ("sk-abc@rest", "***@rest"),
            ("sk-abc#rest", "***#rest"),
            ("sk-abc!rest", "***!rest"),
            ("sk-abc?rest", "***?rest"),
            ("sk-abc&rest", "***&rest"),
        ] {
            assert_eq!(redact(input), want, "input: {input}");
        }
    }

    #[test]
    fn digit_before_pattern_blocks_but_underscore_allows() {
        assert_eq!(redact("9sk-abc123"), "9sk-abc123");
        assert_eq!(redact("9ghp_abc"), "9ghp_abc");
        assert_eq!(redact("_sk-abc123"), "_***");
        assert_eq!(redact("_ghp_abc"), "_***");
        assert_eq!(redact("a9token=abc"), "a9token=abc");
    }

    #[test]
    fn secrets_separated_by_single_terminator_are_each_redacted() {
        assert_eq!(redact("sk-aaa,sk-bbb"), "***,***");
        assert_eq!(redact("ghp_aaa;ghp_bbb"), "***;***");
        assert_eq!(redact("(sk-aa)(sk-bb)"), "(***)(***)");
    }

    #[test]
    fn mixed_case_auth_scheme_and_github_pat() {
        assert_eq!(redact("bAsIc dXNlcg== end"), "*** end");
        assert_eq!(redact("GITHUB_PAT_abc123 end"), "*** end");
        assert_eq!(redact("GitHub_Pat_abc123 end"), "*** end");
    }

    #[test]
    fn redaction_preserves_surrounding_multibyte_and_emoji() {
        assert_eq!(redact("🔑 sk-abc123 🔑"), "🔑 *** 🔑");
        assert_eq!(redact("café sk-aaa✔"), "café ***✔");
        assert_eq!(redact("✔ghp_bbb end"), "✔*** end");
    }

    #[test]
    fn password_and_passwd_key_value_forms_are_redacted() {
        for (input, want) in [
            ("PASSWORD=hunter2", "***"),
            ("password=s3cr3t rest", "*** rest"),
            ("db_password=hunter2 rest", "db_*** rest"),
            ("password=\"hunter2\" rest", "***\" rest"),
            ("password='hunter2' rest", "***' rest"),
            ("password: secret rest", "*** rest"),
            ("password:secret rest", "*** rest"),
            ("password: \"secret\" rest", "***\" rest"),
            ("{\"password\":\"secret-1\"}", "{***\"}"),
            ("{\"password\": \"secret-2\"}", "{***\"}"),
            ("{\"PASSWORD\": \"secret-3\"}", "{***\"}"),
            ("passwd=hunter2 rest", "*** rest"),
            ("passwd=\"hunter2\" rest", "***\" rest"),
            ("passwd: secret rest", "*** rest"),
            ("passwd:secret rest", "*** rest"),
            ("{\"passwd\":\"secret-4\"}", "{***\"}"),
            ("{\"passwd\": \"secret-5\"}", "{***\"}"),
        ] {
            let out = redact(input);
            assert_eq!(out, want, "input: {input}");
            assert!(!out.contains("hunter2"), "secret leaked: {input} -> {out}");
            assert!(!out.contains("secret"), "secret leaked: {input} -> {out}");
            assert!(!out.contains("s3cr3t"), "secret leaked: {input} -> {out}");
        }
    }

    #[test]
    fn ordinary_password_prose_and_paths_are_not_redacted() {
        for clean in [
            "password",
            "Enter your password to continue",
            "forgot password?",
            "mypassword=hunter2",
            "cat /etc/passwd",
        ] {
            assert_eq!(redact(clean), clean, "unexpected redaction of: {clean}");
        }
    }
}

#[cfg(test)]
mod tdd_w120_step2_tests {
    use super::redact;

    #[test]
    fn empty_input_yields_empty_output() {
        assert_eq!(redact(""), "");
    }

    #[test]
    fn pattern_word_alone_without_token() {
        // match_pattern_at matches with zero token bytes after it, so a bare
        // announced pattern collapses to the marker.
        assert_eq!(redact("sk-"), "***");
        assert_eq!(redact("ghp_"), "***");
        assert_eq!(redact("api_key"), "***");
        // Bare prose "password" passes through verbatim, while key-value assignments redact.
        assert_eq!(redact("password"), "password");
        assert_eq!(redact("PASSWORD=hunter2"), "***");
    }

    #[test]
    fn secret_equals_sign_at_end_of_input() {
        assert_eq!(redact("token="), "***");
        assert_eq!(redact("lead token="), "lead ***");
        assert_eq!(redact("token= rest"), "*** rest");
    }

    #[test]
    fn two_secrets_separated_by_dot_space_and_comma() {
        // '.' is inside the token alphabet, so it is consumed by the first
        // token; the following space ends it and the second secret matches.
        assert_eq!(redact("ghp_x. sk-y"), "*** ***");
        assert_eq!(redact("ghp_x,sk-y"), "***,***");
        assert_eq!(redact("sk-a;ghp_b"), "***;***");
    }

    #[test]
    fn uppercase_keyword_in_sentence_form() {
        assert_eq!(
            redact("the BEARER abcdef123 token was shown"),
            "the *** token was shown"
        );
        assert_eq!(
            redact("AUTHORIZATION: Basic dXNlcjpwYXNz end"),
            "AUTHORIZATION: *** end"
        );
    }

    #[test]
    fn newline_and_tab_inside_token_terminate_redaction() {
        assert_eq!(redact("sk-abc\tdef"), "***\tdef");
        assert_eq!(redact("sk-abc\ndef"), "***\ndef");
        assert_eq!(redact("sk-abc\r\ndef"), "***\r\ndef");
    }

    #[test]
    fn alnum_prefix_blocks_but_underscore_and_dash_allow() {
        // is_boundary_before: a preceding ASCII alphanumeric blocks the match.
        assert_eq!(redact("xsk-abcdef"), "xsk-abcdef");
        assert_eq!(redact("ask-abcdef"), "ask-abcdef");
        // '_' and '-' are not alphanumeric, hence valid boundaries.
        assert_eq!(redact("x_sk-abcdef"), "x_***");
        assert_eq!(redact("x-sk-abcdef"), "x-***");
        assert_eq!(redact("-sk-abcdef"), "-***");
    }

    #[test]
    fn very_long_token_is_fully_redacted() {
        let token = "A".repeat(10_000);
        let input = format!("pre sk-{token} post");
        let out = redact(&input);
        assert_eq!(out, "pre *** post");
        assert_eq!(out.len(), 3 + 4 + 5);
    }
}
