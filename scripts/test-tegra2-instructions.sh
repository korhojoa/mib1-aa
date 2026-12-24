#!/usr/bin/env bash
# Host fixtures for the maintained instruction guard. No compiler is run.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
TEMP=$(mktemp -d)
trap 'rm -rf "$TEMP"' EXIT
export MOCK_DISASSEMBLY=$TEMP/disassembly
touch "$TEMP/binary"
cat > "$TEMP/objdump" <<'MOCK'
#!/usr/bin/env bash
cat "$MOCK_DISASSEMBLY"
MOCK
chmod +x "$TEMP/objdump"
check() {
    bash "$ROOT/scripts/check-tegra2-instructions.sh" "$TEMP/binary" "$TEMP/objdump" > "$TEMP/output" 2>&1
}
reject() {
    if check; then
        cat "$TEMP/output"
        echo 'unexpected instruction acceptance' >&2
        exit 1
    else
        [[ $? = 1 ]]
    fi
    grep -Fq "$1" "$TEMP/output"
}
instruction() {
    printf '00000000 <owned>:\n   0:\t%s\t%s\n' "$1" "$2" > "$MOCK_DISASSEMBLY"
}
# Ordinary scalar VFP lower registers and core/scalar transfers remain valid.
instruction vadd.f64 'd0, d1, d2'
check
instruction vmov.32 'r0, d0[0]'
check
# Bitwise/select/table forms cannot evade the guard by omitting their suffix.
for mnemonic in vand vbic veor vorn vorr vmvn vbsl vbit vbif vswp vext vtbl vtbx; do
    instruction "$mnemonic" 'd0, d1, d2'
    reject 'NEON mnemonic'
done
instruction vorr.i32 'd0, d1, d2'
reject 'NEON mnemonic'
instruction vadd.f64 'd16, d0, d1'
reject d16-d31
instruction vadd.i32 'q0, q1, q2'
reject 'q register'
# Only the two exact original unwind names keep their existing exemption.
for symbol in __gnu_Unwind_Save_VFP_D_16_to_31 __gnu_Unwind_Restore_VFP_D_16_to_31; do
    printf '00000000 <%s>:\n   0:\tvstmia\tr0, {d16-d31}\n' "$symbol" > "$MOCK_DISASSEMBLY"
    check
    printf '00000000 <%s_other>:\n   0:\tvstmia\tr0, {d16-d31}\n' "$symbol" > "$MOCK_DISASSEMBLY"
    reject d16-d31
done
printf '%s PASS: receiver instruction-guard host fixtures; native execution NOT_RUN\n' "$(date -u +%FT%TZ)"
