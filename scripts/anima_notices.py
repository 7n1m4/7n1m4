#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Stage and check native preview notices against the locked, offline Rune checkout."""

from __future__ import annotations

import argparse
import json
from pathlib import Path, PurePosixPath
import shutil
import stat
import subprocess
import tarfile
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parent.parent
BACKGROUND_DIR = ROOT / "crates/anima-runtime/assets/backgrounds"
BACKGROUNDS = ("cozy-tea-corner-in-pastel-hues.jpg", "cute-streaming-room-with-pastel-decor.jpg")
RUNE_REV = "080b6271e3f0d3e15b2d7c0a718265217a6a8084"
RUNE_SOURCE = f"git+https://github.com/anomalyco/rune?rev={RUNE_REV}#{RUNE_REV}"
DESKTOP = {
    "linux-wayland-x64": ("", ("launch-anima", "bin/anima")),
    "windows-msvc-x64": ("", ("anima.exe",)),
    "macos-universal": ("AnimaPreview.app/Contents/Resources/assets/notices/",
                        ("AnimaPreview.app/Contents/MacOS/anima",)),
}


def locked_rune_root() -> Path:
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--offline", "--format-version", "1"], cwd=ROOT,
    ))
    manifests = [Path(p["manifest_path"]) for p in metadata["packages"]
                 if p["name"] == "rune" and p.get("source") == RUNE_SOURCE]
    if len(manifests) != 1:
        raise ValueError("expected exactly one Rune dependency at the approved revision")
    return manifests[0].parents[2]  # crates/rune/Cargo.toml


def notice_files(rune: Path, *, flat: bool = False) -> dict[str, Path]:
    files = {path.relative_to(ROOT).as_posix(): path
             for path in (ROOT / "LICENSES").rglob("*") if path.is_file()}
    files.update({
        "THIRD_PARTY_NOTICES.md": ROOT / "THIRD_PARTY_NOTICES.md",
        "LICENSES/AIRI-backgrounds.txt": BACKGROUND_DIR / "AIRI-backgrounds.txt",
        "LICENSE" if flat else "LICENSES/Anima-MIT.txt": ROOT / "LICENSE",
        "LICENSES/Rune-MIT.txt": rune / "LICENSE",
        "LICENSES/Rune-Inter-OFL.txt": rune / "crates/rune-text-fonts/assets/Inter-LICENSE.txt",
        "LICENSES/Rune-IBMPlexMono-OFL.txt": rune / "crates/rune-text-fonts/assets/IBMPlexMono-LICENSE.txt",
        "LICENSES/Rune-Math-OFL.txt": rune / "crates/rune-kit-core/assets/math/OFL.txt",
    })
    for name, source in files.items():
        if not source.is_file() or not source.stat().st_size:
            raise ValueError(f"missing or empty notice source: {name}")
    return files


def verify_mobile(package: ZipFile, files: dict[str, Path]) -> None:
    prefix = {".apk": "assets/notices/", ".aab": "base/assets/notices/",
              ".ipa": "Payload/AnimaPreview.app/assets/notices/"}[Path(package.filename).suffix]
    for name, source in files.items():
        try:
            data = package.read(prefix + name)
        except KeyError as exc:
            raise ValueError(f"{package.filename}: missing notice {name}") from exc
        if data != source.read_bytes():
            raise ValueError(f"{package.filename}: changed notice {name}")
    # Android embeds the JPEGs in the native library; iOS also ships loose copies.
    if Path(package.filename).suffix == ".ipa":
        for name in BACKGROUNDS:
            path = f"Payload/AnimaPreview.app/assets/backgrounds/{name}"
            try:
                data = package.read(path)
            except KeyError as exc:
                raise ValueError(f"{package.filename}: missing background {name}") from exc
            if data != (BACKGROUND_DIR / name).read_bytes():
                raise ValueError(f"{package.filename}: changed background {name}")


def verify_desktop(archive: Path, platform: str, files: dict[str, Path]) -> None:
    prefix, programs = DESKTOP[platform]
    expected = {prefix + name: source for name, source in files.items()}
    assets = prefix.removesuffix("notices/") if prefix else "assets/"
    expected.update({assets + "backgrounds/" + name: BACKGROUND_DIR / name for name in BACKGROUNDS})
    binaries = set(programs)
    # Stream once. Inspect the actual download, not permissions in the staging tree.
    stage = None
    with tarfile.open(archive, "r|*") as package:
        for member in package:
            if not member.isfile():
                continue
            root, *parts = PurePosixPath(member.name).parts
            if stage is None:
                stage = root
            elif root != stage:
                raise ValueError("expected a single desktop staging directory")
            name = "/".join(parts)
            if name in binaries:
                if not member.size or (platform != "windows-msvc-x64" and not member.mode & stat.S_IXUSR):
                    raise ValueError(f"empty or non-executable program: {name}")
                binaries.remove(name)
            elif name in expected:
                with package.extractfile(member) as stream:
                    if stream.read() != expected.pop(name).read_bytes():
                        raise ValueError(f"changed desktop file: {name}")
    if binaries or expected:
        raise ValueError(f"missing desktop files: {sorted(binaries | expected.keys())}")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("sources", help="provide Gradle with the approved host and notice sources")
    stage = commands.add_parser("stage")
    stage.add_argument("directory", type=Path)
    stage.add_argument("--flat", action="store_true", help="keep LICENSE at the desktop package root")
    stage.add_argument("--print-root", action="store_true", help="return the pinned iOS wrapper root")
    desktop = commands.add_parser("verify-desktop")
    desktop.add_argument("platform", choices=DESKTOP)
    desktop.add_argument("archive", type=Path)
    commands.add_parser("verify-mobile").add_argument("archive", type=Path)
    args = parser.parse_args()
    rune = locked_rune_root()
    if args.command == "sources":
        print(json.dumps({"rune": rune, "notices": notice_files(rune)}, default=str))
    elif args.command == "stage":
        directory = args.directory.resolve()
        if not directory.is_relative_to(ROOT / "target/anima-packages"):
            parser.error("stage notices only in a fresh native package")
        for name, source in notice_files(rune, flat=args.flat).items():
            target = directory / name
            target.parent.mkdir(parents=True, exist_ok=True)
            with source.open("rb") as src, target.open("xb") as dst:
                shutil.copyfileobj(src, dst)
        if args.print_root:
            print(rune)
    elif args.command == "verify-desktop":
        verify_desktop(args.archive, args.platform, notice_files(rune, flat=not DESKTOP[args.platform][0]))
    else:
        with ZipFile(args.archive) as package:
            verify_mobile(package, notice_files(rune))


if __name__ == "__main__":
    main()
