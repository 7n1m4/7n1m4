#!/usr/bin/env python3
"""Unit and CLI tests for scripts/check-diff-coverage.py."""

from __future__ import annotations

import importlib.util
import io
import json
import subprocess
import sys
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
SCRIPT_PATH = REPO_ROOT / "scripts" / "check-diff-coverage.py"
FLOOR_PATH = REPO_ROOT / ".github" / "coverage-floor.json"


def _load_module():
    spec = importlib.util.spec_from_file_location("check_diff_coverage", SCRIPT_PATH)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


cdc = _load_module()


def _run_main(argv: list[str]) -> tuple[int, str, str]:
    out = io.StringIO()
    err = io.StringIO()
    with redirect_stdout(out), redirect_stderr(err):
        rc = cdc.main(argv)
    return rc, out.getvalue(), err.getvalue()


class PathNormalizationAndGlobTests(unittest.TestCase):
    def test_add_prefix_and_idempotency(self) -> None:
        self.assertEqual(
            cdc.normalize_path("lib/features/chat/chat_screen.dart", add_prefix="apps/flutter"),
            "apps/flutter/lib/features/chat/chat_screen.dart",
        )
        self.assertEqual(
            cdc.normalize_path(
                "apps/flutter/lib/features/chat/chat_screen.dart",
                add_prefix="apps/flutter",
            ),
            "apps/flutter/lib/features/chat/chat_screen.dart",
        )
        self.assertEqual(
            cdc.normalize_path(r".\lib\main.dart", add_prefix="apps/flutter/"),
            "apps/flutter/lib/main.dart",
        )

    def test_strip_prefix_absolute_and_relative(self) -> None:
        self.assertEqual(
            cdc.normalize_path(
                "/home/runner/work/7n1m4/apps/flutter/lib/main.dart",
                strip_prefixes=["/home/runner/work/7n1m4"],
            ),
            "apps/flutter/lib/main.dart",
        )
        self.assertEqual(
            cdc.normalize_path(
                "/home/runner/work/7n1m4/lib/main.dart",
                strip_prefixes=["/home/runner/work/7n1m4/"],
                add_prefix="apps/flutter",
            ),
            "apps/flutter/lib/main.dart",
        )

    def test_glob_match_double_star_and_wildcards(self) -> None:
        self.assertTrue(
            cdc.glob_match(
                "apps/flutter/lib/l10n/app_localizations_en.dart",
                "**/app_localizations*.dart",
            )
        )
        self.assertTrue(
            cdc.glob_match("app_localizations.dart", "**/app_localizations*.dart")
        )
        self.assertTrue(
            cdc.glob_match(
                "apps/flutter/lib/main.dart",
                "apps/flutter/lib/**/*.dart",
            )
        )
        self.assertTrue(
            cdc.glob_match(
                "apps/flutter/lib/features/stage/stage_screen.dart",
                "apps/flutter/lib/**/*.dart",
            )
        )
        self.assertFalse(
            cdc.glob_match(
                "apps/flutter/test/stage_screen_test.dart",
                "apps/flutter/lib/**/*.dart",
            )
        )


class LcovParsingTests(unittest.TestCase):
    def test_parses_da_brda_dash_and_merges_multiple_files(self) -> None:
        lcov_a = """\
SF:lib/a.dart
DA:10,1
DA:11,0
BRDA:10,0,0,1
BRDA:10,0,1,-
end_of_record
"""
        lcov_b = """\
SF:lib/a.dart
DA:10,2
DA:11,1
BRDA:10,0,1,3
end_of_record
"""
        with tempfile.TemporaryDirectory() as tmp:
            p1 = Path(tmp) / "a.info"
            p2 = Path(tmp) / "b.info"
            p1.write_text(lcov_a, encoding="utf-8")
            p2.write_text(lcov_b, encoding="utf-8")
            cov = cdc.parse_lcov_files([p1, p2], add_prefix="apps/flutter")

        key = "apps/flutter/lib/a.dart"
        self.assertIn(key, cov)
        fc = cov[key]
        self.assertEqual(fc.lines, {10: 3, 11: 1})
        self.assertEqual(fc.lines_hit, 2)
        self.assertEqual(fc.lines_found, 2)
        self.assertEqual(fc.branches, {(10, "0", "0"): 1, (10, "0", "1"): 3})
        self.assertEqual(fc.branches_hit, 2)
        self.assertEqual(fc.branches_found, 2)


class DiffCoverageTests(unittest.TestCase):
    def _write_fixture(self, tmp: str, lcov_text: str, diff_text: str) -> tuple[Path, Path]:
        lcov_path = Path(tmp) / "lcov.info"
        diff_path = Path(tmp) / "changes.diff"
        lcov_path.write_text(lcov_text, encoding="utf-8")
        diff_path.write_text(diff_text, encoding="utf-8")
        return lcov_path, diff_path

    def test_passing_diff_above_thresholds(self) -> None:
        # 10 changed lines (9 hit = 90.0%), 5 changed branches (4 hit = 80.0%).
        da_lines = "\n".join(
            [f"DA:{ln},1" for ln in range(1, 10)] + ["DA:10,0"]
        )
        brda_lines = "\n".join(
            [
                "BRDA:2,0,0,1",
                "BRDA:2,0,1,1",
                "BRDA:4,0,0,1",
                "BRDA:4,0,1,1",
                "BRDA:10,0,0,0",
            ]
        )
        lcov = f"SF:lib/widget.dart\n{da_lines}\n{brda_lines}\nend_of_record\n"
        diff = """\
diff --git a/apps/flutter/lib/widget.dart b/apps/flutter/lib/widget.dart
--- a/apps/flutter/lib/widget.dart
+++ b/apps/flutter/lib/widget.dart
@@ -0,0 +1,10 @@
+line1
"""
        with tempfile.TemporaryDirectory() as tmp:
            lcov_path, diff_path = self._write_fixture(tmp, lcov, diff)
            rc, out, err = _run_main(
                [
                    "--lcov",
                    str(lcov_path),
                    "--add-prefix",
                    "apps/flutter",
                    "--diff-file",
                    str(diff_path),
                ]
            )
        self.assertEqual(rc, 0, msg=f"stdout={out}\nstderr={err}")
        self.assertEqual(err, "")
        self.assertIn("apps/flutter/lib/widget.dart", out)
        self.assertIn("9/10", out)
        self.assertIn("90.00%", out)
        self.assertIn("4/5", out)
        self.assertIn("80.00%", out)
        self.assertIn("Diff Gate [PASS]", out)

    def test_failing_diff_below_line_threshold(self) -> None:
        # 8/10 = 80% lines (< 90%), 4/4 = 100% branches.
        lcov = """\
SF:lib/service.dart
DA:1,1
DA:2,1
DA:3,1
DA:4,1
DA:5,1
DA:6,1
DA:7,1
DA:8,1
DA:9,0
DA:10,0
BRDA:1,0,0,1
BRDA:1,0,1,1
BRDA:2,0,0,1
BRDA:2,0,1,1
end_of_record
"""
        diff = """\
diff --git a/apps/flutter/lib/service.dart b/apps/flutter/lib/service.dart
--- a/apps/flutter/lib/service.dart
+++ b/apps/flutter/lib/service.dart
@@ -1,0 +1,10 @@
"""
        with tempfile.TemporaryDirectory() as tmp:
            lcov_path, diff_path = self._write_fixture(tmp, lcov, diff)
            rc, out, _ = _run_main(
                [
                    "--lcov",
                    str(lcov_path),
                    "--add-prefix",
                    "apps/flutter",
                    "--diff-file",
                    str(diff_path),
                ]
            )
        self.assertEqual(rc, 1)
        self.assertIn("Diff Gate [FAIL]", out)
        self.assertIn("Diff line coverage 80.00% (8/10) < minimum 90.00%", out)

    def test_failing_diff_below_branch_threshold(self) -> None:
        # 10/10 = 100% lines, 3/5 = 60% branches (< 80%), including '-' untaken.
        lcov = """\
SF:lib/branchy.dart
DA:1,1
DA:2,1
DA:3,1
DA:4,1
DA:5,1
BRDA:1,0,0,1
BRDA:1,0,1,0
BRDA:2,0,0,1
BRDA:2,0,1,-
BRDA:3,0,0,1
end_of_record
"""
        diff = """\
diff --git a/apps/flutter/lib/branchy.dart b/apps/flutter/lib/branchy.dart
--- a/apps/flutter/lib/branchy.dart
+++ b/apps/flutter/lib/branchy.dart
@@ -1,0 +1,5 @@
"""
        with tempfile.TemporaryDirectory() as tmp:
            lcov_path, diff_path = self._write_fixture(tmp, lcov, diff)
            rc, out, _ = _run_main(
                [
                    "--lcov",
                    str(lcov_path),
                    "--add-prefix",
                    "apps/flutter",
                    "--diff-file",
                    str(diff_path),
                ]
            )
        self.assertEqual(rc, 1)
        self.assertIn("Diff Gate [FAIL]", out)
        self.assertIn("Diff branch coverage 60.00% (3/5) < minimum 80.00%", out)

    def test_docs_only_and_zero_executable_lines_diff_passes(self) -> None:
        lcov = """\
SF:lib/app.dart
DA:10,1
DA:11,0
end_of_record
"""
        # Diff touches README.md and only comment lines 1-3 of lib/app.dart plus a deletion hunk.
        diff = """\
diff --git a/README.md b/README.md
--- a/README.md
+++ b/README.md
@@ -1,0 +1,4 @@
+# docs
diff --git a/apps/flutter/lib/app.dart b/apps/flutter/lib/app.dart
--- a/apps/flutter/lib/app.dart
+++ b/apps/flutter/lib/app.dart
@@ -1,0 +1,3 @@
+// comment only
@@ -20,2 +23,0 @@
"""
        with tempfile.TemporaryDirectory() as tmp:
            lcov_path, diff_path = self._write_fixture(tmp, lcov, diff)
            rc, out, err = _run_main(
                [
                    "--lcov",
                    str(lcov_path),
                    "--add-prefix",
                    "apps/flutter",
                    "--diff-file",
                    str(diff_path),
                ]
            )
        self.assertEqual(rc, 0, msg=f"stdout={out}\nstderr={err}")
        self.assertIn("0 measurable executable lines in diff", out)
        self.assertIn("PASS", out)

    def test_diff_with_no_branches_does_not_fail_branch_gate(self) -> None:
        lcov = """\
SF:lib/simple.dart
DA:1,1
DA:2,1
end_of_record
"""
        diff = """\
diff --git a/apps/flutter/lib/simple.dart b/apps/flutter/lib/simple.dart
--- a/apps/flutter/lib/simple.dart
+++ b/apps/flutter/lib/simple.dart
@@ -0,0 +1,2 @@
"""
        with tempfile.TemporaryDirectory() as tmp:
            lcov_path, diff_path = self._write_fixture(tmp, lcov, diff)
            rc, out, _ = _run_main(
                [
                    "--lcov",
                    str(lcov_path),
                    "--add-prefix",
                    "apps/flutter",
                    "--diff-file",
                    str(diff_path),
                ]
            )
        self.assertEqual(rc, 0)
        self.assertIn("Diff Gate [PASS]", out)
        self.assertIn("N/A", out)

    def test_real_git_diff_end_to_end(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)
            subprocess.run(["git", "init", "-q"], cwd=repo, check=True)
            subprocess.run(["git", "config", "user.email", "tdd@example.com"], cwd=repo, check=True)
            subprocess.run(["git", "config", "user.name", "TDD Test"], cwd=repo, check=True)

            target = repo / "apps" / "flutter" / "lib" / "calc.dart"
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text("int add(int a, int b) {\n  return a + b;\n}\n", encoding="utf-8")
            subprocess.run(["git", "add", "."], cwd=repo, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "base"], cwd=repo, check=True)

            # Modify line 2 and add line 4-5.
            target.write_text(
                "int add(int a, int b) {\n"
                "  if (a < 0) return b;\n"
                "  return a + b;\n"
                "}\n",
                encoding="utf-8",
            )
            lcov_path = repo / "lcov.info"
            lcov_path.write_text(
                "SF:lib/calc.dart\n"
                "DA:1,1\n"
                "DA:2,1\n"
                "DA:3,1\n"
                "BRDA:2,0,0,1\n"
                "BRDA:2,0,1,1\n"
                "end_of_record\n",
                encoding="utf-8",
            )

            rc, out, err = _run_main(
                [
                    "--lcov",
                    str(lcov_path),
                    "--add-prefix",
                    "apps/flutter",
                    "--diff-base",
                    "HEAD",
                    "--repo-root",
                    str(repo),
                ]
            )
        self.assertEqual(rc, 0, msg=f"stdout={out}\nstderr={err}")
        self.assertIn("apps/flutter/lib/calc.dart", out)
        self.assertIn("1/1", out)
        self.assertIn("2/2", out)
        self.assertIn("Diff Gate [PASS]", out)


class FloorAndExclusionTests(unittest.TestCase):
    def _make_floor(self, tmp: str, line_floor: float = 90.0, branch_floor: float = 80.0) -> Path:
        floor_path = Path(tmp) / "floor.json"
        floor_path.write_text(
            json.dumps(
                {
                    "schema_version": 1,
                    "diff_gate": {"min_diff_line_pct": 90.0, "min_diff_branch_pct": 80.0},
                    "surfaces": {
                        "apps_flutter_prod": {
                            "include_globs": ["apps/flutter/lib/**/*.dart"],
                            "exclude_globs": [
                                "apps/flutter/lib/l10n/app_localizations*.dart"
                            ],
                            "line_floor_pct": line_floor,
                            "branch_floor_pct": branch_floor,
                        }
                    },
                }
            ),
            encoding="utf-8",
        )
        return floor_path

    def test_floor_passes_and_excludes_app_localizations(self) -> None:
        # Prod file: 10/10 lines (100%), 4/4 branches (100%).
        # Generated l10n file: 0/20 lines (0%), 0/10 branches (0%) — MUST be excluded!
        lcov = """\
SF:lib/core/good.dart
DA:1,1
DA:2,1
DA:3,1
DA:4,1
DA:5,1
DA:6,1
DA:7,1
DA:8,1
DA:9,1
DA:10,1
BRDA:1,0,0,1
BRDA:1,0,1,1
BRDA:2,0,0,1
BRDA:2,0,1,1
end_of_record
SF:lib/l10n/app_localizations_en.dart
DA:1,0
DA:2,0
DA:3,0
DA:4,0
DA:5,0
BRDA:1,0,0,0
BRDA:1,0,1,0
end_of_record
"""
        diff = """\
diff --git a/apps/flutter/lib/l10n/app_localizations_en.dart b/apps/flutter/lib/l10n/app_localizations_en.dart
--- a/apps/flutter/lib/l10n/app_localizations_en.dart
+++ b/apps/flutter/lib/l10n/app_localizations_en.dart
@@ -0,0 +1,5 @@
"""
        with tempfile.TemporaryDirectory() as tmp:
            lcov_path = Path(tmp) / "lcov.info"
            lcov_path.write_text(lcov, encoding="utf-8")
            diff_path = Path(tmp) / "diff.patch"
            diff_path.write_text(diff, encoding="utf-8")
            floor_path = self._make_floor(tmp, line_floor=96.0, branch_floor=90.5)

            rc, out, err = _run_main(
                [
                    "--lcov",
                    str(lcov_path),
                    "--add-prefix",
                    "apps/flutter",
                    "--floor",
                    str(floor_path),
                    "--diff-file",
                    str(diff_path),
                ]
            )
        self.assertEqual(rc, 0, msg=f"stdout={out}\nstderr={err}")
        self.assertIn("apps_flutter_prod", out)
        self.assertIn("10/10", out)
        self.assertIn("100.00%", out)
        self.assertIn("PASS", out)
        # Excluded l10n file also yields 0 measurable diff lines.
        self.assertIn("0 measurable executable lines in diff", out)

    def test_floor_regression_fails_loudly_on_line_and_branch(self) -> None:
        # 8/10 lines (80% < 96%), 3/4 branches (75% < 90.5%).
        lcov = """\
SF:lib/core/regressed.dart
DA:1,1
DA:2,1
DA:3,1
DA:4,1
DA:5,1
DA:6,1
DA:7,1
DA:8,1
DA:9,0
DA:10,0
BRDA:1,0,0,1
BRDA:1,0,1,1
BRDA:2,0,0,1
BRDA:2,0,1,0
end_of_record
"""
        with tempfile.TemporaryDirectory() as tmp:
            lcov_path = Path(tmp) / "lcov.info"
            lcov_path.write_text(lcov, encoding="utf-8")
            floor_path = self._make_floor(tmp, line_floor=96.0, branch_floor=90.5)
            rc, out, _ = _run_main(
                [
                    "--lcov",
                    str(lcov_path),
                    "--add-prefix",
                    "apps/flutter",
                    "--floor",
                    str(floor_path),
                ]
            )
        self.assertEqual(rc, 1)
        self.assertIn("FAIL", out)
        self.assertIn("regressed below floor 96.00%", out)
        self.assertIn("regressed below floor 90.50%", out)

    def test_floor_fails_when_branch_records_missing(self) -> None:
        lcov = "SF:lib/core/nobranch.dart\nDA:1,1\nend_of_record\n"
        with tempfile.TemporaryDirectory() as tmp:
            lcov_path = Path(tmp) / "lcov.info"
            lcov_path.write_text(lcov, encoding="utf-8")
            floor_path = self._make_floor(tmp, line_floor=90.0, branch_floor=80.0)
            rc, out, _ = _run_main(
                [
                    "--lcov",
                    str(lcov_path),
                    "--add-prefix",
                    "apps/flutter",
                    "--floor",
                    str(floor_path),
                ]
            )
        self.assertEqual(rc, 1)
        self.assertIn("0 branch records (BRDA)", out)

    def test_unmeasured_surface_cannot_pass_with_empty_or_line_only_lcov(self) -> None:
        cfg = {"surfaces": {"preview": {
            "include_globs": ["apps/anima/src/**/*.rs"],
            "baseline_pending": True,
            "require_branches": True,
        }}}
        for source in ["", "DA:1,1\n", "DA:1,1\nBRDA:1,0,0,1\n"]:
            with self.subTest(source=source):
                data = cdc.parse_lcov_text(f"SF:apps/anima/src/main.rs\n{source}end_of_record\n")
                result, = cdc.evaluate_floor(data, cfg)
                self.assertFalse(result.passed)
                self.assertIn("pending", " ".join(result.reasons))
                self.assertEqual("0 branch records" in " ".join(result.reasons), "BRDA" not in source)

    def test_repo_coverage_floor_config_is_valid(self) -> None:
        cfg = json.loads(FLOOR_PATH.read_text(encoding="utf-8"))
        self.assertEqual(cfg["diff_gate"]["min_diff_line_pct"], 90.0)
        self.assertEqual(cfg["diff_gate"]["min_diff_branch_pct"], 80.0)
        flutter = cfg["surfaces"]["apps_flutter_prod"]
        self.assertEqual(flutter["line_floor_pct"], 96.0)
        self.assertEqual(flutter["branch_floor_pct"], 90.5)
        self.assertLessEqual(flutter["line_floor_pct"], flutter["measured_line_pct"])
        self.assertLessEqual(flutter["branch_floor_pct"], flutter["measured_branch_pct"])
        self.assertIn(
            "apps/flutter/lib/l10n/app_localizations*.dart",
            flutter["exclude_globs"],
        )


class CliErrorHandlingTests(unittest.TestCase):
    def test_missing_lcov_returns_exit_2(self) -> None:
        rc, _, err = _run_main(["--lcov", "/nonexistent/does_not_exist.info"])
        self.assertEqual(rc, 2)
        self.assertIn("LCOV file not found", err)

    def test_conflicting_diff_flags_return_exit_2(self) -> None:
        rc, _, err = _run_main(
            ["--lcov", "x.info", "--diff-base", "HEAD", "--diff-file", "y.diff"]
        )
        self.assertEqual(rc, 2)
        self.assertIn("at most one of --diff-base or --diff-file", err)


if __name__ == "__main__":
    unittest.main()
