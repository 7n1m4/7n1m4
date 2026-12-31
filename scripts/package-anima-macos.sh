#!/usr/bin/env bash
# SPDX-License-Identifier: MIT
# Stage an unsigned, universal macOS app. Never build, install, sign or publish.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
arm64=""
x86_64=""
version=""
build=""
previous=""
channel=preview
lib_count=0
dylibs=()
licenses=()

usage() {
    cat <<'USAGE'
Usage: scripts/package-anima-macos.sh --arm64 PATH --x86_64 PATH
       --version X.Y.Z --build-number N [--production --previous-build-number N]
       [--dylib UNIVERSAL_DYLIB LICENSE_TEXT]...

Supply release anima executables built for aarch64-apple-darwin and
x86_64-apple-darwin with MACOSX_DEPLOYMENT_TARGET=12.0. Native dylibs must
contain both architectures and have redistribution-approved license texts.
No proprietary SDK, model, test fixture or host library is collected.
The locked Rune checkout must already exist; metadata is read offline only.
Output is a fresh directory under target/anima-packages/, never /Applications.
Preview identity is com.example.animaControl.preview. Production identity
requires the previous installed build number and a strictly greater new one.
VERSION, BRANCH, COMMIT and BUILT_ON are copied as supplied build stamps;
missing values stay "unstamped". Use the same stamps when compiling the binary.
No signature is applied. Entitlements are staged for a separate authorized
signing step; an unsigned bundle does not have an active App Sandbox.
USAGE
}

die() { printf 'package-anima-macos: %s\n' "$*" >&2; exit 1; }
value() { [ "$#" -ge 2 ] && [ -n "$2" ] || die "$1 requires a value"; }
while [ "$#" -gt 0 ]; do
    case "$1" in
        --arm64) value "$@"; arm64="$2"; shift 2 ;;
        --x86_64) value "$@"; x86_64="$2"; shift 2 ;;
        --version) value "$@"; version="$2"; shift 2 ;;
        --build-number) value "$@"; build="$2"; shift 2 ;;
        --previous-build-number) value "$@"; previous="$2"; shift 2 ;;
        --production) channel=production; shift ;;
        --dylib)
            [ "$#" -ge 3 ] || die '--dylib requires a dylib and its license text'
            dylibs[lib_count]="$2"; licenses[lib_count]="$3"
            lib_count=$((lib_count + 1)); shift 3 ;;
        -h|--help) usage; exit 0 ;;
        *) die "unknown argument: $1" ;;
    esac
done
[ -n "$arm64" ] && [ -n "$x86_64" ] || die 'supply both --arm64 and --x86_64 executables'
[[ "$version" =~ ^[0-9]+[.][0-9]+[.][0-9]+$ ]] || die '--version must be X.Y.Z'
[[ "$build" =~ ^[1-9][0-9]{0,3}$ ]] || die '--build-number must be an integer from 1 to 9999'
if [ "$channel" = production ] && [ -z "$previous" ]; then
    die 'production packaging requires --previous-build-number from the installed app'
fi
if [ -n "$previous" ]; then
    [[ "$previous" =~ ^[1-9][0-9]{0,3}$ ]] || die 'invalid previous build number'
    [ "$build" -gt "$previous" ] || die 'new build number must exceed the installed build number'
fi
[ "$(uname -s)" = Darwin ] || die 'package on macOS; no cross-host Apple packaging is claimed'
[ -f "$arm64" ] && [ -f "$x86_64" ] || die 'a supplied executable is missing'
[ "$(lipo -archs "$arm64")" = arm64 ] || die '--arm64 must be a thin arm64 Mach-O executable'
[ "$(lipo -archs "$x86_64")" = x86_64 ] || die '--x86_64 must be a thin x86_64 Mach-O executable'

# Refuse iOS slices and binaries that would silently raise the 12.0 floor.
macos_slice() {
    otool -arch "$2" -hv "$1" | awk -v kind="$3" '
        $1 ~ /^MH_(MAGIC|CIGAM)/ { seen++; if ($5 != kind) bad = 1 }
        END { exit !(seen == 1 && !bad) }
    ' || die "$1 ($2) must be a Mach-O $3 image"
    otool -arch "$2" -l "$1" | awk '
        function supported(v, a) {
            split(v, a, ".");
            return a[1] < 12 || (a[1] == 12 && a[2] == 0 && a[3] == 0)
        }
        $1 == "cmd" { cmd = $2 }
        cmd == "LC_VERSION_MIN_MACOSX" && $1 == "cmd" { platform = 1 }
        cmd == "LC_VERSION_MIN_MACOSX" && $1 == "version" { minimum = supported($2); seen = 1 }
        cmd == "LC_BUILD_VERSION" && $1 == "platform" { platform = ($2 == 1 || $2 == "MACOS") }
        cmd == "LC_BUILD_VERSION" && $1 == "minos" { minimum = supported($2); seen = 1 }
        END { exit !(platform && seen && minimum) }
    ' || die "$1 ($2) is not a macOS slice supporting 12.0"
}
macos_slice "$arm64" arm64 EXECUTE
macos_slice "$x86_64" x86_64 EXECUTE

out_root="$ROOT/target/anima-packages"
[ ! -L "$ROOT/target" ] && [ ! -L "$out_root" ] || die 'target staging directories must not be symlinks'
mkdir -p "$out_root"
stage="$(mktemp -d "$out_root/macos-$channel.XXXXXXXX")"
name=Anima
bundle_id=com.example.animaControl
if [ "$channel" = preview ]; then name=AnimaPreview; bundle_id="$bundle_id.preview"; fi
app="$stage/$name.app"
resources="$app/Contents/Resources"
frameworks="$app/Contents/Frameworks"
mkdir -p "$app/Contents/MacOS" "$resources/assets/backgrounds" "$resources/assets/notices" "$frameworks"
lipo -create "$arm64" "$x86_64" -output "$app/Contents/MacOS/anima"
chmod +x "$app/Contents/MacOS/anima"
cp "$ROOT/apps/anima/macos/Info.plist" "$app/Contents/Info.plist"
cp "$ROOT/apps/anima/macos/Anima.entitlements" "$stage/Anima.entitlements"
printf 'APPL????' > "$app/Contents/PkgInfo"
plist="$app/Contents/Info.plist"
plutil -replace CFBundleIdentifier -string "$bundle_id" "$plist"
plutil -replace CFBundleName -string "$name" "$plist"
if [ "$channel" = preview ]; then plutil -replace CFBundleDisplayName -string 'Anima Preview' "$plist"; fi
plutil -replace CFBundleShortVersionString -string "$version" "$plist"
plutil -replace CFBundleVersion -string "$build" "$plist"
plutil -replace AnimaBuildMetadata.VERSION -string "${VERSION:-unstamped}" "$plist"
plutil -replace AnimaBuildMetadata.BRANCH -string "${BRANCH:-unstamped}" "$plist"
plutil -replace AnimaBuildMetadata.COMMIT -string "${COMMIT:-unstamped}" "$plist"
plutil -replace AnimaBuildMetadata.BUILT_ON -string "${BUILT_ON:-unstamped}" "$plist"

# These are the two shipped scene exports, not the user model or test asset trees.
for background in cozy-tea-corner-in-pastel-hues.jpg cute-streaming-room-with-pastel-decor.jpg; do
    cp "$ROOT/crates/anima-runtime/assets/backgrounds/$background" "$resources/assets/backgrounds/"
done
python3 "$ROOT/scripts/anima_notices.py" stage "$resources/assets/notices"

macho_files=("$app/Contents/MacOS/anima")
for ((i=0; i<lib_count; i++)); do
    lib="${dylibs[i]}"
    license="${licenses[i]}"
    base="$(basename "$lib")"
    [[ "$base" == *.dylib && "$base" != *[!A-Za-z0-9._+-]* ]] || die 'native dependencies must be named .dylib files'
    case "$base" in *[Cc]ubism*|*[Ll]ive2[Dd]*) die 'proprietary Cubism/Live2D libraries must not be packaged' ;; esac
    [ -f "$lib" ] && [ -s "$license" ] || die "missing dylib or license: $lib"
    [ ! -e "$frameworks/$base" ] || die "duplicate dylib basename: $base"
    arches="$(lipo -archs "$lib")"
    case "$arches" in 'arm64 x86_64'|'x86_64 arm64') ;; *) die "$lib must contain exactly arm64 and x86_64" ;; esac
    macos_slice "$lib" arm64 DYLIB
    macos_slice "$lib" x86_64 DYLIB
    cp "$lib" "$frameworks/$base"
    chmod u+w "$frameworks/$base"
    cp "$license" "$resources/assets/notices/LICENSES/$base.txt"
    install_name_tool -id "@rpath/$base" "$frameworks/$base"
    macho_files+=("$frameworks/$base")
done

# Do not collect Homebrew, user SDK or build-machine libraries automatically.
# Every non-system dependency, including transitive ones, must be supplied above.
for macho in "${macho_files[@]}"; do
    deps="$(otool -L "$macho" | sed -n 's/^[[:space:]]*\(.*\) (compatibility version.*$/\1/p' | sort -u)"
    while IFS= read -r dependency; do
        [ -n "$dependency" ] || continue
        case "$dependency" in /System/Library/*|/usr/lib/*) continue ;; esac
        base="${dependency##*/}"
        [ -f "$frameworks/$base" ] || die "unbundled dependency of $macho: $dependency (supply --dylib and its license)"
        if [ "$macho" = "$app/Contents/MacOS/anima" ]; then
            replacement="@executable_path/../Frameworks/$base"
        else
            [ "$base" != "${macho##*/}" ] || continue
            replacement="@loader_path/$base"
        fi
        if [ "$dependency" != "$replacement" ]; then
            install_name_tool -change "$dependency" "$replacement" "$macho"
        fi
    done <<< "$deps"
    rpaths="$(otool -l "$macho" | awk '$1 == "cmd" { r = ($2 == "LC_RPATH") } r && $1 == "path" { sub(/^[[:space:]]*path /, ""); sub(/ \(offset [0-9]+\)$/, ""); print }' | sort -u)"
    while IFS= read -r rpath; do
        [ -n "$rpath" ] || continue
        install_name_tool -delete_rpath "$rpath" "$macho"
    done <<< "$rpaths"
done
if [ "$lib_count" -gt 0 ]; then
    install_name_tool -add_rpath '@executable_path/../Frameworks' "$app/Contents/MacOS/anima"
fi
plutil -lint "$plist" "$stage/Anima.entitlements" >/dev/null
printf 'Unsigned universal app: %s\nSandbox entitlements (not applied): %s\n' "$app" "$stage/Anima.entitlements"
printf 'No signing, installation, notarization or publication performed.\n'
