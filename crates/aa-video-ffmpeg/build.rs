//! Link the prebuilt static ffmpeg libraries.
//!
//! The libraries are not built here. They come from an install prefix
//! (`<prefix>/lib/libavcodec.a` and friends):
//!
//! * `AA_FFMPEG_PREFIX` if set (the QNX container build sets it to its mount),
//! * otherwise the prefixes the sibling `qnx-apps` repo builds:
//!   `deps/prefix-armv7-vfpd16` for the QNX target (H.264 decode only, no
//!   NEON and no d16-d31, so it runs on the first-generation unit's Tegra 2;
//!   strict alignment; see its `scripts/build-ffmpeg-vfpd16.sh`) and
//!   `deps/prefix-host` for the host.
//!
//! The two prefixes hold different ffmpeg releases. The Rust side only uses
//! functions and struct prefixes that are the same in both (see `src/lib.rs`).

use std::env;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-env-changed=AA_FFMPEG_PREFIX");
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let qnx = target_os == "nto";
    if qnx && env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("arm") {
        // Link the allocator correction into this crate's benchmark and tests.
        println!("cargo:rustc-link-arg=-Wl,--wrap=posix_memalign");
    }

    let prefix = env::var_os("AA_FFMPEG_PREFIX").map_or_else(
        || {
            let home = PathBuf::from(env::var_os("HOME").unwrap_or_default());
            home.join("qnx-apps/deps").join(if qnx {
                "prefix-armv7-vfpd16"
            } else {
                "prefix-host"
            })
        },
        PathBuf::from,
    );
    let lib = prefix.join("lib");
    assert!(
        lib.join("libavcodec.a").is_file(),
        "no libavcodec.a under {} (set AA_FFMPEG_PREFIX to an ffmpeg install prefix)",
        lib.display()
    );
    println!("cargo:rustc-link-search=native={}", lib.display());
    println!("cargo:rustc-link-lib=static=avcodec");
    // A prefix with audio decoders (the media-player build) needs
    // swresample; the H.264-only one has none.
    if qnx && lib.join("libswresample.a").is_file() {
        println!("cargo:rustc-link-lib=static=swresample");
    }
    println!("cargo:rustc-link-lib=static=avutil");
    println!("cargo:rustc-link-lib=dylib=m");
    if !qnx {
        println!("cargo:rustc-link-lib=dylib=pthread");
        println!("cargo:rustc-link-lib=dylib=atomic");
    }
}
