#!/usr/bin/env bash
# SPDX-License-Identifier: MIT
# Stage an unsigned iOS .app/.ipa from an existing Rust binary, never install it.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
binary=""
target=sim
version=""
build=""
previous=""
channel=preview
lib_count=0
dylibs=()
licenses=()

usage() {
    cat <<'USAGE'
Usage: scripts/package-anima-ios.sh --binary PATH --version X.Y.Z --build-number N
       [--target sim|sim-x86_64|device]
       [--production --previous-build-number N]
       [--dylib TARGET_DYLIB LICENSE_TEXT]...

Supply the shared app's release anima binary, built with
IPHONEOS_DEPLOYMENT_TARGET=15.0 for aarch64-apple-ios-sim (sim),
x86_64-apple-ios (sim-x86_64), or aarch64-apple-ios (device).
Use the simulator target triple supported by the pinned Rust toolchain;
Mach-O platform and architecture, not the filename, determine acceptance.
The locked Rune checkout must already exist; metadata is read offline only.
Its scripts/ios-app is invoked with --binary and --no-sign, never --install.
Native dylibs require the same target and redistribution-approved licenses.
No proprietary SDK, model, test fixture or host library is collected.
Output is a fresh directory under target/anima-packages/. The .ipa is an
unsigned staging archive, not an installable or App Store validated release.
Preview identity is com.example.animaControl.preview. Production identity
requires the previous installed build number and a strictly greater new one.
VERSION, BRANCH, COMMIT and BUILT_ON retain supplied build stamps or "unstamped";
use identical values when compiling. No certificate or provisioning profile is read.
USAGE
}

die() { printf 'package-anima-ios: %s\n' "$*" >&2; exit 1; }
value() { [ "$#" -ge 2 ] && [ -n "$2" ] || die "$1 requires a value"; }
while [ "$#" -gt 0 ]; do
    case "$1" in
        --binary) value "$@"; binary="$2"; shift 2 ;;
        --target) value "$@"; target="$2"; shift 2 ;;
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
[ -n "$binary" ] || die '--binary is required; this wrapper does not compile the app'
[[ "$version" =~ ^[0-9]+[.][0-9]+[.][0-9]+$ ]] || die '--version must be X.Y.Z'
[[ "$build" =~ ^[1-9][0-9]{0,3}$ ]] || die '--build-number must be an integer from 1 to 9999'
if [ "$channel" = production ] && [ -z "$previous" ]; then
    die 'production packaging requires --previous-build-number from the installed app'
fi
if [ -n "$previous" ]; then
    [[ "$previous" =~ ^[1-9][0-9]{0,3}$ ]] || die 'invalid previous build number'
    [ "$build" -gt "$previous" ] || die 'new build number must exceed the installed build number'
fi
case "$target" in
    sim) arch=arm64; platform=7; platform_name=IOSSIMULATOR ;;
    sim-x86_64) arch=x86_64; platform=7; platform_name=IOSSIMULATOR ;;
    device) arch=arm64; platform=2; platform_name=IOS ;;
    *) die '--target must be sim, sim-x86_64 or device' ;;
esac
[ "$(uname -s)" = Darwin ] || die 'package on macOS; no cross-host Apple packaging is claimed'
[ -f "$binary" ] || die "supplied binary not found: $binary"
binary="$(cd "$(dirname "$binary")" && pwd -P)/$(basename "$binary")"
[ "$(lipo -archs "$binary")" = "$arch" ] || die "--binary must contain exactly the $arch architecture"

# Prevent a same-architecture macOS/device binary masquerading as a simulator build.
ios_slice() {
    otool -arch "$arch" -hv "$1" | awk -v kind="$2" '
        $1 ~ /^MH_(MAGIC|CIGAM)/ { seen++; if ($5 != kind) bad = 1 }
        END { exit !(seen == 1 && !bad) }
    ' || die "$1 must be a Mach-O $2 image"
    otool -arch "$arch" -l "$1" | awk -v wanted="$platform" -v name="$platform_name" '
        function supported(v, a) {
            split(v, a, ".");
            return a[1] < 15 || (a[1] == 15 && a[2] == 0 && a[3] == 0)
        }
        $1 == "cmd" { cmd = $2 }
        cmd == "LC_VERSION_MIN_IPHONEOS" && $1 == "cmd" { platform = (wanted == 2) }
        cmd == "LC_VERSION_MIN_IPHONEOS" && $1 == "version" { minimum = supported($2); seen = 1 }
        cmd == "LC_BUILD_VERSION" && $1 == "platform" { platform = ($2 == wanted || $2 == name) }
        cmd == "LC_BUILD_VERSION" && $1 == "minos" { minimum = supported($2); seen = 1 }
        END { exit !(platform && seen && minimum) }
    ' || die "$1 is not an iOS 15.0-compatible $target slice"
}
ios_slice "$binary" EXECUTE

out_root="$ROOT/target/anima-packages"
[ ! -L "$ROOT/target" ] && [ ! -L "$out_root" ] || die 'target staging directories must not be symlinks'
mkdir -p "$out_root"
stage="$(mktemp -d "$out_root/ios-$target-$channel.XXXXXXXX")"
rune_root="$(python3 "$ROOT/scripts/anima_notices.py" stage --print-root "$stage/notices")"
[ -f "$rune_root/scripts/ios-app" ] || die 'pinned Rune ios-app wrapper is missing'
name=Anima
bundle_id=com.example.animaControl
display_name=Anima
if [ "$channel" = preview ]; then
    name=AnimaPreview; bundle_id="$bundle_id.preview"; display_name='Anima Preview'
fi
plist="$stage/Info.plist"
cp "$ROOT/apps/anima/ios/Info.plist" "$plist"
plutil -replace CFBundleIdentifier -string "$bundle_id" "$plist"
plutil -replace CFBundleName -string "$name" "$plist"
plutil -replace CFBundleDisplayName -string "$display_name" "$plist"
plutil -replace CFBundleShortVersionString -string "$version" "$plist"
plutil -replace CFBundleVersion -string "$build" "$plist"
plutil -replace AnimaBuildMetadata.VERSION -string "${VERSION:-unstamped}" "$plist"
plutil -replace AnimaBuildMetadata.BRANCH -string "${BRANCH:-unstamped}" "$plist"
plutil -replace AnimaBuildMetadata.COMMIT -string "${COMMIT:-unstamped}" "$plist"
plutil -replace AnimaBuildMetadata.BUILT_ON -string "${BUILT_ON:-unstamped}" "$plist"
if [ "$target" = device ]; then
    plutil -replace UIRequiredDeviceCapabilities -json '["arm64","metal"]' "$plist"
fi

# Do not pass a package/manifest: with --binary + explicit version/info, the pinned
# wrapper's prebuilt path avoids its example workspace's Cargo build/metadata path.
bash "$rune_root/scripts/ios-app" \
    --binary "$binary" --bin anima --name "$name" --display-name "$display_name" \
    --bundle-id "$bundle_id" --version "$version" --build-number "$build" \
    --target "$target" --deployment-target 15.0 --info-plist "$plist" \
    --privacy-manifest "$ROOT/apps/anima/ios/PrivacyInfo.xcprivacy" \
    --no-sign --out "$stage/Payload"
app="$stage/Payload/$name.app"
frameworks="$app/Frameworks"
mkdir -p "$frameworks" "$app/assets/backgrounds"
mv "$stage/notices" "$app/assets/notices"
for background in cozy-tea-corner-in-pastel-hues.jpg cute-streaming-room-with-pastel-decor.jpg; do
    cp "$ROOT/crates/anima-runtime/assets/backgrounds/$background" "$app/assets/backgrounds/"
done

macho_files=("$app/anima")
for ((i=0; i<lib_count; i++)); do
    lib="${dylibs[i]}"
    license="${licenses[i]}"
    base="$(basename "$lib")"
    [[ "$base" == *.dylib && "$base" != *[!A-Za-z0-9._+-]* ]] || die 'native dependencies must be named .dylib files'
    case "$base" in *[Cc]ubism*|*[Ll]ive2[Dd]*) die 'proprietary Cubism/Live2D libraries must not be packaged' ;; esac
    [ -f "$lib" ] && [ -s "$license" ] || die "missing dylib or license: $lib"
    [ ! -e "$frameworks/$base" ] || die "duplicate dylib basename: $base"
    [ "$(lipo -archs "$lib")" = "$arch" ] || die "$lib must contain exactly the $arch architecture"
    ios_slice "$lib" DYLIB
    cp "$lib" "$frameworks/$base"
    chmod u+w "$frameworks/$base"
    cp "$license" "$app/assets/notices/LICENSES/$base.txt"
    install_name_tool -id "@rpath/$base" "$frameworks/$base"
    macho_files+=("$frameworks/$base")
done
for macho in "${macho_files[@]}"; do
    deps="$(otool -L "$macho" | sed -n 's/^[[:space:]]*\(.*\) (compatibility version.*$/\1/p' | sort -u)"
    while IFS= read -r dependency; do
        [ -n "$dependency" ] || continue
        case "$dependency" in /System/Library/*|/usr/lib/*) continue ;; esac
        base="${dependency##*/}"
        [ -f "$frameworks/$base" ] || die "unbundled dependency of $macho: $dependency (supply --dylib and its license)"
        if [ "$macho" = "$app/anima" ]; then
            replacement="@executable_path/Frameworks/$base"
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
    install_name_tool -add_rpath '@executable_path/Frameworks' "$app/anima"
fi
plutil -lint "$app/Info.plist" "$app/PrivacyInfo.xcprivacy" >/dev/null
# Archive only after assets and native dependencies are present, not the wrapper's
# earlier app state. No signing, profile installation or Simulator/device access.
(cd "$stage" && zip -qry "$stage/$name-unsigned.ipa" Payload)
printf 'Unsigned %s app: %s\nUnsigned staging archive: %s\n' "$target" "$app" "$stage/$name-unsigned.ipa"
printf 'No signing, provisioning, installation, device access or publication performed.\n'
