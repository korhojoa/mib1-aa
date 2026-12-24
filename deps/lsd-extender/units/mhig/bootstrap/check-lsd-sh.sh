#!/bin/sh
# Run ON THE UNIT (MHIG) after copying the patched launcher into place and BEFORE
# remounting /mnt/app read-only or rebooting. It only reads; it changes nothing.
# Exits non-zero on the first failed check; if anything fails, restore the backup
# (docs/mhig.md, "Removing it") before rebooting.
#
#   sh /fs/sdb0/lsd-extender/check-lsd-sh.sh [lsd.sh] [stock backup]
#
# Uses the shell and grep only. Read from the firmware images: this unit has no
# printf, cmp or diff, and sed, awk and wc are in /mnt/app/armle/usr/bin, which a
# login shell may not have in PATH.
LSD=${1:-/mnt/app/eso/hmi/lsd/lsd.sh}
BU=${2:-/mnt/app/eso/hmi/lsd/lsd.sh.bu}
fail() { echo "FAIL: $*"; exit 1; }
ok() { echo "ok: $*"; }

[ -s "$LSD" ] || fail "$LSD missing or empty"
[ -s "$BU" ] || fail "stock backup $BU missing or empty"
/bin/sh -n "$LSD" || fail "syntax check of $LSD"
ok "syntax"

n=$(grep -c 'LSD_EXTENDER_JAR=' "$LSD"); [ "$n" = 1 ] || fail "expected one LSD_EXTENDER_JAR= line, found $n"
n=$(grep -c 'LSD_EXTENDER_JAR' "$BU"); [ "$n" = 0 ] || fail "the stock backup $BU contains an lsd-extender block"

# The installed launcher must be the stock backup plus the block, line for line.
jar=""; version=""; inblock=0; blocklines=0; stocklines=0
exec 3< "$LSD" 4< "$BU"
while IFS= read -r new <&3; do
  case "$new" in "# lsd-extender block begin"*) inblock=1 ;; esac
  if [ "$inblock" = 1 ]; then
    blocklines=$((blocklines + 1))
    case "$new" in
      LSD_EXTENDER_JAR=*) jar=${new#LSD_EXTENDER_JAR=} ;;
      LSD_EXTENDER_BOOTSTRAP=*) version=${new#LSD_EXTENDER_BOOTSTRAP=} ;;
      "# lsd-extender block end"*) inblock=0 ;;
    esac
    continue
  fi
  IFS= read -r old <&4 || fail "$LSD has more lines than the stock backup plus the block"
  stocklines=$((stocklines + 1))
  [ "$new" = "$old" ] || fail "stock line $stocklines differs: '$new' instead of '$old'"
done
[ "$inblock" = 0 ] || fail "the block has no end marker"
if IFS= read -r old <&4; then fail "$LSD lacks stock lines after line $stocklines"; fi
exec 3<&- 4<&-
[ "$blocklines" -gt 0 ] || fail "no lsd-extender block found"
[ -n "$jar" ] || fail "no LSD_EXTENDER_JAR assignment inside the block"
ok "$stocklines stock lines unchanged, one block of $blocklines lines (bootstrap v$version)"

j9_new=$(grep '^\$J9 ' "$LSD"); j9_old=$(grep '^\$J9 ' "$BU")
[ "$j9_new" = "$j9_old" ] || fail "the \$J9 launch line differs from the stock backup"
ok "launch line identical to stock"

type waitfor >/dev/null 2>&1 || fail "'waitfor' not found by /bin/sh"
type info >/dev/null 2>&1 || fail "'info' not found by /bin/sh"
ok "waitfor and info available"

dir=${jar%/*}; conf="$dir/lsd-extender.conf"
echo "configured JAR: $jar"
if [ -r "$jar" ]; then ok "JAR present and readable now"; else echo "note: no readable JAR at that path now (a boot in this state is stock)"; fi
if [ -r "$conf" ]; then
  while IFS= read -r line; do
    case "$line" in
      *[!\ -~]) fail "$conf has a line that ends in a control character (CR line ends?); convert to LF" ;;
      "jar "*|"feature "*) echo "  note: '$line' is ignored on this unit (bundled features only)" ;;
      "#"*|"") ;;
      *) echo "  $line" ;;
    esac
  done < "$conf"
  ok "conf present, LF line ends"
else
  echo "note: no conf at $conf (defaults; the features bundled in the jar still run)"
fi
echo "== all checks passed; finish with: sync; mount -ur /mnt/app"
