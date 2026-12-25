#!/bin/sh
# SPDX-License-Identifier: MIT
# Stage only. Supply any target-native runtime .so files in the optional directory.
set -eu

usage() {
    printf '%s\n' 'Usage: sh scripts/package-anima-linux.sh /path/to/anima [runtime-library-directory]' >&2
    exit 2
}
[ "$#" -ge 1 ] && [ "$#" -le 2 ] || usage
repo=$(CDPATH= cd -P -- "$(dirname -- "$0")/.." && pwd)
binary=$1
case "$binary" in /*) ;; *) binary="$PWD/$binary" ;; esac
[ -f "$binary" ] && [ -x "$binary" ] || { printf '%s\n' 'An executable Rust anima binary is required.' >&2; exit 1; }
magic=$(od -An -tx1 -N4 "$binary" | tr -d ' \n')
[ "$magic" = 7f454c46 ] || { printf '%s\n' 'Input is not an ELF binary.' >&2; exit 1; }
if [ "$#" -eq 2 ]; then
    [ -d "$2" ] || { printf '%s\n' 'Runtime library directory does not exist.' >&2; exit 1; }
fi

# Never accept an output root or remove an old tree. Every attempt gets a new
# directory, including failures, so a typo cannot overwrite another package.
root="$repo/target/anima-packages"
mkdir -p -- "$root"
stage=$(mktemp -d "$root/linux-wayland.XXXXXXXX")
mkdir -- "$stage/bin" "$stage/lib" "$stage/assets" "$stage/assets/backgrounds"
cp -- "$binary" "$stage/bin/anima"
if [ "$#" -eq 2 ]; then
    for library in "$2"/*.so "$2"/*.so.*; do
        [ -f "$library" ] || continue
        cp -L -- "$library" "$stage/lib/"
    done
fi
cp -- "$repo/apps/flutter/assets/backgrounds/cute-streaming-room-with-pastel-decor.jpg" "$stage/assets/backgrounds/"
cp -- "$repo/apps/flutter/assets/backgrounds/cozy-tea-corner-in-pastel-hues.jpg" "$stage/assets/backgrounds/"
python3 "$repo/scripts/anima_notices.py" stage --flat "$stage"

cat > "$stage/launch-anima" <<'LAUNCHER'
#!/bin/sh
set -eu
if [ -z "${WAYLAND_DISPLAY:-}" ] || [ "${XDG_SESSION_TYPE:-wayland}" != wayland ]; then
    printf '%s\n' 'Anima requires your native Wayland desktop session.' >&2
    exit 1
fi
here=$(CDPATH= cd -P -- "$(dirname -- "$0")" && pwd)
LD_LIBRARY_PATH="$here/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
export LD_LIBRARY_PATH
exec "$here/bin/anima" "$@"
LAUNCHER
chmod 755 "$stage/launch-anima" "$stage/bin/anima"
printf 'Staged (not installed): %s\n' "$stage"
printf '%s\n' 'Review target-native shared-library requirements and redistribution rights before distribution.'
