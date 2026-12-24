#!/bin/sh
# Starts one foreground receiver; the caller retains its exact PID.
# USB accessory switching is the only default side effect. Display, audio,
# input and HMI settings require explicit reviewed process configuration.
# No firmware/config/mount edits, shared RAM executable copy or log file.
# Native diagnostics go to shared slog. Builds pass the Tegra 2 instruction audit.
# vehicle.env is user-owned shell configuration: review it before launch.
# --check parses this optional file but never executes it or the receiver.

fail() { echo "start-android-auto: $*" >&2; exit 1; }
MODE=--serve
CHECK=0
case ${1:-} in
    --help|-h)
        echo "usage: sh start-android-auto.sh [--check] [--serve|--project] [USB-stack]"
        echo "AA_ROOT: executable directory (default: script directory)"
        echo "AA_USB: stack (default: /dev/io-usb/io-usb)"
        exit 0 ;;
    --check) CHECK=1; shift ;;
esac
case ${1:-} in --serve|--project) MODE=$1; shift ;; esac
[ "$#" -le 1 ] || fail "unexpected arguments (use --help)"
USB=${1:-${AA_USB:-/dev/io-usb/io-usb}}
case $USB in /*) ;; *) fail "USB stack must be absolute: $USB" ;; esac
if [ -n "${AA_ROOT:-}" ]; then
    ROOT=$AA_ROOT
else
    case $0 in */*) ROOT=${0%/*} ;; *) ROOT=. ;; esac
fi
ROOT=$(cd "$ROOT" 2>/dev/null && pwd -P) || fail "cannot open executable directory"
BIN=$ROOT/mib1-aa
[ -f "$BIN" ] && [ ! -L "$BIN" ] || fail "missing regular executable: $BIN"
[ -x "$BIN" ] || fail "not executable: $BIN; use an executable filesystem, no RAM copy is made"
# The normal builder writes this only after the unit instruction audit and
# stripping. A filename or a generic Pi ELF is not unit-target provenance.
PROOF=$BIN.build-info
[ -f "$PROOF" ] && [ ! -L "$PROOF" ] && [ -r "$PROOF" ] || fail "missing normal unit build proof: $PROOF"
{
    if ! { IFS= read -r TARGET && IFS= read -r FEATURES && IFS= read -r IMAGE &&
        IFS= read -r SUM && IFS= read -r BYTES; }; then
        fail "incomplete build proof"
    fi
    if IFS= read -r EXTRA || [ -n "$EXTRA" ]; then fail "unexpected build proof record"; fi
} < "$PROOF"
case $TARGET in
    target=armv7-unknown-nto-qnx650vfpd16|target=armv7-unknown-nto-qnx650) ;;
    *) fail "not a unit target (D16 or generic with the Tegra 2 instruction check): $TARGET" ;;
esac
[ "$FEATURES" = features= ] || fail "unit proof has bench or other features"
case $IMAGE in image=sha256:*) ID=${IMAGE#image=sha256:} ;; *) fail "missing immutable compiler ID" ;; esac
case $ID in *[!0-9a-f]*|'') fail "invalid compiler ID" ;; esac
[ "${#ID}" -eq 64 ] || fail "invalid compiler ID length"
case $SUM in cksum=*) SUM=${SUM#cksum=} ;; *) fail "missing checksum" ;; esac
case $BYTES in bytes=*) BYTES=${BYTES#bytes=} ;; *) fail "missing byte count" ;; esac
case $SUM:$BYTES in *[!0-9:]*|:*|*:) fail "invalid checksum/byte count" ;; esac
# The first-generation unit ships no cksum or sum; wc lives under
# /mnt/app/armle/usr/bin, which is not on every shell's PATH. Verify the byte
# count always, and the checksum wherever a cksum tool exists.
WC=$(command -v wc 2>/dev/null) || WC=/mnt/app/armle/usr/bin/wc
[ -x "$WC" ] || fail "wc tool is required (none on PATH or at /mnt/app/armle/usr/bin/wc)"
ACTUAL_BYTES=$("$WC" -c < "$BIN") || fail "cannot count executable bytes"
set -f
# wc may pad its single field; splitting trims it. Glob expansion is off.
# shellcheck disable=SC2086
set -- $ACTUAL_BYTES
[ "$#" -eq 1 ] && [ "$1" = "$BYTES" ] || fail "executable size differs from normal build proof"
if CKSUM=$(command -v cksum 2>/dev/null); then
    ACTUAL=$("$CKSUM" < "$BIN") || fail "cannot checksum executable"
    # shellcheck disable=SC2086
    set -- $ACTUAL
    [ "$#" -eq 2 ] && [ "$1" = "$SUM" ] || fail "executable checksum differs from normal build proof"
else
    echo "start-android-auto: no cksum on this unit; byte count verified, checksum skipped" >&2
fi
[ -e "$USB" ] || fail "USB stack does not exist: $USB"
[ -r "$USB" ] && [ -w "$USB" ] || fail "USB stack is not readable/writable: $USB"
CONFIG=$ROOT/vehicle.env
if [ -e "$CONFIG" ] || [ -L "$CONFIG" ]; then
    [ -f "$CONFIG" ] && [ ! -L "$CONFIG" ] && [ -r "$CONFIG" ] || fail "invalid vehicle.env: $CONFIG"
    sh -n "$CONFIG" || fail "vehicle.env syntax failed"
fi
if [ "$CHECK" = 1 ]; then
    echo "start-android-auto: preflight OK: $BIN $MODE $USB"
    echo "start-android-auto: no process started; no USB request or vehicle.env command executed"
    exit 0
fi
# Firmware paths from startup.sh and showscreen.sh; no firmware library shipped.
export LD_LIBRARY_PATH=/mnt/app/root/lib-target:/eso/lib:/mnt/app/usr/lib:/mnt/app/armle/lib:/mnt/app/armle/lib/dll:/mnt/app/armle/usr/lib
# libcgdrv loads C++ RTTI from the global namespace. Without this stock
# runtime, the Tegra shader compiler fails with unresolved type-info symbols.
export LD_PRELOAD=/lib/libecpp-ne.so.4
export IPL_CONFIG_DIR=/etc/eso/production
if [ -f "$CONFIG" ]; then
    # shellcheck disable=SC1090
    . "$CONFIG" || fail "vehicle.env returned failure"
fi
echo "start-android-auto: exec $BIN $MODE $USB; diagnostics: shared slog"
# No '&': the caller can wait/reap or stop the exact receiver PID.
exec "$BIN" "$MODE" "$USB" </dev/null >/dev/null 2>&1
