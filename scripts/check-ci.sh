#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
set -euo pipefail

cd "$(dirname "$0")/.."
source_root=$PWD
work=$(mktemp -d)
trap 'rm -r "$work"' EXIT
cd "$work"
python3 - <<'PY'
from urllib.request import urlretrieve

urlretrieve("https://ffmpeg.org/releases/ffmpeg-6.1.2.tar.xz", "ffmpeg.tar.xz")
PY
printf '%s\n' '3b624649725ecdc565c903ca6643d41f33bd49239922e45c9b1442c63dca4e38  ffmpeg.tar.xz' |
    sha256sum --check
tar -xf ffmpeg.tar.xz
mkdir ffmpeg-build
cd ffmpeg-build
../ffmpeg-6.1.2/configure --prefix="$work/prefix" --disable-all --disable-autodetect \
    --disable-x86asm --enable-avcodec --enable-avutil --enable-decoder=h264 \
    --enable-parser=h264 --disable-doc --disable-debug
make -j "${CI_JOBS:-2}"
make install
cd "$source_root"
export AA_FFMPEG_PREFIX="$work/prefix"
cargo vendor --locked "$source_root/vendor" > "$work/vendor-config.toml"
cargo --config "$work/vendor-config.toml" build --offline --locked -p mib1-aa
timeout 15 target/debug/mib1-aa --selftest
cargo --config "$work/vendor-config.toml" test --offline --locked --workspace --no-run
timeout 58 cargo --config "$work/vendor-config.toml" test --offline --locked --workspace
python3 scripts/test-unit-launch.py
bash scripts/test-tegra2-instructions.sh
