# SPDX-License-Identifier: MIT
"""Exercise the native archive checks on disposable packages without running an app."""

import io
from pathlib import Path
import tarfile
import tempfile
import unittest
from zipfile import ZipFile

from scripts import anima_notices


class PreviewPackageTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.notice = self.root / "LICENSE"
        self.notice.write_bytes(b"Copyright (c) 2026 Anomaly\nMIT License\n")
        self.files = {"LICENSES/Rune-MIT.txt": self.notice}

    def test_native_packages_require_original_rune_and_font_attribution(self):
        fonts = self.root / "crates/rune-text-fonts/assets"
        math = self.root / "crates/rune-kit-core/assets/math"
        fonts.mkdir(parents=True)
        math.mkdir(parents=True)
        inter = fonts / "Inter-LICENSE.txt"
        inter.write_bytes(b"Copyright The Inter Project Authors\nOFL\n")
        (fonts / "IBMPlexMono-LICENSE.txt").write_bytes(b"IBM Plex Mono\nOFL\n")
        (math / "OFL.txt").write_bytes(b"Math font\nOFL\n")
        for flat in (True, False):
            notices = anima_notices.notice_files(self.root, flat=flat)
            self.assertEqual(notices["LICENSES/Rune-MIT.txt"].read_bytes(), self.notice.read_bytes())
            self.assertEqual(notices["LICENSES/Rune-Inter-OFL.txt"].read_bytes(), inter.read_bytes())
        inter.write_bytes(b"")
        with self.assertRaisesRegex(ValueError, "Rune-Inter-OFL"):
            anima_notices.notice_files(self.root)

    def test_mobile_rejects_generic_or_misplaced_copyright(self):
        for suffix, prefix in (("apk", "assets/notices/"), ("aab", "base/assets/notices/"),
                               ("ipa", "Payload/AnimaPreview.app/assets/notices/")):
            path = self.root / f"preview.{suffix}"
            for directory, contents, error in (
                ("", self.notice.read_bytes(), "missing notice"),
                (prefix, b"MIT License\n", "changed notice"),
                (prefix, self.notice.read_bytes(), None),
            ):
                with self.subTest(suffix=suffix, error=error):
                    with ZipFile(path, "w") as package:
                        package.writestr(directory + "LICENSES/Rune-MIT.txt", contents)
                    with ZipFile(path) as package:
                        if error:
                            with self.assertRaisesRegex(ValueError, error):
                                anima_notices.verify_mobile(package, self.files)
                        else:
                            anima_notices.verify_mobile(package, self.files)

    def test_desktop_rejects_lost_executable_modes_and_dropped_notices(self):
        for platform, prefix, programs in (
            ("linux-wayland-x64", "", ["launch-anima", "bin/anima"]),
            ("macos-universal", "AnimaPreview.app/Contents/Resources/assets/notices/",
             ["AnimaPreview.app/Contents/MacOS/anima"]),
        ):
            archive = self.root / "preview.tar.gz"
            for missing in [*programs, "notice", None]:
                with self.subTest(platform=platform, missing=missing):
                    with tarfile.open(archive, "w:gz") as package:
                        for program in programs:
                            entry = tarfile.TarInfo(f"./stage/{program}")
                            entry.size = 1
                            entry.mode = 0o644 if missing == program else 0o755
                            package.addfile(entry, io.BytesIO(b"x"))
                        if missing != "notice":
                            package.add(self.notice, f"stage/{prefix}LICENSES/Rune-MIT.txt")
                    if missing:
                        reason = "missing desktop files" if missing == "notice" else "non-executable"
                        with self.assertRaisesRegex(ValueError, reason):
                            anima_notices.verify_desktop(archive, platform, self.files)
                    else:
                        anima_notices.verify_desktop(archive, platform, self.files)
