// SPDX-License-Identifier: MIT
//! Hand-rolled credential redactor. Applied to every `event` and `detail`
//! string before it reaches the audit log (and nowhere else — the ring buffer
//! stays unredacted in memory only; see the lane note).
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
    use super::redact;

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
    fn token_equals_respects_alphanumeric_boundary() {
        // Quote before `token=` acts as the boundary: the whole thing redacts.
        assert_eq!(redact("\"token=abc123\""), "\"***\"");
        // Underscore is a non-alphanumeric boundary before `authtoken`.
        assert_eq!(redact("my_authtoken=abc123"), "my_***");
        // Alphanumeric directly against the pattern: not a match, at all.
        assert_eq!(redact("xauthtoken=abc123"), "xauthtoken=abc123");
        assert_eq!(redact("authtoken=abc123"), "***");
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
    fn sk_key_and_api_key_are_redacted() {
        // Regression for F4: a sk- key and a bare apiKey value (no recognizable
        // prefix) must both disappear, matching the api_key handling.
        let input = "media: sk-ant-abc123 and apiKey=supersecretvalue123";
        let out = redact(input);
        assert!(!out.contains("sk-ant-abc123"), "sk key leaked: {out}");
        assert!(
            !out.contains("supersecretvalue123"),
            "apiKey value leaked: {out}"
        );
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
    fn punctuation_adjacent_secrets_are_each_redacted() {
        assert_eq!(redact("sk-aaa,token=bbb"), "***,***");
        assert_eq!(redact("sk-aaa;ghp_bbb"), "***;***");
        assert_eq!(redact("(sk-aaa)(token=bbb)"), "(***)(***)");
    }

    #[test]
    fn garbage_bytes_do_not_panic() {
        // Invalid-looking but valid UTF-8; must not panic.
        assert_eq!(redact("\u{0}\u{1f}\u{7f}sk-abc"), "\u{0}\u{1f}\u{7f}***");
    }
}

#[cfg(test)]
mod tdd_w063_tests {
    use super::{is_boundary_before, match_pattern_at, redact, token_end};

    #[test]
    fn empty_and_pattern_only_inputs() {
        assert_eq!(redact(""), "");
        assert_eq!(redact("sk-"), "***");
        assert_eq!(redact("token="), "***");
        assert_eq!(redact("Bearer "), "***");
        assert_eq!(redact("api_key"), "***");
    }

    #[test]
    fn case_insensitive_variants_redact() {
        assert_eq!(redact("SK-ABCdef rest"), "*** rest");
        assert_eq!(redact("GiThUb_PaT_XYZ rest"), "*** rest");
        assert_eq!(redact("XOXB-AAAA rest"), "*** rest");
        assert_eq!(redact("aIzAxyz rest"), "*** rest");
        assert_eq!(redact("bAsIc dXNl rest"), "*** rest");
    }

    #[test]
    fn left_boundary_edges() {
        assert_eq!(redact("xsk-abc rest"), "xsk-abc rest");
        assert_eq!(redact("9sk-abc rest"), "9sk-abc rest");
        assert_eq!(redact("_sk-abc"), "_***");
        assert_eq!(redact(".sk-abc"), ".***");
        assert_eq!(redact("-sk-abc"), "-***");
        assert_eq!(redact("ésk-abc"), "é***");
        assert_eq!(redact("my-token=abc end"), "my-*** end");
    }

    #[test]
    fn token_end_consumes_full_token_alphabet() {
        assert_eq!(redact("sk-abc+/=~._DEF rest"), "*** rest");
        assert_eq!(redact("sk-abc:def"), "***:def");
        assert_eq!(redact("sk-abc!def"), "***!def");
        assert_eq!(
            redact("sk-abc(def)"),
            "*** (def)".replace(" (", "(").as_str()
        );
        assert_eq!(token_end(b"abc:/def", 0), 3);
        assert_eq!(token_end(b"+/=~._-x", 0), 8);
        assert_eq!(token_end(b"abc", 3), 3);
        assert_eq!(token_end(b"a b", 0), 1);
    }

    #[test]
    fn boundary_and_match_helpers() {
        assert!(is_boundary_before(b"ab", 0));
        assert!(!is_boundary_before(b"ab", 1));
        assert!(is_boundary_before(b"-a", 1));
        assert!(!is_boundary_before(b"9a", 1));
        assert_eq!(match_pattern_at(b"sk-ant-foo", 0), Some(7));
        assert_eq!(match_pattern_at(b"SK-foo", 0), Some(3));
        assert_eq!(match_pattern_at(b"xsk-foo", 1), None);
        assert_eq!(match_pattern_at(b"hi", 5), None);
        assert_eq!(match_pattern_at(b"Bearer abc", 0), Some(7));
    }

    #[test]
    fn non_secret_passthrough_and_embedded() {
        assert_eq!(redact("bearerx abc"), "bearerx abc");
        assert_eq!(redact("token abc"), "token abc");
        assert_eq!(redact("api-keys abc"), "api-keys abc");
        assert_eq!(redact("prefix Bearer abc+/def,ghi"), "prefix ***,ghi");
        assert_eq!(redact("café sk-abc fin"), "café *** fin");
        assert_eq!(redact("sk-aaa sk-aaa sk-aaa"), "*** *** ***");
    }
}
