// SPDX-License-Identifier: MIT

//! Permission-policy decision logic for `session/request_permission`.
//!
//! Kept pure (no I/O) so the policy table can be unit-tested exhaustively.
//! The deleted Electron main-process implementation
//! (`apps/stage-tamagotchi/src/main/services/airi/acp-agents/index.ts`,
//! deleted with `apps/stage-tamagotchi`, T3-5a `7c945b5d4`) had
//! three branches: `auto-all` and `auto-read` were byte-identical (both pick
//! the first `kind.startsWith("allow")` option, falling back to
//! `options[0]`) — i.e. `auto-read` never actually inspected the tool call.
//! This crate implements the documented intent instead:
//!
//! * [`PermissionPolicy::Prompt`] — the request is **enqueued** for the human
//!   (see [`crate::AcpAgentClient::permission_requests`]); the agent stays
//!   blocked until [`crate::AcpAgentClient::answer_permission`] supplies a
//!   [`PromptDecision`]. [`PromptDecision::AllowSession`] additionally records
//!   the session in a client-side allowlist: subsequent requests from that
//!   session are auto-allowed (an approximation of "allow for session" — see
//!   [`PromptDecision`](crate::PromptDecision)). If the enqueue queue is full
//!   or the receiver is gone, the request fails closed: the single-use
//!   `reject_once` option when offered, otherwise protocol-level
//!   `cancelled` (never a permanent or allow option).
//! * [`PermissionPolicy::AutoRead`] — allow when the tool call is read-like,
//!   otherwise reject. Read-like means the tool call's `kind` is `read`
//!   (case-insensitive) or its `title` contains `read` (case-insensitive).
//!   The Electron service had no equivalent check at all. A read-like call
//!   is allowed only via `allow_once` (never a permanent approval such as
//!   `allow_always`); a non-read call is rejected only via `reject_once`.
//!   When the suitable single-use option is not offered, the answer is
//!   `cancelled`.
//! * [`PermissionPolicy::AutoAll`] — allow everything: first `allow_*`
//!   option, or the first option when no allow option is offered
//!   (matching Electron's `|| options[0]` fallback).
//!
//! When the agent offers no options at all, every policy answers with the
//! protocol-level `cancelled` outcome instead of `selected`.

use serde_json::Value;

use crate::types::{PermissionOption, PermissionPolicy, PromptDecision};

/// What the client should answer a permission request with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PermissionOutcome {
    /// Select the given option id.
    Select(String),
    /// Protocol-level `outcome: "cancelled"` (agent offered no options, or
    /// no suitable single-use option for a fail-closed path).
    Cancelled,
}

/// Decides how to answer a `session/request_permission` request.
///
/// `tool_call` is the raw `toolCall` object from the request (a
/// `ToolCallUpdate` on the wire); it is inspected leniently.
pub(crate) fn decide_permission(
    policy: PermissionPolicy,
    tool_call: &Value,
    options: &[PermissionOption],
) -> PermissionOutcome {
    if options.is_empty() {
        return PermissionOutcome::Cancelled;
    }
    match policy {
        PermissionPolicy::AutoAll => select_allow(options)
            .or_else(|| options.first().map(|o| o.option_id.clone()))
            .map(PermissionOutcome::Select)
            .unwrap_or(PermissionOutcome::Cancelled),
        PermissionPolicy::AutoRead => {
            if is_read_tool(tool_call) {
                // Never a permanent approval: only `allow_once`, else cancel.
                select_allow_once(options)
                    .map(PermissionOutcome::Select)
                    .unwrap_or(PermissionOutcome::Cancelled)
            } else {
                select_deny(options)
                    .map(PermissionOutcome::Select)
                    .unwrap_or(PermissionOutcome::Cancelled)
            }
        }
        PermissionPolicy::Prompt => select_deny(options)
            .map(PermissionOutcome::Select)
            .unwrap_or(PermissionOutcome::Cancelled),
    }
}

/// Maps a human [`PromptDecision`] to a [`PermissionOutcome`] against the
/// options the agent actually offered.
///
/// `AllowOnce`/`AllowSession` select only the `allow_once` option;
/// `Reject` selects only the `reject_once` option. When that single-use
/// option is not offered (including an empty option list), the outcome is
/// `cancelled` — a human choice is never silently mapped to a permanent
/// (`allow_always`/`reject_always`) or opposite-kind option, nor to the
/// first/last option by position.
pub(crate) fn decide_prompt_decision(
    decision: PromptDecision,
    options: &[PermissionOption],
) -> PermissionOutcome {
    if options.is_empty() {
        return PermissionOutcome::Cancelled;
    }
    match decision {
        PromptDecision::AllowOnce | PromptDecision::AllowSession => select_allow_once(options)
            .map(PermissionOutcome::Select)
            .unwrap_or(PermissionOutcome::Cancelled),
        PromptDecision::Reject => select_deny(options)
            .map(PermissionOutcome::Select)
            .unwrap_or(PermissionOutcome::Cancelled),
    }
}

/// First option whose `kind` starts with `allow`, in wire order.
///
/// Used by [`PermissionPolicy::AutoAll`] only; fail-closed paths must use
/// [`select_allow_once`] instead so a permanent approval is never selected
/// silently.
pub(crate) fn select_allow(options: &[PermissionOption]) -> Option<String> {
    options
        .iter()
        .find(|o| o.kind.starts_with("allow"))
        .map(|o| o.option_id.clone())
}

/// First option whose `kind` is exactly `allow_once`, in wire order.
///
/// Mirrors [`select_allow`] for the peer client implementation: human
/// approvals and the `auto-read` allow path must resolve to this single-use
/// option, never to `allow_always` (or any other `allow_*`) by position.
pub(crate) fn select_allow_once(options: &[PermissionOption]) -> Option<String> {
    options
        .iter()
        .find(|o| o.kind == "allow_once")
        .map(|o| o.option_id.clone())
}

/// First option whose `kind` is exactly `reject_once`, in wire order.
///
/// Returns `None` when no single-use denial is offered; callers map that to
/// `cancelled`. Never falls back to the last option, a permanent
/// `reject_always`, or an allow option — the Electron
/// `options[options.length - 1]` deny fallback could silently approve a
/// rejection when the last option was an allow.
pub(crate) fn select_deny(options: &[PermissionOption]) -> Option<String> {
    options
        .iter()
        .find(|o| o.kind == "reject_once")
        .map(|o| o.option_id.clone())
}

/// Read-like heuristic for the `auto-read` policy: `kind == "read"` or the
/// title contains `read`, case-insensitive. Intentionally ignores `name` and
/// `rawInput` — a broader heuristic would auto-allow more than the user asked
/// for.
pub(crate) fn is_read_tool(tool_call: &Value) -> bool {
    let kind = tool_call
        .get("kind")
        .and_then(Value::as_str)
        .map(str::to_lowercase)
        .unwrap_or_default();
    if kind == "read" {
        return true;
    }
    let title = tool_call
        .get("title")
        .and_then(Value::as_str)
        .map(str::to_lowercase)
        .unwrap_or_default();
    title.contains("read")
}

/// Builds the JSON-RPC `result` object for a permission decision.
pub(crate) fn permission_result(outcome: &PermissionOutcome) -> Value {
    match outcome {
        PermissionOutcome::Select(option_id) => serde_json::json!({
            "outcome": { "outcome": "selected", "optionId": option_id },
        }),
        PermissionOutcome::Cancelled => serde_json::json!({
            "outcome": { "outcome": "cancelled" },
        }),
    }
}

/// Parses the `options` array of a permission request leniently. Entries
/// without a string `optionId` are skipped; `name` and `kind` default to `""`.
pub(crate) fn parse_permission_options(params: Option<&Value>) -> Vec<PermissionOption> {
    params
        .and_then(|p| p.get("options"))
        .and_then(Value::as_array)
        .map(|opts| {
            opts.iter()
                .filter_map(|o| {
                    Some(PermissionOption {
                        option_id: o.get("optionId")?.as_str()?.to_string(),
                        name: o
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        kind: o
                            .get("kind")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn opts() -> Vec<PermissionOption> {
        vec![
            PermissionOption {
                option_id: "allow-1".into(),
                name: "Allow once".into(),
                kind: "allow_once".into(),
            },
            PermissionOption {
                option_id: "reject-1".into(),
                name: "Reject once".into(),
                kind: "reject_once".into(),
            },
        ]
    }

    fn opt(option_id: &str, kind: &str) -> PermissionOption {
        PermissionOption {
            option_id: option_id.into(),
            name: option_id.into(),
            kind: kind.into(),
        }
    }

    #[test]
    fn auto_all_picks_first_allow() {
        let out = decide_permission(
            PermissionPolicy::AutoAll,
            &json!({"kind": "execute"}),
            &opts(),
        );
        assert_eq!(out, PermissionOutcome::Select("allow-1".into()));
    }

    #[test]
    fn auto_read_allows_kind_read() {
        let out = decide_permission(
            PermissionPolicy::AutoRead,
            &json!({"kind": "read"}),
            &opts(),
        );
        assert_eq!(out, PermissionOutcome::Select("allow-1".into()));
    }

    #[test]
    fn auto_read_allows_title_containing_read() {
        let out = decide_permission(
            PermissionPolicy::AutoRead,
            &json!({"kind": "execute", "title": "Read config file"}),
            &opts(),
        );
        assert_eq!(out, PermissionOutcome::Select("allow-1".into()));
    }

    #[test]
    fn auto_read_denies_edit_kind() {
        let out = decide_permission(
            PermissionPolicy::AutoRead,
            &json!({"kind": "edit", "title": "Edit a file"}),
            &opts(),
        );
        assert_eq!(out, PermissionOutcome::Select("reject-1".into()));
    }

    #[test]
    fn decide_prompt_decision_allow_once_picks_allow_once() {
        let out = decide_prompt_decision(PromptDecision::AllowOnce, &opts());
        assert_eq!(out, PermissionOutcome::Select("allow-1".into()));
    }

    #[test]
    fn decide_prompt_decision_allow_session_picks_allow_once() {
        let out = decide_prompt_decision(PromptDecision::AllowSession, &opts());
        assert_eq!(out, PermissionOutcome::Select("allow-1".into()));
    }

    #[test]
    fn decide_prompt_decision_reject_picks_reject_once() {
        let out = decide_prompt_decision(PromptDecision::Reject, &opts());
        assert_eq!(out, PermissionOutcome::Select("reject-1".into()));
    }

    #[test]
    fn decide_prompt_decision_allow_without_allow_once_cancels() {
        for decision in [PromptDecision::AllowOnce, PromptDecision::AllowSession] {
            let options = vec![opt("first", "reject_once"), opt("last", "reject_always")];
            let out = decide_prompt_decision(decision, &options);
            assert_eq!(out, PermissionOutcome::Cancelled);
        }
    }

    #[test]
    fn decide_prompt_decision_reject_without_reject_once_cancels() {
        let options = vec![opt("first", "allow_once"), opt("last", "allow_always")];
        let out = decide_prompt_decision(PromptDecision::Reject, &options);
        assert_eq!(out, PermissionOutcome::Cancelled);
    }

    #[test]
    fn allow_picks_allow_once_when_allow_always_comes_first() {
        let options = vec![
            opt("always", "allow_always"),
            opt("once", "allow_once"),
            opt("reject", "reject_once"),
        ];
        for decision in [PromptDecision::AllowOnce, PromptDecision::AllowSession] {
            let out = decide_prompt_decision(decision, &options);
            assert_eq!(out, PermissionOutcome::Select("once".into()));
        }
        assert_eq!(select_allow_once(&options), Some("once".into()));
    }

    #[test]
    fn allow_with_only_allow_always_cancels() {
        let options = vec![opt("always", "allow_always"), opt("reject", "reject_once")];
        for decision in [PromptDecision::AllowOnce, PromptDecision::AllowSession] {
            let out = decide_prompt_decision(decision, &options);
            assert_eq!(out, PermissionOutcome::Cancelled);
        }
    }

    #[test]
    fn reject_picks_reject_once_when_reordered() {
        // `reject_once` first and an allow last: the old last-option
        // fallback would have approved; exact-kind selection must not.
        let options = vec![
            opt("no", "reject_once"),
            opt("no-always", "reject_always"),
            opt("yes-always", "allow_always"),
        ];
        let out = decide_prompt_decision(PromptDecision::Reject, &options);
        assert_eq!(out, PermissionOutcome::Select("no".into()));
        assert_eq!(select_deny(&options), Some("no".into()));
    }

    #[test]
    fn deny_picks_first_reject_once_when_two_offered() {
        let options = vec![
            opt("yes-always", "allow_always"),
            opt("no-first", "reject_once"),
            opt("no-always", "reject_always"),
            opt("yes", "allow_once"),
            opt("no-second", "reject_once"),
        ];
        assert_eq!(select_deny(&options), Some("no-first".into()));
        let out = decide_prompt_decision(PromptDecision::Reject, &options);
        assert_eq!(out, PermissionOutcome::Select("no-first".into()));
    }

    #[test]
    fn reject_with_only_reject_always_cancels() {
        let options = vec![opt("yes", "allow_once"), opt("no-always", "reject_always")];
        let out = decide_prompt_decision(PromptDecision::Reject, &options);
        assert_eq!(out, PermissionOutcome::Cancelled);
        assert_eq!(select_deny(&options), None);
    }

    #[test]
    fn decide_prompt_decision_empty_options_cancel() {
        for decision in [
            PromptDecision::AllowOnce,
            PromptDecision::AllowSession,
            PromptDecision::Reject,
        ] {
            let out = decide_prompt_decision(decision, &[]);
            assert_eq!(out, PermissionOutcome::Cancelled);
        }
    }

    #[test]
    fn prompt_rejects_read_tool_too() {
        let out = decide_permission(PermissionPolicy::Prompt, &json!({"kind": "read"}), &opts());
        assert_eq!(out, PermissionOutcome::Select("reject-1".into()));
    }

    #[test]
    fn prompt_fail_closed_cancels_when_no_reject_once() {
        let options = vec![
            opt("only-allow", "allow_once"),
            opt("also-allow", "allow_always"),
        ];
        let out = decide_permission(PermissionPolicy::Prompt, &json!({}), &options);
        assert_eq!(out, PermissionOutcome::Cancelled);
    }

    #[test]
    fn prompt_fail_closed_picks_reject_once_when_reordered() {
        let options = vec![
            opt("yes-always", "allow_always"),
            opt("no", "reject_once"),
            opt("yes", "allow_once"),
        ];
        let out = decide_permission(PermissionPolicy::Prompt, &json!({}), &options);
        assert_eq!(out, PermissionOutcome::Select("no".into()));
    }

    #[test]
    fn auto_read_never_selects_permanent_approval() {
        let options = vec![opt("always", "allow_always"), opt("no", "reject_once")];
        let out = decide_permission(
            PermissionPolicy::AutoRead,
            &json!({"kind": "read"}),
            &options,
        );
        assert_eq!(out, PermissionOutcome::Cancelled);
    }

    #[test]
    fn auto_read_picks_allow_once_when_reordered() {
        let options = vec![
            opt("always", "allow_always"),
            opt("no", "reject_once"),
            opt("once", "allow_once"),
        ];
        let out = decide_permission(
            PermissionPolicy::AutoRead,
            &json!({"kind": "read"}),
            &options,
        );
        assert_eq!(out, PermissionOutcome::Select("once".into()));
    }

    #[test]
    fn auto_read_denial_without_reject_once_cancels() {
        let options = vec![
            opt("yes", "allow_once"),
            opt("no-always", "reject_always"),
            opt("yes-always", "allow_always"),
        ];
        let out = decide_permission(
            PermissionPolicy::AutoRead,
            &json!({"kind": "edit"}),
            &options,
        );
        assert_eq!(out, PermissionOutcome::Cancelled);
    }

    #[test]
    fn auto_all_falls_back_to_first_option_when_no_allow_kind() {
        let options = vec![PermissionOption {
            option_id: "reject-only".into(),
            name: "No".into(),
            kind: "reject_once".into(),
        }];
        let out = decide_permission(PermissionPolicy::AutoAll, &json!({}), &options);
        assert_eq!(out, PermissionOutcome::Select("reject-only".into()));
    }

    #[test]
    fn empty_options_cancels() {
        for policy in [
            PermissionPolicy::Prompt,
            PermissionPolicy::AutoRead,
            PermissionPolicy::AutoAll,
        ] {
            let out = decide_permission(policy, &json!({"kind": "read"}), &[]);
            assert_eq!(out, PermissionOutcome::Cancelled);
        }
    }

    #[test]
    fn parse_options_skips_entries_without_option_id() {
        let params = json!({
            "sessionId": "s",
            "toolCall": {"toolCallId": "t"},
            "options": [
                {"optionId": "a", "name": "A", "kind": "allow_once"},
                {"name": "no id", "kind": "allow_once"},
                {"optionId": "b", "kind": "reject_once"}
            ]
        });
        let parsed = parse_permission_options(Some(&params));
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].option_id, "a");
        assert_eq!(parsed[1].kind, "reject_once");
        assert_eq!(parsed[1].name, "");
    }

    #[test]
    fn permission_result_selected_shape() {
        let value = permission_result(&PermissionOutcome::Select("x".into()));
        assert_eq!(
            value,
            json!({"outcome": {"outcome": "selected", "optionId": "x"}})
        );
    }

    #[test]
    fn permission_result_cancelled_shape() {
        let value = permission_result(&PermissionOutcome::Cancelled);
        assert_eq!(value, json!({"outcome": {"outcome": "cancelled"}}));
    }

    #[test]
    fn is_read_tool_ignores_non_string_fields() {
        assert!(!is_read_tool(&json!({"kind": 5, "title": null})));
        assert!(is_read_tool(&json!({"kind": "READ"})));
        assert!(is_read_tool(&json!({"title": "pread the file"})));
    }
}

#[cfg(test)]
mod tdd_w104_tests {
    use super::*;
    use serde_json::json;

    fn o(id: &str, kind: &str) -> PermissionOption {
        PermissionOption {
            option_id: id.into(),
            name: id.into(),
            kind: kind.into(),
        }
    }

    #[test]
    fn w104_select_allow_matches_allow_prefix_only_and_first() {
        let opts = vec![
            o("r", "reject_once"),
            o("a1", "allow_always"),
            o("a2", "allow_once"),
        ];
        assert_eq!(select_allow(&opts), Some("a1".into()));
        // "allow" prefix is case-sensitive on the wire and exact-kind helpers differ.
        let opts2 = vec![o("x", "Allow_once"), o("y", "allow")];
        assert_eq!(select_allow(&opts2), Some("y".into()));
        assert_eq!(select_allow_once(&opts2), None);
        assert_eq!(select_allow(&[]), None);
    }

    #[test]
    fn w104_auto_all_empty_kind_options_fall_back_to_first() {
        let opts = vec![o("first", ""), o("second", "reject_once")];
        let out = decide_permission(PermissionPolicy::AutoAll, &json!({}), &opts);
        assert_eq!(out, PermissionOutcome::Select("first".into()));
    }

    #[test]
    fn w104_is_read_tool_ignores_name_and_raw_input_and_non_exact_kind() {
        assert!(!is_read_tool(
            &json!({"kind": "read_file", "title": "open it", "name": "read"})
        ));
        assert!(!is_read_tool(&json!({"rawInput": {"path": "read.txt"}})));
        assert!(is_read_tool(&json!({"title": "READING the manual"})));
        assert!(is_read_tool(&json!({"kind": "execute", "title": "ReAdMe"})));
    }

    #[test]
    fn w104_parse_options_lenient_shapes() {
        assert!(parse_permission_options(None).is_empty());
        assert!(parse_permission_options(Some(&json!({}))).is_empty());
        assert!(parse_permission_options(Some(&json!({"options": "nope"}))).is_empty());
        let params = json!({"options": [
            {"optionId": 42, "kind": "allow_once"},
            {"optionId": "", "name": 7, "kind": null},
            {"optionId": "b"}
        ]});
        let parsed = parse_permission_options(Some(&params));
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].option_id, "");
        assert_eq!(parsed[0].name, "");
        assert_eq!(parsed[0].kind, "");
        assert_eq!(parsed[1].option_id, "b");
    }

    #[test]
    fn w104_auto_read_non_read_with_only_reject_always_vs_reject_once_order() {
        // Non-read path must not fall back to allow options even when first.
        let opts = vec![o("allow", "allow_once"), o("deny-always", "reject_always")];
        assert_eq!(
            decide_permission(
                PermissionPolicy::AutoRead,
                &json!({"kind": "delete"}),
                &opts
            ),
            PermissionOutcome::Cancelled
        );
    }
}
