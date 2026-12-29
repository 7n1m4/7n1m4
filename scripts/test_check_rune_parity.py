# SPDX-License-Identifier: MIT
"""Behavioral regression tests for the Rune parity inventory and proof gates.

All source trees and machine logs are disposable. Cargo is replaced only at its
process boundary; listing and execution proof parsing use the real helper.
"""
from __future__ import annotations

import copy
import hashlib
import importlib.util
import io
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from unittest.mock import patch

SCRIPTS = Path(__file__).resolve().parent
if str(SCRIPTS) not in sys.path:
    sys.path.insert(0, str(SCRIPTS))

import rune_cargo
import rune_flutter
import rune_native

_spec = importlib.util.spec_from_file_location("check_rune_parity", SCRIPTS / "check-rune-parity.py")
assert _spec is not None and _spec.loader is not None
checker = importlib.util.module_from_spec(_spec)
sys.modules[_spec.name] = checker
_spec.loader.exec_module(checker)


def case(name="chat sends hello", *, status="pending", feature="chat", line=4):
    row = {
        "original": {
            "file": "apps/flutter/test/chat_test.dart",
            "line": line,
            "name": name,
            "input": "Send hello in a new chat session",
            "expect": "One user message and one assistant reply are persisted",
            "skip": None,
            "digest": hashlib.sha256(name.encode()).hexdigest(),
        },
        "feature": feature,
        "status": status,
    }
    if status not in {"pending", "retired", "withdrawn"}:
        row["target"] = {
            "package": "anima-runtime",
            "binary": "lib",
            "name": "chat::tests::sends_hello",
        }
    return row


def asset(path="apps/flutter/test/fixtures/messages.json"):
    return {"asset": {"file": path, "kind": "fixture", "digest": "a" * 64}}


def review(action="keep"):
    return {
        "action": action,
        "risk": "A sent turn could lose the persisted user message or assistant reply",
    }


def write_jsonl(path, rows):
    path.write_text("".join(json.dumps(row, ensure_ascii=False) + "\n" for row in rows), encoding="utf-8")


def run_main(argv):
    with redirect_stdout(io.StringIO()), redirect_stderr(io.StringIO()):
        try:
            result = checker.main(argv)
        except SystemExit as exc:
            return exc.code
    return 0 if result is None else result


class InventoryValidationTests(unittest.TestCase):
    def test_pending_inventory_is_not_an_empty_or_fake_corpus(self):
        self.assertEqual(checker.validate(checker.seal([case(), asset()])), [])
        with self.assertRaises(ValueError):
            checker.validate([])
        with self.assertRaises(ValueError):
            checker.validate(checker.seal([asset()]))

    def test_missing_manifest_is_rejected(self):
        with self.assertRaises(ValueError):
            checker.validate([case()])

    def test_missing_case_is_detected_without_resealing(self):
        rows = checker.seal([case(), case("chat cancel", line=12)])
        rows = [row for row in rows if row.get("original", {}).get("name") != "chat cancel"]
        with self.assertRaises(ValueError):
            checker.validate(rows)

    def test_missing_previous_case_is_detected_even_after_resealing(self):
        first = case()
        previous = checker.seal([first, case("chat cancel", line=12)])
        with self.assertRaises(ValueError):
            checker.validate(checker.seal([first]), previous)

    def test_missing_asset_is_detected_against_previous(self):
        previous = checker.seal([case(), asset()])
        with self.assertRaises(ValueError):
            checker.validate(checker.seal([case()]), previous)

    def test_duplicate_case_cannot_inflate_denominator(self):
        with self.assertRaises(ValueError):
            checker.validate(checker.seal([case(), case()]))

    def test_duplicate_manifest_is_rejected(self):
        rows = checker.seal([case()])
        manifest = next(row for row in rows if "manifest" in row)
        with self.assertRaises(ValueError):
            checker.validate(rows + [copy.deepcopy(manifest)])

    def test_renaming_or_rewriting_original_cannot_reset_history(self):
        previous = checker.seal([case()])
        for field, value in {
            "name": "chat sends greeting",
            "line": 5,
            "input": "Send goodbye",
            "expect": "No reply is persisted",
            "digest": "b" * 64,
        }.items():
            with self.subTest(field=field):
                changed = case()
                changed["original"][field] = value
                with self.assertRaises(ValueError):
                    checker.validate(checker.seal([changed]), previous)

    def test_unreviewed_skipped_case_fails_even_while_pending(self):
        skipped = case()
        skipped["original"]["skip"] = "requires optional renderer"
        with self.assertRaises(ValueError):
            checker.validate(checker.seal([skipped]))
        skipped["skip_review"] = "Reviewed: port the pure state assertion without rendering"
        self.assertEqual(checker.validate(checker.seal([skipped])), [])
        with self.assertRaises(ValueError):
            checker.validate(checker.seal([skipped]), feature="chat")

    def test_skip_review_must_explain_the_review(self):
        for review in [True, "", " ", {}, []]:
            with self.subTest(review=review):
                row = case()
                row["original"]["skip"] = "optional renderer"
                row["skip_review"] = review
                with self.assertRaises(ValueError):
                    checker.validate(checker.seal([row]))

    def test_feature_and_final_gates_reject_pending_and_no_matches(self):
        rows = checker.seal([case()])
        for kwargs in [{"feature": "chat"}, {"feature": "voice"}, {"feature": ""}, {"final": True}]:
            with self.subTest(kwargs=kwargs), self.assertRaises(ValueError):
                checker.validate(rows, **kwargs)

    def test_feature_scope_does_not_borrow_proof_from_another_feature(self):
        completed = case(status="ported")
        rows = checker.seal([completed, case("voice speaks", feature="voice", line=20)])
        self.assertEqual(checker.validate(rows, feature="chat"), [completed])
        with self.assertRaises(ValueError):
            checker.validate(rows, feature="voice")
        with self.assertRaises(ValueError):
            checker.validate(rows, final=True)

    def test_withdrawing_overstated_credit_keeps_the_original_and_blocks_cutover(self):
        old = case(status="changed")
        old.update(audit=review(), reason="The app now sends through a direct Rust call")
        previous = checker.seal([old])
        pending = case()
        pending.update(audit=review(), reason=old["reason"])
        explanation = "The mapped test asserts send acknowledgement, not persistence of the reply"
        for extra in [{}, {"corrections": []}, {"corrections": [" "]},
                      {"corrections": [explanation], "target": old["target"]},
                      {"corrections": [explanation], "coverage": "Reply saved"}]:
            with self.subTest(extra=extra), self.assertRaises(ValueError):
                checker.validate(checker.seal([{**pending, **extra}]), previous)
        corrected = {**pending, "corrections": [explanation]}
        rows = checker.seal([corrected])
        self.assertEqual(checker.validate(rows, previous), [])
        with tempfile.TemporaryDirectory() as tmp:
            write_jsonl(Path(tmp) / "before.jsonl", previous)
            write_jsonl(Path(tmp) / "after.jsonl", rows)
            args = ["--root", tmp, "--inventory", "after.jsonl", "--compare", "before.jsonl"]
            with patch.object(rune_cargo, "verify") as verify:
                self.assertEqual(run_main([*args, "--audit"]), 0)
                for gate in [["--feature", "chat"], ["--final"]]:
                    self.assertNotEqual(run_main([*args, *gate]), 0)
                verify.assert_not_called()

    def test_correction_history_survives_recredit_and_cannot_excuse_another_regression(self):
        withdrawn = case()
        withdrawn.update(audit=review(), corrections=["Original witness omitted persisted assistant text"])
        previous = checker.seal([withdrawn])
        restored = case(status="ported")
        restored["audit"] = review()
        for revision in [restored, {**restored, "corrections": ["Unrelated explanation"]}]:
            with self.subTest(revision=revision), self.assertRaises(ValueError):
                checker.validate(checker.seal([revision]), previous)
        restored["corrections"] = withdrawn["corrections"]
        credited = checker.seal([restored])
        self.assertEqual(checker.validate(credited, previous, final=True), [restored])
        with self.assertRaises(ValueError):
            checker.validate(previous, credited)
        again = {**withdrawn, "corrections": [*withdrawn["corrections"],
                                             "The reopened database assertion reads a different session"]}
        self.assertEqual(checker.validate(checker.seal([again]), credited), [])

    def test_reopening_cannot_discard_review_or_rewrite_the_frozen_failure(self):
        old = case(status="ported")
        old["audit"] = review()
        previous = checker.seal([old])
        reopened = case()
        reopened["corrections"] = ["Only the send acknowledgement was tested"]
        with self.assertRaises(ValueError):
            checker.validate(checker.seal([reopened]), previous)
        reopened["audit"] = old["audit"]
        reopened["original"]["expect"] = "Send acknowledged"
        with self.assertRaises(ValueError):
            checker.validate(checker.seal([reopened]), previous)
        with self.assertRaises(ValueError):
            checker.validate(checker.seal([case(status="ported")]), previous)

    def test_nonpending_cases_require_a_specific_target(self):
        for field, value in [("target", None), ("package", ""), ("binary", ""), ("binary", "all"), ("name", "")]:
            with self.subTest(field=field, value=value):
                row = case(status="ported")
                if field == "target":
                    row.pop("target")
                else:
                    row["target"][field] = value
                with self.assertRaises(ValueError):
                    checker.validate(checker.seal([row]), final=True)

    def test_changed_and_retired_cases_require_a_reason(self):
        for status in ["changed", "retired"]:
            with self.subTest(status=status):
                row = case(status=status)
                if status == "retired":
                    row["retirement"] = "transport"
                with self.assertRaises(ValueError):
                    checker.validate(checker.seal([row]), final=True)

    def test_retirement_is_limited_to_removed_transport_or_toolkit(self):
        for category in ["transport", "toolkit"]:
            with self.subTest(category=category):
                row = case(status="retired")
                row.update(retirement=category, reason="Old socket framing is removed from the single-process application")
                self.assertEqual(checker.validate(checker.seal([row]), final=True), [])
        row["retirement"] = "not-implemented"
        with self.assertRaises(ValueError):
            checker.validate(checker.seal([row]), final=True)

    def test_shared_target_needs_distinct_explicit_behavior_coverage(self):
        first = case(status="ported")
        second = case("chat cancel", status="ported", line=12)
        second["original"].update(input="Cancel a streaming reply", expect="Partial text is retained and the turn stops")
        with self.assertRaises(ValueError):
            checker.validate(checker.seal([first, second]), final=True)
        first["coverage"] = "Send hello: assert the persisted user message and assistant reply"
        second["coverage"] = "Cancel a streaming reply: assert retained partial text and stopped turn"
        self.assertEqual(len(checker.validate(checker.seal([first, second]), final=True)), 2)
        second["coverage"] = first["coverage"]
        with self.assertRaises(ValueError):
            checker.validate(checker.seal([first, second]), final=True)

    def test_reviewed_current_source_move_preserves_frozen_original(self):
        original = case(status="ported")
        previous = checker.seal([original])
        moved = copy.deepcopy(original)
        moved["current"] = {**original["original"], "file": "crates/anima-runtime/tests/chat.rs", "line": 18}
        with self.assertRaises(ValueError):
            checker.validate(checker.seal([moved]), previous)
        moved["reason"] = "Reviewed adaptation to the in-process runtime test"
        self.assertEqual(checker.validate(checker.seal([moved]), previous, final=True), [moved])
        self.assertEqual(moved["original"], original["original"])

    def test_removed_current_source_requires_completed_reviewed_mapping(self):
        row = case()
        row.update(current=None, reason="Old source removed after its runtime adaptation")
        with self.assertRaises(ValueError):
            checker.validate(checker.seal([row]))
        row.update(status="ported", target=case(status="ported")["target"])
        self.assertEqual(checker.validate(checker.seal([row]), final=True), [row])

    def test_final_returns_actual_mapped_cases_not_assets_or_manifest(self):
        row = case(status="existing")
        self.assertEqual(checker.validate(checker.seal([row, asset()]), final=True), [row])


class ProductWithdrawalTests(unittest.TestCase):
    def setUp(self):
        live = case("live sends audio", feature="voice", status="ported")
        live["original"].update(skip="Requires a microphone", input="Send a live audio chunk",
                                expect="The open remote session receives that chunk")
        live.update(audit=review(), skip_review="Capture replaced with recorded audio",
                    corrections=["The first witness only opened the session"], coverage="Chunk received")
        stream = case("streaming transcript — final", feature="voice", line=12)
        stream["original"].update(input="Finish streamed speech", expect="One final transcript arrives")
        stream["audit"] = review("strengthen")
        self.before = [live, stream]
        self.previous = checker.seal(self.before)
        self.withdrawn = [
            dict({key: value for key, value in row.items() if key not in {"target", "coverage"}},
                 status="withdrawn", current=None, decision="openai-compatible-and-local-only",
                 reason="ProviderCut: The continuous remote audio session was removed")
            for row in self.before
        ]
        # Authorize only these two synthetic originals; never amend the production decision.
        originals = sorted(json.dumps(row["original"], sort_keys=True, separators=(",", ":"),
                                      ensure_ascii=False) for row in self.before)
        digest = hashlib.sha256(("\n".join(originals) + "\n").encode("utf-8")).hexdigest()
        self.approval = patch.object(checker, "_PROVIDER_CUT", (2, digest))

    def test_full_cohort_preserves_reviews_but_only_retained_targets_run(self):
        kept = case(status="existing")
        kept["audit"] = review()
        with self.approval:
            rows = checker.seal([*reversed(self.withdrawn), kept])
            self.assertEqual(checker.validate(rows, self.previous, final=True), [kept])
            self.assertEqual(checker.validate_audit(rows, feature="voice"), self.withdrawn[::-1])
            self.assertEqual(checker.validate(rows, feature="voice"), [])
            with self.assertRaises(ValueError):
                checker.validate(checker.seal([*self.withdrawn, case()]), final=True)

    def test_unapproved_incomplete_substituted_and_rewritten_cohorts_fail_even_if_resealed(self):
        with self.assertRaises(ValueError):
            checker.seal(self.withdrawn)
        first, second = self.withdrawn
        other = {**second, "original": case("retained dictation", feature="voice")["original"]}
        edited = {**second, "original": {**second["original"], "expect": "Any partial transcript"}}
        with self.approval:
            for body in [[first], [first, other], [first, edited], [first, second, other]]:
                with self.subTest(body=body), self.assertRaises(ValueError):
                    checker.seal(body)
            with self.assertRaises(ValueError):
                checker.validate(checker.seal(self.withdrawn), checker.seal(self.before[:1]))

    def test_withdrawal_needs_an_explanation_review_removed_source_and_no_credit(self):
        first, second = self.withdrawn
        with self.approval:
            rows = checker.seal(self.withdrawn)
            for key in ("decision", "reason", "audit", "current", "skip_review"):
                with self.subTest(missing=key), self.assertRaises(ValueError):
                    checker.validate_audit([{k: v for k, v in first.items() if k != key}, *rows[1:]])
            for extra in [{"current": first["original"]}, {"decision": "unknown"}, {"decision": []},
                          {"reason": "ProviderCut:  "}, {"target": self.before[0]["target"]},
                          {"retirement": "transport"}, {"coverage": "The session opens"}]:
                with self.subTest(extra=extra), self.assertRaises(ValueError):
                    checker.validate([{**first, **extra}, *rows[1:]])
            with self.assertRaises(ValueError):
                checker.seal([{**self.before[1], "decision": second["decision"]}])

    def test_compare_prevents_rewriting_reviews_or_restoring_the_whole_cohort(self):
        first, second = self.withdrawn
        with self.approval:
            for change in [{"feature": "chat"}, {"audit": review("adapt")},
                           {"skip_review": "A different review"}, {"corrections": ["Rewritten"]}]:
                with self.subTest(change=change), self.assertRaises(ValueError):
                    checker.validate(checker.seal([{**first, **change}, second]), self.previous)
            missing = {key: value for key, value in first.items() if key != "corrections"}
            with self.assertRaises(ValueError):
                checker.validate(checker.seal([missing, second]), self.previous)
            restored = [{**row, "current": row["original"], "reason": "Reopen old mapping"}
                        for row in self.before]
            restored[1]["corrections"] = ["Reopen the streaming transcript"]
            with self.assertRaises(ValueError):
                checker.validate(checker.seal(restored), checker.seal(self.withdrawn))

    def test_live_source_or_audit_cannot_hide_behind_a_withdrawal(self):
        source = self.before[1]["original"]
        with self.approval:
            alias = dict(case(), current=source, audit=review(), reason="Relocated live case")
            with self.assertRaises(ValueError):
                checker.seal([*self.withdrawn, alias])
            into = {key: source[key] for key in ("file", "name", "line")}
            retained = dict(case(), audit={**review("merge"), "into": into})
            with self.assertRaises(ValueError):
                checker.validate_audit(checker.seal([*self.withdrawn, retained]))
            for additive in [False, True]:
                for line in [source["line"], source["line"] + 2]:
                    incoming = {**self.before[1], "original": {**source, "line": line}}
                    with self.subTest(additive=additive, line=line), self.assertRaises(ValueError):
                        checker._discovery_match(self.withdrawn, [incoming], additive=additive)

    def test_only_withdrawals_pass_audit_not_feature_or_final_and_never_invoke_cargo(self):
        with self.approval, tempfile.TemporaryDirectory() as tmp, patch.object(rune_cargo, "verify") as verify:
            write_jsonl(Path(tmp) / "previous.jsonl", self.previous)
            write_jsonl(Path(tmp) / "current.jsonl", checker.seal(self.withdrawn))
            args = ["--root", tmp, "--inventory", "current.jsonl", "--compare", "previous.jsonl"]
            self.assertEqual(run_main([*args, "--audit"]), 0)
            self.assertEqual(run_main(args), 0)
            for gate in [["--feature", "voice"], ["--final"]]:
                with self.subTest(gate=gate):
                    self.assertNotEqual(run_main([*args, *gate]), 0)
            verify.assert_not_called()


class AuditValidationTests(unittest.TestCase):
    def test_audit_requires_review_of_every_selected_case_not_assets(self):
        chat = case()
        voice = case("voice speaks", feature="voice", line=20)
        rows = checker.seal([chat, voice, asset()])
        with self.assertRaises(ValueError):
            checker.validate_audit(rows)
        chat["audit"] = review()
        rows = checker.seal([chat, voice, asset()])
        checker.validate_audit(rows, feature="chat")
        with self.assertRaises(ValueError):
            checker.validate_audit(rows)
        with self.assertRaises(ValueError):
            checker.validate_audit(rows, feature="voice")
        with self.assertRaises(ValueError):
            checker.validate_audit(rows, feature="absent")
        voice["audit"] = {
            "action": "adapt",
            "risk": "Queued speech could survive cancellation and play after the turn stops",
        }
        checker.validate_audit(checker.seal([chat, voice, asset()]))

    def test_audit_rejects_unknown_actions_and_missing_specific_risk(self):
        for invalid in [
            {"action": "passed", "risk": review()["risk"]},
            {"action": "keep"},
            {"action": "keep", "risk": " "},
            {"action": "keep", "risk": True},
        ]:
            with self.subTest(audit=invalid), self.assertRaises(ValueError):
                row = case()
                row["audit"] = invalid
                checker.validate_audit(checker.seal([row]))

    def test_pending_audit_does_not_supply_replacement_credit(self):
        row = case()
        row["audit"] = review("strengthen")
        rows = checker.seal([row])
        checker.validate_audit(rows)
        self.assertEqual(checker.validate(rows), [])
        for gate in [{"feature": "chat"}, {"final": True}]:
            with self.subTest(gate=gate), self.assertRaises(ValueError):
                checker.validate(rows, **gate)

    def test_audit_does_not_create_a_new_completion_status(self):
        for status in ["reviewed", "passed"]:
            with self.subTest(status=status), self.assertRaises(ValueError):
                row = case(status=status)
                row["audit"] = review()
                checker.validate_audit(checker.seal([row]))

    def test_merge_requires_another_existing_original_not_a_target_or_self(self):
        first = case()
        second = case("chat cancel", line=12)
        second["audit"] = review()
        destination = {key: second["original"][key] for key in ("file", "line", "name")}
        first["audit"] = {**review("merge"), "into": destination}
        checker.validate_audit(checker.seal([first, second]))
        for invalid in [
            None,
            {**destination, "name": "unknown case"},
            {**destination, "line": 13},
            {key: first["original"][key] for key in ("file", "line", "name")},
            case(status="ported")["target"],
        ]:
            with self.subTest(into=invalid), self.assertRaises(ValueError):
                first["audit"] = {**review("merge"), "into": invalid}
                checker.validate_audit(checker.seal([first, second]))

    def test_merge_cycles_are_not_duplicate_behavior_proof(self):
        rows = [case(), case("chat cancel", line=12), case("chat retry", line=20)]
        for row, destination in zip(rows, rows[1:] + rows[:1]):
            row["audit"] = {
                **review("merge"),
                "into": {key: destination["original"][key] for key in ("file", "line", "name")},
            }
        with self.assertRaises(ValueError):
            checker.validate_audit(checker.seal(rows))

    def test_nonmerge_review_cannot_redirect_to_another_original(self):
        row = case()
        row["audit"] = {
            **review(),
            "into": {"file": row["original"]["file"], "line": 12, "name": "chat cancel"},
        }
        with self.assertRaises(ValueError):
            checker.validate_audit(checker.seal([row]))

    def test_retirement_must_match_the_reviewed_removed_surface(self):
        for retirement in ["transport", "toolkit"]:
            for action in ["keep", "strengthen", "adapt", "transport", "toolkit"]:
                with self.subTest(retirement=retirement, action=action):
                    row = case(status="retired")
                    row.update(
                        retirement=retirement,
                        reason="Removed socket framing or Flutter widget lifecycle has no in-process equivalent",
                        audit=review(action),
                    )
                    if action == retirement:
                        rows = checker.seal([row])
                        checker.validate_audit(rows)
                        self.assertEqual(checker.validate(rows, final=True), [])
                    else:
                        with self.assertRaises(ValueError):
                            checker.validate_audit(checker.seal([row]))

    def test_completed_strengthening_requires_explicit_stronger_outcome_coverage(self):
        row = case(status="ported")
        row["audit"] = {
            "action": "strengthen",
            "risk": "Acknowledging a send alone would miss loss of either persisted message",
        }
        with self.assertRaises(ValueError):
            checker.validate_audit(checker.seal([row]))
        row["coverage"] = "After sending hello, reopen the session and assert both persisted user text and assistant reply, not merely send acknowledgement"
        rows = checker.seal([row])
        checker.validate_audit(rows)
        self.assertEqual(checker.validate(rows, final=True), [row])


class DiscoveryRelocationTests(unittest.TestCase):
    def test_unique_line_shift_is_rediscovery_not_a_frozen_ledger_edit(self):
        row = case()
        body = [row, asset()]
        before = copy.deepcopy(body)
        sealed = checker.seal(body)
        relocated = copy.deepcopy(row)
        relocated["original"]["line"] += 9
        for additive in [False, True]:
            with self.subTest(additive=additive):
                result = checker._discovery_match(body, [relocated, asset()], additive=additive)
                self.assertEqual(result, before)
                self.assertEqual(checker.seal(result), sealed)
        self.assertEqual(body, before)
        self.assertEqual(relocated["original"]["line"], 13)
        with self.assertRaises(ValueError):
            checker.validate(checker.seal([relocated, asset()]), sealed)

    def test_line_shift_of_explicit_current_source_keeps_both_records_frozen(self):
        row = case(status="ported")
        row.update(
            current={**row["original"], "file": "crates/anima-runtime/tests/chat.rs", "line": 18},
            reason="Reviewed in-process adaptation of persistence assertions",
        )
        before = copy.deepcopy(row)
        incoming = {"original": {**row["current"], "line": 25}, "feature": "chat", "status": "pending"}
        self.assertEqual(checker._discovery_match([row], [incoming], additive=False), [before])
        self.assertEqual(row, before)

    def test_edited_pending_source_needs_a_live_review_and_does_not_consume_new_cases(self):
        frozen = case()
        frozen["audit"] = review()
        current = case(line=12)
        current["original"].update(digest="f" * 64, input="Send hello after opening a fresh local profile")
        added = case("chat cancel", line=24)
        discovered = [current, added]
        with self.assertRaises(ValueError):
            checker._discovery_match([frozen], discovered, additive=True)
        updated = {**frozen, "current": current["original"], "reason": "Setup now opens an isolated profile"}
        for invalid in [{**updated, "current": None}, {k: v for k, v in updated.items() if k != "audit"}]:
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                checker.seal([invalid])
        with self.assertRaises(ValueError):
            checker._discovery_match([updated], discovered, additive=False)
        with self.assertRaises(ValueError):
            checker._discovery_match([updated], [added], additive=True)
        combined = checker._discovery_match([updated], discovered, additive=True)
        self.assertEqual(combined, [updated, added])
        self.assertEqual(checker.validate(checker.seal(combined), checker.seal([frozen])), [])

    def test_line_shift_does_not_hide_other_source_drift_even_during_additive_capture(self):
        row = case()
        for field, value in {
            "file": "apps/flutter/test/renamed_test.dart",
            "name": "renamed behavior",
            "digest": "f" * 64,
            "input": "Send goodbye instead",
            "expect": "No assistant reply is persisted",
            "skip": "requires optional audio",
            "platform": "windows",
        }.items():
            for additive in [False, True]:
                with self.subTest(field=field, additive=additive), self.assertRaises(ValueError):
                    incoming = copy.deepcopy(row)
                    incoming["original"].update(line=15, **{field: value})
                    checker._discovery_match([row], [incoming], additive=additive)

    def test_ambiguous_repeated_cases_cannot_be_guessed_from_line_shifts(self):
        first, second = case(), case(line=12)
        incoming = copy.deepcopy([first, second])
        for row in incoming:
            row["original"]["line"] += 2
        for discovered in [incoming, incoming[:1]]:
            for additive in [False, True]:
                with self.subTest(discovered=discovered, additive=additive), self.assertRaises(ValueError):
                    checker._discovery_match([first, second], discovered, additive=additive)


class CargoProofTests(unittest.TestCase):
    def setUp(self):
        self.row = case(status="ported")
        self.name = self.row["target"]["name"]
        self.header = "     Running unittests src/lib.rs (target/debug/deps/anima_runtime-0123456789abcdef)\n"

    def listing(self, *, name=None, header=None):
        return (self.header if header is None else header) + f"{name or self.name}: test\n\n1 test, 0 benchmarks\n"

    def execution(self, *, name=None, outcome="ok", header=None):
        return (self.header if header is None else header) + f"\nrunning 1 test\ntest {name or self.name} ... {outcome}\n\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n"

    def test_real_named_success_matches_the_exact_library_binary(self):
        self.assertIsNone(rune_cargo.verify_output([self.row], self.listing(), self.execution()))

    def test_empty_selection_is_not_proof(self):
        with self.assertRaises(ValueError):
            rune_cargo.verify_output([], self.listing(), self.execution())
        with tempfile.TemporaryDirectory() as tmp, self.assertRaises(ValueError):
            rune_cargo.verify([], Path(tmp))

    def test_withdrawn_case_cannot_reclaim_a_passing_target_directly(self):
        forged = {**self.row, "status": "withdrawn"}
        with self.assertRaises(ValueError):
            rune_cargo.verify_output([forged], self.listing(), self.execution())

    def test_listing_alone_is_never_success(self):
        with self.assertRaises(ValueError):
            rune_cargo.verify_output([self.row], self.listing(), self.listing())

    def test_no_match_zero_tests_and_renamed_target_are_rejected(self):
        for listing, execution in [
            ("", ""),
            (self.header + "0 tests, 0 benchmarks\n", self.header + "running 0 tests\ntest result: ok. 0 passed; 0 failed; 0 ignored;\n"),
            (self.listing(name="chat::tests::renamed"), self.execution(name="chat::tests::renamed")),
        ]:
            with self.subTest(execution=execution), self.assertRaises(ValueError):
                rune_cargo.verify_output([self.row], listing, execution)

    def test_ignored_or_failed_named_run_does_not_count(self):
        for outcome in ["ignored", "ignored, requires hardware", "FAILED"]:
            with self.subTest(outcome=outcome), self.assertRaises(ValueError):
                rune_cargo.verify_output([self.row], self.listing(), self.execution(outcome=outcome))

    def test_wrong_binary_cannot_supply_a_named_pass(self):
        wrong = "     Running tests/profile.rs (target/debug/deps/profile-0123456789abcdef)\n"
        for listing, execution in [
            (self.listing(header=wrong), self.execution(header=wrong)),
            (self.listing(), self.execution(header=wrong)),
            (self.listing(header=wrong), self.execution()),
        ]:
            with self.subTest(listing=listing, execution=execution), self.assertRaises(ValueError):
                rune_cargo.verify_output([self.row], listing, execution)

    def test_integration_and_bin_selectors_match_their_own_running_headers(self):
        for binary, header in [
            ("test:profile", "     Running tests/profile.rs (target/debug/deps/profile-0123456789abcdef)\n"),
            ("bin:anima", "     Running unittests src/main.rs (target/debug/deps/anima-0123456789abcdef)\n"),
        ]:
            with self.subTest(binary=binary):
                row = copy.deepcopy(self.row)
                row["target"]["binary"] = binary
                self.assertIsNone(rune_cargo.verify_output([row], self.listing(header=header), self.execution(header=header)))

    def test_cross_package_library_success_is_rejected(self):
        wrong = self.header.replace("anima_runtime-", "other_package-")
        with self.assertRaises(ValueError):
            rune_cargo.verify_output([self.row], self.listing(header=wrong), self.execution(header=wrong))

    def test_nonzero_listing_or_execution_fails_even_with_pass_text(self):
        for failure_at in [0, 1]:
            with self.subTest(failure_at=failure_at), tempfile.TemporaryDirectory() as tmp:
                results = [
                    subprocess.CompletedProcess(["cargo"], 0, self.listing(), ""),
                    subprocess.CompletedProcess(["cargo"], 0, self.execution(), ""),
                ]
                results[failure_at].returncode = 101
                with patch.object(rune_cargo.subprocess, "run", side_effect=results), self.assertRaises(ValueError):
                    rune_cargo.verify([self.row], Path(tmp))


    def test_wrong_host_fails_before_cargo_is_started(self):
        self.row["original"]["platform"] = "windows"
        with tempfile.TemporaryDirectory() as tmp:
            with patch.object(rune_cargo.platform, "system", return_value="Linux"), patch.object(rune_cargo.subprocess, "run") as run:
                with self.assertRaises(ValueError):
                    rune_cargo.verify([self.row], Path(tmp))
                run.assert_not_called()

    def test_verify_batches_binaries_and_uses_actual_success_not_listing_only(self):
        profile = case("profile reopens", status="ported", feature="profile", line=22)
        profile["target"].update(binary="test:profile", name="reopens_profile")
        header = "     Running tests/profile.rs (target/debug/deps/profile-0123456789abcdef)\n"
        listing = self.listing() + self.listing(name="reopens_profile", header=header)
        execution = self.execution() + self.execution(name="reopens_profile", header=header)
        results = [subprocess.CompletedProcess(["cargo"], 0, output, "") for output in [listing, execution]]
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            with patch.object(rune_cargo.subprocess, "run", side_effect=results) as run:
                self.assertIsNone(rune_cargo.verify([self.row, profile], root))
                self.assertEqual(run.call_count, 2)
                for call in run.call_args_list:
                    command = call.args[0]
                    self.assertIn("--locked", command)
                    self.assertIn("--lib", command)
                    self.assertEqual(command[command.index("--test") + 1], "profile")
                    self.assertEqual(command[command.index("-p") + 1], "anima-runtime")
                    self.assertEqual(call.kwargs["cwd"], root)
                    self.assertNotIn(self.name, command)

    def test_app_proofs_enable_ui_test_feature_in_both_invocations(self):
        row = copy.deepcopy(self.row)
        row["target"].update(package="anima-app", binary="bin:anima")
        header = "     Running unittests src/main.rs (target/debug/deps/anima-0123456789abcdef)\n"
        results = [subprocess.CompletedProcess(["cargo"], 0, output, "") for output in [self.listing(header=header), self.execution(header=header)]]
        with tempfile.TemporaryDirectory() as tmp:
            with patch.object(rune_cargo.subprocess, "run", side_effect=results) as run:
                rune_cargo.verify([row], Path(tmp))
                self.assertEqual(run.call_count, 2)
                for call in run.call_args_list:
                    command = call.args[0]
                    self.assertEqual(command[command.index("--bin") + 1], "anima")
                    self.assertIn("ui-test", command[command.index("--features") + 1].split(","))


class CheckerCliTests(unittest.TestCase):
    def test_missing_previous_inventory_fails_before_running_cargo(self):
        with tempfile.TemporaryDirectory() as tmp:
            inventory = Path(tmp) / "inventory.jsonl"
            write_jsonl(inventory, checker.seal([case(status="ported")]))
            with patch.object(rune_cargo, "verify") as verify:
                self.assertNotEqual(run_main(["--root", tmp, "--inventory", str(inventory), "--compare", str(Path(tmp) / "absent.jsonl")]), 0)
                verify.assert_not_called()

    def test_completed_feature_is_verified_and_cargo_failure_reaches_cli(self):
        row = case(status="ported")
        row["audit"] = review()
        with tempfile.TemporaryDirectory() as tmp:
            inventory = Path(tmp) / "inventory.jsonl"
            write_jsonl(inventory, checker.seal([row, asset()]))
            with patch.object(rune_cargo, "verify") as verify:
                self.assertEqual(run_main(["--root", tmp, "--inventory", str(inventory), "--feature", "chat"]), 0)
                self.assertEqual(verify.call_args.args[0], [row])
                self.assertIsInstance(verify.call_args.args[1], Path)
            with patch.object(rune_cargo, "verify", side_effect=ValueError("target execution failed")):
                self.assertNotEqual(run_main(["--root", tmp, "--inventory", str(inventory), "--feature", "chat"]), 0)


    def test_check_baseline_compares_both_helpers_without_running_targets_or_writing(self):
        row = case()
        fixture = asset()
        with tempfile.TemporaryDirectory() as tmp:
            inventory = Path(tmp) / "inventory.jsonl"
            write_jsonl(inventory, checker.seal([row, fixture]))
            before = inventory.read_bytes()
            app_log, plugin_log = Path(tmp) / "app.jsonl", Path(tmp) / "plugin.jsonl"
            with patch.object(rune_flutter, "discover", return_value=[row]) as flutter, patch.object(rune_native, "discover", return_value=[fixture]) as native, patch.object(rune_cargo, "verify") as verify:
                self.assertEqual(run_main(["--root", tmp, "--inventory", str(inventory), "--check-baseline", str(app_log), str(plugin_log)]), 0)
                self.assertEqual(flutter.call_count, 1)
                self.assertEqual(native.call_count, 1)
                self.assertEqual(flutter.call_args.args[1:], (app_log, plugin_log))
                self.assertEqual(flutter.call_args.args[0], Path(tmp))
                self.assertEqual(native.call_args.args[0], Path(tmp))
                verify.assert_not_called()
            self.assertEqual(inventory.read_bytes(), before)

    def test_check_baseline_rejects_new_missing_and_drifted_source_cases(self):
        row = case()
        changed = copy.deepcopy(row)
        changed["original"]["digest"] = "f" * 64
        for discovered in [[], [row, case("new case", line=25)], [changed]]:
            with self.subTest(discovered=discovered), tempfile.TemporaryDirectory() as tmp:
                inventory = Path(tmp) / "inventory.jsonl"
                write_jsonl(inventory, checker.seal([row]))
                with patch.object(rune_flutter, "discover", return_value=discovered), patch.object(rune_native, "discover", return_value=[]), patch.object(rune_cargo, "verify") as verify:
                    self.assertNotEqual(run_main(["--root", tmp, "--inventory", str(inventory), "--check-baseline", "app.jsonl", "plugin.jsonl"]), 0)
                    verify.assert_not_called()

    def test_check_baseline_accepts_reviewed_current_alias_not_silent_original_edit(self):
        original = case(status="ported")
        discovered = case()
        discovered["original"].update(file="crates/anima-runtime/tests/chat.rs", line=18)
        mapped = copy.deepcopy(original)
        mapped.update(current=copy.deepcopy(discovered["original"]), reason="Reviewed runtime adaptation of the chat persistence case")
        with tempfile.TemporaryDirectory() as tmp:
            inventory = Path(tmp) / "inventory.jsonl"
            write_jsonl(inventory, checker.seal([mapped]))
            with patch.object(rune_flutter, "discover", return_value=[]), patch.object(rune_native, "discover", return_value=[discovered]), patch.object(rune_cargo, "verify") as verify:
                self.assertEqual(run_main(["--root", tmp, "--inventory", str(inventory), "--check-baseline", "app.jsonl", "plugin.jsonl"]), 0)
                verify.assert_not_called()


    def test_audit_only_is_read_only_and_never_executes_pending_replacements(self):
        row = case()
        row["audit"] = review()
        with tempfile.TemporaryDirectory() as tmp:
            inventory = Path(tmp) / "inventory.jsonl"
            write_jsonl(inventory, checker.seal([row]))
            before = inventory.read_bytes()
            with patch.object(rune_cargo, "verify") as verify:
                self.assertEqual(run_main(["--root", tmp, "--inventory", str(inventory), "--audit"]), 0)
                self.assertNotEqual(run_main(["--root", tmp, "--inventory", str(inventory), "--feature", "chat"]), 0)
                self.assertNotEqual(run_main(["--root", tmp, "--inventory", str(inventory), "--final"]), 0)
                verify.assert_not_called()
            self.assertEqual(inventory.read_bytes(), before)

    def test_completed_mapping_without_review_fails_feature_final_and_audit_before_cargo(self):
        with tempfile.TemporaryDirectory() as tmp:
            inventory = Path(tmp) / "inventory.jsonl"
            write_jsonl(inventory, checker.seal([case(status="ported")]))
            for gate in [["--feature", "chat"], ["--final"], ["--audit"]]:
                with self.subTest(gate=gate), patch.object(rune_cargo, "verify") as verify:
                    self.assertNotEqual(run_main(["--root", tmp, "--inventory", str(inventory), *gate]), 0)
                    verify.assert_not_called()

    def test_audit_of_completed_mapping_does_not_execute_its_target(self):
        row = case(status="ported")
        row["audit"] = review()
        with tempfile.TemporaryDirectory() as tmp:
            inventory = Path(tmp) / "inventory.jsonl"
            write_jsonl(inventory, checker.seal([row]))
            before = inventory.read_bytes()
            with patch.object(rune_cargo, "verify") as verify:
                self.assertEqual(run_main(["--root", tmp, "--inventory", str(inventory), "--audit"]), 0)
                verify.assert_not_called()
            self.assertEqual(inventory.read_bytes(), before)


class TemporarySources(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)

    def source(self, name, text):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")
        return path


class FlutterDiscoveryTests(TemporarySources):
    def setUp(self):
        super().setUp()
        self.app = self.source("apps/flutter/test/chat_test.dart", """import 'package:flutter_test/flutter_test.dart';
void main() {
  group('chat', () {
    test('sends hello', () { expect('hello'.length, 5); });
  });
}
""")
        self.plugin = self.source("packages/flutter_anima_render/test/render_test.dart", """import 'package:flutter_test/flutter_test.dart';
void main() {
  test('renderer releases handles', () { expect(2 - 1, 1); });
}
""")
        self.app_log = self.root / "app.jsonl"
        self.plugin_log = self.root / "plugin.jsonl"
        self.machine(self.app_log, self.app, "chat sends hello")
        self.machine(self.plugin_log, self.plugin, "renderer releases handles")

    def machine(self, destination, source, name, *, success=True, skipped=False, loading=False):
        suite = {"id": 0, "platform": "vm", "path": str(source)}
        events = [{"type": "start", "protocolVersion": "0.1.1", "runnerVersion": "1.25.0"}, {"type": "suite", "suite": suite}]
        if loading:
            events.extend([
                {"type": "testStart", "test": {"id": 0, "name": "loading " + str(source), "suiteID": 0, "groupIDs": [], "metadata": {"skip": False, "skipReason": None}, "line": None, "column": None, "url": None}},
                {"type": "testDone", "testID": 0, "result": "success", "skipped": False, "hidden": True},
            ])
        events.extend([
            {"type": "testStart", "test": {"id": 1, "name": name, "suiteID": 0, "groupIDs": [], "metadata": {"skip": skipped, "skipReason": "requires optional renderer" if skipped else None}, "line": 4 if source == self.app else 3, "column": 5, "url": source.as_uri()}},
            {"type": "testDone", "testID": 1, "result": "success", "skipped": skipped, "hidden": False},
            {"type": "done", "success": success},
        ])
        write_jsonl(destination, events)

    def discover(self):
        return rune_flutter.discover(self.root, self.app_log, self.plugin_log)

    def test_sources_include_untracked_nested_app_and_plugin_tests(self):
        self.source("apps/flutter/test/nested/voice_test.dart", "void main() {}\n")
        self.source("apps/flutter/test/support/fake.dart", "class Fake {}\n")
        self.assertEqual(rune_flutter.sources(self.root), {
            "apps/flutter/test/chat_test.dart", "apps/flutter/test/nested/voice_test.dart", "packages/flutter_anima_render/test/render_test.dart",
        })

    def test_machine_cases_join_source_and_exclude_loading_entries(self):
        self.machine(self.app_log, self.app, "chat sends hello", loading=True)
        rows = self.discover()
        self.assertEqual([row["original"]["name"] for row in rows], ["chat sends hello", "renderer releases handles"])
        self.assertTrue(all(row["status"] == "pending" for row in rows))
        original = rows[0]["original"]
        self.assertEqual(original["file"], "apps/flutter/test/chat_test.dart")
        self.assertIsNone(original["skip"])
        self.assertIn("hello", original["input"] + original["expect"])
        self.assertIn("5", original["expect"])
        self.assertEqual(len(original["digest"]), 64)

    def test_failed_or_truncated_machine_run_is_not_a_baseline(self):
        for success in [False, True]:
            with self.subTest(success=success):
                self.machine(self.app_log, self.app, "chat sends hello", success=success)
                if success:
                    events = self.app_log.read_text(encoding="utf-8").splitlines()
                    self.app_log.write_text("\n".join(events[:-1]) + "\n", encoding="utf-8")
                with self.assertRaises(ValueError):
                    self.discover()

    def test_complete_failed_case_requires_explicit_discovery_opt_in(self):
        self.machine(self.app_log, self.app, "chat sends hello", success=False)
        events = [json.loads(line) for line in self.app_log.read_text(encoding="utf-8").splitlines()]
        next(event for event in events if event["type"] == "testDone")["result"] = "failure"
        write_jsonl(self.app_log, events)
        with self.assertRaises(ValueError):
            self.discover()
        rows = rune_flutter.discover(self.root, self.app_log, self.plugin_log, allow_failures=True)
        self.assertEqual([row["original"]["name"] for row in rows], ["chat sends hello", "renderer releases handles"])
        self.assertTrue(all(row["status"] == "pending" and "target" not in row for row in rows))

    def test_conditionally_unregistered_case_is_not_silently_lost(self):
        self.source("apps/flutter/test/chat_test.dart", """import 'package:flutter_test/flutter_test.dart';
void main() {
  group('chat', () {
    test('sends hello', () { expect('hello'.length, 5); });
    if (const bool.fromEnvironment('OPTIONAL_AUDIO')) {
      test('optional voice', () { expect('voice'.length, 5); });
    }
  });
}
""")
        rows = self.discover()
        conditional = [row for row in rows if "optional voice" in row["original"]["name"]]
        self.assertEqual(len(conditional), 1)
        self.assertTrue(conditional[0]["original"]["skip"])
        self.assertNotIn("skip_review", conditional[0])

    def test_missing_unconditionally_registered_test_is_rejected(self):
        self.source("apps/flutter/test/missing_test.dart", "import 'package:flutter_test/flutter_test.dart';\nvoid main() { test('must be captured', () { expect(4, 4); }); }\n")
        with self.assertRaises(ValueError):
            self.discover()

    def test_skipped_machine_case_is_retained_for_explicit_review(self):
        self.source("apps/flutter/test/chat_test.dart", """import 'package:flutter_test/flutter_test.dart';
void main() {
  group('chat', () {
    test('sends hello', () { expect('hello'.length, 5); }, skip: 'requires optional renderer');
  });
}
""")
        self.machine(self.app_log, self.app, "chat sends hello", skipped=True)
        rows = self.discover()
        skipped = next(row for row in rows if row["original"]["name"] == "chat sends hello")
        self.assertIn("requires optional renderer", skipped["original"]["skip"])
        self.assertNotIn("skip_review", skipped)
        with self.assertRaises(ValueError):
            checker.validate(checker.seal(rows))


class NativeDiscoveryTests(TemporarySources):
    def test_rust_nested_and_ignored_cases_retain_their_behavior(self):
        self.source("crates/anima-daemon/src/lib.rs", """#[cfg(test)]
mod tests {
    #[test]
    fn stores_message() {
        let input = "hello";
        assert_eq!(input.len(), 5);
    }
    mod cancellation {
        #[test]
        #[ignore = "requires optional audio backend"]
        fn stops_turn() {
            let pending = false;
            assert!(!pending);
        }
    }
}
""")
        self.source("crates/anima-channel/tests/messages.rs", """#[test]
fn decodes_message() {
    let message = "hello";
    assert_eq!(message, "hello");
}
""")
        rows = rune_native.discover(self.root)
        by_name = {row["original"]["name"]: row for row in rows if "original" in row}
        self.assertEqual(set(by_name), {"tests::stores_message", "tests::cancellation::stops_turn", "decodes_message"})
        self.assertIn("hello", by_name["tests::stores_message"]["original"]["input"])
        self.assertIn("5", by_name["tests::stores_message"]["original"]["expect"])
        self.assertIn("optional audio backend", by_name["tests::cancellation::stops_turn"]["original"]["skip"])
        self.assertTrue(all(row["status"] == "pending" for row in by_name.values()))

    def test_retained_crate_counts_but_new_app_and_runtime_ports_do_not(self):
        self.source("crates/anima-store/src/lib.rs", """#[cfg(test)]
mod tests {
    #[test]
    fn reopens_saved_message() {
        let saved = Some("hello");
        assert_eq!(saved, Some("hello"));
    }
}
""")
        for crate in ["anima-runtime", "anima-app"]:
            self.source(f"crates/{crate}/src/lib.rs", """#[test]
fn replacement_reopens_saved_message() {
    let saved = Some("hello");
    assert_eq!(saved, Some("hello"));
}
""")
        rows = rune_native.discover(self.root)
        cases = [row for row in rows if "original" in row]
        self.assertEqual(
            [(row["original"]["file"], row["original"]["name"]) for row in cases],
            [("crates/anima-store/src/lib.rs", "tests::reopens_saved_message")],
        )
        self.assertEqual(cases[0]["status"], "pending")
        self.assertNotIn("target", cases[0])
        self.assertIn("hello", cases[0]["original"]["expect"])

    def test_relocated_provider_module_does_not_absorb_new_types_tests(self):
        legacy = "crates/anima-channel/src/provider.rs"
        moved = "crates/anima-types/src/provider.rs"
        retained = """#[cfg(test)]
mod tdd_w122_tests {
    #[test]
    fn state_requires_hash() { assert!(parse("missing hash").is_err()); }
}
"""
        self.source("crates/anima-channel/src/lib.rs", "mod provider;\n")
        old = self.source(legacy, retained)
        frozen, = rune_native.discover(self.root)
        frozen["audit"] = {"action": "keep", "risk": "Reject validation state without the required hash"}
        old.unlink()
        unrelated = "#[test] fn new_case() { assert!(parse_new().is_ok()); }\n"
        self.source("crates/anima-types/src/lib.rs", "mod provider; mod media;\n" + unrelated)
        self.source("crates/anima-types/src/media.rs", unrelated)
        provider = self.source(moved, retained + unrelated)
        current = {**frozen["original"], "file": moved}
        relocated = {**frozen, "current": current, "reason": "Provider values moved to the shared crate"}
        observed = rune_native.discover(self.root)
        self.assertEqual([row["original"] for row in observed], [current])
        self.assertEqual(checker._discovery_match([relocated], observed, additive=False), [relocated])
        self.assertEqual(checker.validate(checker.seal([relocated]), checker.seal([frozen])), [])
        provider.write_text(unrelated, encoding="utf-8")
        with self.assertRaises(ValueError):
            checker._discovery_match([relocated], rune_native.discover(self.root), additive=True)

    def test_cpp_controller_function_is_a_case_not_an_asset(self):
        self.source("packages/flutter_anima_render/linux/test/plugin_controller_test.cc", """#include <cassert>
static void test_pauses_hidden_view() {
    const bool visible = false;
    assert(!visible);
}
int main() {
    test_pauses_hidden_view();
    return 0;
}
""")
        rows = rune_native.discover(self.root)
        cases = [row for row in rows if "original" in row]
        self.assertEqual([row["original"]["name"] for row in cases], ["test_pauses_hidden_view"])
        self.assertIn("false", cases[0]["original"]["input"])
        self.assertIn("visible", cases[0]["original"]["expect"])

    def test_core_catalog_relocation_preserves_the_frozen_fixture_and_detects_drift(self):
        old = "crates/anima-daemon/assets/free-ai-catalog-baseline.json"
        new = "crates/anima-core/assets/free-ai-catalog-baseline.json"
        catalog = self.source(old, '{"models":["original"]}\n')
        frozen, = rune_native.discover(self.root)
        self.source("crates/anima-core/assets/unrelated.json", "{}\n")
        moved = catalog.rename(self.root / new)
        current = {**frozen["asset"], "file": new}
        relocated = {**frozen, "current": current, "reason": "Catalog ownership moved to core"}
        observed = rune_native.discover(self.root)
        self.assertEqual(observed, [{"asset": current}])
        with self.assertRaises(ValueError):
            checker._discovery_match([frozen], observed, additive=True)
        self.assertEqual(checker._discovery_match([relocated], observed, additive=False), [relocated])
        checker.validate(checker.seal([case(), relocated]), checker.seal([case(), frozen]))
        moved.write_text('{"models":[]}\n', encoding="utf-8")
        with self.assertRaises(ValueError):
            checker._discovery_match([relocated], rune_native.discover(self.root), additive=False)

    def test_fixtures_support_and_empty_swift_templates_are_assets_not_cases(self):
        fixture = self.source("crates/anima-channel/fixtures/golden/message.json", '{"text":"hello"}\n')
        self.source("apps/flutter/test/support/fakes.dart", "class FakeProvider {}\n")
        self.source("apps/flutter/test/fixtures/message.json", '{"text":"hello"}\n')
        self.source("apps/flutter/ios/RunnerTests/RunnerTests.swift", "import XCTest\nclass RunnerTests: XCTestCase {}\n")
        self.source("apps/flutter/macos/RunnerTests/RunnerTests.swift", "import XCTest\nclass RunnerTests: XCTestCase {}\n")
        rows = rune_native.discover(self.root)
        assets = {row["asset"]["file"]: row["asset"] for row in rows if "asset" in row}
        self.assertEqual(set(assets), {
            "crates/anima-channel/fixtures/golden/message.json", "apps/flutter/test/support/fakes.dart", "apps/flutter/test/fixtures/message.json",
            "apps/flutter/ios/RunnerTests/RunnerTests.swift", "apps/flutter/macos/RunnerTests/RunnerTests.swift",
        })
        self.assertEqual(assets[fixture.relative_to(self.root).as_posix()]["digest"], hashlib.sha256(fixture.read_bytes()).hexdigest())
        self.assertEqual(assets["apps/flutter/test/support/fakes.dart"]["kind"], "support")
        self.assertEqual(assets["apps/flutter/ios/RunnerTests/RunnerTests.swift"]["kind"], "template")
        self.assertFalse(any("original" in row for row in rows))


if __name__ == "__main__":
    unittest.main()
