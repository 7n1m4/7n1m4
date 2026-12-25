#!/usr/bin/env python3
"""Diff-coverage and monotonic coverage-floor gate (stdlib Python 3 only).

Parses one or more LCOV files (SF:, DA:, BRDA: records), normalizes source
paths, and enforces:
  1. PR/local diff coverage against `git diff -U0 <base>` (`--diff-base`),
     requiring `--min-diff-line` (default 90.0%) and `--min-diff-branch`
     (default 80.0%) on added/modified executable lines and branches.
  2. Monotonic surface coverage floors from `.github/coverage-floor.json`
     (`--floor`), failing loudly on any line or branch regression.
"""

from __future__ import annotations

import argparse
import dataclasses
import functools
import json
import os
import posixpath
import re
import subprocess
import sys
from pathlib import Path
from typing import Any, Iterable, Sequence

DEFAULT_MIN_DIFF_LINE_PCT = 90.0
DEFAULT_MIN_DIFF_BRANCH_PCT = 80.0
FLOAT_EPSILON = 1e-9

_HUNK_HEADER_RE = re.compile(r"^@@ -\d+(?:,\d+)? \+(\d+)(?:,(\d+))? @@")


@dataclasses.dataclass
class FileCoverage:
    """Merged line and branch hit counts for a single normalized source file."""

    lines: dict[int, int] = dataclasses.field(default_factory=dict)
    branches: dict[tuple[int, str, str], int] = dataclasses.field(default_factory=dict)

    @property
    def lines_found(self) -> int:
        return len(self.lines)

    @property
    def lines_hit(self) -> int:
        return sum(1 for count in self.lines.values() if count > 0)

    @property
    def branches_found(self) -> int:
        return len(self.branches)

    @property
    def branches_hit(self) -> int:
        return sum(1 for count in self.branches.values() if count > 0)


@dataclasses.dataclass
class DiffFileResult:
    path: str
    lines_hit: int
    lines_found: int
    branches_hit: int
    branches_found: int


@dataclasses.dataclass
class DiffEvalResult:
    files: list[DiffFileResult]
    lines_hit: int
    lines_found: int
    branches_hit: int
    branches_found: int
    min_line_pct: float
    min_branch_pct: float
    skipped: bool
    passed: bool
    reasons: list[str]

    @property
    def line_pct(self) -> float | None:
        if self.lines_found == 0:
            return None
        return 100.0 * self.lines_hit / self.lines_found

    @property
    def branch_pct(self) -> float | None:
        if self.branches_found == 0:
            return None
        return 100.0 * self.branches_hit / self.branches_found


@dataclasses.dataclass
class SurfaceFloorResult:
    name: str
    files_matched: int
    lines_hit: int
    lines_found: int
    line_floor_pct: float | None
    branches_hit: int
    branches_found: int
    branch_floor_pct: float | None
    passed: bool
    reasons: list[str]

    @property
    def line_pct(self) -> float | None:
        if self.lines_found == 0:
            return None
        return 100.0 * self.lines_hit / self.lines_found

    @property
    def branch_pct(self) -> float | None:
        if self.branches_found == 0:
            return None
        return 100.0 * self.branches_hit / self.branches_found


@functools.lru_cache(maxsize=512)
def _compile_glob(pattern: str) -> re.Pattern[str]:
    """Compile a POSIX glob supporting `**/`, `**`, `*`, `?`, and `[...]`."""
    norm = pattern.replace("\\", "/")
    while norm.startswith("./"):
        norm = norm[2:]
    out: list[str] = ["^"]
    i = 0
    n = len(norm)
    while i < n:
        if norm[i : i + 3] == "**/":
            out.append("(?:.+/)?")
            i += 3
        elif norm[i : i + 2] == "**":
            out.append(".*")
            i += 2
        elif norm[i] == "*":
            out.append("[^/]*")
            i += 1
        elif norm[i] == "?":
            out.append("[^/]")
            i += 1
        elif norm[i] == "[":
            j = i + 1
            if j < n and norm[j] in ("!", "^"):
                j += 1
            if j < n and norm[j] == "]":
                j += 1
            while j < n and norm[j] != "]":
                j += 1
            if j >= n:
                out.append(re.escape("["))
                i += 1
            else:
                inner = norm[i + 1 : j]
                if inner.startswith("!"):
                    inner = "^" + inner[1:]
                out.append(f"[{inner}]")
                i = j + 1
        else:
            out.append(re.escape(norm[i]))
            i += 1
    out.append("$")
    return re.compile("".join(out))


def glob_match(path: str, pattern: str) -> bool:
    """Return True if normalized POSIX `path` matches `pattern`."""
    norm_path = path.replace("\\", "/")
    while norm_path.startswith("./"):
        norm_path = norm_path[2:]
    return _compile_glob(pattern).match(norm_path) is not None


def matches_any_glob(path: str, globs: Sequence[str]) -> bool:
    return any(glob_match(path, g) for g in globs)


def normalize_path(
    raw: str,
    strip_prefixes: Sequence[str] = (),
    add_prefix: str = "",
) -> str:
    """Normalize an LCOV `SF:` path into a clean repo-relative POSIX path."""
    path = raw.strip().replace("\\", "/")
    if not path:
        return ""
    is_abs = path.startswith("/")
    path = posixpath.normpath(path)
    if is_abs and not path.startswith("/"):
        path = "/" + path

    for raw_pref in strip_prefixes:
        pref = raw_pref.strip().replace("\\", "/")
        if not pref:
            continue
        pref_clean = pref.rstrip("/")
        if pref.endswith("/") and path.startswith(pref):
            path = path[len(pref) :]
            break
        if path == pref_clean:
            path = ""
            break
        if path.startswith(pref_clean + "/"):
            path = path[len(pref_clean) + 1 :]
            break

    while path.startswith("./"):
        path = path[2:]

    ap = add_prefix.strip().replace("\\", "/").strip("/")
    if ap:
        rel = path.lstrip("/")
        if rel == ap or rel.startswith(ap + "/"):
            path = rel
        elif rel:
            path = f"{ap}/{rel}"
        else:
            path = ap

    if path:
        path = posixpath.normpath(path)
        while path.startswith("./"):
            path = path[2:]
    return path


def parse_lcov_text(
    text: str,
    strip_prefixes: Sequence[str] = (),
    add_prefix: str = "",
    into: dict[str, FileCoverage] | None = None,
) -> dict[str, FileCoverage]:
    """Parse LCOV text (`SF:`, `DA:`, `BRDA:`) and merge into `into`."""
    coverage: dict[str, FileCoverage] = {} if into is None else into
    current: FileCoverage | None = None

    for raw_line in text.splitlines():
        line = raw_line.strip()
        if not line:
            continue
        if line.startswith("SF:"):
            norm = normalize_path(
                line[3:],
                strip_prefixes=strip_prefixes,
                add_prefix=add_prefix,
            )
            current = coverage.setdefault(norm, FileCoverage())
        elif line == "end_of_record":
            current = None
        elif current is None:
            continue
        elif line.startswith("DA:"):
            parts = line[3:].split(",")
            if len(parts) < 2:
                continue
            line_no = int(parts[0])
            hits = int(parts[1])
            current.lines[line_no] = current.lines.get(line_no, 0) + hits
        elif line.startswith("BRDA:"):
            parts = line[5:].split(",")
            if len(parts) < 4:
                continue
            line_no = int(parts[0])
            key = (line_no, parts[1], parts[2])
            taken_raw = parts[3].strip()
            taken = 0 if taken_raw == "-" else int(taken_raw)
            current.branches[key] = current.branches.get(key, 0) + taken

    return coverage


def parse_lcov_files(
    paths: Sequence[str | os.PathLike[str]],
    strip_prefixes: Sequence[str] = (),
    add_prefix: str = "",
) -> dict[str, FileCoverage]:
    """Load and merge one or more LCOV files."""
    coverage: dict[str, FileCoverage] = {}
    for p in paths:
        file_path = Path(p).expanduser()
        if not file_path.is_file():
            raise FileNotFoundError(f"LCOV file not found: {file_path}")
        parse_lcov_text(
            file_path.read_text(encoding="utf-8"),
            strip_prefixes=strip_prefixes,
            add_prefix=add_prefix,
            into=coverage,
        )
    return coverage


def parse_unified_diff(diff_text: str) -> dict[str, set[int]]:
    """Parse `git diff -U0` output into `{repo_rel_path: {added/modified lines}}`."""
    changed: dict[str, set[int]] = {}
    current_file: str | None = None

    for line in diff_text.splitlines():
        if line.startswith("diff --git "):
            current_file = None
            continue
        if line.startswith("+++ "):
            target = line[4:].strip()
            # Strip trailing tab metadata if present (standard diff -u format).
            if "\t" in target:
                target = target.split("\t", 1)[0]
            if target.startswith('"') and target.endswith('"') and len(target) >= 2:
                target = target[1:-1]
            if target == "/dev/null":
                current_file = None
                continue
            if target.startswith("b/"):
                target = target[2:]
            current_file = normalize_path(target)
            continue
        if current_file is None:
            continue
        m = _HUNK_HEADER_RE.match(line)
        if m:
            start = int(m.group(1))
            count = 1 if m.group(2) is None else int(m.group(2))
            if count > 0:
                changed.setdefault(current_file, set()).update(
                    range(start, start + count)
                )

    return changed


def run_git_diff(
    diff_base: str,
    diff_paths: Sequence[str] = (),
    repo_root: str | os.PathLike[str] | None = None,
) -> str:
    """Invoke `git diff -U0 <diff_base>` and return unified diff text."""
    cmd = ["git", "-c", "core.quotepath=false", "diff", "-U0", diff_base]
    if diff_paths:
        cmd.append("--")
        cmd.extend(diff_paths)
    proc = subprocess.run(
        cmd,
        cwd=str(repo_root) if repo_root is not None else None,
        capture_output=True,
        text=True,
        check=False,
    )
    if proc.returncode != 0:
        err = proc.stderr.strip() or proc.stdout.strip() or f"exit code {proc.returncode}"
        raise RuntimeError(f"git diff failed ({' '.join(cmd)}): {err}")
    return proc.stdout


def evaluate_diff_coverage(
    coverage: dict[str, FileCoverage],
    changed_lines: dict[str, set[int]],
    min_line_pct: float = DEFAULT_MIN_DIFF_LINE_PCT,
    min_branch_pct: float = DEFAULT_MIN_DIFF_BRANCH_PCT,
    exclude_globs: Sequence[str] = (),
) -> DiffEvalResult:
    """Intersect changed lines with LCOV DA/BRDA records and evaluate thresholds."""
    file_results: list[DiffFileResult] = []
    total_lh = 0
    total_lf = 0
    total_bh = 0
    total_bf = 0

    for path in sorted(changed_lines):
        if matches_any_glob(path, exclude_globs):
            continue
        fc = coverage.get(path)
        if fc is None:
            continue
        line_set = changed_lines[path]
        lf = 0
        lh = 0
        for ln, hits in fc.lines.items():
            if ln in line_set:
                lf += 1
                if hits > 0:
                    lh += 1
        bf = 0
        bh = 0
        for (ln, _blk, _br), hits in fc.branches.items():
            if ln in line_set:
                bf += 1
                if hits > 0:
                    bh += 1
        if lf == 0 and bf == 0:
            continue
        file_results.append(
            DiffFileResult(
                path=path,
                lines_hit=lh,
                lines_found=lf,
                branches_hit=bh,
                branches_found=bf,
            )
        )
        total_lh += lh
        total_lf += lf
        total_bh += bh
        total_bf += bf

    if total_lf == 0 and total_bf == 0:
        return DiffEvalResult(
            files=[],
            lines_hit=0,
            lines_found=0,
            branches_hit=0,
            branches_found=0,
            min_line_pct=min_line_pct,
            min_branch_pct=min_branch_pct,
            skipped=True,
            passed=True,
            reasons=[],
        )

    reasons: list[str] = []
    if total_lf > 0:
        line_pct = 100.0 * total_lh / total_lf
        if line_pct + FLOAT_EPSILON < min_line_pct:
            reasons.append(
                f"Diff line coverage {line_pct:.2f}% ({total_lh}/{total_lf}) "
                f"< minimum {min_line_pct:.2f}%"
            )
    if total_bf > 0:
        branch_pct = 100.0 * total_bh / total_bf
        if branch_pct + FLOAT_EPSILON < min_branch_pct:
            reasons.append(
                f"Diff branch coverage {branch_pct:.2f}% ({total_bh}/{total_bf}) "
                f"< minimum {min_branch_pct:.2f}%"
            )

    return DiffEvalResult(
        files=file_results,
        lines_hit=total_lh,
        lines_found=total_lf,
        branches_hit=total_bh,
        branches_found=total_bf,
        min_line_pct=min_line_pct,
        min_branch_pct=min_branch_pct,
        skipped=False,
        passed=len(reasons) == 0,
        reasons=reasons,
    )


def evaluate_floor(
    coverage: dict[str, FileCoverage],
    floor_config: dict[str, Any],
    surfaces_filter: Sequence[str] = (),
) -> list[SurfaceFloorResult]:
    """Evaluate overall coverage against configured surface floors."""
    surfaces: dict[str, Any] = floor_config.get("surfaces", {})
    if not surfaces:
        raise ValueError("Floor config defines no 'surfaces'")

    if surfaces_filter:
        missing = [s for s in surfaces_filter if s not in surfaces]
        if missing:
            raise ValueError(f"Unknown surface(s) in --surface: {', '.join(missing)}")
        selected = list(surfaces_filter)
    else:
        selected = list(surfaces.keys())

    results: list[SurfaceFloorResult] = []
    for name in selected:
        spec = surfaces[name]
        include_globs: list[str] = list(spec.get("include_globs", []))
        exclude_globs: list[str] = list(spec.get("exclude_globs", []))
        line_floor = spec.get("line_floor_pct")
        branch_floor = spec.get("branch_floor_pct")

        files_matched = 0
        lh = 0
        lf = 0
        bh = 0
        bf = 0

        for path, fc in coverage.items():
            if include_globs and not matches_any_glob(path, include_globs):
                continue
            if exclude_globs and matches_any_glob(path, exclude_globs):
                continue
            files_matched += 1
            lh += fc.lines_hit
            lf += fc.lines_found
            bh += fc.branches_hit
            bf += fc.branches_found

        reasons: list[str] = []
        if spec.get("baseline_pending"):
            reasons.append(f"Surface '{name}' is pending a measured coverage baseline")
        if lf == 0:
            reasons.append(
                f"Surface '{name}' matched 0 executable lines "
                f"(files={files_matched}; check --add-prefix/--strip-prefix or LCOV input)"
            )
        else:
            if line_floor is not None:
                line_pct = 100.0 * lh / lf
                if line_pct + FLOAT_EPSILON < float(line_floor):
                    reasons.append(
                        f"Surface '{name}' line coverage {line_pct:.2f}% ({lh}/{lf}) "
                        f"regressed below floor {float(line_floor):.2f}%"
                    )

        if branch_floor is not None or spec.get("require_branches"):
            if bf == 0:
                reasons.append(
                    f"Surface '{name}' has 0 branch records (BRDA) but requires branch coverage"
                )
            elif branch_floor is not None:
                branch_pct = 100.0 * bh / bf
                if branch_pct + FLOAT_EPSILON < float(branch_floor):
                    reasons.append(
                        f"Surface '{name}' branch coverage {branch_pct:.2f}% ({bh}/{bf}) "
                        f"regressed below floor {float(branch_floor):.2f}%"
                    )

        results.append(
            SurfaceFloorResult(
                name=name,
                files_matched=files_matched,
                lines_hit=lh,
                lines_found=lf,
                line_floor_pct=float(line_floor) if line_floor is not None else None,
                branches_hit=bh,
                branches_found=bf,
                branch_floor_pct=float(branch_floor) if branch_floor is not None else None,
                passed=len(reasons) == 0,
                reasons=reasons,
            )
        )

    return results


def _fmt_pct(pct: float | None) -> str:
    return "N/A" if pct is None else f"{pct:.2f}%"


def _render_table(headers: Sequence[str], rows: Sequence[Sequence[str]], right_align: set[int]) -> str:
    widths = [len(h) for h in headers]
    for row in rows:
        for idx, cell in enumerate(row):
            if len(cell) > widths[idx]:
                widths[idx] = len(cell)

    def fmt_row(cells: Sequence[str]) -> str:
        parts = []
        for idx, cell in enumerate(cells):
            w = widths[idx]
            parts.append(cell.rjust(w) if idx in right_align else cell.ljust(w))
        return "  ".join(parts)

    sep = "  ".join("-" * w for w in widths)
    lines = [fmt_row(headers), sep]
    for row in rows:
        lines.append(fmt_row(row))
    return "\n".join(lines)


def format_diff_report(result: DiffEvalResult) -> str:
    out: list[str] = ["=== Diff Coverage ==="]
    if result.skipped:
        out.append(
            "0 measurable executable lines in diff — skipping diff threshold check (PASS)."
        )
        return "\n".join(out)

    rows: list[list[str]] = []
    for f in result.files:
        l_pct = (100.0 * f.lines_hit / f.lines_found) if f.lines_found else None
        b_pct = (100.0 * f.branches_hit / f.branches_found) if f.branches_found else None
        rows.append(
            [
                f.path,
                f"{f.lines_hit}/{f.lines_found}",
                _fmt_pct(l_pct),
                f"{f.branches_hit}/{f.branches_found}",
                _fmt_pct(b_pct),
            ]
        )
    rows.append(
        [
            "TOTAL",
            f"{result.lines_hit}/{result.lines_found}",
            _fmt_pct(result.line_pct),
            f"{result.branches_hit}/{result.branches_found}",
            _fmt_pct(result.branch_pct),
        ]
    )
    out.append(
        _render_table(
            ["File", "Diff Lines", "Line %", "Diff Branches", "Branch %"],
            rows,
            right_align={1, 2, 3, 4},
        )
    )
    status = "PASS" if result.passed else "FAIL"
    out.append(
        f"Diff Gate [{status}]: line {_fmt_pct(result.line_pct)} "
        f"(min {result.min_line_pct:.2f}%), branch {_fmt_pct(result.branch_pct)} "
        f"(min {result.min_branch_pct:.2f}%)"
    )
    for reason in result.reasons:
        out.append(f"  ERROR: {reason}")
    return "\n".join(out)


def format_floor_report(results: Sequence[SurfaceFloorResult]) -> str:
    out: list[str] = ["=== Coverage Floor Check ==="]
    rows: list[list[str]] = []
    for r in results:
        rows.append(
            [
                r.name,
                str(r.files_matched),
                f"{r.lines_hit}/{r.lines_found}",
                _fmt_pct(r.line_pct),
                _fmt_pct(r.line_floor_pct),
                f"{r.branches_hit}/{r.branches_found}",
                _fmt_pct(r.branch_pct),
                _fmt_pct(r.branch_floor_pct),
                "PASS" if r.passed else "FAIL",
            ]
        )
    out.append(
        _render_table(
            [
                "Surface",
                "Files",
                "Lines",
                "Line %",
                "Floor",
                "Branches",
                "Branch %",
                "Floor",
                "Status",
            ],
            rows,
            right_align={1, 2, 3, 4, 5, 6, 7},
        )
    )
    for r in results:
        for reason in r.reasons:
            out.append(f"  ERROR: {reason}")
    return "\n".join(out)


def format_overall_summary(coverage: dict[str, FileCoverage]) -> str:
    lh = sum(fc.lines_hit for fc in coverage.values())
    lf = sum(fc.lines_found for fc in coverage.values())
    bh = sum(fc.branches_hit for fc in coverage.values())
    bf = sum(fc.branches_found for fc in coverage.values())
    l_pct = (100.0 * lh / lf) if lf else None
    b_pct = (100.0 * bh / bf) if bf else None
    return (
        "=== LCOV Summary ===\n"
        + _render_table(
            ["Files", "Lines", "Line %", "Branches", "Branch %"],
            [[str(len(coverage)), f"{lh}/{lf}", _fmt_pct(l_pct), f"{bh}/{bf}", _fmt_pct(b_pct)]],
            right_align={0, 1, 2, 3, 4},
        )
    )


def _collect_floor_excludes(floor_config: dict[str, Any] | None) -> list[str]:
    if not floor_config:
        return []
    globs: list[str] = []
    diff_gate = floor_config.get("diff_gate", {})
    for g in diff_gate.get("exclude_globs", []):
        if g not in globs:
            globs.append(g)
    for spec in floor_config.get("surfaces", {}).values():
        for g in spec.get("exclude_globs", []):
            if g not in globs:
                globs.append(g)
    return globs


def build_arg_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="Enforce diff coverage and monotonic coverage floors from LCOV files."
    )
    parser.add_argument(
        "--lcov",
        action="append",
        required=True,
        help="Path to an LCOV .info file (repeatable).",
    )
    parser.add_argument(
        "--strip-prefix",
        action="append",
        default=[],
        help="Prefix to strip from LCOV SF: paths (repeatable).",
    )
    parser.add_argument(
        "--add-prefix",
        default="",
        help="Prefix to prepend to normalized LCOV SF: paths (e.g. apps/flutter).",
    )
    parser.add_argument(
        "--diff-base",
        default=None,
        help="Git base ref for `git diff -U0 <ref>` diff-coverage check.",
    )
    parser.add_argument(
        "--diff-file",
        default=None,
        help="Unified diff (-U0) file to read instead of invoking `git diff`.",
    )
    parser.add_argument(
        "--diff-path",
        action="append",
        default=[],
        help="Limit `git diff` to specific repo path(s) (repeatable).",
    )
    parser.add_argument(
        "--repo-root",
        default=None,
        help="Working directory for `git diff` (default: current directory).",
    )
    parser.add_argument(
        "--min-diff-line",
        type=float,
        default=None,
        help=f"Minimum diff line coverage %% (default: floor diff_gate or {DEFAULT_MIN_DIFF_LINE_PCT}).",
    )
    parser.add_argument(
        "--min-diff-branch",
        type=float,
        default=None,
        help=f"Minimum diff branch coverage %% (default: floor diff_gate or {DEFAULT_MIN_DIFF_BRANCH_PCT}).",
    )
    parser.add_argument(
        "--exclude",
        action="append",
        default=[],
        help="Glob pattern to exclude from diff coverage (repeatable).",
    )
    parser.add_argument(
        "--floor",
        default=None,
        help="Path to JSON coverage floor config (e.g. .github/coverage-floor.json).",
    )
    parser.add_argument(
        "--surface",
        action="append",
        default=[],
        help="Surface name(s) in --floor to check (repeatable; default: all).",
    )
    return parser


def main(argv: Sequence[str] | None = None) -> int:
    parser = build_arg_parser()
    args = parser.parse_args(argv)

    if args.diff_base and args.diff_file:
        print("ERROR: specify at most one of --diff-base or --diff-file", file=sys.stderr)
        return 2

    try:
        coverage = parse_lcov_files(
            args.lcov,
            strip_prefixes=args.strip_prefix,
            add_prefix=args.add_prefix,
        )
    except (OSError, ValueError) as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        return 2

    floor_config: dict[str, Any] | None = None
    if args.floor:
        try:
            floor_path = Path(args.floor).expanduser()
            floor_config = json.loads(floor_path.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError) as exc:
            print(f"ERROR: failed to read floor config '{args.floor}': {exc}", file=sys.stderr)
            return 2

    failed = False
    sections: list[str] = []

    if floor_config is not None:
        try:
            floor_results = evaluate_floor(
                coverage,
                floor_config,
                surfaces_filter=args.surface,
            )
        except ValueError as exc:
            print(f"ERROR: {exc}", file=sys.stderr)
            return 2
        sections.append(format_floor_report(floor_results))
        if any(not r.passed for r in floor_results):
            failed = True

    if args.diff_base or args.diff_file:
        diff_gate_cfg = (floor_config or {}).get("diff_gate", {})
        min_line = (
            args.min_diff_line
            if args.min_diff_line is not None
            else float(diff_gate_cfg.get("min_diff_line_pct", DEFAULT_MIN_DIFF_LINE_PCT))
        )
        min_branch = (
            args.min_diff_branch
            if args.min_diff_branch is not None
            else float(diff_gate_cfg.get("min_diff_branch_pct", DEFAULT_MIN_DIFF_BRANCH_PCT))
        )
        try:
            if args.diff_file:
                diff_text = Path(args.diff_file).expanduser().read_text(encoding="utf-8")
            else:
                diff_text = run_git_diff(
                    args.diff_base,
                    diff_paths=args.diff_path,
                    repo_root=args.repo_root,
                )
        except (OSError, RuntimeError) as exc:
            print(f"ERROR: {exc}", file=sys.stderr)
            return 2

        changed_lines = parse_unified_diff(diff_text)
        diff_excludes = list(args.exclude) + _collect_floor_excludes(floor_config)
        diff_result = evaluate_diff_coverage(
            coverage,
            changed_lines,
            min_line_pct=min_line,
            min_branch_pct=min_branch,
            exclude_globs=diff_excludes,
        )
        sections.append(format_diff_report(diff_result))
        if not diff_result.passed:
            failed = True

    if not sections:
        sections.append(format_overall_summary(coverage))

    print("\n\n".join(sections))
    return 1 if failed else 0


if __name__ == "__main__":
    raise SystemExit(main())
