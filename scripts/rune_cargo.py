# SPDX-License-Identifier: MIT
"""Prove replacement cases against Cargo discovery and named libtest results."""

from __future__ import annotations

from dataclasses import dataclass, field
import os
from pathlib import Path
import platform
import re
import subprocess
import sys
import unicodedata


_IDENTIFIER = re.compile(r"[A-Za-z0-9_][A-Za-z0-9_-]*\Z")
_FEATURE = re.compile(r"[A-Za-z0-9_][A-Za-z0-9_./?+-]*\Z")
_TEST_NAME = re.compile(r"(?:r#)?[A-Za-z_][A-Za-z0-9_]*(?:::(?:r#)?[A-Za-z_][A-Za-z0-9_]*)*\Z")
_RUNNING = re.compile(r"^ {5}Running (.+?\.rs) \((.+)\)$")
_LISTED = re.compile(r"^(.+): (test|benchmark)$")
_RESULT = re.compile(r"^test (.+?)(?: - should panic)? \.\.\. (ok|FAILED|ignored(?:, .*)?)$")
_SUMMARY = re.compile(
    r"^test result: (ok|FAILED)\. (\d+) passed; (\d+) failed; "
    r"(\d+) ignored; (\d+) measured; (\d+) filtered out(?:; finished in .+)?$"
)


@dataclass(frozen=True)
class _Target:
    package: str
    binary: str
    name: str
    features: tuple[str, ...]

    @property
    def description(self) -> str:
        return f"{self.package}/{self.binary}::{self.name}"


@dataclass
class _Section:
    unit: bool
    source: str
    artifact: str
    executable: str
    cases: dict[str, str] = field(default_factory=dict)
    summary: tuple[int, int, int] | None = None
    announced: int | None = None

    @property
    def identity(self) -> tuple[bool, str, str]:
        return self.unit, self.source, self.artifact


def _targets(rows: list[dict]) -> list[_Target]:
    if not isinstance(rows, list) or not rows:
        raise ValueError("Cargo verification requires at least one replacement case")
    host = {
        "Linux": "linux", "Darwin": "macos", "Windows": "windows",
        "Android": "android", "iOS": "ios", "iPadOS": "ios",
    }.get(platform.system())
    if sys.platform == "android" or hasattr(sys, "getandroidapilevel"):
        host = "android"
    elif sys.platform == "ios":
        host = "ios"
    targets: dict[_Target, set[str | None]] = {}
    originals: set[tuple[str, int, str]] = set()
    for index, row in enumerate(rows, 1):
        if not isinstance(row, dict) or not isinstance(row.get("target"), dict):
            raise ValueError(f"Cargo case {index} requires a target object")
        if row.get("status") in ("pending", "retired", "withdrawn"):
            raise ValueError(f"Cargo case {index} is not a runnable replacement")
        target = row["target"]
        if set(target) - {"package", "binary", "name", "features"}:
            raise ValueError(f"Cargo case {index} has unsupported target fields")
        package, binary, name = (target.get(key) for key in ("package", "binary", "name"))
        if not isinstance(package, str) or not _IDENTIFIER.fullmatch(package):
            raise ValueError(f"Cargo case {index} requires an exact package name")
        if not isinstance(binary, str) or not (
            binary == "lib"
            or (
                binary.startswith(("bin:", "test:"))
                and _IDENTIFIER.fullmatch(binary.split(":", 1)[1])
            )
        ):
            raise ValueError(f"Cargo case {index} requires lib, bin:NAME or test:NAME")
        if not isinstance(name, str) or not _TEST_NAME.fullmatch(name):
            raise ValueError(f"Cargo case {index} requires an exact Rust test name")
        features = target.get("features", [])
        if not isinstance(features, list) or any(
            not isinstance(value, str) or not _FEATURE.fullmatch(value)
            for value in features
        ):
            raise ValueError(f"Cargo case {index} has invalid target features")
        if len(features) != len(set(features)):
            raise ValueError(f"Cargo case {index} repeats a target feature")
        effective = set(features)
        if package == "anima-app":
            effective.add("ui-test")
        original = row.get("original", {})
        if not isinstance(original, dict):
            raise ValueError(f"Cargo case {index} has an invalid original object")
        required_host = original.get("platform")
        if required_host is not None:
            if not isinstance(required_host, str) or required_host not in {
                "linux", "windows", "macos", "android", "ios"
            }:
                raise ValueError(f"Cargo case {index} has an invalid platform")
            if required_host != host:
                raise ValueError(
                    f"Cargo case {index} requires {required_host}; current host is {host or 'unsupported'}"
                )
        if all(key in original for key in ("file", "line", "name")):
            identity = (original["file"], original["line"], original["name"])
            try:
                if identity in originals:
                    raise ValueError(f"Cargo case {index} duplicates an original case")
                originals.add(identity)
            except TypeError as error:
                raise ValueError(f"Cargo case {index} has an invalid original identity") from error
        selected = _Target(package, binary, name, tuple(sorted(effective)))
        coverage = row.get("coverage")
        if coverage is not None and (not isinstance(coverage, str) or not coverage.strip()):
            raise ValueError(f"Cargo case {index} requires nonempty coverage text")
        if selected in targets:
            if not coverage or None in targets[selected] or coverage in targets[selected]:
                raise ValueError(f"Cargo case {index} duplicates a target without distinct coverage")
            targets[selected].add(coverage)
        else:
            targets[selected] = {coverage}
    return list(targets)


def _clean_output(text: str, kind: str) -> list[str]:
    if not isinstance(text, str):
        raise ValueError(f"Cargo {kind} output must be text")
    text = text.replace("\r\n", "\n")
    if any(
        character not in "\n\t" and unicodedata.category(character) in {"Cc", "Cf"}
        for character in text
    ):
        raise ValueError(f"Cargo {kind} output contains terminal control characters")
    return text.split("\n")


def _sections(text: str, *, listing: bool) -> list[_Section]:
    kind = "listing" if listing else "execution"
    sections: list[_Section] = []
    identities: set[tuple[bool, str, str]] = set()
    current: _Section | None = None
    for line in _clean_output(text, kind):
        header = _RUNNING.fullmatch(line)
        if header:
            if not listing and current is not None and current.summary is None:
                raise ValueError("Cargo execution changes binary before its result summary")
            label, artifact = header.groups()
            unit = label.startswith("unittests ")
            source = label.removeprefix("unittests ").replace("\\", "/")
            artifact = artifact.replace("\\", "/")
            executable = artifact.rsplit("/", 1)[-1]
            if executable.endswith(".exe"):
                executable = executable[:-4]
            executable = re.sub(r"-[0-9a-fA-F]{8,}$", "", executable)
            if not _IDENTIFIER.fullmatch(executable) or not source.endswith(".rs"):
                raise ValueError(f"Cargo {kind} has an unsupported Running header")
            current = _Section(unit, source, artifact, executable)
            if current.identity in identities:
                raise ValueError(f"Cargo {kind} repeats a test binary")
            identities.add(current.identity)
            sections.append(current)
            continue
        if line.lstrip().startswith("Running "):
            raise ValueError(f"Cargo {kind} has a malformed Running header")
        if line.lstrip().startswith("Doc-tests "):
            if not listing and current is not None and current.summary is None:
                raise ValueError("Cargo execution changes target before its result summary")
            current = None
            continue
        listed = _LISTED.fullmatch(line) if listing else None
        result = _RESULT.fullmatch(line) if not listing else None
        if listed or result:
            if current is None:
                raise ValueError(f"Cargo {kind} contains a case without its binary header")
            if current.summary is not None:
                raise ValueError(f"Cargo {kind} contains a result after its binary finished")
            if not listing and current.announced is None:
                raise ValueError("Cargo execution contains a result before its test count")
            match = listed or result
            assert match is not None
            name, status = match.groups()
            if not _TEST_NAME.fullmatch(name):
                raise ValueError(f"Cargo {kind} contains a malformed Rust test name")
            if name in current.cases:
                raise ValueError(f"Cargo {kind} repeats a named case")
            current.cases[name] = status.split(",", 1)[0]
            continue
        if not listing:
            announced = re.fullmatch(r"running (\d+) tests?", line)
            if announced and current is not None:
                if current.announced is not None:
                    raise ValueError("Cargo execution repeats a binary's test count")
                current.announced = int(announced[1])
            summary = _SUMMARY.fullmatch(line)
            if summary:
                if current is None or current.summary is not None:
                    raise ValueError("Cargo execution has an unmatched or duplicate result summary")
                status, passed, failed, ignored, measured, _filtered = summary.groups()
                counts = (int(passed), int(failed), int(ignored))
                if status != "ok" or counts[1] or int(measured):
                    raise ValueError("Cargo execution did not complete successfully")
                observed = tuple(
                    sum(value == value_kind for value in current.cases.values())
                    for value_kind in ("ok", "FAILED", "ignored")
                )
                if counts != observed or (
                    current.announced is not None and current.announced != sum(counts)
                ):
                    raise ValueError("Cargo execution counts do not match its named results")
                current.summary = counts
    return sections


def _matches(target: _Target, section: _Section) -> bool:
    if target.binary == "lib":
        names = {target.package, target.package.replace("-", "_")}
        is_binary_source = section.source.endswith("/main.rs") or "/bin/" in f"/{section.source}"
        return section.unit and not is_binary_source and section.executable in names
    kind, name = target.binary.split(":", 1)
    names = {name, name.replace("-", "_")}
    if section.executable not in names:
        return False
    if kind == "test":
        # An integration target can legitimately be declared beneath src/.
        return not section.unit
    return section.unit and not section.source.endswith("/lib.rs")


def verify_output(rows: list[dict], listing: str, execution: str) -> None:
    """Require exact binary/name discovery and completed, non-ignored success.

    Both strings must retain Cargo's Running headers interleaved with libtest
    output. The caller checks subprocess return codes; text alone cannot prove
    a process exit status. One package/feature invocation is checked at a time.
    """
    targets = _targets(rows)
    if len({target.package for target in targets}) != 1:
        raise ValueError("Cargo output must be verified separately for each package")
    feature_sets: dict[str, tuple[str, ...]] = {}
    for target in targets:
        if target.package in feature_sets and feature_sets[target.package] != target.features:
            raise ValueError("Cargo output must be verified separately for each package/feature set")
        feature_sets[target.package] = target.features
    discovered = _sections(listing, listing=True)
    executed = _sections(execution, listing=False)
    for target in targets:
        listed = [section for section in discovered if _matches(target, section)]
        ran = [section for section in executed if _matches(target, section)]
        if len(listed) != 1 or len(ran) != 1:
            raise ValueError(f"Cargo requires one exact binary proof for {target.description}")
        before, after = listed[0], ran[0]
        if before.identity != after.identity:
            raise ValueError(f"Cargo binary/feature artifact changed between listing and execution for {target.description}")
        if before.cases.get(target.name) != "test":
            raise ValueError(f"Cargo listing did not discover {target.description}")
        if after.cases.get(target.name) != "ok" or after.summary is None:
            raise ValueError(f"Cargo did not complete a named, non-ignored pass for {target.description}")


def _run(arguments: list[str], root: Path, environment: dict[str, str], phase: str) -> str:
    try:
        result = subprocess.run(
            arguments,
            cwd=root,
            env=environment,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            check=False,
        )
    except (OSError, UnicodeError) as error:
        raise ValueError(f"Could not capture Cargo {phase}; check Cargo and the working directory") from error
    if result.returncode:
        raise ValueError(f"Cargo {phase} failed with exit code {result.returncode}")
    return result.stdout


def verify(rows: list[dict], root: Path) -> None:
    """List then run selected binaries once per package and effective feature set."""
    targets = _targets(rows)
    groups: dict[tuple[str, tuple[str, ...]], list[dict]] = {}
    for row in rows:
        target = row["target"]
        features = set(target.get("features", []))
        if target["package"] == "anima-app":
            features.add("ui-test")
        groups.setdefault((target["package"], tuple(sorted(features))), []).append(row)
    environment = os.environ.copy()
    environment["CARGO_TERM_COLOR"] = "never"
    environment["RUST_TEST_NOCAPTURE"] = "0"
    environment["RUST_TEST_THREADS"] = "1"
    environment.pop("RUST_TEST_LOGFILE", None)
    environment.setdefault("CARGO_INCREMENTAL", "0")
    for (package, features), selected in groups.items():
        arguments = ["cargo", "test", "--locked", "--color", "never", "-p", package]
        if features:
            arguments.extend(("--features", ",".join(features)))
        binaries = sorted(
            {target.binary for target in targets if target.package == package and target.features == features}
        )
        for binary in binaries:
            if binary == "lib":
                arguments.append("--lib")
            else:
                kind, name = binary.split(":", 1)
                arguments.extend((f"--{kind}", name))
        listing = _run(
            arguments + ["--", "--list", "--format", "terse", "--color", "never"],
            root,
            environment,
            "listing",
        )
        execution = _run(
            arguments + ["--", "--format", "pretty", "--color", "never", "--test-threads=1"],
            root,
            environment,
            "execution",
        )
        verify_output(selected, listing, execution)
