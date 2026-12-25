# SPDX-License-Identifier: MIT
"""Discover the frozen Dart behavior denominator from source and reporter logs.

This module never invokes Flutter or executes a discovered test. Reporter results
are evidence of discovery, not proof that a replacement implementation passes.
"""

from __future__ import annotations

from collections import Counter, defaultdict
from dataclasses import dataclass
import hashlib
import json
from pathlib import Path
import re
import subprocess
from urllib.parse import unquote, urlparse
import warnings


_ROOTS = ("apps/flutter/test", "packages/flutter_anima_render/test")
_CALLS = {"test", "testWidgets"}
_ASSERTIONS = {"expect", "expectLater", "assert", "fail", "check"}
_WORD = re.compile(r"[A-Za-z_$][\w$]*|\d+(?:\.\d+)?")


def sources(root: Path) -> set[str]:
    """Reconcile recursive files with Git's tracked and untracked inventories."""
    root = Path(root).resolve()
    found = {
        p.relative_to(root).as_posix()
        for base in _ROOTS
        for p in (root / base).rglob("*_test.dart")
        if p.is_file()
    }
    if (root / ".git").exists():
        result = subprocess.run(
            ["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", *_ROOTS],
            cwd=root, capture_output=True, check=False,
        )
        if result.returncode:
            raise ValueError("Cannot reconcile Dart sources: git ls-files failed")
        try:
            tracked = result.stdout.decode("utf-8").split("\0")
        except UnicodeDecodeError as exc:
            raise ValueError("Cannot decode Git Dart source paths as UTF-8") from exc
        for name in tracked:
            if name.endswith("_test.dart"):
                if not (root / name).is_file():
                    raise ValueError(f"Dart source missing from working tree: {name}")
                found.add(name)
    for name in found:
        if not (root / name).resolve().is_relative_to(root):
            raise ValueError(f"Dart source escapes repository: {name}")
    return found


@dataclass(frozen=True)
class _Token:
    text: str
    start: int
    end: int
    kind: str = "code"


def _string_end(text: str, start: int) -> int:
    raw = text[start] in "rR" and start + 1 < len(text) and text[start + 1] in "\"'"
    quote_at = start + int(raw)
    quote = text[quote_at]
    delimiter = quote * (3 if text.startswith(quote * 3, quote_at) else 1)
    i = quote_at + len(delimiter)
    while i < len(text):
        if text.startswith(delimiter, i):
            return i + len(delimiter)
        if not raw and text[i] == "\\":
            i += 2
        elif not raw and text.startswith("${", i):
            depth = 1
            i += 2
            while i < len(text) and depth:
                if text[i] in "\"'" or (text[i] in "rR" and i + 1 < len(text) and text[i + 1] in "\"'"):
                    i = _string_end(text, i)
                elif text.startswith("//", i):
                    end = text.find("\n", i)
                    i = len(text) if end < 0 else end
                else:
                    depth += (text[i] == "{") - (text[i] == "}")
                    i += 1
        else:
            i += 1
    raise ValueError("Unterminated string in Dart test source")


def _tokens(text: str) -> list[_Token]:
    result = []
    i = 0
    while i < len(text):
        if text[i].isspace():
            i += 1
        elif text.startswith("//", i):
            end = text.find("\n", i)
            i = len(text) if end < 0 else end
        elif text.startswith("/*", i):
            depth = 1
            i += 2
            while i < len(text) and depth:
                if text.startswith("/*", i):
                    depth += 1
                    i += 2
                elif text.startswith("*/", i):
                    depth -= 1
                    i += 2
                else:
                    i += 1
            if depth:
                raise ValueError("Unterminated comment in Dart test source")
        elif text[i] in "\"'" or (text[i] in "rR" and i + 1 < len(text) and text[i + 1] in "\"'"):
            end = _string_end(text, i)
            result.append(_Token(text[i:end], i, end, "string"))
            i = end
        else:
            match = _WORD.match(text, i)
            end = match.end() if match else i + 1
            result.append(_Token(text[i:end], i, end))
            i = end
    return result


def _pairs(tokens: list[_Token]) -> dict[int, int]:
    stack = []
    pairs = {}
    for i, token in enumerate(tokens):
        if token.kind == "string":
            continue
        if token.text in ("(", "[", "{"):
            stack.append(i)
        elif token.text in (")", "]", "}"):
            if not stack or tokens[stack[-1]].text != {")": "(", "]": "[", "}": "{"}[token.text]:
                raise ValueError("Unbalanced delimiters in Dart test source")
            start = stack.pop()
            pairs[start] = i
    if stack:
        raise ValueError("Unbalanced delimiters in Dart test source")
    return pairs


def _compact(text: str, limit: int = 900) -> str:
    text = re.sub(r"\s+", " ", text).strip()
    return text if len(text) <= limit else text[: limit - 1] + "…"


def _literal(tokens: list[_Token]) -> str:
    """Decode adjacent Dart name literals; leave interpolation visible in source-only names."""
    if not tokens or any(t.kind != "string" for t in tokens):
        return _compact(" ".join(t.text for t in tokens))
    result = []
    for token in tokens:
        value = token.text
        raw = value[:1] in ("r", "R")
        if raw:
            value = value[1:]
        width = 3 if value.startswith(value[0] * 3) else 1
        value = value[width:-width]
        if not raw:
            value = re.sub(r"\\(u\{[0-9a-fA-F]+\}|u[0-9a-fA-F]{4}|x[0-9a-fA-F]{2}|.)", _unescape, value)
        result.append(value)
    return "".join(result)


def _unescape(match: re.Match) -> str:
    value = match[1]
    if value.startswith("u{"):
        return chr(int(value[2:-1], 16))
    if value.startswith(("u", "x")):
        return chr(int(value[1:], 16))
    return {"n": "\n", "r": "\r", "t": "\t", "b": "\b", "f": "\f", "v": "\v"}.get(value, value)


def _arguments(tokens: list[_Token], pairs: dict[int, int], opening: int) -> list[tuple[int, int]]:
    end = pairs[opening]
    args = []
    start = opening + 1
    i = start
    while i < end:
        if tokens[i].text == "," and tokens[i].kind != "string":
            if start < i:
                args.append((start, i))
            start = i + 1
        i = pairs[i] + 1 if i in pairs else i + 1
    if start < end:
        args.append((start, end))
    return args


def _feature(file: str, name: str) -> str:
    subject = (file + " " + name).lower()
    # Specific concepts precede generic screen/controller vocabulary.
    rules = (
        ("accessibility", ("accessibility", "semantics")),
        ("about", ("about_", "notices", "third_party")),
        ("onboarding", ("onboarding", "starter_card", "first_run", "step_defs")),
        ("integrations", ("acp", "mcp", "discord", "tool_registry")),
        ("live", ("live_session", "gemini_live")),
        ("memory", ("memory", "journal", "echo_chip", "stmm")),
        ("story", ("dating", "storyline")),
        ("transfer", ("vault", "backup", "export", "import")),
        ("providers", ("provider",)),
        ("cards", ("cards", "card_editor", "outfit")),
        ("sessions", ("session",)),
        ("profile", ("user_profile",)),
        ("transport", ("daemon_client", "transport", "gateway", "rpc", "protocol", "reconnect", "connection")),
        ("voice", ("speech", "tts", "stt", "voice", "audio", "pcm", "lip_sync", "lipsync", "viseme", "vad", "mic_", "amplitude", "wav_")),
        ("chat", ("chat", "composer", "genui", "act_marker", "act_token", "pacing", "producer")),
        ("rendering", ("render", "model_", "vrm", "spine", "live2d", "tachie", "motion_")),
        ("settings", ("settings", "theme", "l10n", "locale", "captions_values")),
        ("stage", ("stage", "sticker", "caption", "presence", "resource_status", "status_bits", "navigation", "home_")),
        ("lifecycle", ("lifecycle", "bootstrap", "latest_operation", "loading_placeholder", "snackbar")),
    )
    for feature, words in rules:
        if any(word in subject for word in words):
            return feature
    return "lifecycle"


@dataclass
class _Declaration:
    start: int
    end: int
    line: int
    end_line: int
    name: str
    text: str
    stimulus: str
    expectation: str
    skip: str | None
    conditional: str | None


def _declarations(text: str, file: str) -> list[_Declaration]:
    tokens = _tokens(text)
    pairs = _pairs(tokens)
    calls = []
    for i, token in enumerate(tokens[:-1]):
        if token.kind == "code" and token.text in _CALLS | {"group"} and tokens[i + 1].text == "(" and i + 1 in pairs:
            args = _arguments(tokens, pairs, i + 1)
            if len(args) >= 2:
                calls.append((i, pairs[i + 1], args, token.text))
    declarations = []
    for start, end, args, kind in calls:
        if kind == "group":
            continue
        # Ignore identifiers inside another test body (not registrations).
        if any(a < start < b and k in _CALLS for a, b, _, k in calls):
            continue
        a, b = args[0]
        names = [_literal(tokens[x[2][0][0]:x[2][0][1]]) for x in calls if x[3] == "group" and x[0] < start < x[1]]
        names.append(_literal(tokens[a:b]))
        name = " ".join(n for n in names if n)
        skip = None
        for cstart, cend, cargs, ckind in calls:
            if ckind == "group" and not cstart < start < cend:
                continue
            if ckind != "group" and cstart != start:
                continue
            for left, right in cargs[1:]:
                if tokens[left].text == "skip" and left + 2 < right and tokens[left + 1].text == ":":
                    value = tokens[left + 2:right]
                    if len(value) == 1 and value[0].text in ("false", "null"):
                        continue
                    skip = _literal(value) if value[0].kind == "string" else "source skip: " + _compact(text[value[0].start:value[-1].end])
        conditional = None
        # Registration guards, including a guard without a brace-delimited body.
        for j in range(start):
            if tokens[j].text not in ("if", "for", "while", "switch") or j + 1 not in pairs or tokens[j + 1].text != "(":
                continue
            close = pairs[j + 1]
            body = close + 1
            if body >= len(tokens):
                continue
            body_end = pairs.get(body, body)
            if tokens[body].text != "{":
                body_end = next((k for k in range(body, len(tokens)) if tokens[k].text == ";"), body)
            if body <= start <= body_end:
                conditional = _compact(text[tokens[j].start:tokens[close].end], 240)
        source = text[tokens[start].start:tokens[end].end]
        expectations = []
        for j in range(start + 2, end):
            if tokens[j].kind == "code" and tokens[j].text in _ASSERTIONS and j + 1 in pairs and tokens[j + 1].text == "(":
                expectations.append(_compact(text[tokens[j].start:tokens[pairs[j + 1]].end], 460))
        positional = [(left, right) for left, right in args[1:]
                      if left + 1 >= right or tokens[left + 1].text != ":"]
        if not positional:
            raise ValueError(f"Dart test callback missing in {file}")
        left, right = positional[0]
        body_text = text[tokens[left].start:tokens[right - 1].end]
        # Keep actions, inputs and setup before the first assertion, rather than
        # mistaking an assertion nested inside a callback for a separate case.
        first_assert = next((tokens[j].start for j in range(left, right) if tokens[j].text in _ASSERTIONS and tokens[j].kind == "code"), tokens[right - 1].end)
        procedure = _compact(text[tokens[left].start:first_assert].strip("{} \n"), 1000)
        expectation = "; ".join(expectations)
        if not expectation:
            # Assertion helpers and expect-errors callbacks can live elsewhere.
            # Preserve the actual procedure, never invent a passing assertion.
            expectation = "Procedure/implicit completion: " + _compact(body_text, 1200)
        declarations.append(_Declaration(
            tokens[start].start, tokens[end].end,
            text.count("\n", 0, tokens[start].start) + 1,
            text.count("\n", 0, tokens[end].end) + 1,
            name, source, procedure, expectation, skip, conditional,
        ))
    return declarations


def _source_path(value: str, base: str) -> str:
    if not isinstance(value, str) or not value:
        raise ValueError("Reporter suite has no source path")
    value = unquote(urlparse(value).path) if value.startswith("file:") else value
    value = value.replace("\\", "/")
    marker = base + "/"
    if marker in value:
        suffix = value.rsplit(marker, 1)[1]
    elif value.startswith("test/"):
        suffix = value[5:]
    else:
        raise ValueError(f"Reporter suite is not beneath {base}")
    if not suffix or any(part in (".", "..") for part in suffix.split("/")):
        raise ValueError("Reporter suite has an invalid relative path")
    return marker + suffix


def _read_log(path: Path, base: str) -> tuple[dict, dict, dict, list]:
    suites, starts, finishes, errors = {}, {}, {}, []
    groups = {}
    started = False
    done = None
    declared_count = None
    try:
        stream = Path(path).open(encoding="utf-8")
    except OSError as exc:
        raise ValueError(f"Cannot read Flutter discovery log: {path}") from exc
    with stream:
        for number, line in enumerate(stream, 1):
            if not line.strip():
                continue
            try:
                event = json.loads(line)
            except (json.JSONDecodeError, UnicodeError) as exc:
                raise ValueError(f"Invalid Flutter JSON event at {path.name}:{number}") from exc
            # Flutter --machine adds process notifications around package:test's
            # JSON reporter. These are controls, not discovered behavior cases.
            if isinstance(event, list) and event and all(
                isinstance(item, dict) and item.get("event") == "test.startedProcess" and isinstance(item.get("params"), dict)
                for item in event
            ):
                continue
            if not isinstance(event, dict) or not isinstance(event.get("type"), str):
                raise ValueError(f"Unrecognized Flutter event at {path.name}:{number}")
            if done is not None:
                raise ValueError(f"Flutter events follow done at {path.name}:{number}")
            kind = event["type"]
            if kind == "suite":
                suite = event.get("suite")
                if not isinstance(suite, dict):
                    raise ValueError(f"Invalid Flutter suite at {path.name}:{number}")
                sid = suite.get("id")
                if type(sid) is not int or sid in suites:
                    raise ValueError(f"Invalid or repeated Flutter suite ID at {path.name}:{number}")
                suites[sid] = _source_path(suite.get("path"), base)
            elif kind == "testStart":
                test = event.get("test")
                if not isinstance(test, dict) or not isinstance(test.get("metadata", {}), dict):
                    raise ValueError(f"Invalid Flutter test at {path.name}:{number}")
                tid = test.get("id")
                sid = test.get("suiteID")
                group_ids = test.get("groupIDs", [])
                if type(tid) is not int or tid in starts or type(sid) is not int or sid not in suites or not isinstance(test.get("name"), str) or not test["name"]:
                    raise ValueError(f"Invalid Flutter test identity at {path.name}:{number}")
                if not isinstance(group_ids, list) or any(type(gid) is not int or groups.get(gid) != sid for gid in group_ids):
                    raise ValueError(f"Unmatched Flutter test group at {path.name}:{number}")
                metadata = test.get("metadata", {})
                if type(metadata.get("skip", False)) is not bool or metadata.get("skipReason") is not None and not isinstance(metadata["skipReason"], str):
                    raise ValueError(f"Invalid Flutter skip metadata at {path.name}:{number}")
                starts[tid] = test
            elif kind == "testDone":
                tid = event.get("testID")
                if type(tid) is not int or tid not in starts or tid in finishes or event.get("result") not in ("success", "failure", "error") or any(type(event.get(key, False)) is not bool for key in ("hidden", "skipped")):
                    raise ValueError(f"Unmatched Flutter testDone at {path.name}:{number}")
                finishes[tid] = event
            elif kind == "error":
                if type(event.get("testID")) is not int or event.get("testID") not in starts:
                    raise ValueError(f"Unmatched Flutter error at {path.name}:{number}")
                errors.append(event["testID"])
            elif kind == "print":
                if type(event.get("testID")) is not int or event.get("testID") not in starts:
                    raise ValueError(f"Unmatched Flutter print at {path.name}:{number}")
            elif kind == "group":
                group = event.get("group")
                if not isinstance(group, dict) or type(group.get("suiteID")) is not int or group.get("suiteID") not in suites or type(group.get("id")) is not int or group["id"] in groups:
                    raise ValueError(f"Unmatched Flutter group at {path.name}:{number}")
                parent = group.get("parentID")
                if parent is not None and (type(parent) is not int or groups.get(parent) != group["suiteID"]):
                    raise ValueError(f"Unmatched Flutter parent group at {path.name}:{number}")
                groups[group["id"]] = group["suiteID"]
            elif kind == "allSuites":
                if declared_count is not None or type(event.get("count")) is not int or event["count"] < 1:
                    raise ValueError(f"Invalid Flutter allSuites at {path.name}:{number}")
                declared_count = event["count"]
            elif kind == "done":
                if type(event.get("success")) is not bool:
                    raise ValueError(f"Invalid Flutter done at {path.name}:{number}")
                done = event
            elif kind == "start":
                if started or suites or starts:
                    raise ValueError(f"Repeated or late Flutter start at {path.name}:{number}")
                started = True
            else:
                raise ValueError(f"Unknown Flutter event type at {path.name}:{number}")
    if done is None or not suites or starts.keys() != finishes.keys():
        raise ValueError(f"Incomplete Flutter discovery log: {path.name}; require done and every testDone")
    if declared_count is not None and declared_count != len(suites):
        raise ValueError(f"Flutter suite count mismatch in {path.name}")
    failed = set(errors)
    for tid, test in starts.items():
        result = finishes[tid]
        synthetic = test["name"].startswith("loading ") and not test.get("root_line") and not test.get("line")
        hook = test["name"].endswith(("(setUpAll)", "(tearDownAll)"))
        if result.get("hidden") or synthetic:
            if not (synthetic or hook) or result.get("result") != "success" or tid in failed or result.get("skipped"):
                raise ValueError(f"Hidden Flutter loading/lifecycle failure in {path.name}")
        elif result["result"] != "success":
            failed.add(tid)
    if not done["success"] and not failed:
        raise ValueError(f"Unexplained unsuccessful Flutter discovery log: {path.name}")
    if done["success"] and failed:
        raise ValueError(f"Inconsistent Flutter success and failures in {path.name}")
    return suites, starts, finishes, sorted(failed)


def discover(root: Path, app: Path, plugin: Path, *, allow_failures: bool = False) -> list[dict]:
    """Return complete pending rows, preserving all visible discovered cases.

    ``allow_failures`` is solely for additive baseline extraction: complete named
    red cases remain pending. It never permits broken/incomplete loading logs.
    """
    root = Path(root).resolve()
    files = sources(root)
    parsed = {}
    for file in sorted(files):
        try:
            parsed[file] = _declarations((root / file).read_text(encoding="utf-8"), file)
        except (OSError, UnicodeError, ValueError) as exc:
            raise ValueError(f"Cannot parse Dart test source {file}: {type(exc).__name__}") from exc
    rows = []
    failures = 0
    for log, base in zip((Path(app), Path(plugin)), _ROOTS):
        suites, starts, finishes, failed = _read_log(log, base)
        failures += len(failed)
        if failed and not allow_failures:
            raise ValueError(f"Flutter discovery log {log.name} has {len(failed)} failed visible case(s); additive baseline capture requires allow_failures=True")
        expected = {file for file in files if file.startswith(base + "/")}
        observed = set(suites.values())
        if observed - expected:
            raise ValueError("Flutter log contains absent source suites: " + ", ".join(sorted(observed - expected)))
        if len(observed) != len(suites):
            raise ValueError(f"Repeated Flutter suites in {log.name}; capture exactly one run")
        missing = expected - observed
        if missing:
            raise ValueError("Flutter suites missing from discovery: " + ", ".join(sorted(missing)))
        represented = defaultdict(set)
        package_rows = []
        for tid, test in starts.items():
            finish = finishes[tid]
            if finish.get("hidden") or (test["name"].startswith("loading ") and not test.get("root_line") and not test.get("line")):
                continue
            file = suites[test["suiteID"]]
            declarations = parsed[file]
            line = test.get("root_line") or test.get("line")
            anchor = test.get("root_url") or test.get("url")
            if isinstance(anchor, str) and anchor.startswith("file:") and _source_path(anchor, base) != file:
                raise ValueError(f"Flutter test points outside its suite: {file}")
            matches = [d for d in declarations if type(line) is int and d.line <= line <= d.end_line]
            if not matches:
                matches = [d for d in declarations if d.name == test["name"]]
            if len(matches) != 1:
                raise ValueError(f"Cannot uniquely anchor Flutter test in {file} at line {line}; preserve reporter source locations")
            declaration = matches[0]
            represented[file].add(declaration.start)
            metadata = test.get("metadata") or {}
            skip = None
            if metadata.get("skip") or finish.get("skipped"):
                skip = metadata.get("skipReason") or declaration.skip or "Reporter marks this case skipped without a reason"
            package_rows.append(_row(file, declaration, test["name"], skip))
        for file in sorted(expected):
            for declaration in parsed[file]:
                if declaration.start in represented[file]:
                    continue
                if not declaration.skip and not declaration.conditional:
                    raise ValueError(f"Unconditionally registered Dart test absent from log: {file}:{declaration.line}")
                reason = declaration.skip or "Not discovered; conditional registration: " + declaration.conditional
                package_rows.append(_row(file, declaration, declaration.name, reason))
        # Multiple registrations may intentionally share a name. Add a stable
        # source discriminator only when the machine identity really collides.
        counts = Counter((row["original"]["file"], row["original"]["name"]) for row in package_rows)
        occurrence = Counter()
        for row in sorted(package_rows, key=lambda r: (r["original"]["file"], r["original"]["line"], r["original"]["name"], r["original"]["digest"])):
            original = row["original"]
            key = (original["file"], original["name"])
            if counts[key] > 1:
                discriminator = (*key, original["line"])
                occurrence[discriminator] += 1
                suffix = f" [line {original['line']}]"
                if occurrence[discriminator] > 1:
                    suffix += f" [repeat {occurrence[discriminator]}]"
                original["name"] += suffix
            rows.append(row)
    if not rows:
        raise ValueError("Flutter discovery produced no behavior cases")
    if failures:
        warnings.warn(f"Baseline discovery preserves {failures} failed visible Flutter case(s) as pending; no passing parity proof", RuntimeWarning, stacklevel=2)
    return rows


def _row(file: str, declaration: _Declaration, name: str, skip: str | None) -> dict:
    return {
        "original": {
            "file": file,
            "line": declaration.line,
            "name": name,
            "input": name + "; " + declaration.stimulus,
            "expect": declaration.expectation,
            "skip": skip,
            "digest": hashlib.sha256(declaration.text.encode("utf-8")).hexdigest(),
        },
        "feature": _feature(file, name),
        "status": "pending",
    }
