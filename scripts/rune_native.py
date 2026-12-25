# SPDX-License-Identifier: MIT
"""Deterministic, source-only discovery of legacy native regression cases."""

from __future__ import annotations

from collections import deque
from dataclasses import dataclass
import hashlib
from pathlib import Path
import re


@dataclass(frozen=True)
class _Token:
    text: str
    start: int
    end: int


_WORD = re.compile(r"[A-Za-z_][A-Za-z_0-9]*|[0-9][A-Za-z_0-9.]*")
_RAW = re.compile(r'(?:br|rb|r)(#{0,})"')
_CHAR = re.compile(r"(?:b)?'(?:\\(?:u\{[0-9a-fA-F_]+\}|x[0-9a-fA-F]{2}|.)|[^'\\\n])'")
_TEST = re.compile(r"^(?:[A-Za-z_]\w*::)*test(?:\(|$)")
_CPP_TEST = re.compile(r"(?:Test\w*|test_\w+)")
# Freeze the pre-Rune workspace boundary at dd22d8a3. Discovery must not
# absorb replacement crates into the legacy denominator as the app evolves.
_RUST_BASELINE_CRATES = (
    "anima-store", "anima-llm", "anima-core", "anima-render", "anima-stt",
    "anima-speech", "anima-local-llm", "anima-mcp", "anima-mmd", "anima-acp",
    "anima-jsonrpc", "anima-channel", "anima-daemon", "anima-a11y",
)
# The provider validation tests followed their shared values out of anima-channel.
# Do not enroll the rest of the new crate, even other tests in the same file.
_RELOCATED_MODULES = {"anima-types": {"src/provider.rs": "tdd_w122_tests"}}


def _tokens(source: str) -> list[_Token]:
    """Keep literal spans, but never interpret their braces or comment markers."""
    result = []
    pos = 0
    while pos < len(source):
        char = source[pos]
        if char.isspace():
            pos += 1
            continue
        if source.startswith("//", pos):
            end = source.find("\n", pos)
            pos = len(source) if end < 0 else end + 1
            continue
        if source.startswith("/*", pos):
            depth = 1
            pos += 2
            while depth and pos < len(source):
                if source.startswith("/*", pos):
                    depth += 1
                    pos += 2
                elif source.startswith("*/", pos):
                    depth -= 1
                    pos += 2
                else:
                    pos += 1
            if depth:
                raise ValueError("Unterminated native source block comment")
            continue
        raw = _RAW.match(source, pos)
        if raw:
            end = source.find('"' + raw[1], raw.end())
            if end < 0:
                raise ValueError("Unterminated native source raw string")
            end += 1 + len(raw[1])
        elif char == '"':
            end = pos + 1
            while end < len(source):
                if source[end] == "\\":
                    end += 2
                elif source[end] == '"':
                    end += 1
                    break
                else:
                    end += 1
            else:
                raise ValueError("Unterminated native source string")
        else:
            match = _CHAR.match(source, pos) or _WORD.match(source, pos)
            end = match.end() if match else pos + 1
        result.append(_Token(source[pos:end], pos, end))
        pos = end
    return result


def _pairs(tokens: list[_Token]) -> dict[int, int]:
    result = {}
    stack = []
    closing = {"}": "{", ")": "(", "]": "["}
    for index, token in enumerate(tokens):
        if token.text in ("{", "(", "["):
            stack.append((token.text, index))
        elif token.text in closing:
            if not stack or stack[-1][0] != closing[token.text]:
                raise ValueError("Unbalanced native source delimiters")
            _, start = stack.pop()
            result[start] = index
    if stack:
        raise ValueError("Unbalanced native source delimiters")
    return result


def _compact(text: str) -> str:
    # Preserve literal contents (including whitespace), not source indentation.
    tokens = _tokens(text)
    output = []
    previous = None
    for token in tokens:
        if previous is not None:
            gap = text[previous.end:token.start]
            if gap:
                output.append(" ")
        output.append(token.text)
        previous = token
    return "".join(output).strip()


def _excerpt(source: str, tokens: list[_Token], pairs: dict[int, int],
             start: int, stop: int, *, assertions: bool) -> list[str]:
    """Extract complete assertions or action statements, including literal inputs."""
    result = []
    pos = start
    statement = start
    while pos < stop:
        text = tokens[pos].text
        is_assertion = bool(re.fullmatch(
            r"(?:assert(?:_[A-Za-z_0-9]+)?|debug_assert(?:_[A-Za-z_0-9]+)?|"
            r"CHECK|CHECK_[A-Z_]+|EXPECT_[A-Z_]+|ASSERT_[A-Z_]+)", text))
        if is_assertion:
            opening = pos + 1
            if opening < stop and tokens[opening].text == "!":
                opening += 1
            if opening < stop and opening in pairs:
                end = pairs[opening]
                if assertions:
                    result.append(_compact(source[tokens[pos].start:tokens[end].end]))
                pos = end + 1
                statement = pos
                continue
        if not assertions and text == ";":
            if statement < pos:
                value = _compact(source[tokens[statement].start:tokens[pos].end])
                if value and not value.startswith(("use ", "return ")):
                    result.append(value)
            statement = pos + 1
        pos += 1
    return result


def _description(source: str, tokens: list[_Token], pairs: dict[int, int],
                 body: int, end: int, name: str) -> tuple[str, str]:
    actions = _excerpt(source, tokens, pairs, body + 1, end, assertions=False)
    checks = _excerpt(source, tokens, pairs, body + 1, end, assertions=True)
    # Assertion-only cases still contain a real stimulus inside the assertion.
    if not actions:
        actions = checks[:1]
    if not actions:
        actions = [_compact(source[tokens[body + 1].start:tokens[end].start])]
    if not any(actions):
        return (f"Invoke {name} with its empty source body {{}}",
                "Returns immediately; this source case contains no assertions or operations")
    def sample(values: list[str], maximum: int) -> list[str]:
        if len(values) <= maximum:
            return values
        # Keep both setup and late failure/cleanup observations. Do not truncate
        # expressions or literals into an invented expectation.
        first = maximum // 2
        return values[:first] + values[-(maximum - first):]

    scenario = f"{name}: " + " ".join(sample(actions, 6))
    if checks:
        # Inline calls such as assert_eq!(parse("70"), ...) are stimuli too;
        # do not describe these cases solely by an empty/default setup value.
        scenario += " Exercise " + "; ".join(sample(checks, 2))
    if not checks:
        # Some tests put every comparison in a local round-trip/replay helper.
        # Record the real helper assertion, not a generic "test passes" claim.
        identifiers = {token.text for token in tokens[body + 1:end]}
        for pos in range(len(tokens) - 2):
            if tokens[pos].text != "fn" or tokens[pos + 1].text not in identifiers:
                continue
            helper_name = tokens[pos + 1].text
            cursor = pos + 2
            while cursor < len(tokens) and tokens[cursor].text not in ("{", ";"):
                cursor = pairs[cursor] + 1 if cursor in pairs else cursor + 1
            if cursor < len(tokens) and tokens[cursor].text == "{":
                helper_checks = _excerpt(source, tokens, pairs, cursor + 1, pairs[cursor], assertions=True)
                checks.extend(f"{helper_name}: {check}" for check in helper_checks)
    expectation = "; ".join(sample(checks, 8))
    if not expectation:
        checked = []
        for action in actions:
            if re.search(r"\.(?:unwrap_err|expect_err)\s*\(", action):
                checked.append("returns Err: " + action)
            elif re.search(r"\.(?:unwrap|expect)\s*\(", action):
                checked.append("returns Ok/Some: " + action)
        expectation = "; ".join(sample(checked, 6))
    if not expectation:
        calls = [action for action in actions if "(" in action]
        if not calls:
            raise ValueError(f"Native case {name} has no observable operation")
        expectation = "No panic or propagated error from: " + " ".join(sample(calls, 4))
    return scenario, expectation


def _feature(file: str, name: str, scenario: str) -> str:
    subject = (name + " " + file).lower()
    categories = (
        ("onboarding", ("onboarding", "starter")),
        ("transfer", ("vault", "archive", "backup", "export", "import")),
        ("memory", ("journal", "stmm", "echo", "retrieval", "memory", "grounding")),
        ("story", ("dating", "intimacy", "storyline")),
        ("rendering", ("plugin_controller", "controller_stress", "plugin_lifecycle", "texture", "render_contract")),
        ("stage", ("display_model", "emotion", "caption", "scene", "outfit", "motion", "lip_sync", "lipsync")),
        ("live", ("live_relay", "live_session")),
        ("voice", ("stt", "tts", "speech", "audio", "pcm", "voice", "viseme")),
        ("providers", ("provider", "catalog", "model_list")),
        ("settings", ("settings", "theme", "keybinding")),
        ("cards", ("card", "character")),
        ("sessions", ("session", "history")),
        ("chat", ("chat", "token_delta", "cue_parser", "act_marker")),
        ("integrations", ("mcp", "acp", "discord", "twitter", "tool_")),
        ("lifecycle", ("observe", "logind", "screensaver", "network", "upower", "mpris", "wake", "sleep", "ring", "audit", "redact", "logging", "systemd")),
        ("profile", ("profile", "database", "storage")),
        ("transport", ("gateway", "channel", "wire", "protocol", "tls", "auth", "control")),
    )
    for feature, needles in categories:
        if any(needle in subject for needle in needles):
            return feature
    # A generic integration file can still name its actual operation in source.
    for feature, needles in categories:
        if any(needle in scenario.lower() for needle in needles):
            return feature
    return "runtime"


def _attributes(tokens: list[_Token], pairs: dict[int, int], source: str,
                start: int, stop: int) -> tuple[list[tuple[str, int]], int]:
    result = []
    pos = start
    while pos < stop and tokens[pos].text == "#":
        opening = pos + 1
        if opening < stop and tokens[opening].text == "!":
            opening += 1
        if opening >= stop or tokens[opening].text != "[":
            break
        end = pairs[opening]
        value = source[tokens[opening].end:tokens[end].start]
        result.append((value.strip(), tokens[pos].start))
        pos = end + 1
    return result, pos


def _conditions(attributes: list[tuple[str, int]]) -> tuple[list[str], str | None]:
    reasons = []
    platform = None
    for attribute, _ in attributes:
        compact = re.sub(r"\s+", "", attribute)
        if compact.startswith("ignore"):
            reasons.append("#[" + attribute + "]")
        elif compact.startswith(("cfg(", "cfg_attr(")) and compact != "cfg(test)":
            reasons.append("conditional #[" + attribute + "]")
            match = re.search(r'target_os\s*=\s*"(linux|windows|macos|android|ios)"', attribute)
            if match and "not(" not in compact and "any(" not in compact:
                platform = match[1]
    return reasons, platform


def _rust_file(path: Path) -> tuple[str, list[_Token], dict[int, int], list[dict], list[dict]]:
    source = path.read_text(encoding="utf-8")
    tokens = _tokens(source)
    pairs = _pairs(tokens)
    cases = []
    modules = []

    def scope(start: int, stop: int, names: tuple[str, ...], inherited: list[tuple[str, int]]) -> None:
        pos = start
        while pos < stop:
            # Inner cfg attributes govern the entire containing file/module,
            # not merely the first item following the attribute.
            if pos + 2 < stop and tokens[pos].text == "#" and tokens[pos + 1].text == "!" and tokens[pos + 2].text == "[":
                closing = pairs[pos + 2]
                attribute = source[tokens[pos + 2].end:tokens[closing].start].strip()
                inherited = inherited + [(attribute, tokens[pos].start)]
                pos = closing + 1
                continue
            attributes, item = _attributes(tokens, pairs, source, pos, stop)
            if item >= stop:
                break
            cursor = item
            while cursor < stop and tokens[cursor].text in ("pub", "async", "unsafe", "const", "extern", "default"):
                cursor += 1
                if cursor < stop and tokens[cursor].text == "(":
                    cursor = pairs[cursor] + 1
                if cursor < stop and tokens[cursor].text.startswith('"'):
                    cursor += 1
            kind = tokens[cursor].text if cursor < stop else ""
            if kind in ("fn", "mod") and cursor + 1 < stop:
                name = tokens[cursor + 1].text
                tail = cursor + 2
                while tail < stop and tokens[tail].text not in ("{", ";"):
                    tail = pairs[tail] + 1 if tail in pairs else tail + 1
                if tail >= stop:
                    break
                inherited_attributes = inherited + attributes
                if kind == "mod":
                    if tokens[tail].text == "{":
                        scope(tail + 1, pairs[tail], names + (name,), inherited_attributes)
                    else:
                        override = None
                        for attr, _ in attributes:
                            match = re.fullmatch(r'path\s*=\s*"([^"\n]+)"', attr)
                            if match:
                                override = match[1]
                        modules.append({"names": names + (name,), "path": override,
                                        "attributes": inherited_attributes})
                elif tokens[tail].text == "{" and any(
                    _TEST.match(re.sub(r"\s+", "", attr)) or (
                        attr.startswith("cfg_attr") and re.search(r",\s*(?:\w+::)*test\s*[,)]", attr))
                    for attr, _ in attributes
                ):
                    cases.append({"names": names + (name,), "attributes": inherited_attributes,
                                  "start": attributes[0][1] if attributes else tokens[item].start,
                                  "fn": tokens[cursor].start, "body": tail, "end": pairs[tail]})
                pos = pairs[tail] + 1 if tail in pairs else tail + 1
                continue
            if kind == "#":
                pos = item + 1
            else:
                pos = item
                while pos < stop and tokens[pos].text != ";":
                    if pos in pairs:
                        pos = pairs[pos] + 1
                        break
                    pos += 1
                if pos < stop and tokens[pos].text == ";":
                    pos += 1

    scope(0, len(tokens), (), [])
    return source, tokens, pairs, cases, modules


def _relative(root: Path, path: Path) -> str:
    try:
        relative = path.resolve().relative_to(root)
    except ValueError:
        raise ValueError("Native source or asset escapes repository root") from None
    return relative.as_posix()


def _rust(root: Path) -> list[dict]:
    rows = []
    for crate_name in (*_RUST_BASELINE_CRATES, *_RELOCATED_MODULES):
        crate = root / "crates" / crate_name
        if not crate.is_dir():
            continue
        relocated = _RELOCATED_MODULES.get(crate_name)
        if relocated:
            # Follow the parent declaration for its qualified name and cfg guards.
            files = [crate / name for name in ("src/lib.rs", *relocated) if (crate / name).is_file()]
        else:
            files = sorted(crate.rglob("*.rs"))
        parsed = {}
        for path in files:
            _relative(root, path)
            try:
                parsed[path.resolve()] = _rust_file(path)
            except ValueError as error:
                raise ValueError(f"Cannot parse native Rust source {_relative(root, path)}: {error}") from None
        # Canonical production modules win over aliases included by integration
        # binaries. Each physical source case contributes to the denominator once.
        entrypoints = [crate / "src/lib.rs", crate / "src/main.rs"]
        entrypoints += sorted((crate / "tests").glob("*.rs"))
        entrypoints += sorted((crate / "src/bin").glob("*.rs"))
        entrypoints += sorted((crate / "examples").glob("*.rs"))
        for directory in (crate / "tests", crate / "src/bin", crate / "examples"):
            entrypoints += sorted(directory.glob("*/main.rs"))
        roots = deque((path.resolve(), (), [], True) for path in entrypoints if path.is_file())
        queue = deque()
        visited = set()
        while queue or roots or len(visited) < len(parsed):
            if not queue:
                if roots:
                    queue.append(roots.popleft())
                else:
                    path = next(path for path in parsed if path not in visited)
                    relative = path.relative_to(crate)
                    parts = list(relative.with_suffix("").parts)
                    if parts[0] in ("src", "tests", "examples"):
                        parts.pop(0)
                    if parts and parts[-1] in ("lib", "main", "mod"):
                        parts.pop()
                    queue.append((path, tuple(parts), [], False))
            path, prefix, inherited, entrypoint = queue.popleft()
            if path in visited or path not in parsed:
                continue
            visited.add(path)
            source, tokens, pairs, cases, modules = parsed[path]
            file = _relative(root, path)
            module_filter = relocated.get(path.relative_to(crate).as_posix()) if relocated else None
            for case in cases:
                if relocated and case["names"][0] != module_filter:
                    continue
                name = "::".join(prefix + case["names"])
                scenario, expectation = _description(source, tokens, pairs, case["body"], case["end"], name)
                attributes = inherited + case["attributes"]
                reasons, platform = _conditions(attributes)
                panic_attributes = [attr for attr, _ in attributes if attr.startswith("should_panic")]
                if panic_attributes:
                    requirement = "; ".join("#[" + attr + "]" for attr in panic_attributes)
                    expectation = "Panics as required by " + requirement + " while executing: " + scenario
                original = {
                    "file": file,
                    "line": source.count("\n", 0, case["fn"]) + 1,
                    "name": name,
                    "input": scenario,
                    "expect": expectation,
                    "skip": "; ".join(dict.fromkeys(reasons)) or None,
                    "digest": hashlib.sha256(source[case["start"]:tokens[case["end"]].end].encode()).hexdigest(),
                }
                if platform:
                    original["platform"] = platform
                rows.append({"original": original, "feature": _feature(file, name, scenario), "status": "pending"})
            module_dir = path.parent if entrypoint or path.stem == "mod" else path.with_suffix("")
            for module in modules:
                if module["path"]:
                    base = path.parent if len(module["names"]) == 1 else module_dir.joinpath(*module["names"][:-1])
                    target = (base / module["path"]).resolve()
                    _relative(root, target)
                else:
                    base = module_dir.joinpath(*module["names"])
                    target = base.with_suffix(".rs")
                    if not target.is_file():
                        target = base / "mod.rs"
                    target = target.resolve()
                if target in parsed:
                    queue.append((target, prefix + module["names"], inherited + module["attributes"], False))
    return rows


def _cpp(root: Path) -> list[dict]:
    rows = []
    directory = root / "packages/flutter_anima_render/linux/test"
    for path in sorted(directory.glob("*.cc")):
        _relative(root, path)
        source = path.read_text(encoding="utf-8")
        tokens = _tokens(source)
        pairs = _pairs(tokens)
        functions = {}
        for pos, token in enumerate(tokens[:-2]):
            if (token.text == "main" or _CPP_TEST.fullmatch(token.text)) and tokens[pos + 1].text == "(":
                end = pairs[pos + 1]
                if end + 1 < len(tokens) and tokens[end + 1].text == "{":
                    functions[token.text] = (pos, end + 1, pairs[end + 1])
        if not functions:
            continue
        if "main" not in functions:
            raise ValueError(f"Native C++ test runner has no main: {_relative(root, path)}")
        _, main, end = functions["main"]
        called = {tokens[pos].text for pos in range(main + 1, end - 1)
                  if _CPP_TEST.fullmatch(tokens[pos].text) and tokens[pos + 1].text == "("}
        if not called:
            raise ValueError(f"Native C++ test runner has no recognized cases: {_relative(root, path)}")
        for name in sorted(called):
            if name not in functions:
                raise ValueError(f"Native C++ runner calls undefined case {name}: {_relative(root, path)}")
            pos, body, end = functions[name]
            scenario, expectation = _description(source, tokens, pairs, body, end, name)
            file = _relative(root, path)
            rows.append({"original": {
                "file": file, "line": source.count("\n", 0, tokens[pos].start) + 1,
                "name": name, "input": scenario, "expect": expectation, "skip": None,
                "digest": hashlib.sha256(source[tokens[pos].start:tokens[end].end].encode()).hexdigest(),
            }, "feature": "rendering", "status": "pending"})
    return rows


def _assets(root: Path) -> list[dict]:
    assets = {}
    roots = (root / "apps/flutter/test", root / "packages/flutter_anima_render/test",
             root / "crates/anima-daemon", root / "crates/anima-channel")
    for directory in roots:
        if not directory.is_dir():
            continue
        for path in sorted(directory.rglob("*")):
            if not path.is_file():
                continue
            relative = path.relative_to(directory)
            fixture = any(part in ("fixture", "fixtures", "assets") for part in relative.parts[:-1])
            flutter = directory.name == "test"
            support = flutter and path.suffix == ".dart" and not path.name.endswith("_test.dart")
            if fixture or support or (flutter and path.suffix != ".dart"):
                assets[_relative(root, path)] = (path, "fixture" if fixture or not support else "support")
    # Only the catalog moved from daemon assets; other core assets are not part
    # of the frozen fixture inventory.
    catalog = root / "crates/anima-core/assets/free-ai-catalog-baseline.json"
    if catalog.is_file():
        assets[_relative(root, catalog)] = (catalog, "fixture")
    for platform in ("ios", "macos"):
        path = root / f"apps/flutter/{platform}/RunnerTests/RunnerTests.swift"
        if path.is_file():
            assets[_relative(root, path)] = (path, "template")
    rows = []
    for file, (path, kind) in sorted(assets.items()):
        with path.open("rb") as stream:
            digest = hashlib.file_digest(stream, "sha256").hexdigest()
        rows.append({"asset": {"file": file, "kind": kind, "digest": digest}})
    return rows


def discover(root: Path) -> list[dict]:
    """Return pending Rust/C++ cases and immutable fixture/support/template rows.

    This never invokes a toolchain, follows an include twice, or writes files.
    Missing optional legacy trees permit isolated source-discovery fixtures and
    permit explicitly reviewed retirement after the original baseline is frozen.
    """
    root = Path(root).resolve()
    if not root.is_dir():
        raise ValueError("Native discovery requires an existing repository root")
    try:
        cases = _rust(root) + _cpp(root)
        cases.sort(key=lambda row: (row["original"]["file"], row["original"]["line"], row["original"]["name"]))
        return cases + _assets(root)
    except (OSError, UnicodeError) as error:
        raise ValueError(f"Cannot read native inventory source ({type(error).__name__})") from None
