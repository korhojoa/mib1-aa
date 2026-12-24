#!/bin/bash
# Produce the patched MHIG launcher OFFLINE from the stock lsd.sh of the firmware.
#
#   units/mhig/bootstrap/make-lsd-sh.sh <stock lsd.sh> <out patched> <out diff>
#
# The block in lsd-extender.block (next to this script) is inserted directly after
# the one line that assigns BOOTCLASSPATH, which is before the line that exports
# LD_PRELOAD for the JVM: the block's waitfor and info then run without the JVM's
# preloaded libraries, as every command above that line does in the stock script.
# Every stock line is kept byte for byte. The result is syntax-checked (bash -n, and
# ksh -n when a ksh is installed: the unit's /bin/sh is a ksh and the file uses
# [[ ]]), the $J9 launch line is compared with stock, and the unified diff against
# stock is written to <out diff>: it must consist of the added block and nothing
# else. This script changes nothing on a unit; docs/mhig.md has the install steps.
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
STOCK="${1:?stock lsd.sh}"; OUT="${2:?out patched}"; DIFF="${3:?out diff}"
BLOCK="$HERE/lsd-extender.block"
ANCHOR='^BOOTCLASSPATH=-Xbootclasspath/a:'

if grep -q 'LSD_EXTENDER_JAR' "$STOCK"; then
  echo "refusing: $STOCK already contains an lsd-extender block"; exit 1
fi
anchor_n=$(grep -c -E "$ANCHOR" "$STOCK" || true)
assign_n=$(grep -c -E '^[[:space:]]*(export[[:space:]]+)?BOOTCLASSPATH=' "$STOCK" || true)
j9_n=$(grep -c -E '^\$J9 .*\$BOOTCLASSPATH.* -jxe ' "$STOCK" || true)
[ "$anchor_n" = 1 ] || { echo "expected exactly one 'BOOTCLASSPATH=-Xbootclasspath/a:' line, found $anchor_n"; exit 1; }
[ "$assign_n" = 1 ] || { echo "expected exactly one assignment to BOOTCLASSPATH, found $assign_n"; exit 1; }
[ "$j9_n" = 1 ] || { echo "expected exactly one '\$J9 ... \$BOOTCLASSPATH ... -jxe' launch line, found $j9_n"; exit 1; }
anchor_line=$(grep -n -E "$ANCHOR" "$STOCK" | cut -d: -f1)
j9_line=$(grep -n -E '^\$J9 .*\$BOOTCLASSPATH.* -jxe ' "$STOCK" | cut -d: -f1)
[ "$anchor_line" -lt "$j9_line" ] || { echo "the BOOTCLASSPATH assignment is not before the launch line"; exit 1; }
[ "$(grep -c 'LSD_EXTENDER_JAR=' "$BLOCK")" = 1 ] || { echo "$BLOCK must assign LSD_EXTENDER_JAR once"; exit 1; }
head -n 1 "$BLOCK" | grep -q '^# lsd-extender block begin' || { echo "$BLOCK must start with its begin marker"; exit 1; }
tail -n 1 "$BLOCK" | grep -q '^# lsd-extender block end' || { echo "$BLOCK must end with its end marker"; exit 1; }

awk -v block="$BLOCK" -v anchor="$ANCHOR" '
  BEGIN { while ((getline l < block) > 0) b = b l "\n" }
  { print }
  $0 ~ anchor { printf "%s", b }
' "$STOCK" > "$OUT"

bash -n "$OUT"
if command -v ksh > /dev/null 2>&1; then ksh -n "$OUT"; echo "syntax: bash -n and ksh -n passed"; else echo "syntax: bash -n passed (no ksh on this host)"; fi
[ "$(grep -c 'LSD_EXTENDER_JAR=' "$OUT")" = 1 ]
diff <(grep -E '^\$J9 ' "$STOCK") <(grep -E '^\$J9 ' "$OUT") > /dev/null || { echo "launch line differs from stock"; exit 1; }

# Labels instead of file names: the diff has the same bytes wherever it is made.
diff -u --label stock/lsd.sh --label patched/lsd.sh "$STOCK" "$OUT" > "$DIFF" || true
removed=$(grep -c -E '^-([^-]|$)' "$DIFF" || true)
added=$(grep -c -E '^\+([^+]|$)' "$DIFF" || true)
block_lines=$(wc -l < "$BLOCK")
[ "$removed" = 0 ] || { echo "the diff removes $removed stock line(s); see $DIFF"; exit 1; }
[ "$added" = "$block_lines" ] || { echo "the diff adds $added line(s), the block has $block_lines; see $DIFF"; exit 1; }
# the patched file minus the block is the stock file, byte for byte
awk '/^# lsd-extender block begin/ { skip = 1 } !skip { print } /^# lsd-extender block end/ { skip = 0 }' "$OUT" \
  | cmp -s - "$STOCK" || { echo "removing the block from $OUT does not give back the stock file"; exit 1; }

echo "stock:   $(sha256sum "$STOCK" | cut -d' ' -f1)  $(wc -l < "$STOCK") lines"
echo "patched: $(sha256sum "$OUT" | cut -d' ' -f1)  $(wc -l < "$OUT") lines (stock + the $block_lines block lines after stock line $anchor_line)"
echo "card path the block reads: $(sed -n 's/^LSD_EXTENDER_JAR=//p' "$BLOCK")"
echo "diff against stock: $DIFF ($added added, $removed removed)"
