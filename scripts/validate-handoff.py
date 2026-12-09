#!/usr/bin/env python3
"""Validate a lane handoff artifact (`_lane.jsonl`) per AGENTS.md §§11.7/11.10/11.12/11.13.

One committed definition of the nested-wave reporting schema. Lane leads run
this before emitting (exit 0 only); the coordinator re-runs it at admission.

Usage: validate-handoff.py <lane _lane.jsonl> <matrix.md> <rulings.jsonl>

Checks (each failure prints `FAIL <check>: <detail>`; exit non-zero if any):
  json_lines         every non-blank line parses as JSON
  trailing_gate      last line is the gate object: status/owned_files/dispatch/
                     gate_check/lane_id present and typed, status in gate enum,
                     and rulings_head matches ^[A-Z]-?[0-9]+[a-z]?@[0-9a-f]{12}$
                     against the head recomputed from the rulings file
                     (<last-ruling-id>@<sha256(rulings file)[:12]>)
  item_schema        item lines carry the closed field set for their kind
                     (file / verb / caller) with verdict, gap, confidence and
                     dispatch_state values from the frozen allowlists below
  fileset_equality   item-line file set (and gate owned_files) equals the
                     lane's matrix row exactly, one line per item, no doubles
  evidence_refs      every evidence_ref resolves: a frozen:<hex> / bare 64-hex
                     token prefix-matching the gate frozen_evidence_sha, an
                     existing repo path, or a <verb|flutter>-inventory reference
  worker_refs        gate workers map present; each entry classifies as
                     spawned-worker (delivered*), lead-executed fallback
                     (spawn-blocked-executed-by-lead), or missing; dict file
                     refs must exist on disk. Counts are reported, never
                     derived from the matrix budget (§11.10 flattened mode).

Frozen allowlists (normative — amend here, nowhere else):
  verdict        DELETE-READY | BLOCKED
  gap (file)     live-consumers | no-verb | wrapper-only | ambiguous |
                 unverified-straggler | dynamic-import-risk | partial-coverage
                 (null iff DELETE-READY; non-null enum iff BLOCKED)
  confidence     high | med | low
  dispatch_state never-dispatched | lost-after-dispatch (provisional lines;
                 a provisional line may not carry DELETE-READY, §11.13)
  gate status    complete | aborted
  spec_kind      new-screen | extend-screen (caller lines)

Item-line kinds, classified by key (file wins over verb; §11.7 closed set):
  file   required: file verdict gap confidence prod_consumers test_consumers
                    co_delete verb flutter_caller anchors evidence_ref
         optional: unblock lane_adjusted dispatch_state
         provisional (dispatch_state present) required drops to:
                    file verdict gap confidence dispatch_state evidence_ref
  verb   required: verb evidence_ref
         optional: verb_name handler_area gateway_anchor request_shape
                    response_shape allowlist_notes tests_required
                    unblocks_files anchors claim_check gap sub_scope verdict
                    confidence dispatch_state
  caller required: caller spec_kind target_file evidence_ref
         optional: daemon_verb fn_signatures unblocks_files anchors gap
                    verdict confidence dispatch_state

A gap of unverified-straggler without dispatch_state is a FAIL: every
provisional line states its dispatch state explicitly (§11.10/§11.13).
"""

import hashlib
import json
import re
import sys
from collections import Counter
from pathlib import Path

VERDICTS = {"DELETE-READY", "BLOCKED"}
GAPS = {
    "live-consumers",
    "no-verb",
    "wrapper-only",
    "ambiguous",
    "unverified-straggler",
    "dynamic-import-risk",
    "partial-coverage",
}
CONFIDENCE = {"high", "med", "low"}
DISPATCH_STATES = {"never-dispatched", "lost-after-dispatch"}
GATE_STATUSES = {"complete", "aborted"}
SPEC_KINDS = {"new-screen", "extend-screen"}
UNBLOCK_KEYS = {"daemon_verbs", "flutter_callers", "ts_plan"}

FILE_REQUIRED = {
    "file", "verdict", "gap", "confidence", "prod_consumers", "test_consumers",
    "co_delete", "verb", "flutter_caller", "anchors", "evidence_ref",
}
FILE_OPTIONAL = {"unblock", "lane_adjusted", "dispatch_state"}
FILE_PROVISIONAL_REQUIRED = {
    "file", "verdict", "gap", "confidence", "dispatch_state", "evidence_ref",
}
VERB_REQUIRED = {"verb", "evidence_ref"}
VERB_OPTIONAL = {
    "verb_name", "handler_area", "gateway_anchor", "request_shape",
    "response_shape", "allowlist_notes", "tests_required", "unblocks_files",
    "anchors", "claim_check", "gap", "sub_scope", "verdict", "confidence",
    "dispatch_state",
}
CALLER_REQUIRED = {"caller", "spec_kind", "target_file", "evidence_ref"}
CALLER_OPTIONAL = {
    "daemon_verb", "fn_signatures", "unblocks_files", "anchors", "gap",
    "verdict", "confidence", "dispatch_state",
}

RULINGS_HEAD_RE = re.compile(r"^[A-Z]-?[0-9]+[a-z]?@[0-9a-f]{12}$")
GATE_KEYS = {"status", "owned_files", "dispatch", "gate_check"}

failures = 0


def fail(check, detail):
    global failures
    failures += 1
    print(f"FAIL {check}: {detail}")


def is_int(v):
    return isinstance(v, int) and not isinstance(v, bool)


def is_str_list(v):
    return isinstance(v, list) and all(isinstance(x, str) for x in v)


def is_gate(obj):
    return isinstance(obj, dict) and GATE_KEYS.issubset(obj)


# --- check 1: every line parses -------------------------------------------------
def check_json_lines(lines):
    parsed = []
    for lineno, text in lines:
        try:
            parsed.append((lineno, json.loads(text)))
        except json.JSONDecodeError as e:
            fail("json_lines", f"line {lineno}: invalid JSON ({e.msg})")
            parsed.append((lineno, None))
    return parsed


# --- check 2: trailing gate + rulings_head --------------------------------------
def recompute_rulings_head(path):
    try:
        data = Path(path).read_bytes()
    except OSError as e:
        return None, f"cannot read rulings file ({e.strerror or e})"
    nonblank = [ln for ln in data.decode("utf-8", "replace").splitlines() if ln.strip()]
    if not nonblank:
        return None, "rulings file is empty; no head to recompute"
    try:
        last = json.loads(nonblank[-1])
    except json.JSONDecodeError:
        return None, "last rulings line is not valid JSON; no ruling id"
    rid = last.get("id") if isinstance(last, dict) else None
    if not isinstance(rid, str) or not rid:
        return None, "last rulings line has no id; no head to recompute"
    return f"{rid}@{hashlib.sha256(data).hexdigest()[:12]}", None


def check_trailing_gate(gate, rulings_path):
    if gate is None:
        fail("trailing_gate", "missing trailing gate line (last non-blank line is not an object with status/owned_files/dispatch/gate_check)")
        return
    for key in ("status", "owned_files", "dispatch", "gate_check", "lane_id"):
        if key not in gate:
            fail("trailing_gate", f"gate missing required field {key!r}")
    if "status" in gate and gate["status"] not in GATE_STATUSES:
        fail("trailing_gate", f"status {gate['status']!r} not in {sorted(GATE_STATUSES)}")
    if "owned_files" in gate and not is_str_list(gate["owned_files"]):
        fail("trailing_gate", "owned_files must be a list of strings")
    for key in ("dispatch", "gate_check", "lane_id"):
        if key in gate and not (isinstance(gate[key], str) and gate[key].strip()):
            fail("trailing_gate", f"{key} must be a non-empty string")
    head = gate.get("rulings_head")
    if not isinstance(head, str) or not head:
        fail("trailing_gate", "rulings_head missing (pre-Amendment-2 artifact; §11.12 requires <last-ruling-id>@<sha256[:12]>)")
        return
    if not RULINGS_HEAD_RE.match(head):
        fail("trailing_gate", f"rulings_head {head!r} does not match {RULINGS_HEAD_RE.pattern}")
        return
    expected, err = recompute_rulings_head(rulings_path)
    if err:
        fail("trailing_gate", f"rulings_head unverifiable: {err}")
    elif head != expected:
        fail("trailing_gate", f"rulings_head {head!r} != recomputed escrow head {expected!r}")


# --- check 3: item schema ---------------------------------------------------------
def item_kind(obj):
    if not isinstance(obj, dict):
        return None
    if "file" in obj:
        return "file"
    if "caller" in obj:
        return "caller"
    if "verb" in obj:
        return "verb"
    return None


def check_item_schema(items):
    for lineno, obj in items:
        where = f"line {lineno}"
        kind = item_kind(obj)
        if kind is None:
            keys = sorted(obj) if isinstance(obj, dict) else type(obj).__name__
            fail("item_schema", f"{where}: not a file/verb/caller item line (keys: {keys})")
            continue
        provisional = "dispatch_state" in obj
        if kind == "file":
            required = FILE_PROVISIONAL_REQUIRED if provisional else FILE_REQUIRED
            allowed = FILE_REQUIRED | FILE_OPTIONAL
        elif kind == "verb":
            required, allowed = VERB_REQUIRED, VERB_REQUIRED | VERB_OPTIONAL
        else:
            required, allowed = CALLER_REQUIRED, CALLER_REQUIRED | CALLER_OPTIONAL
        extra = sorted(set(obj) - allowed)
        if extra:
            fail("item_schema", f"{where}: {kind} line has fields outside the closed set: {extra}")
        missing = sorted(required - set(obj))
        if missing:
            fail("item_schema", f"{where}: {kind} line missing required fields: {missing}")

        if provisional and obj.get("dispatch_state") not in DISPATCH_STATES:
            fail("item_schema", f"{where}: dispatch_state {obj.get('dispatch_state')!r} not in {sorted(DISPATCH_STATES)}")
        if obj.get("gap") == "unverified-straggler" and not provisional:
            fail("item_schema", f"{where}: provisional unverified-straggler line without dispatch_state (never-dispatched|lost-after-dispatch, §11.10)")
        if "verdict" in obj and obj["verdict"] not in VERDICTS:
            fail("item_schema", f"{where}: verdict {obj['verdict']!r} not in {sorted(VERDICTS)}")
        if "confidence" in obj and obj["confidence"] not in CONFIDENCE:
            fail("item_schema", f"{where}: confidence {obj['confidence']!r} not in {sorted(CONFIDENCE)}")
        if provisional and obj.get("verdict") == "DELETE-READY":
            fail("item_schema", f"{where}: provisional line may not carry DELETE-READY (§11.13)")
        if "evidence_ref" in obj and not (isinstance(obj["evidence_ref"], str) and obj["evidence_ref"].strip()):
            fail("item_schema", f"{where}: evidence_ref must be a non-empty string")

        if kind == "file":
            if "file" in obj and not (isinstance(obj["file"], str) and obj["file"]):
                fail("item_schema", f"{where}: file must be a non-empty string")
            if obj.get("verdict") == "DELETE-READY":
                if obj.get("gap") is not None:
                    fail("item_schema", f"{where}: DELETE-READY requires gap null, got {obj.get('gap')!r}")
                if isinstance(obj.get("anchors"), list) and len(obj["anchors"]) < 2:
                    fail("item_schema", f"{where}: DELETE-READY requires >=2 anchors (§11.7), got {len(obj['anchors'])}")
            elif obj.get("verdict") == "BLOCKED" and obj.get("gap") not in GAPS:
                fail("item_schema", f"{where}: BLOCKED gap {obj.get('gap')!r} not in {sorted(GAPS)}")
            if "prod_consumers" in obj and not (is_int(obj["prod_consumers"]) and obj["prod_consumers"] >= 0):
                fail("item_schema", f"{where}: prod_consumers must be a non-negative int")
            for key in ("test_consumers", "co_delete", "anchors"):
                if key in obj and not is_str_list(obj[key]):
                    fail("item_schema", f"{where}: {key} must be a list of strings")
            for key in ("verb", "flutter_caller"):
                if key in obj and obj[key] is not None and not isinstance(obj[key], str):
                    fail("item_schema", f"{where}: {key} must be a string or null")
            if "unblock" in obj and obj["unblock"] is not None:
                if not isinstance(obj["unblock"], dict):
                    fail("item_schema", f"{where}: unblock must be an object")
                elif set(obj["unblock"]) - UNBLOCK_KEYS:
                    fail("item_schema", f"{where}: unblock keys outside {sorted(UNBLOCK_KEYS)}: {sorted(set(obj['unblock']) - UNBLOCK_KEYS)}")
        elif kind == "verb":
            if "verb" in obj and not (isinstance(obj["verb"], str) and re.fullmatch(r"V-\d+", obj["verb"])):
                fail("item_schema", f"{where}: verb {obj.get('verb')!r} must match V-<n>")
            if "gap" in obj and obj["gap"] is not None and not isinstance(obj["gap"], str):
                fail("item_schema", f"{where}: gap must be a string or null on verb lines")
        else:  # caller
            if "caller" in obj and not (isinstance(obj["caller"], str) and re.fullmatch(r"F-\d+", obj["caller"])):
                fail("item_schema", f"{where}: caller {obj.get('caller')!r} must match F-<n>")
            if "spec_kind" in obj and obj["spec_kind"] not in SPEC_KINDS:
                fail("item_schema", f"{where}: spec_kind {obj['spec_kind']!r} not in {sorted(SPEC_KINDS)}")
            if "gap" in obj and obj["gap"] is not None and not isinstance(obj["gap"], str):
                fail("item_schema", f"{where}: gap must be a string or null on caller lines")


# --- check 4: file-set equality vs matrix row -------------------------------------
def expand_range_token(tok):
    tok = tok.strip()
    m = re.search(r"([VF])-(\d+)\.\.([VF])-(\d+)", tok)
    if m and m.group(1) == m.group(3):
        a, b, width = int(m.group(2)), int(m.group(4)), len(m.group(2))
        return {f"{m.group(1)}-{i:0{width}d}" for i in range(a, b + 1)}
    return {tok}


def parse_matrix_row(text, lane_id):
    lines = text.splitlines()
    start = next((i for i, ln in enumerate(lines) if re.match(rf"^#+\s+{re.escape(lane_id)}\b", ln)), None)
    if start is None:
        return None
    owned_idx = next(
        (i for i in range(start + 1, len(lines)) if re.match(r"^#{1,3}\s", lines[i]) or re.search(r"\bOwned\b", lines[i])),
        None,
    )
    if owned_idx is None or not re.search(r"\bOwned\b", lines[owned_idx]):
        return None
    body_lines = [lines[owned_idx]]
    for ln in lines[owned_idx + 1:]:
        if not ln.strip() or re.match(r"^#{1,3}\s", ln) or ln.lstrip().startswith(("Escrow", "Blob")) or not re.search(r"`[^`]+`", ln):
            break
        body_lines.append(ln)
    body = "\n".join(body_lines)
    tokens = re.findall(r"`([^`]+)`", body)

    def expand(tok):
        out = set()
        for part in tok.split(","):
            out |= expand_range_token(part.strip())
        return out

    items = set()
    for tok in tokens:
        items |= expand(tok)
    full = [t for t in tokens if t.startswith(("packages/", "apps/", "crates/", "docs/"))]
    if full:
        # Wave-3 matrices abbreviate continuations (`agentic-intentions.ts`
        # under a first full path); re-join fragments onto the first path's dir.
        base = full[0].rsplit("/", 1)[0]
        items = {t if t.startswith(("packages/", "apps/", "crates/", "docs/")) else f"{base}/{t}" for t in items}
    else:
        for m in re.finditer(r"\b([VF])-(\d+)\.\.([VF])-(\d+)\b", body):
            items |= expand_range_token(m.group(0))
        bare = body.split("Owned items:")[-1]
        for tok in re.findall(r"`([^`]+)`", bare):
            items |= expand(tok)
        items |= set(re.findall(r"\b[VF]-\d+\b", body))
        items = {t for t in items if re.fullmatch(r"[VF]-\d+", t)}
    return items


def item_id(obj):
    kind = item_kind(obj)
    if kind == "file":
        return obj.get("file")
    if kind == "caller":
        return obj.get("caller")
    if kind == "verb":
        return obj.get("verb")
    return None


def check_fileset_equality(items, gate, matrix_path):
    lane_id = gate.get("lane_id") if gate else None
    if not lane_id:
        fail("fileset_equality", "gate lane_id missing; cannot resolve the lane's matrix row")
        return
    try:
        matrix_text = Path(matrix_path).read_text(encoding="utf-8")
    except OSError as e:
        fail("fileset_equality", f"cannot read matrix file ({e.strerror or e})")
        return
    expected = parse_matrix_row(matrix_text, lane_id)
    if expected is None:
        fail("fileset_equality", f"lane {lane_id!r} has no heading row in matrix {matrix_path}")
        return
    actual_ids = [item_id(o) for _, o in items if item_id(o)]
    def is_provisional(o):
        return "dispatch_state" in o or o.get("gap") == "unverified-straggler"
    primary_ids = [item_id(o) for _, o in items if item_id(o) and not is_provisional(o)]
    dupes = sorted(i for i, n in Counter(primary_ids).items() if n > 1)
    if dupes:
        fail("fileset_equality", f"duplicate primary item lines (one verdict line per item, §11.7): {dupes}")
    actual = set(actual_ids)
    if actual != expected:
        fail("fileset_equality", f"item set != matrix row for {lane_id} ({len(actual)}/{len(expected)}): missing={sorted(expected - actual)} extra={sorted(actual - expected)}")
    if gate and is_str_list(gate.get("owned_files")):
        owned = set()
        for entry in gate["owned_files"]:
            owned |= expand_range_token(entry)
        if owned != expected:
            fail("fileset_equality", f"gate owned_files != matrix row for {lane_id}: missing={sorted(expected - owned)} extra={sorted(owned - expected)}")


# --- check 5: evidence refs resolve ------------------------------------------------
def ref_resolves(ref, gate_sha):
    if not isinstance(ref, str) or not ref.strip():
        return "evidence_ref empty"
    for m in re.finditer(r"frozen:([0-9a-f]{12,64})", ref):
        if gate_sha and gate_sha.startswith(m.group(1)):
            return None
        return "frozen:<hex> does not prefix-match gate frozen_evidence_sha" if gate_sha else "frozen:<hex> ref but gate has no frozen_evidence_sha to match"
    for m in re.finditer(r"\b([0-9a-f]{64})\b", ref):
        if gate_sha and gate_sha.startswith(m.group(1)):
            return None
    for m in re.finditer(r"[\w./-]+\.(?:md|json|jsonl|ts|vue|dart|rs|py)", ref):
        if Path(m.group(0)).exists():
            return None
    m = re.match(r"(verb|flutter)-inventory\s+[VF]-\d+", ref.strip())
    if m and list(Path("docs/autonomous-parity").rglob(f"{m.group(1)}-inventory.md")):
        return None
    return "no frozen-sha prefix match, existing repo path, or inventory reference found"


def check_evidence_refs(items, gate):
    gate_sha = gate.get("frozen_evidence_sha") if gate else None
    if gate_sha is not None and not isinstance(gate_sha, str):
        gate_sha = None
    for lineno, obj in items:
        if isinstance(obj, dict) and "evidence_ref" in obj:
            err = ref_resolves(obj["evidence_ref"], gate_sha)
            if err:
                fail("evidence_refs", f"line {lineno}: {err}: {str(obj['evidence_ref'])[:120]!r}")


# --- check 6: per-worker refs, counted separately -----------------------------------
def check_worker_refs(gate, lane_dir):
    info = {"spawned": 0, "lead_executed": 0, "missing": 0}
    if gate is None:
        fail("worker_refs", "no gate line; cannot inspect workers map")
        return info
    workers = gate.get("workers")
    if not isinstance(workers, dict) or not workers:
        fail("worker_refs", "gate workers map missing or empty; per-worker refs are required (§11.10)")
        return info
    for name, val in workers.items():
        if isinstance(val, dict):
            status = val.get("status", "")
            file_ref = val.get("file")
            if "transcript_ref" in val and not val["transcript_ref"]:
                fail("worker_refs", f"worker {name!r}: empty transcript_ref")
        elif isinstance(val, str):
            status, file_ref = val, None
        else:
            fail("worker_refs", f"worker {name!r}: workers entry must be a status string or object, got {type(val).__name__}")
            continue
        s = str(status).lower()
        if "executed-by-lead" in s or "spawn-blocked" in s or "lead-executed" in s:
            info["lead_executed"] += 1
        elif "missing" in s:
            info["missing"] += 1
        elif "delivered" in s:
            info["spawned"] += 1
        else:
            fail("worker_refs", f"worker {name!r}: unclassifiable status {status!r} (expected delivered*/spawn-blocked-executed-by-lead/missing*)")
        if file_ref:
            if not (lane_dir / file_ref).exists() and not Path(file_ref).exists():
                fail("worker_refs", f"worker {name!r}: referenced artifact {file_ref!r} not found (lane dir or repo root)")
    missing_workers = gate.get("missing_workers")
    if missing_workers is not None:
        if not is_str_list(missing_workers):
            fail("worker_refs", "missing_workers must be a list of worker names")
        else:
            def covered(w):
                return any(w == k or k.startswith(w + "(") or k.startswith(w + "-") or k.startswith(w + "_") for k in workers)
            unknown = [w for w in missing_workers if not covered(w)]
            if unknown:
                fail("worker_refs", f"missing_workers entries absent from workers map: {unknown}")
    return info


def main(argv):
    if len(argv) != 4:
        print("usage: validate-handoff.py <lane _lane.jsonl> <matrix.md> <rulings.jsonl>", file=sys.stderr)
        return 2
    lane_path, matrix_path, rulings_path = argv[1:4]
    try:
        raw = Path(lane_path).read_text(encoding="utf-8").splitlines()
    except OSError as e:
        print(f"FAIL io: cannot read lane file ({e.strerror or e})")
        return 2
    lines = [(i + 1, ln) for i, ln in enumerate(raw) if ln.strip()]

    parsed = check_json_lines(lines)
    objs = [(ln, o) for ln, o in parsed if o is not None]
    gate, gate_idx = None, None
    if objs and is_gate(objs[-1][1]):
        gate, gate_idx = objs[-1][1], len(objs) - 1
    items = [pair for i, pair in enumerate(objs) if i != gate_idx]

    check_trailing_gate(gate, rulings_path)
    check_item_schema(items)
    check_fileset_equality(items, gate, matrix_path)
    check_evidence_refs(items, gate)
    info = check_worker_refs(gate, Path(lane_path).parent)
    print(f"INFO workers: spawned={info['spawned']} lead-executed={info['lead_executed']} missing={info['missing']}")

    if failures:
        return 1
    print(f"PASS {len(lines)} lines, 6 checks")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
