#!/usr/bin/env bash
# Fails when an ARM binary contains instructions that the first-generation
# unit's CPU cannot execute. That CPU is a Tegra 2: Cortex-A9 with no NEON
# (Advanced SIMD) and a VFPv3-D16 floating point unit, which has registers
# d0-d15 only. Either kind of instruction raises an undefined-instruction
# fault on the unit. The Raspberry Pi bench has both, so it cannot show this.
#
# Usage: scripts/check-tegra2-instructions.sh <binary> [objdump]
#   objdump defaults to arm-unknown-nto-qnx6.5.0eabi-objdump (the compiler
#   image's). Run it on the unstripped binary: the report then names the
#   functions.
#
# Read-only: it disassembles the file and prints a report. Exit status 0 when
# the binary is clean, 1 when it is not, 2 on a usage or tool error.
#
# What counts as an offending instruction (in the disassembly text):
#   * any use of d16-d31 (including register lists such as {d16-d31});
#   * any q register (q0-q15 exist only with NEON);
#   * NEON bitwise, select and table instructions, including forms with no
#     element suffix that use only d0-d15 (such as veor d0, d0, d0);
#   * a NEON data-processing or element load/store: a v-instruction with an
#     integer or plain element type (.i8 .i16 .i32 .i64 .s8 .s16 .s32 .s64
#     .u8 .u16 .u32 .u64 .p8 .8 .16 .32 .64), except the VFP forms vcvt
#     (conversions such as vcvt.s32.f64) and vmov.32 (core register <->
#     scalar);
#   * a .f32 operation on a d register, except vcvt: VFP does single
#     precision on s registers only.
# Exempt, by exact function name: libgcc's unwinder routines
# __gnu_Unwind_Save_VFP_D_16_to_31 and __gnu_Unwind_Restore_VFP_D_16_to_31.
# They run only while unwinding a frame whose unwind table says it saved
# d16-d31, which no clean code produces; the unit's own firmware carries the
# same two (libsqlite3_icu.so in MU0407).
#
# The check is exact for a binary whose code does not choose instructions at
# run time. mib1-aa qualifies: its ffmpeg is built with runtime CPU detection
# off and its Rust code is compiled for one fixed target.
set -euo pipefail

BINARY=${1:-}
OBJDUMP=${2:-arm-unknown-nto-qnx6.5.0eabi-objdump}
[ -n "$BINARY" ] && [ -f "$BINARY" ] || { echo "usage: $0 <binary> [objdump]" >&2; exit 2; }
command -v "$OBJDUMP" >/dev/null || { echo "no $OBJDUMP" >&2; exit 2; }

WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

"$OBJDUMP" -d -C --no-show-raw-insn "$BINARY" > "$WORK/dis" 2>/dev/null \
    || { echo "$OBJDUMP could not disassemble $BINARY" >&2; exit 2; }

# One line per offending instruction: <category> <TAB> <function>.
awk '
    /^[0-9a-f]+ <.*>:$/ {
        fn = $0; sub(/^[0-9a-f]+ </, "", fn); sub(/>:$/, "", fn)
        exempt = (fn == "__gnu_Unwind_Save_VFP_D_16_to_31" || fn == "__gnu_Unwind_Restore_VFP_D_16_to_31")
        next
    }
    exempt { next }
    /^ *[0-9a-f]+:\t/ {
        split($0, part, "\t"); insn = part[2]; ops = part[3]
        # Strip the comment objdump adds after "@".
        sub(/[ \t]*@.*$/, "", ops)
        mnemonic = insn; sub(/[ \t].*$/, "", mnemonic)
        if (mnemonic !~ /^v/) {
            # Only VFP/NEON instructions are of interest; a d16 in a branch
            # comment or a symbol name is not a register.
            next
        }
        text = mnemonic " " ops
        if (text ~ /(^|[^a-z0-9_])d(1[6-9]|2[0-9]|3[01])([^0-9]|$)/) { print "d16-d31\t" fn; next }
        if (text ~ /(^|[^a-z0-9_])q([0-9]|1[0-5])([^0-9]|$)/) { print "q register\t" fn; next }
        if (mnemonic ~ /^(vand|vbic|veor|vorn|vorr|vmvn|vbsl|vbit|vbif|vswp|vext|vtbl|vtbx)(\.|$)/) { print "NEON mnemonic\t" fn; next }
        if (mnemonic ~ /^vcvt/) next
        if (mnemonic ~ /\.(i8|i16|i32|i64|s8|s16|s32|s64|u8|u16|u32|u64|p8|8|16|64)(\.|$)/) { print "NEON element type\t" fn; next }
        if (mnemonic ~ /\.32$/ && mnemonic !~ /^vmov/) { print "NEON element type\t" fn; next }
        if (mnemonic ~ /\.f32$/ && ops ~ /(^|[^a-z0-9_])d[0-9]/) { print "f32 on a d register\t" fn; next }
    }
' "$WORK/dis" > "$WORK/hits"

TOTAL=$(wc -l < "$WORK/hits")
INSNS=$(grep -c $'^ *[0-9a-f]\+:\t' "$WORK/dis" || true)
echo "== Tegra 2 instruction check: $BINARY"
echo "   instructions disassembled: $INSNS"
if [ "$TOTAL" -eq 0 ]; then
    echo "   clean: no NEON instruction and no use of d16-d31"
    exit 0
fi

echo "   FAIL: $TOTAL instruction(s) the unit's CPU cannot execute"
echo "-- by kind"
cut -f1 "$WORK/hits" | sort | uniq -c | sort -rn | sed 's/^/   /'
echo "-- by origin (ffmpeg = ff_/av_/swr_/sws_ symbols; Rust = the first path segment)"
cut -f2 "$WORK/hits" | awk '
    {
        name = $0
        sub(/^</, "", name)
        if (name ~ /^(ff_|av_|avpriv_|avcodec|avutil|swr_|sws_)/) origin = "ffmpeg"
        else if (name ~ /::/) { origin = name; sub(/::.*/, "", origin); sub(/^.* as /, "", origin); sub(/^[^a-z_]*/, "", origin) }
        else origin = "other C/asm"
        print origin
    }
' | sort | uniq -c | sort -rn | head -15 | sed 's/^/   /'
echo "-- functions with the most (first 15)"
cut -f2 "$WORK/hits" | sort | uniq -c | sort -rn | head -15 | cut -c1-150 | sed 's/^/   /'
exit 1
