fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("nto")
        && std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("arm")
    {
        // Bind the static decoder's allocator correction at the final link.
        println!("cargo:rustc-link-arg-bin=mib1-aa=-Wl,--wrap=posix_memalign");
    }
}
