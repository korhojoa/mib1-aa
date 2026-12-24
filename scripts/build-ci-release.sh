#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
test -x /opt/rust-qnx/bin/rustc
test -x /usr/local/bin/link-qnx.sh

image=$(cat scripts/compiler-image.txt)
[[ $image =~ @sha256:[0-9a-f]{64}$ ]]
target=armv7-unknown-nto-qnx650
cross=arm-unknown-nto-qnx6.5.0eabi
ffmpeg=6.1.2
jobs=${CI_JOBS:-2}
lsd=$root/deps/lsd-extender
work=$(mktemp -d)
output=$root/build/release/mib1-aa-mhig.zip
cp Cargo.lock "$work/Cargo.lock"
cleanup() {
    cp "$work/Cargo.lock" "$root/Cargo.lock"
    rm -r "$work"
}
trap cleanup EXIT

bash scripts/prepare-ci-deps.sh
if [[ ! -d vendor ]]; then
    cargo vendor --locked vendor > "$work/vendor-config.toml"
fi

printf '%s\n' 'Build the ARM H.264 decoder'
python3 - "$work" "$ffmpeg" <<'PYTHON'
import shutil
import sys
import urllib.request
from pathlib import Path

directory = Path(sys.argv[1])
version = sys.argv[2]
with urllib.request.urlopen(f"https://ffmpeg.org/releases/ffmpeg-{version}.tar.xz", timeout=60) as response:
    with (directory / "ffmpeg.tar.xz").open("wb") as stream:
        shutil.copyfileobj(response, stream)

PYTHON
gcc_headers=$("$cross-gcc" -print-file-name=include)
(
    cd "$work"
    printf '%s\n' '3b624649725ecdc565c903ca6643d41f33bd49239922e45c9b1442c63dca4e38  ffmpeg.tar.xz' |
        sha256sum --check
    tar -xf ffmpeg.tar.xz
    mkdir ffmpeg-build
    cd ffmpeg-build
    if ! "../ffmpeg-$ffmpeg/configure" --prefix="$work/ffmpeg" \
        --enable-cross-compile --target-os=none --arch=arm --cpu=cortex-a9 \
        --cross-prefix="$cross-" --cc="$cross-gcc" --ld=/usr/local/bin/link-qnx-exe.sh \
        --disable-all --disable-autodetect --disable-shared --enable-static --enable-pic \
        --enable-avcodec --enable-avutil --enable-decoder=h264 --enable-parser=h264 \
        --disable-neon --disable-runtime-cpudetect --disable-fast-unaligned \
        --disable-doc --disable-debug --enable-pthreads \
        --extra-cflags="-nostdinc -isystem $gcc_headers -I$root/deps/compiler-inputs/ffmpeg-headers -D_QNX_SOURCE -Dstatic_assert=_Static_assert -mno-unaligned-access -mfpu=vfpv3-d16 -mfloat-abi=softfp -Werror=implicit-function-declaration" \
        --extra-libs="-lm -lc"; then
        tail -n 50 ffbuild/config.log >&2
        exit 1
    fi
    make -j "$jobs"
    make install
)

printf '%s\n' 'Build and check the ARM receiver'
export GIT_TERMINAL_PROMPT=0
libc_revision=ef0906e20828777175f65caa7e681a0ce33c559a
git init -q "$work/libc"
git -C "$work/libc" fetch --no-tags --depth=1 https://github.com/rust-lang/libc.git "$libc_revision"
git -C "$work/libc" checkout -q --detach FETCH_HEAD
test "$(git -C "$work/libc" rev-parse HEAD)" = "$libc_revision"
libc_patch=$root/deps/compiler-inputs/libc.patch
printf '%s  %s\n' e91f9dd2d81b5f2b928393e3f361aef213e45c3f12eb247ec7aa19606698a45d "$libc_patch" |
    sha256sum --check
git -C "$work/libc" apply "$libc_patch"
cargo_config=(
    --config 'source.crates-io.replace-with="vendored-sources"'
    --config "source.vendored-sources.directory=\"$root/vendor\""
    --config "patch.crates-io.libc.path=\"$work/libc\""
)
export AA_FFMPEG_PREFIX="$work/ffmpeg"
target_dir=${CARGO_TARGET_DIR:-"$root/target"}
cargo "${cargo_config[@]}" update --offline -p libc --precise 0.2.189
cargo "${cargo_config[@]}" build --offline --locked --release --target "$target" \
    --target-dir "$target_dir" -p mib1-aa --bin mib1-aa --jobs "$jobs"
receiver=$target_dir/$target/release/mib1-aa
bash scripts/check-tegra2-instructions.sh "$receiver"
readelf -d "$receiver" > "$work/receiver-elf"
sed -n 's/.*(NEEDED).*\[\([^]]*\)\].*/\1/p' "$work/receiver-elf" | sort > "$work/NEEDED"
test -s "$work/NEEDED"
cat "$work/NEEDED"
if grep -q '^libgcc_s' "$work/NEEDED"; then
    echo 'The unit does not have libgcc_s.' >&2
    exit 1
fi

stage=$work/zip
mkdir -p "$stage"/{lsd-extender,bootstrap}
card=$stage/lsd-extender
"$cross-strip" -o "$card/mib1-aa" "$receiver"
read -r checksum bytes < <(cksum < "$card/mib1-aa")
printf 'target=%s\nfeatures=\nimage=%s\ncksum=%s\nbytes=%s\n' \
    "$target" "${image#*@}" "$checksum" "$bytes" > "$card/mib1-aa.build-info"

printf '%s\n' 'Build and test the MHIG core and touch JAR'
python3 -B "$lsd/tools/java-compiler.py" "$work/jdk"
mkdir -p "$work/java/bin"
ln -s "$work/jdk/bin/java" "$work/java/bin/java"
# Use the version labels of this pinned MHIG source.
core_version=3.3.1+1796
touch_version=2.1.3+1796
lsd_revision=$(awk '$1 == "lsd-extender" { print $2 }' deps/SOURCES.txt)
[[ $lsd_revision =~ ^[0-9a-f]{40}$ ]]
cat > "$work/java/bin/javac" <<'JAVAC'
#!/bin/bash
set -euo pipefail
for arg in "$@"; do
    case $arg in
        */stamps/core/Build.java)
            sed -i "s/lsd-extender-core CI/lsd-extender-core $MHIG_CORE_VERSION/" "$arg" ;;
        */stamps/touch/Build.java)
            sed -i "s/lsd-extender-touch CI/lsd-extender-touch $MHIG_TOUCH_VERSION/" "$arg" ;;
    esac
done
exec "$MHIG_REAL_JAVAC" "$@"
JAVAC
chmod 755 "$work/java/bin/javac"
# Keep the JAR that the pinned upstream script builds and tests.
cat > "$work/java/bin/jar" <<'JAR'
#!/bin/bash
set -euo pipefail
"$MHIG_REAL_JAR" "$@"
if [[ $1 = cf && $2 = */lsd-extender.jar ]]; then
    cp "$2" "$MHIG_OUTPUT_JAR"
fi
JAR
chmod 755 "$work/java/bin/jar"
# The class audit needs only these two unzip operations.
if ! command -v unzip >/dev/null; then
    cat > "$work/java/bin/unzip" <<'UNZIP'
#!/usr/bin/env python3
import shutil
import sys
import zipfile

with zipfile.ZipFile(sys.argv[2]) as archive:
    if sys.argv[1] == "-Z1" and len(sys.argv) == 3:
        print("\n".join(archive.namelist()))
    elif sys.argv[1] == "-p" and len(sys.argv) == 4:
        with archive.open(sys.argv[3]) as entry:
            shutil.copyfileobj(entry, sys.stdout.buffer)
    else:
        raise SystemExit("Unsupported unzip arguments")
UNZIP
    chmod 755 "$work/java/bin/unzip"
fi
PATH="$work/java/bin:$PATH" JAVA_HOME="$work/java" MHIG_REAL_JAR="$work/jdk/bin/jar" \
    MHIG_REAL_JAVAC="$work/jdk/bin/javac" MHIG_CORE_VERSION="$core_version" \
    MHIG_TOUCH_VERSION="$touch_version" MHIG_OUTPUT_JAR="$card/lsd-extender.jar" bash "$lsd/tests/mhig-ci/run.sh"
python3 - "$card/lsd-extender.jar" "$core_version" "$touch_version" <<'PYTHON'
import sys
import zipfile

with zipfile.ZipFile(sys.argv[1]) as archive:
    for folder, part, version in (("", "core", sys.argv[2]), ("touch/", "touch", sys.argv[3])):
        code = archive.read(f"org/korho/lsdextender/{folder}Build.class")
        if f"lsd-extender-{part} {version}".encode() not in code:
            raise SystemExit(f"The MHIG {part} banner does not match {version}")
PYTHON

cp LICENSE README.md "$stage/"
sed "s/8\.1\.2/$ffmpeg/" FFMPEG-NOTICE > "$stage/FFMPEG-NOTICE"
bootstrap=$lsd/units/mhig/bootstrap
cp "$bootstrap"/{lsd-extender.block,make-lsd-sh.sh} "$stage/bootstrap/"
cp "$bootstrap/check-lsd-sh.sh" "$card/"
# The package starts the receiver with the HMI and shows its menu entry.
sed -e 's/^\(lsdextender\.androidauto\.entry\.enabled=\)false$/\1true/' \
    -e 's/^#\(spawn sh .*start-android-auto\.sh\)$/\1/' \
    "$bootstrap/lsd-extender.conf" > "$card/lsd-extender.conf"
grep -qx 'lsdextender.androidauto.entry.enabled=true' "$card/lsd-extender.conf"
grep -qx 'spawn sh /fs/sda0/lsd-extender/start-android-auto.sh' "$card/lsd-extender.conf"
cp "$lsd/units/mhig/assets/android-auto.png" unit/start-android-auto.sh "$card/"
cat > "$card/vehicle.env" <<'ENV'
export AA_SCREEN=64
export AA_VIDEO_DECODE=auto
export LD_PRELOAD=/lib/libecpp-ne.so.4
export LD_LIBRARY_PATH=/mnt/app/root/lib-target:/eso/lib:/proc/boot:/lib:/usr/lib:/lib/dll:/mnt/app/usr/lib:/mnt/app/armle/lib:/mnt/app/armle/lib/dll:/mnt/app/armle/usr/lib
export IPL_CONFIG_DIR=/etc/eso/production
export AA_UNIT=1
export AA_HMI_FEED=127.0.0.1:5310
export AA_MENU_ENTRY=1
unset AA_AUDIO
ENV
touch "$work/usb-stack"
sh "$card/start-android-auto.sh" --check --project "$work/usb-stack"
version=$(sed -n 's/^version = "\([^"]*\)"/\1/p' crates/mib1-aa/Cargo.toml)
{
    printf 'mib1-aa %s built from %s\n' "$version" "$(git rev-parse HEAD)"
    printf 'Compiler image: %s\n' "$image"
    printf 'FFmpeg %s\n' "$ffmpeg"
    printf 'lsd-extender JAR: %s\n' "$lsd_revision"
    printf 'lsd-extender core %s, touch %s\n' "$core_version" "$touch_version"
    cat "$work/NEEDED"
} > "$stage/BUILD.txt"

mkdir -p "$(dirname "$output")"
python3 - "$stage" "$work/mib1-aa-mhig.zip" <<'PYTHON'
import sys
import zipfile
from pathlib import Path

stage = Path(sys.argv[1])
with zipfile.ZipFile(sys.argv[2], "w", compression=zipfile.ZIP_DEFLATED) as archive:
    for path in sorted(stage.rglob("*")):
        if path.is_file():
            archive.write(path, path.relative_to(stage))
with zipfile.ZipFile(sys.argv[2]) as archive:
    if archive.testzip() is not None:
        raise SystemExit("The ZIP did not pass its CRC check")
    print(f"{len(archive.namelist())} files in the ZIP")
PYTHON
mv "$work/mib1-aa-mhig.zip" "$output"
printf 'CI ZIP: %s\n' "$output"
