// SPDX-License-Identifier: MIT

use std::borrow::Cow;

use anima_runtime::display::{balance_chat_code_fences, message_preview, strip_markers};
use anima_runtime::events::CueParser;

const DISPLAY_UTF16_LIMIT: usize = 256 * 1024;
const TRUNCATION_MARKER: &str = "\n\n… (truncated)";

#[test]
fn marker_table_preserves_exact_normalized_legacy_and_unclosed_text() {
    let cases = [
        ("empty marker input stays empty", "", ""),
        ("whitespace-only CRLF text stays exact", " \r\n ", " \r\n "),
        (
            "normalized alternative closer preserves Unicode surroundings",
            "雪<|ACT:{\"emotion\":\"happy\"}|}a<|ACTOR:hero_1|}😀",
            "雪a😀",
        ),
        (
            "punctuation and line breaks around ACT and ACTOR",
            "Hello<|ACT|>, world<|ACTOR|>\nnext line",
            "Hello, world\nnext line",
        ),
        (
            "multiline non-acting block",
            "a<|thinking\nacross lines|>b",
            "ab",
        ),
        (
            "normalized marker between Unicode words",
            "雪<|ACTOR\ndescends\n|>café",
            "雪café",
        ),
        (
            "legacy marker span closed by a later normalized marker",
            "a<|ACT>b<|LLM:x|>c",
            "ac",
        ),
        (
            "closed marker stops at the first pipe-close",
            "x<|a<|b|>c|>y",
            "xc|>y",
        ),
        (
            "adjacent markers preserve surrounding whitespace",
            "a <|ACT|> <|DELAY 500>\tb",
            "a  \tb",
        ),
        (
            "mixed ACT, ACTOR, DELAY, and JSON STICKER markers leave literal text",
            "Hi<|ACTOR:hero_1|><|act {\"emotion\":{\"name\":\"HAPPY\"}}|><|DELAY:0.5|><|STICKER:{\"id\":\"spark\"}|>bye",
            "Hibye",
        ),
        (
            "legacy body markers and whitespace remain exact",
            "a<|ACTOR name>b <|DELAY 500> c",
            "ab  c",
        ),
        ("bare legacy action", "a<|ACT>b", "ab"),
        ("legacy actor name", "a<|ACTOR name>b", "ab"),
        ("legacy delay", "a<|DELAY 500>b", "ab"),
        ("bare legacy sticker", "a<|STICKER>b", "ab"),
        ("custom legacy LLM marker", "a<|LLM_custom:x-y>b", "ab"),
        ("lowercase legacy action", "x<|act>y", "xy"),
        (
            "malformed but closed ACTOR marker is removed",
            "a<|ACTOR:bad/id|>b",
            "ab",
        ),
        (
            "unterminated ACT marker remains visible",
            "a<|ACT:emotion=happy",
            "a<|ACT:emotion=happy",
        ),
        (
            "legacy prefixes strip while incomplete or unrelated families remain",
            "a<|ACTIVITY>b<|ACTORS>c<|llm_>d<|llm b>e<|THINKING>f",
            "abc<|llm_>d<|llm b>e<|THINKING>f",
        ),
        (
            "unclosed marker inside code remains literal",
            "```rust\n`<|not a closed marker`\n```",
            "```rust\n`<|not a closed marker`\n```",
        ),
        (
            "multiline legacy JSON marker",
            "a<|ACT: {\n  \"emotion\": \"sad\"\n}>b",
            "ab",
        ),
        (
            "unknown plain marker and unclosed Unicode marker",
            "<|NOT_A_MARKER> café <|ACTOR\n雪 descends — naïve façade",
            "<|NOT_A_MARKER> café <|ACTOR\n雪 descends — naïve façade",
        ),
        (
            "HTML, comparisons and both spaces before an unknown marker",
            "Hi <b>there</b>!\nA < B > C  <|NOT_A_MARKER> stays.",
            "Hi <b>there</b>!\nA < B > C  <|NOT_A_MARKER> stays.",
        ),
        (
            "unterminated actor preserves all following Unicode prose",
            "café <|ACTOR\n雪 descends — naïve façade",
            "café <|ACTOR\n雪 descends — naïve façade",
        ),
        (
            "closed ACT marker keeps both surrounding spaces",
            "a <|ACT|> b",
            "a  b",
        ),
        (
            "malformed JSON with a normalized closer still strips",
            "<|ACT:{\"broken\": json|>",
            "",
        ),
        (
            "all supported alternative closers preserve the literal Unicode turn",
            "雪<|ACT:{\"emotion\":\"happy\"}|}a<|ACT \"motion\":\"wave\">b<|ACTOR:hero_1|}c<|DELAY:0.5|}d<|STICKER:{\"id\":\"x\"}|}😀",
            "雪abcd😀",
        ),
    ];

    for (index, (name, input, expected)) in cases.into_iter().enumerate() {
        assert_eq!(
            strip_markers(input).as_ref(),
            expected,
            "marker case {index} ({name})",
        );
    }
}

#[test]
fn quoted_marker_terminators_do_not_expose_metadata_or_swallow_following_prose() {
    let raw = concat!(
        r#"雪<|ACT:{"note":"x > HIDDEN","motion":"wave"}|>! "#,
        r#"<|STICKER:{"id":"a\"|>b|}c"}>Hello, "#,
        r#"<|ACT:note='quoted |> text'|}there. <|tool:{"arg":"|>"}|>Done."#,
    );
    assert_eq!(strip_markers(raw), "雪! Hello, there. Done.");
    assert_eq!(
        message_preview(strip_markers(raw)),
        "雪! Hello, there. Done."
    );
    let prefix = r#"before <|ACT:{"note":"quoted > HIDDEN""#;
    assert_eq!(strip_markers(prefix), prefix);
}

#[test]
fn unchanged_display_policies_borrow_the_input_and_changed_text_is_owned() {
    let plain = "prose with `inline` code and no markers";
    assert!(matches!(strip_markers(plain), Cow::Borrowed(text) if text == plain));
    assert!(matches!(balance_chat_code_fences(plain), Cow::Borrowed(text) if text == plain));
    assert!(matches!(strip_markers("a<|ACT:sad|>b"), Cow::Owned(text) if text == "ab"));
    assert!(
        matches!(balance_chat_code_fences("```rust\ncode"), Cow::Owned(text) if text == "```rust\n```\ncode")
    );
}

#[test]
fn short_literal_operators_do_not_hide_text_before_the_next_display_marker() {
    let raw = "left <|> right <|} 雪<|ACT:motion=wave|>!<||>end<||}";
    assert_eq!(
        message_preview(strip_markers(raw)),
        "left <|> right <|} 雪!end"
    );
}

#[test]
fn message_preview_combines_display_policies_without_rewriting_the_turn() {
    let raw = String::from(
        "雪<|ACT:emotion=\"happy\"|> café<|DELAY 500>\n<|ACTOR\n未完了\n~~~rust\nprint(\"A\");",
    );

    assert_eq!(
        message_preview(strip_markers(&raw)),
        "雪 café\n<|ACTOR\n未完了\n~~~rust\n~~~\nprint(\"A\");",
    );

    let cues = CueParser::default().feed(&raw, true);
    assert_eq!(cues.len(), 1);
    assert_eq!(cues[0].tag, "happy");
}

#[test]
fn streamed_turn_prefixes_have_independently_specified_display_text() {
    let chunks = [
        ("雪", "雪"),
        ("<|ACT:emotion=\"ha", "雪<|ACT:emotion=\"ha"),
        ("ppy\"|}", "雪"),
        (" before\n``", "雪 before\n``"),
        ("`rust", "雪 before\n```rust\n```\nrust"),
        ("\nbody", "雪 before\n```rust\n```\nbody"),
        ("\n``", "雪 before\n```rust\n```\nbody\n``"),
        ("`\nafter", "雪 before\n```rust\nbody\n```\nafter"),
    ];
    let mut raw = String::new();
    for (index, (chunk, expected)) in chunks.into_iter().enumerate() {
        raw.push_str(chunk);
        assert_eq!(
            message_preview(strip_markers(&raw)),
            expected,
            "stream prefix {index}"
        );
    }
}

#[test]
fn mixed_fence_stream_has_exact_intermediate_previews_at_each_chunk_boundary() {
    let raw = "before\n```dart\ncode\nmid\n~~~\nmore\nafter";
    // Indexed by the length of the received ASCII prefix. The language is
    // visible as prose only until the first nonblank body character arrives.
    let snapshots = [
        "",
        "b",
        "be",
        "bef",
        "befo",
        "befor",
        "before",
        "before\n",
        "before\n`",
        "before\n``",
        "before\n```\n```",
        "before\n```d\n```\nd",
        "before\n```da\n```\nda",
        "before\n```dar\n```\ndar",
        "before\n```dart\n```\ndart",
        "before\n```dart\n```\ndart\n",
        "before\n```dart\n```\nc",
        "before\n```dart\n```\nco",
        "before\n```dart\n```\ncod",
        "before\n```dart\n```\ncode",
        "before\n```dart\n```\ncode\n",
        "before\n```dart\n```\ncode\nm",
        "before\n```dart\n```\ncode\nmi",
        "before\n```dart\n```\ncode\nmid",
        "before\n```dart\n```\ncode\nmid\n",
        "before\n```dart\n```\ncode\nmid\n~",
        "before\n```dart\n```\ncode\nmid\n~~",
        "before\n```dart\n```\ncode\nmid\n~~~\n~~~",
        "before\n```dart\n```\ncode\nmid\n~~~\n~~~\n",
        "before\n```dart\n```\ncode\nmid\n~~~\n~~~\nm",
        "before\n```dart\n```\ncode\nmid\n~~~\n~~~\nmo",
        "before\n```dart\n```\ncode\nmid\n~~~\n~~~\nmor",
        "before\n```dart\n```\ncode\nmid\n~~~\n~~~\nmore",
        "before\n```dart\n```\ncode\nmid\n~~~\n~~~\nmore\n",
        "before\n```dart\n```\ncode\nmid\n~~~\n~~~\nmore\na",
        "before\n```dart\n```\ncode\nmid\n~~~\n~~~\nmore\naf",
        "before\n```dart\n```\ncode\nmid\n~~~\n~~~\nmore\naft",
        "before\n```dart\n```\ncode\nmid\n~~~\n~~~\nmore\nafte",
        "before\n```dart\n```\ncode\nmid\n~~~\n~~~\nmore\nafter",
    ];
    for chunk_size in [1, 2, 5, 100] {
        for start in (0..raw.len()).step_by(chunk_size) {
            let end = (start + chunk_size).min(raw.len());
            assert_eq!(
                message_preview(strip_markers(&raw[..end])),
                snapshots[end],
                "chunk size {chunk_size}, received {end} bytes",
            );
        }
    }
}

#[test]
fn fences_cannot_pair_across_separate_quote_containers() {
    assert_eq!(
        balance_chat_code_fences("> ```rust\r\n> code\r\nafter\r\n> ```\r\n> tail"),
        "> ```rust\n> ```\n> code\nafter\n> ```\n> ```\n> tail",
    );
    assert_eq!(
        balance_chat_code_fences(">> ~~~~py\n>> code\ngap\n>> ~~~~\n>> after"),
        ">> ~~~~py\n>> ~~~~\n>> code\ngap\n>> ~~~~\n>> ~~~~\n>> after",
    );
    let raw = "> ```rs\r\n> <|ACT:motion=wave|>code\r\n\r\n> ```\r\n> tail";
    assert_eq!(
        balance_chat_code_fences(raw),
        "> ```rs\n> ```\n> <|ACT:motion=wave|>code\n\n> ```\n> ```\n> tail",
    );
    assert_eq!(
        message_preview(strip_markers(raw)),
        "> ```rs\n> ```\n> code\n\n> ```\n> ```\n> tail",
    );
    assert_eq!(
        strip_markers(raw),
        "> ```rs\r\n> code\r\n\r\n> ```\r\n> tail"
    );
}

#[test]
fn fence_table_preserves_exact_matching_and_repair_outputs() {
    // Indices 0..18 retain the reviewed w213 exact-output table identities.
    let cases = [
        ("empty input", "", ""),
        ("plain text", "plain text only", "plain text only"),
        ("balanced backticks", "```\nx\n```", "```\nx\n```"),
        ("longer backtick closer", "````\nx\n`````", "````\nx\n`````"),
        ("longer tilde closer", "~~~\nx\n~~~~", "~~~\nx\n~~~~"),
        ("unclosed quoted tilde", "> ~~~\n> x", "> ~~~\n> ~~~\n> x"),
        (
            "only the second block is unclosed",
            "text\n```\ncode\n```\nmore\n```\ncode2",
            "text\n```\ncode\n```\nmore\n```\n```\ncode2",
        ),
        ("five-backtick opener", "`````js\nx", "`````js\n`````\nx"),
        (
            "three-space tilde prefix",
            "   ~~~py\nx",
            "   ~~~py\n   ~~~\nx",
        ),
        (
            "balanced quote with blank line",
            "> ```\n>\n> ```",
            "> ```\n>\n> ```",
        ),
        (
            "unquoted opener cannot close on a quoted delimiter",
            "```\n> ```\nstill open text",
            "```\n```\n> ```\n> ```\nstill open text",
        ),
        (
            "tilde info accepts backticks",
            "~~~info`with backticks\nx",
            "~~~info`with backticks\n~~~\nx",
        ),
        (
            "opener retains trailing space",
            "``` \ncode",
            "``` \n```\ncode",
        ),
        (
            "closer retains trailing spaces and newline",
            "```\ncode\n```   \n",
            "```\ncode\n```   \n",
        ),
        (
            "leading and trailing blank lines",
            "\n\n```\n",
            "\n\n```\n```\n",
        ),
        ("mixed CRLF and CR", "a\r\nb\r```", "a\nb\n```\n```"),
        (
            "nested quote depths receive their own closer",
            "> > ```\n> > x\n> ```",
            "> > ```\n> > ```\n> > x\n> ```\n> ```",
        ),
        (
            "terminal info is demoted to prose",
            "```python\n",
            "```python\n```\npython\n",
        ),
        (
            "depth-one opener ignores paired depth-two delimiters",
            "> ```rust\n>> ```\n> code\n>> ```\n> after",
            "> ```rust\n> ```\n>> ```\n> code\n>> ```\n> after",
        ),
        (
            "depth-one closer matches after an inner depth-two line",
            "> ```rust\n>> ```\n> code\n> ```\n> after",
            "> ```rust\n>> ```\n> code\n> ```\n> after",
        ),
        (
            "shorter delimiter does not close a longer opener",
            "````rust\n```\ncode\n````\nafter",
            "````rust\n```\ncode\n````\nafter",
        ),
        (
            "shorter unmatched delimiter is repaired independently",
            "````rust\n```\ncode\nafter",
            "````rust\n````\n```\n```\ncode\nafter",
        ),
        (
            "backtick in unsupported info is not a fence",
            "``` foo`bar\nnot a fence\n````\ntrailing secret prose",
            "``` foo`bar\nnot a fence\n````\n````\ntrailing secret prose",
        ),
        (
            "fences inside a matched block are not revisited",
            "```\n```js\ncode\n```\n```\nafter",
            "```\n```js\ncode\n```\n```\n```\nafter",
        ),
        (
            "three-space indentation is accepted but four-space is not",
            "   ```\ncode\n    ```\nplain",
            "   ```\n   ```\ncode\n    ```\nplain",
        ),
        (
            "one-space closer matches an unindented opener",
            "```dart\n  let x = 1;\n ```\nafter",
            "```dart\n  let x = 1;\n ```\nafter",
        ),
        (
            "different delimiter kinds cannot close each other",
            "```\ncode\n~~~\nafter",
            "```\n```\ncode\n~~~\n~~~\nafter",
        ),
        (
            "info-only opener re-emits a2ui",
            "```a2ui\n",
            "```a2ui\n```\na2ui\n",
        ),
        (
            "plain opener keeps its blank rest",
            "```\n\n",
            "```\n```\n\n",
        ),
        (
            "Unicode fence info stays exact",
            "```日本語\ncode",
            "```日本語\n```\ncode",
        ),
        (
            "info-bearing fence is not a closer",
            "```\ncode\n```dart\nafter",
            "```\n```\ncode\n```dart\n```\nafter",
        ),
        (
            "inline backticks stay literal",
            "some `code` here and `more` there",
            "some `code` here and `more` there",
        ),
        ("inline code alone", "`code`", "`code`"),
        ("single line", "single line", "single line"),
        ("multi-line prose", "hello\nworld", "hello\nworld"),
        (
            "three lines of prose",
            "Hello world\nmore plain text\nand a final line",
            "Hello world\nmore plain text\nand a final line",
        ),
        (
            "Unicode prose",
            "héllo\nwörld\n日本語",
            "héllo\nwörld\n日本語",
        ),
        ("plain block", "```\ncode\n```", "```\ncode\n```"),
        (
            "Dart block with indented body",
            "```dart\nvoid main() {\n  print(\"hi\");\n}\n```",
            "```dart\nvoid main() {\n  print(\"hi\");\n}\n```",
        ),
        (
            "tagged block between paragraphs",
            "before\n```dart\nvar x = 1;\n```\nafter",
            "before\n```dart\nvar x = 1;\n```\nafter",
        ),
        (
            "balanced blocks of both kinds",
            "```\na\n```\nmid\n~~~\nb\n~~~\nend",
            "```\na\n```\nmid\n~~~\nb\n~~~\nend",
        ),
        ("backtick in language", "```da`rt\ncode", "```da`rt\ncode"),
        ("four leading spaces", "    ```\ncode", "    ```\ncode"),
        ("two prose lines", "```\ncode\nmore", "```\n```\ncode\nmore"),
        ("open Dart block", "```dart\ncode", "```dart\n```\ncode"),
        (
            "closed then open block",
            "```\na\n```\nmid\n```\nb",
            "```\na\n```\nmid\n```\n```\nb",
        ),
        (
            "two open blocks",
            "```\na\n~~~\nb",
            "```\n```\na\n~~~\n~~~\nb",
        ),
        ("open tilde", "~~~\ncode", "~~~\n~~~\ncode"),
        ("terminal opener", "text\n```", "text\n```\n```"),
        (
            "three leading spaces",
            "   ```\ncode",
            "   ```\n   ```\ncode",
        ),
        ("equal four-tick runs", "````\nx\n````", "````\nx\n````"),
        (
            "longer closer before prose",
            "```\ncode\n````\nafter",
            "```\ncode\n````\nafter",
        ),
        (
            "shorter run after code becomes a separate opener",
            "````\ncode\n```\nafter",
            "````\n````\ncode\n```\n```\nafter",
        ),
        (
            "closed quote",
            "> ```\n> code\n> ```",
            "> ```\n> code\n> ```",
        ),
        ("open quote", "> ```\n> code", "> ```\n> ```\n> code"),
        (
            "adjacent quote markers",
            ">> ```dart\n>> code",
            ">> ```dart\n>> ```\n>> code",
        ),
        (
            "quoted opener then unquoted delimiter",
            "> ```\n> code\n```\nafter",
            "> ```\n> ```\n> code\n```\n```\nafter",
        ),
        (
            "unquoted opener then quoted delimiter",
            "```\ncode\n> ```\nafter",
            "```\n```\ncode\n> ```\n> ```\nafter",
        ),
        (
            "closed with final LF",
            "```\ncode\n```\n",
            "```\ncode\n```\n",
        ),
        ("open with final LF", "```\ncode\n", "```\n```\ncode\n"),
        ("closed CRLF", "```\r\ncode\r\n```\r\n", "```\ncode\n```\n"),
        ("open CRLF", "```\r\ncode\r\n", "```\n```\ncode\n"),
        ("tagged CRLF", "```dart\r\ncode\r\n", "```dart\n```\ncode\n"),
        ("lone CR", "a\r```\rcode", "a\n```\n```\ncode"),
    ];

    for (index, (name, input, expected)) in cases.into_iter().enumerate() {
        assert_eq!(
            balance_chat_code_fences(input).as_ref(),
            expected,
            "fence case {index} ({name})",
        );
    }
}

#[test]
fn fence_normalizes_crlf_and_cr_while_retaining_the_trailing_newline() {
    assert_eq!(
        balance_chat_code_fences("before\r\n```python\rprint(1)\r\nafter\r\n").as_ref(),
        "before\n```python\n```\nprint(1)\nafter\n",
    );
}

#[test]
fn fence_line_limit_keeps_2000_lines_and_marks_the_2001st_cut_exactly() {
    let terminated = "a\n".repeat(2_000);
    assert_eq!(balance_chat_code_fences(&terminated), terminated);
    assert_eq!(
        balance_chat_code_fences(&format!("{terminated}a")),
        format!("{}{TRUNCATION_MARKER}", terminated.trim_end_matches('\n')),
    );

    let mut input_lines = vec!["```rust".to_owned()];
    input_lines.extend((1..2000).map(|line| format!("line {line}")));
    let input = input_lines.join("\n");

    let mut expected_lines = vec!["```rust".to_owned(), "```".to_owned()];
    expected_lines.extend((1..2000).map(|line| format!("line {line}")));
    assert_eq!(
        balance_chat_code_fences(&input).as_ref(),
        expected_lines.join("\n"),
        "exactly 2000 content lines are retained",
    );

    let mut over_limit_lines = input_lines.clone();
    over_limit_lines.push("tail sentinel".to_owned());
    let mut expected_prefix = vec!["```rust".to_owned(), "```".to_owned()];
    expected_prefix.extend((1..2000).map(|line| format!("line {line}")));
    assert_eq!(
        balance_chat_code_fences(&over_limit_lines.join("\r\n")).as_ref(),
        format!("{}{TRUNCATION_MARKER}", expected_prefix.join("\n")),
        "case 2001 truncates after the first 2000 lines and reports the cut",
    );
    assert_eq!(
        balance_chat_code_fences(&format!("{}\n", over_limit_lines.join("\n"))).as_ref(),
        format!("{}{TRUNCATION_MARKER}", expected_prefix.join("\n")),
        "a trailing newline does not excuse a 2001st content line",
    );

    let newline_terminated = format!("{}\n", input_lines.join("\n"));
    assert_eq!(
        balance_chat_code_fences(&newline_terminated).as_ref(),
        format!("{}\n", expected_lines.join("\n")),
        "a terminal newline does not turn 2000 content lines into 2001",
    );
}

#[test]
fn fence_length_limit_counts_utf16_units_and_never_splits_a_scalar() {
    let exact_utf16_limit = "🙂".repeat(DISPLAY_UTF16_LIMIT / 2);
    assert_eq!(
        exact_utf16_limit.encode_utf16().count(),
        DISPLAY_UTF16_LIMIT
    );
    assert_eq!(
        balance_chat_code_fences(&exact_utf16_limit).as_ref(),
        exact_utf16_limit,
        "the limit is UTF-16 units, not UTF-8 bytes",
    );

    let beyond_limit = format!("{}tail", "x".repeat(DISPLAY_UTF16_LIMIT));
    assert_eq!(
        balance_chat_code_fences(&beyond_limit).as_ref(),
        format!("{}{TRUNCATION_MARKER}", "x".repeat(DISPLAY_UTF16_LIMIT)),
        "the 256 Ki-unit preview is exact",
    );

    let split_pair = format!("{}😀tail sentinel", "x".repeat(DISPLAY_UTF16_LIMIT - 1));
    assert_eq!(
        balance_chat_code_fences(&split_pair).as_ref(),
        format!("{}{TRUNCATION_MARKER}", "x".repeat(DISPLAY_UTF16_LIMIT - 1)),
        "a scalar beginning at the final UTF-16 slot is excluded whole",
    );
}

#[test]
fn fenced_length_cap_balances_the_exact_normalized_prefix() {
    let prefix = "x".repeat(DISPLAY_UTF16_LIMIT - 3);
    assert_eq!(
        balance_chat_code_fences(&format!("{prefix}\r\n😀\rmore")),
        format!("{prefix}\n😀{TRUNCATION_MARKER}"),
        "CRLF occupies one preview unit before the final scalar pair",
    );

    let raw = format!("```dart\r\n{}\r\ntail sentinel", "x".repeat(257 * 1024));
    assert_eq!(
        balance_chat_code_fences(&raw).as_ref(),
        format!(
            "```dart\n```\n{}{TRUNCATION_MARKER}",
            "x".repeat(DISPLAY_UTF16_LIMIT - "```dart\n".len()),
        ),
    );
}

#[test]
fn interleaved_quote_depths_and_delimiters_keep_all_bodies_exact() {
    let mut input = Vec::new();
    let mut expected = Vec::new();
    for index in 0..100 {
        let prefix = "> ".repeat(index % 5 + 1);
        let marker = if index % 2 == 0 { "```" } else { "~~~" };
        let opener = format!("{prefix}{marker}lang{index}");
        let body = format!("{prefix}body {index}");
        input.push(opener.clone());
        input.push(body.clone());
        expected.push(opener);
        expected.push(format!("{prefix}{marker}"));
        expected.push(body);
    }
    assert_eq!(
        balance_chat_code_fences(&input.join("\n")).as_ref(),
        expected.join("\n"),
    );
}

#[test]
fn fence_closer_cap_inserts_exactly_256_repairs() {
    let mut input = Vec::with_capacity(515);
    let mut expected = Vec::with_capacity(771);
    for index in 0..257 {
        let opener = format!("```lang{index}");
        let body = format!("body {index}");
        input.push(opener.clone());
        expected.push(opener);
        if index < 256 {
            expected.push("```".to_owned());
        }
        input.push(body.clone());
        expected.push(body);
    }
    input.push("tail after 257".to_owned());
    expected.push("tail after 257".to_owned());

    assert_eq!(
        balance_chat_code_fences(&input.join("\n")).as_ref(),
        expected.join("\n"),
        "the 257th unmatched fence keeps its body but gets no synthetic closer",
    );
}
