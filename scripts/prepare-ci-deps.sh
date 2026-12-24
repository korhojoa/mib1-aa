#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
set -euo pipefail

cd "$(dirname "$0")/.."
mkdir -p deps
cd deps
export GIT_TERMINAL_PROMPT=0

checkout() {
    local repository=$1 revision=$2 destination=$3
    if [[ ! $revision =~ ^[0-9a-f]{40}$ ]]; then
        echo "Expected a full commit ID for $repository" >&2
        return 2
    fi
    if [[ ! -L "$destination" && -e "$destination/.git" ]]; then
        test "$(git -C "$destination" rev-parse HEAD)" = "$revision"
        test -z "$(git -C "$destination" status --porcelain --untracked-files=no --ignore-submodules=all)"
        return
    fi
    if [[ -L "$destination" || ( -e "$destination" && ! -d "$destination" ) ]] ||
        [[ -d "$destination" && -n $(find "$destination" -mindepth 1 -maxdepth 1 -print -quit) ]]; then
        echo "Expected a new dependency directory: $destination" >&2
        return 1
    fi
    : "${SOURCE_URL:?Set SOURCE_URL to the address that holds the pinned source repositories}"
    git init -q "$destination"
    git -C "$destination" fetch --no-tags --depth=1 "$repository" "$revision"
    git -C "$destination" checkout -q --detach FETCH_HEAD
    test "$(git -C "$destination" rev-parse HEAD)" = "$revision"
}

if [[ -f SOURCES.txt && ! -e Raspberry-QNX/.git ]]; then
    test -f compiler-inputs/libc.patch
    test -f compiler-inputs/ffmpeg-headers/sys/types.h
    echo "Use the dependency sources in the export"
else
    work=${SOURCE_URL:-}
    pi=68b9c7e080ed8887ac734ab963f03289ae7393d4
    qnx=b56bd529add2e612ffe784a5ab25e4c217b2febf
    gal=4bb0eccce8896ce241f38624226e25404399df23
    shared=cab041573e451996fb0bdc8b3dbc77ea335735fe
    lsd=8f0b47740827d350c89e5b24569fb77d17fdad26
    checkout "$work/qnx650-raspberrypi2.git" "$pi" Raspberry-QNX
    checkout "$work/qnx650-crates.git" "$qnx" Raspberry-QNX/third_party/qnx650-crates
    checkout "$work/gal-extender.git" "$gal" gal-extender
    checkout "$work/mib2-shared-crates.git" "$shared" gal-extender/public/third_party/mib2-shared-crates
    checkout "$work/lsd-extender.git" "$lsd" lsd-extender
    printf 'Raspberry-QNX %s\nqnx650-crates %s\ngal-extender %s\nmib2-shared-crates %s\nlsd-extender %s\n' \
        "$pi" "$qnx" "$gal" "$shared" "$lsd" > SOURCES.txt
fi

if [[ ! -d compiler-inputs ]]; then
    python3 - <<'PYTHON'
import concurrent.futures
import shutil
import tempfile
import urllib.request
from pathlib import Path

public = "https://raw.githubusercontent.com/korhojoa"
dio = f"{public}/dio-extender/f3b1e4ac8d328d4bceee17cd669c95f6f6e00b0e"
compiler = f"{public}/qnx650-compiler/9d8ad6f4e18c1fc7415a321056a0f3cea2067337"
headers = (
    "assert.h ctype.h errno.h fcntl.h inttypes.h limits.h math.h "
    "pthread.h signal.h stdint.h stdio.h stdlib.h string.h time.h unistd.h "
    "sys/mman.h sys/stat.h sys/time.h sys/types.h"
).split()
downloads = {
    f"ffmpeg-headers/{name}": f"{dio}/tools/ffmpeg-headers/{name}" for name in headers
}
downloads.update(
    {
        "ffmpeg-headers/COPYING": f"{dio}/COPYING",
        "libc.patch": f"{compiler}/rust-port/libc-qnx650.patch",
        "LICENSE": f"{compiler}/LICENSE",
    }
)

with tempfile.TemporaryDirectory(prefix="compiler-inputs-", dir=".") as temporary:
    staging = Path(temporary) / "sources"
    (staging / "ffmpeg-headers/sys").mkdir(parents=True)

    def fetch(item):
        name, url = item
        with urllib.request.urlopen(url, timeout=60) as response:
            with (staging / name).open("wb") as stream:
                shutil.copyfileobj(response, stream)

    with concurrent.futures.ThreadPoolExecutor(max_workers=8) as pool:
        list(pool.map(fetch, downloads.items()))
    staging.rename("compiler-inputs")
PYTHON
fi
