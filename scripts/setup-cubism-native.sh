#!/usr/bin/env bash
# Local-only helper for the user-fetched Cubism SDK for Native (Live2D Core).
#
# This script never downloads the SDK, never accepts or bypasses the Live2D
# license terms, and never commits proprietary artifacts. The SDK is fetched
# by you from Live2D after accepting their terms, and is extracted only into
# the git-ignored local cache under `.cache/cubism-native/`.
set -euo pipefail

SDK_DOWNLOAD_URL="https://www.live2d.com/en/sdk/download/native/"
REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CACHE_DIR="$REPO_ROOT/.cache/cubism-native"

info() { printf '%s\n' "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

usage() {
    cat <<'EOF'
Usage:
  scripts/setup-cubism-native.sh [--open]
  scripts/setup-cubism-native.sh <path/to/CubismSdkForNative-*.zip> [--build] [--debug]
  scripts/setup-cubism-native.sh --from-downloads [--build] [--debug]
  scripts/setup-cubism-native.sh --build [--debug]
  scripts/setup-cubism-native.sh --check
  scripts/setup-cubism-native.sh --help

Modes:
  --open              Open the Live2D download page in your browser and
                      print the next steps. This is also the default when
                      no SDK is installed and no zip is given.
  <zip>               Extract a downloaded CubismSdkForNative zip into the
                      git-ignored .cache/cubism-native/ directory.
  --from-downloads    Same, using the newest ~/Downloads/CubismSdkForNative*.zip.
  --build             Build anima-render with the live2d feature and then
                      the Flutter Linux app. Combine with <zip> or
                      --from-downloads, or use standalone when
                      .cache/cubism-native is already populated.
  --debug             Debug profile for --build (default: release).
  --check             Report SDK status without modifying anything.
  --help              Show this help.

The SDK is user-fetched after accepting the Live2D terms; this script
never downloads it, accepts terms on your behalf, or commits it.
EOF
}

open_download_page() {
    info "Opening the Cubism SDK for Native download page..."
    info "  $SDK_DOWNLOAD_URL"
    if command -v xdg-open >/dev/null 2>&1; then
        xdg-open "$SDK_DOWNLOAD_URL" >/dev/null 2>&1 || true
    elif command -v open >/dev/null 2>&1; then
        open "$SDK_DOWNLOAD_URL" >/dev/null 2>&1 || true
    else
        info "No browser opener found (xdg-open/open). Open this URL manually:"
        info "  $SDK_DOWNLOAD_URL"
    fi
    cat <<EOF

Next steps:
  1. Download "Cubism SDK for Native" from the page above and accept the
     Live2D terms there yourself.
  2. Run one of:
       $REPO_ROOT/scripts/setup-cubism-native.sh <path/to/CubismSdkForNative-*.zip>
       $REPO_ROOT/scripts/setup-cubism-native.sh --from-downloads
     This extracts only into the git-ignored .cache/cubism-native/ --
     nothing proprietary is committed.
  3. Build a self-contained local Linux bundle:
       $REPO_ROOT/scripts/setup-cubism-native.sh --build
EOF
}

effective_sdk_dir() {
    if [ -n "${AIRI_CUBISM_NATIVE_DIR:-}" ]; then
        printf '%s\n' "$AIRI_CUBISM_NATIVE_DIR"
    else
        printf '%s\n' "$CACHE_DIR"
    fi
}

core_lib_present() {
    local dir="$1"
    [ -f "$dir/Core/lib/linux/x86_64/libLive2DCubismCore.a" ] \
        || [ -f "$dir/Core/lib/linux/x86_64/libLive2DCubismCore.so" ] \
        || [ -f "$dir/Core/dll/linux/x86_64/libLive2DCubismCore.a" ] \
        || [ -f "$dir/Core/dll/linux/x86_64/libLive2DCubismCore.so" ]
}

sdk_present() {
    local dir="$1"
    [ -f "$dir/Core/include/Live2DCubismCore.h" ] && core_lib_present "$dir"
}

check_status() {
    local dir
    dir="$(effective_sdk_dir)"
    info "Cubism SDK status:"
    info "  effective dir : $dir"
    info "  env override  : ${AIRI_CUBISM_NATIVE_DIR:-<unset>}"
    info "  local cache   : $CACHE_DIR"
    if [ -f "$dir/Core/include/Live2DCubismCore.h" ]; then
        info "  header        : present ($dir/Core/include/Live2DCubismCore.h)"
    else
        info "  header        : MISSING ($dir/Core/include/Live2DCubismCore.h)"
    fi
    if core_lib_present "$dir"; then
        info "  linux x86_64 Core library (.a/.so): present"
    else
        info "  linux x86_64 Core library (.a/.so): MISSING"
    fi
    if (cd "$REPO_ROOT" && git check-ignore -q .cache/cubism-native); then
        info "  .cache/ git-ignored: yes"
    else
        info "  .cache/ git-ignored: NO (check .gitignore before extracting!)"
    fi
    if sdk_present "$dir"; then
        info "  result: SDK found."
        return 0
    fi
    info "  result: SDK not found. Run with --open, a zip path, or --from-downloads."
    return 1
}

extract_zip() {
    local zip="$1"
    [ -f "$zip" ] || die "zip not found: $zip"
    case "$CACHE_DIR" in
        "$REPO_ROOT"/.cache/cubism-native) ;;
        *) die "refusing to extract outside .cache/cubism-native: $CACHE_DIR" ;;
    esac
    (cd "$REPO_ROOT" && git check-ignore -q .cache/cubism-native) \
        || die ".cache/cubism-native is not git-ignored; refusing to extract proprietary artifacts"

    local tmp
    tmp="$(mktemp -d)"
    # shellcheck disable=SC2064
    trap "rm -rf -- '$tmp'" EXIT

    if command -v unzip >/dev/null 2>&1; then
        # Reject absolute paths and ../ traversal before extracting.
        if unzip -Z1 "$zip" | grep -Eq '(^/|(^|/)\.\.(/|$)'; then
            die "unsafe paths in zip archive: $zip"
        fi
        unzip -q -o "$zip" -d "$tmp"
    elif command -v python3 >/dev/null 2>&1; then
        python3 - "$zip" "$tmp" <<'PY'
import sys, zipfile
from pathlib import Path
src, dst = Path(sys.argv[1]), Path(sys.argv[2])
with zipfile.ZipFile(src) as zf:
    for name in zf.namelist():
        p = Path(name)
        if p.is_absolute() or ".." in p.parts:
            raise SystemExit(f"unsafe path in zip: {name}")
    zf.extractall(dst)
PY
    else
        die "need unzip or python3 to extract the SDK zip"
    fi

    # Strip a top-level CubismSdkForNative-* (or any single) wrapper dir so
    # Core/ lands at the canonical .cache/cubism-native/Core/... path.
    local src_dir="" d
    if [ -d "$tmp/Core" ]; then
        src_dir="$tmp"
    else
        for d in "$tmp"/*/; do
            [ -d "${d}Core" ] && { src_dir="${d%/}"; break; }
        done
    fi
    [ -n "$src_dir" ] || die "no Core/ directory found in $zip"

    rm -rf -- "$CACHE_DIR"
    mkdir -p "$CACHE_DIR"
    cp -a "$src_dir/." "$CACHE_DIR/"
    rm -rf -- "$tmp"
    trap - EXIT

    [ -f "$CACHE_DIR/Core/include/Live2DCubismCore.h" ] \
        || die "extracted SDK is missing Core/include/Live2DCubismCore.h"
    core_lib_present "$CACHE_DIR" \
        || die "extracted SDK has no Linux x86_64 libLive2DCubismCore.a/.so under Core/lib/linux/x86_64/ or Core/dll/linux/x86_64/"
    (cd "$REPO_ROOT" && git check-ignore -q .cache/cubism-native) \
        || die ".cache/ is not git-ignored; do not commit the extracted SDK"
    info "Extracted SDK into git-ignored $CACHE_DIR"
}

newest_download_zip() {
    local candidate=""
    shopt -s nullglob
    local files=("$HOME"/Downloads/CubismSdkForNative*.zip)
    if [ "${#files[@]}" -eq 0 ]; then
        die "no ~/Downloads/CubismSdkForNative*.zip found"
    fi
    candidate="$(ls -t "${files[@]}" | head -n 1)"
    printf '%s\n' "$candidate"
}

build_bundle() {
    local profile="${1:-release}"
    sdk_present "$CACHE_DIR" \
        || die "no SDK in $CACHE_DIR; pass a zip, --from-downloads, or --open first"
    local cargo_profile flutter_profile
    if [ "$profile" = "debug" ]; then
        cargo_profile=()
        flutter_profile="--debug"
    else
        cargo_profile=(--release)
        flutter_profile="--release"
    fi
    info "Building anima-render (--lib, live2d feature, $profile)..."
    (cd "$REPO_ROOT" && AIRI_CUBISM_NATIVE_DIR="$CACHE_DIR" \
        cargo build --locked -p anima-render --lib --features live2d "${cargo_profile[@]}")
    info "Building Flutter Linux app ($profile)..."
    (cd "$REPO_ROOT/apps/flutter" && flutter build linux "$flutter_profile")
    info "Self-contained local Linux bundle:"
    info "  $REPO_ROOT/apps/flutter/build/linux/x64/$profile/bundle/anima_control"
}

ZIP_PATH=""
FROM_DOWNLOADS=0
DO_OPEN=0
DO_BUILD=0
DO_CHECK=0
PROFILE="release"

while [ "$#" -gt 0 ]; do
    case "$1" in
        --open) DO_OPEN=1 ;;
        --from-downloads) FROM_DOWNLOADS=1 ;;
        --build) DO_BUILD=1 ;;
        --debug) PROFILE="debug" ;;
        --check) DO_CHECK=1 ;;
        --help | -h) usage; exit 0 ;;
        --) shift; break ;;
        -*) die "unknown option: $1 (see --help)" ;;
        *) [ -z "$ZIP_PATH" ] || die "multiple zip paths given"; ZIP_PATH="$1" ;;
    esac
    shift
done
while [ "$#" -gt 0 ]; do
    [ -z "$ZIP_PATH" ] || die "multiple zip paths given"
    ZIP_PATH="$1"
    shift
done

if [ "$DO_CHECK" -eq 1 ]; then
    check_status
    exit $?
fi

if [ "$FROM_DOWNLOADS" -eq 1 ]; then
    ZIP_PATH="$(newest_download_zip)"
fi

if [ -n "$ZIP_PATH" ]; then
    extract_zip "$ZIP_PATH"
fi

if [ "$DO_BUILD" -eq 1 ]; then
    build_bundle "$PROFILE"
    exit 0
fi

if [ -n "$ZIP_PATH" ]; then
    info "Next: $REPO_ROOT/scripts/setup-cubism-native.sh --build"
    exit 0
fi

if [ "$DO_OPEN" -eq 1 ] || ! sdk_present "$(effective_sdk_dir)"; then
    open_download_page
    exit 0
fi

check_status
