#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Freeze legacy behaviors and verify their explicitly reviewed Rust replacements."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import subprocess
import sys
import tempfile

import rune_cargo
import rune_flutter
import rune_native


BASE = "dd22d8a3a5464ece82f954a0d4b7d5b56bfcb70c"
MAPPED_STATUSES = {"ported", "changed", "existing"}
STATUSES = MAPPED_STATUSES | {"pending", "retired", "withdrawn"}
# Only a reviewed, complete cohort may be withdrawn. Never derive approval from the inventory.
_PROVIDER_CUT = (683, "6d55548d2dff3fad7d35fbfbfdbfa9670fc0f6d4965e991f3b8edbc5479a156c")
PLATFORMS = {"linux", "windows", "macos", "android", "ios"}
ORIGINAL_KEYS = {"file", "line", "name", "input", "expect", "skip", "digest"}
CASE_KEYS = {"original", "feature", "status", "target", "reason", "skip_review",
             "retirement", "coverage", "current", "audit", "corrections", "decision"}
AUDIT_ACTIONS = {"keep", "strengthen", "adapt", "merge", "transport", "toolkit"}
DIGEST = re.compile(r"[0-9a-f]{64}\Z")
FEATURE = re.compile(r"[a-z][a-z0-9]*(?:-[a-z0-9]+)*\Z")
PACKAGE = re.compile(r"[A-Za-z0-9_][A-Za-z0-9_-]*\Z")


def _canonical(value: object) -> str:
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False,
                      allow_nan=False)


def _text(value: object, label: str) -> str:
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"{label} must be a nonempty string")
    if any(ord(char) < 32 and char not in "\n\t\r" for char in value):
        raise ValueError(f"{label} contains control characters")
    return value


def _path(value: object, label: str) -> str:
    value = _text(value, label)
    path = PurePosixPath(value)
    if (path.is_absolute() or "\\" in value or ":" in value or
            any(part in {"", ".", ".."} for part in value.split("/")) or
            any(ord(char) < 32 for char in value)):
        raise ValueError(f"{label} must be a normalized repository-relative POSIX path")
    return value


def _digest(value: object, label: str) -> None:
    if not isinstance(value, str) or DIGEST.fullmatch(value) is None:
        raise ValueError(f"{label} must be a lowercase SHA256 hex digest")


def _original(value: object, label: str) -> None:
    if not isinstance(value, dict):
        raise ValueError(f"{label} must be an original case object")
    if set(value) not in (ORIGINAL_KEYS, ORIGINAL_KEYS | {"platform"}):
        raise ValueError(f"{label} has missing or unknown fields")
    _path(value["file"], f"{label}.file")
    if type(value["line"]) is not int or value["line"] < 1:
        raise ValueError(f"{label}.line must be a positive integer")
    for field in ("name", "input", "expect"):
        _text(value[field], f"{label}.{field}")
    if value["skip"] is not None:
        _text(value["skip"], f"{label}.skip")
    _digest(value["digest"], f"{label}.digest")
    if "platform" in value and (not isinstance(value["platform"], str) or
                                value["platform"] not in PLATFORMS):
        raise ValueError(f"{label}.platform is not a supported platform")


def _asset(value: object, label: str) -> None:
    if not isinstance(value, dict) or set(value) != {"file", "kind", "digest"}:
        raise ValueError(f"{label} must contain exactly file, kind and digest")
    _path(value["file"], f"{label}.file")
    if not isinstance(value["kind"], str) or value["kind"] not in {"fixture", "template", "support"}:
        raise ValueError(f"{label}.kind must be fixture, template or support")
    _digest(value["digest"], f"{label}.digest")


def _target(value: object, label: str) -> None:
    if not isinstance(value, dict) or not {"package", "binary", "name"} <= set(value):
        raise ValueError(f"{label} requires package, binary and name")
    if set(value) - {"package", "binary", "name", "features"}:
        raise ValueError(f"{label} has unknown fields")
    if not isinstance(value["package"], str) or not PACKAGE.fullmatch(value["package"]):
        raise ValueError(f"{label}.package must be an exact Cargo package name")
    binary = value["binary"]
    if not isinstance(binary, str) or (binary != "lib" and
            re.fullmatch(r"(?:bin|test):[A-Za-z0-9_][A-Za-z0-9_-]*", binary) is None):
        raise ValueError(f"{label}.binary must be lib, bin:NAME or test:NAME")
    name = _text(value["name"], f"{label}.name")
    if name.startswith("-") or any(char.isspace() or ord(char) < 32 for char in name):
        raise ValueError(f"{label}.name must be an exact fully qualified test name")
    features = value.get("features", [])
    if not isinstance(features, list) or any(
            not isinstance(item, str) or re.fullmatch(r"[A-Za-z0-9_][A-Za-z0-9_/-]*", item) is None
            for item in features):
        raise ValueError(f"{label}.features must be a list of Cargo feature names")
    if len(set(features)) != len(features):
        raise ValueError(f"{label}.features contains duplicates")


def _audit(value: object, label: str) -> None:
    if not isinstance(value, dict):
        raise ValueError(f"{label} must be an audit object")
    action = value.get("action")
    if not isinstance(action, str) or action not in AUDIT_ACTIONS:
        raise ValueError(f"{label}.action must be keep, strengthen, adapt, merge, transport or toolkit")
    expected = {"action", "risk", "into"} if action == "merge" else {"action", "risk"}
    if set(value) != expected:
        raise ValueError(f"{label} has missing or unknown fields")
    _text(value["risk"], f"{label}.risk")
    if action == "merge":
        into = value["into"]
        if not isinstance(into, dict) or set(into) != {"file", "line", "name"}:
            raise ValueError(f"{label}.into requires exactly file, line and name")
        _path(into["file"], f"{label}.into.file")
        _text(into["name"], f"{label}.into.name")
        if type(into["line"]) is not int or into["line"] < 1:
            raise ValueError(f"{label}.into.line must be a positive integer")


def _identity(row: dict, *, current: bool = False) -> tuple:
    kind = "original" if "original" in row else "asset"
    value = row.get("current", row[kind]) if current else row[kind]
    if value is None:
        return (kind, None)
    if kind == "asset":
        return (kind, value["file"])
    return (kind, value["file"], value["name"], value["line"])


def _immutable(row: dict) -> dict:
    kind = "original" if "original" in row else "asset"
    return {kind: row[kind]}


def _manifest(body: list[dict]) -> dict:
    protected = sorted((_immutable(row) for row in body), key=_canonical)
    digest = hashlib.sha256(_canonical(protected).encode("utf-8")).hexdigest()
    return {"manifest": {"base": BASE, "count": len(body), "digest": digest}}


def _body(rows: list[dict], *, manifest: bool, allow_unreviewed: bool) -> list[dict]:
    if not isinstance(rows, list) or not rows:
        raise ValueError("inventory must contain cases and a manifest; empty corpus is not parity")
    body = []
    manifests = []
    seen = set()
    current_seen = set()
    withdrawals = []
    case_count = 0
    for number, row in enumerate(rows, 1):
        label = f"inventory row {number}"
        if not isinstance(row, dict):
            raise ValueError(f"{label} must be an object")
        if "manifest" in row:
            if set(row) != {"manifest"}:
                raise ValueError(f"{label} mixes manifest with case fields")
            manifests.append(row)
            continue
        if "original" in row:
            case_count += 1
            if not {"original", "feature", "status"} <= set(row) or set(row) - CASE_KEYS:
                raise ValueError(f"{label} has missing or unknown case fields")
            _original(row["original"], f"{label}.original")
            if not isinstance(row["feature"], str) or not FEATURE.fullmatch(row["feature"]):
                raise ValueError(f"{label}.feature must be a specific kebab-case feature")
            if not isinstance(row["status"], str) or row["status"] not in STATUSES:
                raise ValueError(f"{label}.status must be pending, ported, changed, existing, retired or withdrawn")
            for key in ("reason", "skip_review", "coverage"):
                if key in row:
                    _text(row[key], f"{label}.{key}")
            if "corrections" in row:
                corrections = row["corrections"]
                if not isinstance(corrections, list) or not corrections or "audit" not in row:
                    raise ValueError(f"{label}: corrections require an audit and a nonempty list of reasons")
                for reason in corrections:
                    _text(reason, f"{label}.corrections reason")
            if row["status"] == "pending" and ("target" in row or "coverage" in row):
                raise ValueError(f"{label}: pending cases cannot claim a target or coverage")
            if row["status"] == "withdrawn":
                if row.get("decision") != "openai-compatible-and-local-only":
                    raise ValueError(f"{label}: withdrawal requires the reviewed provider decision")
                if "current" not in row or row["current"] is not None or "audit" not in row:
                    raise ValueError(f"{label}: withdrawal requires current:null and the original audit")
                if "target" in row or "coverage" in row or "retirement" in row:
                    raise ValueError(f"{label}: withdrawal cannot claim a target, coverage or retirement")
                prefix, _, explanation = row.get("reason", "").partition(": ")
                if prefix != "ProviderCut" or not explanation.strip():
                    raise ValueError(f"{label}: withdrawal requires a ProviderCut: explanation")
                withdrawals.append(row)
            elif "decision" in row:
                raise ValueError(f"{label}: decision is only valid for withdrawn cases")
            if (row["original"]["skip"] is not None and "skip_review" not in row
                    and (not allow_unreviewed or row["status"] == "withdrawn")):
                raise ValueError(f"{label}: skipped original requires explicit skip_review")
            if "target" in row:
                _target(row["target"], f"{label}.target")
            if row["status"] == "retired":
                if (not isinstance(row.get("retirement"), str) or
                        row["retirement"] not in {"transport", "toolkit"} or not row.get("reason")):
                    raise ValueError(f"{label}: retirement requires transport/toolkit and a reason")
                if "target" in row:
                    raise ValueError(f"{label}: retired cases cannot claim a passing target")
            else:
                if "retirement" in row:
                    raise ValueError(f"{label}: retirement is only valid for retired cases")
                if row["status"] in MAPPED_STATUSES and "target" not in row:
                    raise ValueError(f"{label}: mapped case requires an exact target")
            if row["status"] == "changed" and not row.get("reason"):
                raise ValueError(f"{label}: changed behavior requires a reason")
            if "audit" in row:
                _audit(row["audit"], f"{label}.audit")
                action = row["audit"]["action"]
                if row["status"] == "retired" and action != row["retirement"]:
                    raise ValueError(f"{label}: audited retirement requires a matching transport/toolkit action")
                if (action == "strengthen" and row["status"] in MAPPED_STATUSES
                        and not row.get("coverage")):
                    raise ValueError(f"{label}: strengthen requires explicit coverage of the stronger outcome")
            if "current" in row:
                if not row.get("reason"):
                    raise ValueError(f"{label}: current source mapping requires a reason")
                if row["status"] == "pending" and (row["current"] is None or "audit" not in row):
                    raise ValueError(f"{label}: pending cases must retain a live, reviewed source")
                if row["current"] is not None:
                    _original(row["current"], f"{label}.current")
                    if row["current"]["skip"] is not None and "skip_review" not in row and not allow_unreviewed:
                        raise ValueError(f"{label}: skipped current source requires explicit skip_review")
        elif "asset" in row:
            if set(row) - {"asset", "current", "reason"}:
                raise ValueError(f"{label} has unknown asset fields")
            _asset(row["asset"], f"{label}.asset")
            if "reason" in row:
                _text(row["reason"], f"{label}.reason")
            if "current" in row:
                if not row.get("reason"):
                    raise ValueError(f"{label}: asset relocation requires a reason")
                _asset(row["current"], f"{label}.current")
        else:
            raise ValueError(f"{label} is neither a case, asset nor manifest")
        identity = _identity(row)
        if identity in seen:
            raise ValueError(f"{label}: duplicate frozen identity")
        seen.add(identity)
        effective = _identity(row, current=True)
        if effective[1] is not None:
            if effective in current_seen:
                raise ValueError(f"{label}: duplicate current source identity")
            current_seen.add(effective)
        body.append(row)
    if not case_count:
        raise ValueError("inventory contains no cases; assets do not establish parity")
    if withdrawals:
        if any(_identity(row) in current_seen for row in withdrawals):
            raise ValueError("a withdrawn original cannot be another case's live source")
        # Full frozen inputs, assertions and metadata, sorted independently of ledger order.
        digest = hashlib.sha256()
        for original in sorted(_canonical(row["original"]) for row in withdrawals):
            digest.update(original.encode("utf-8"))
            digest.update(b"\n")
        if (len(withdrawals), digest.hexdigest()) != _PROVIDER_CUT:
            raise ValueError("withdrawals do not match the complete reviewed provider cohort")
    if manifest:
        if len(manifests) != 1:
            raise ValueError("inventory requires exactly one manifest")
        value = manifests[0]["manifest"]
        if not isinstance(value, dict) or set(value) != {"base", "count", "digest"}:
            raise ValueError("manifest requires exactly base, count and digest")
        if type(value["count"]) is not int or value["count"] < 1:
            raise ValueError("manifest count must be a positive integer")
        _digest(value["digest"], "manifest.digest")
        if manifests[0] != _manifest(body):
            raise ValueError("manifest mismatch: frozen originals/assets changed, disappeared or were added; use additive baseline discovery")
    elif manifests:
        raise ValueError("seal expects rows without a manifest")
    return body


def seal(rows: list[dict]) -> list[dict]:
    """Seal immutable originals/assets; pending skips remain available for manual review."""
    body = _body(rows, manifest=False, allow_unreviewed=True)
    return [*body, _manifest(body)]


def _compare(body: list[dict], previous: list[dict]) -> None:
    old_body = _body(previous, manifest=True, allow_unreviewed=True)
    by_id = {_identity(row): row for row in body}
    for old in old_body:
        identity = _identity(old)
        if identity not in by_id:
            raise ValueError("previous inventory frozen identity was removed or changed; retain originals and use current for relocation")
        row = by_id.pop(identity)
        if _immutable(row) != _immutable(old):
            raise ValueError("previous inventory original/asset changed; preserve it verbatim")
        if "original" not in row:
            if "current" in old and "current" not in row:
                raise ValueError("previous asset relocation was silently removed")
            continue
        if old["status"] == "withdrawn" and row != old:
            raise ValueError("a product withdrawal cannot be reactivated or rewritten")
        if row["status"] == "withdrawn" and any(
                row.get(key) != old.get(key) for key in ("feature", "audit", "skip_review", "corrections")):
            raise ValueError("withdrawal must preserve the previous feature, audit, skip review and corrections")
        if old["feature"] != row["feature"] and not row.get("reason"):
            raise ValueError("feature reclassification requires a reason")
        # A standing relocation or retirement reason is not a review of a false
        # credit. Keep each correction even after the case is credited again.
        previous_reasons = old.get("corrections")
        reasons = row.get("corrections")
        reopened = old["status"] != "pending" and row["status"] == "pending"
        if reopened:
            if not reasons or reasons[:-1] != (previous_reasons or []):
                raise ValueError("reopening a reviewed case requires appending one correction reason")
        elif reasons != previous_reasons:
            raise ValueError("correction history must be retained and only extended when reopening a case")
        if "skip_review" in old and "skip_review" not in row:
            raise ValueError("previous skip review was removed")
        if "audit" in old and "audit" not in row:
            raise ValueError("previous audit review was removed")
        if "current" in old and "current" not in row:
            raise ValueError("previous current source mapping was silently removed")
        if old["status"] != "pending" and not reopened and (
                old["status"] != row["status"] or old.get("target") != row.get("target")) and not row.get("reason"):
            raise ValueError("reviewed mapping/status transition requires a reason")
    if any(row.get("status") == "withdrawn" for row in by_id.values()):
        raise ValueError("withdrawal requires a previously inventoried original")


def validate(rows: list[dict], previous: list[dict] | None = None, *,
             feature: str | None = None, final: bool = False) -> list[dict]:
    """Validate the complete ledger and return mapped cases requiring Cargo proof."""
    body = _body(rows, manifest=True, allow_unreviewed=False)
    if previous is not None:
        _compare(body, previous)
    if feature is not None and final:
        raise ValueError("choose either a feature gate or the final all-feature gate")
    if feature is not None and (not isinstance(feature, str) or not FEATURE.fullmatch(feature)):
        raise ValueError("feature must be a specific kebab-case feature")
    cases = [row for row in body if "original" in row]
    selected = [row for row in cases if feature is None or row["feature"] == feature]
    if not selected:
        raise ValueError("feature selection matched zero cases")
    if final and any(row["status"] == "pending" for row in cases):
        raise ValueError("final parity requires zero pending cases across all features")
    if feature is not None and any(row["status"] == "pending" for row in selected):
        raise ValueError("feature parity requires zero pending cases in the selected feature")
    targets: dict[tuple, list[dict]] = {}
    for row in cases:
        if row["status"] not in MAPPED_STATUSES:
            continue
        target = row["target"]
        identity = (target["package"], target["binary"], target["name"])
        targets.setdefault(identity, []).append(row)
    for mapped in targets.values():
        if len(mapped) > 1:
            coverage = [row.get("coverage") for row in mapped]
            if any(not value for value in coverage) or len(set(coverage)) != len(coverage):
                raise ValueError("many-to-one target mapping requires distinct explicit coverage for every original input/expectation pair")
    return [row for row in selected if row["status"] in MAPPED_STATUSES]


def validate_audit(rows: list[dict], *, feature: str | None = None) -> list[dict]:
    """Require meaningfulness reviews, independently of replacement passing status."""
    body = _body(rows, manifest=True, allow_unreviewed=True)
    if feature is not None and (not isinstance(feature, str) or not FEATURE.fullmatch(feature)):
        raise ValueError("feature must be a specific kebab-case feature")
    cases = [row for row in body if "original" in row]
    selected = [row for row in cases if feature is None or row["feature"] == feature]
    if not selected:
        raise ValueError("feature selection matched zero cases")
    identities = {_identity(row): row["status"] for row in cases}
    merges = {}
    for row in cases:
        audit = row.get("audit")
        if audit is None or audit["action"] != "merge":
            continue
        into = audit["into"]
        target = ("original", into["file"], into["name"], into["line"])
        identity = _identity(row)
        if target not in identities:
            raise ValueError("audit merge target must identify another frozen original case")
        if target == identity:
            raise ValueError("audit merge cannot target itself")
        if identities[target] == "withdrawn" and row["status"] != "withdrawn":
            raise ValueError("a retained audit cannot merge into a withdrawn case")
        merges[identity] = target
    checked = set()
    for identity in merges:
        chain = set()
        while identity in merges and identity not in checked:
            if identity in chain:
                raise ValueError("audit merge targets contain a cycle")
            chain.add(identity)
            identity = merges[identity]
        checked.update(chain)
    if any("audit" not in row for row in selected):
        raise ValueError("audit requires a meaningfulness review for every selected case")
    return selected


def _pairs(pairs: list[tuple]) -> dict:
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("inventory JSON contains a duplicate object key")
        result[key] = value
    return result


def _read(path: Path) -> list[dict]:
    try:
        text = path.read_text(encoding="utf-8")
    except OSError as error:
        raise ValueError(f"cannot read inventory {path}: {error.strerror}") from error
    rows = []
    for number, line in enumerate(text.splitlines(), 1):
        if not line.strip():
            raise ValueError(f"inventory {path}, line {number}: blank JSONL row")
        try:
            rows.append(json.loads(line, object_pairs_hook=_pairs,
                                   parse_constant=lambda _: (_ for _ in ()).throw(ValueError("nonfinite JSON value"))))
        except (ValueError, json.JSONDecodeError) as error:
            raise ValueError(f"inventory {path}, line {number}: invalid JSON object") from error
    return rows


def _write_atomic(path: Path, rows: list[dict]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    temporary = None
    try:
        with tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", newline="\n",
                                         dir=path.parent, prefix=f".{path.name}.",
                                         suffix=".tmp", delete=False) as stream:
            temporary = Path(stream.name)
            for row in rows:
                stream.write(_canonical(row) + "\n")
            stream.flush()
            os.fsync(stream.fileno())
        os.replace(temporary, path)
        temporary = None
        if hasattr(os, "O_DIRECTORY"):
            descriptor = os.open(path.parent, os.O_RDONLY | os.O_DIRECTORY)
            try:
                os.fsync(descriptor)
            finally:
                os.close(descriptor)
    finally:
        if temporary is not None:
            temporary.unlink(missing_ok=True)


def _discover(root: Path, logs: list[str], *, baseline: bool) -> list[dict]:
    app, plugin = (Path(path).resolve() for path in logs)
    flutter = (rune_flutter.discover(root, app, plugin, allow_failures=True)
               if baseline else rune_flutter.discover(root, app, plugin))
    rows = [*flutter, *rune_native.discover(root)]
    _body(rows, manifest=False, allow_unreviewed=True)
    return rows


def _discovery_match(body: list[dict], discovered: list[dict], *, additive: bool) -> list[dict]:
    """Compare discovery to explicit current records, never rewriting frozen originals."""
    effective = {_identity(row, current=True): row for row in body
                 if _identity(row, current=True)[1] is not None}
    originals = {_identity(row): row for row in body}
    incoming = {_identity(row): row for row in discovered}

    def signature(value: dict) -> tuple:
        return (value["file"], value["name"], value["input"], value["expect"],
                value["skip"], value["digest"], value.get("platform"))

    expected_signatures: dict[tuple, list[tuple]] = {}
    incoming_signatures: dict[tuple, list[tuple]] = {}
    for identity, row in effective.items():
        if "original" in row:
            value = row.get("current", row["original"])
            expected_signatures.setdefault(signature(value), []).append(identity)
    withdrawn = {signature(row["original"]) for row in body if row.get("status") == "withdrawn"}
    for identity, row in incoming.items():
        if "original" in row:
            key = signature(row["original"])
            if (originals.get(identity, {}).get("status") == "withdrawn" or
                    key in withdrawn and key not in expected_signatures):
                raise ValueError("discovery found a withdrawn source, possibly at a new line")
            incoming_signatures.setdefault(key, []).append(identity)
    matched = set()
    for identity, row in effective.items():
        kind = "original" if "original" in row else "asset"
        expected = row.get("current", row[kind])
        if identity in incoming and expected == incoming[identity][kind]:
            matched.add(identity)
            continue
        if kind == "original":
            key = signature(expected)
            candidates = incoming_signatures.get(key, [])
            if len(expected_signatures[key]) == 1 and len(candidates) == 1:
                matched.add(candidates[0])
                continue
        if identity not in incoming:
            raise ValueError("discovery is missing an inventoried current case/asset; retain original and record an explicit reviewed current relocation/removal")
        raise ValueError("discovery source drift requires an explicit reviewed current record and reason")
    additions = []
    for identity, row in incoming.items():
        if identity in matched:
            continue
        if identity in effective:
            raise ValueError("discovery source drift requires an explicit reviewed current record and reason")
        if identity in originals:
            raise ValueError("discovery found a frozen original after explicit relocation/removal; resolve current mapping rather than re-adding it")
        additions.append(row)
    if additions and not additive:
        raise ValueError("discovery contains new cases/assets; capture them with additive --baseline before checking parity")
    return [*body, *additions]


def _git(root: Path, *args: str) -> subprocess.CompletedProcess:
    return subprocess.run(["git", "-C", str(root), *args], capture_output=True,
                          text=True, encoding="utf-8", errors="replace", check=False)


def _check_git_baseline(root: Path, path: Path, body: list[dict]) -> None:
    """Keep tracked baseline source files covered when the known base is available."""
    try:
        present = _git(root, "cat-file", "-e", f"{BASE}^{{commit}}")
    except OSError:
        return
    if present.returncode:
        return
    listing = _git(root, "ls-tree", "-r", "--name-only", "-z", BASE)
    if listing.returncode:
        raise ValueError("cannot enumerate tracked files at the frozen git baseline")
    files = listing.stdout.split("\0")
    expected = set()
    dart_roots = ("apps/flutter/test/", "packages/flutter_anima_render/test/")
    fixture_roots = ("crates/anima-channel/fixtures/", "crates/anima-daemon/fixtures/",
                     "crates/anima-channel/assets/", "crates/anima-daemon/assets/",
                     "crates/anima-channel/tests/fixtures/", "crates/anima-daemon/tests/fixtures/")
    swift = {"apps/flutter/ios/RunnerTests/RunnerTests.swift", "apps/flutter/macos/RunnerTests/RunnerTests.swift"}
    cpp = "packages/flutter_anima_render/linux/test/"
    for file in files:
        if (file.startswith(dart_roots) or
                file.startswith(fixture_roots) or file in swift or
                file.startswith(cpp) and file.endswith(".cc")):
            expected.add(file)
    test_attribute = (r"^[[:space:]]*#\[([[:alnum:]_]+::)*(test|rstest)([^[:alnum:]_]|$)"
                      r"|^[[:space:]]*#\[cfg_attr\(.*([[:space:],]|::)test([[:space:],)]|$)")
    rust = _git(root, "grep", "-l", "-E", test_attribute, BASE,
                "--", "crates/anima-daemon/**/*.rs", "crates/anima-channel/**/*.rs")
    if rust.returncode not in {0, 1}:
        raise ValueError("cannot enumerate test-bearing Rust files at the frozen git baseline")
    expected.update(line.removeprefix(BASE + ":") for line in rust.stdout.splitlines())
    represented = {row.get("original", row.get("asset"))["file"] for row in body}
    missing = expected - represented
    if missing:
        raise ValueError(f"frozen git baseline has {len(missing)} unrepresented source/asset files; restore original inventory rows before baseline capture")
    try:
        relative = path.resolve().relative_to(root).as_posix()
    except ValueError:
        return
    ledger = _git(root, "show", f"{BASE}:{relative}")
    if ledger.returncode == 0:
        try:
            old = [json.loads(line, object_pairs_hook=_pairs) for line in ledger.stdout.splitlines()]
        except ValueError as error:
            raise ValueError("tracked original baseline inventory is malformed") from error
        _compare(body, old)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parent.parent,
                        help="repository root (default: script parent)")
    parser.add_argument("--inventory", type=Path, default=Path("docs/rune-test-parity.jsonl"))
    operation = parser.add_mutually_exclusive_group()
    operation.add_argument("--baseline", nargs=2, metavar=("APP", "PLUGIN"),
                           help="add discovered pending cases/assets; never claim parity")
    operation.add_argument("--check-baseline", nargs=2, metavar=("APP", "PLUGIN"),
                           help="require exact current discovery without writing")
    operation.add_argument("--audit", action="store_true",
                           help="check all meaningfulness reviews without executing Cargo")
    parser.add_argument("--compare", type=Path, help="optional existing previous ledger to protect frozen rows")
    parser.add_argument("--feature", help="gate one completed feature")
    parser.add_argument("--final", action="store_true", help="gate zero pending cases overall")
    args = parser.parse_args(argv)
    if (args.baseline or args.audit) and (args.feature is not None or args.final):
        parser.error("--baseline and --audit are standalone; run --feature/--final separately after manual review")
    if args.feature is not None and args.final:
        parser.error("choose either --feature or --final")
    root = args.root.resolve()
    inventory = args.inventory if args.inventory.is_absolute() else root / args.inventory
    try:
        previous_path = args.compare
        if previous_path is not None and not previous_path.is_absolute():
            previous_path = root / previous_path
        previous = _read(previous_path) if previous_path is not None else None
        if args.baseline:
            if inventory.exists():
                existing = _read(inventory)
                body = _body(existing, manifest=True, allow_unreviewed=True)
            else:
                body = []
            discovered = _discover(root, args.baseline, baseline=True)
            combined = _discovery_match(body, discovered, additive=True)
            rows = seal(combined)
            if previous is not None:
                _compare(combined, previous)
            _check_git_baseline(root, inventory, combined)
            _write_atomic(inventory, rows)
            cases = [row for row in combined if "original" in row]
            skips = sum(row["original"]["skip"] is not None and "skip_review" not in row for row in cases)
            print(f"Captured {len(cases)} cases and {len(combined) - len(cases)} assets; "
                  f"{skips} skips await manual review. Discovery only: parity not verified.")
            return 0
        rows = _read(inventory)
        if args.audit:
            body = _body(rows, manifest=True, allow_unreviewed=True)
            if previous is not None:
                _compare(body, previous)
            reviewed = validate_audit(rows)
            print(f"Validated review metadata for {len(reviewed)} cases; "
                  "no replacement cases executed, parity not verified.")
            return 0
        if args.check_baseline:
            body = _body(rows, manifest=True, allow_unreviewed=True)
            if previous is not None:
                _compare(body, previous)
            discovered = _discover(root, args.check_baseline, baseline=False)
            _discovery_match(body, discovered, additive=False)
            _check_git_baseline(root, inventory, body)
            if args.feature is None and not args.final:
                print("Current discovery matches the frozen inventory; "
                      "no replacement cases executed, parity not verified.")
                return 0
        selected = validate(rows, previous, feature=args.feature, final=args.final)
        if args.feature is not None or args.final:
            validate_audit(rows, feature=args.feature)
        if selected:
            rune_cargo.verify(selected, root)
            print(f"Verified {len(selected)} explicitly mapped cases against executed Cargo targets.")
            if args.feature is None and not args.final:
                pending = sum(row.get("status") == "pending" for row in rows)
                print(f"{pending} pending; no feature or final parity gate requested.")
        elif args.feature is not None or args.final:
            raise ValueError("zero executable replacement cases selected; retirement or withdrawal is not a passing test run")
        else:
            cases = [row for row in rows if "original" in row]
            pending = sum(row["status"] == "pending" for row in cases)
            print(f"Inventory valid: {len(cases)} cases, {pending} pending; "
                  "no replacement cases executed, parity not verified.")
        return 0
    except (ValueError, OSError, UnicodeError) as error:
        print(f"rune parity: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
