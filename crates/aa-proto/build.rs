//! Generate Rust types from the vendored open-android-auto protobuf schema.
//!
//! Every `.proto` under `proto/oaa` is compiled in one pass with `proto/` as
//! the include root, so the `import "oaa/.../X.proto"` paths resolve. Requires
//! `protoc` on `PATH` (or the `PROTOC` environment variable).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

fn collect(dir: &Path, out: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            collect(&path, out)?;
        } else if path.extension().is_some_and(|e| e == "proto") {
            out.push(path);
        }
    }
    Ok(())
}

fn main() -> io::Result<()> {
    // Point prost-build at a bundled protoc so no system protoc is needed
    // (the offline QNX cross-build container has none).
    let bundled_protoc = protoc_bin_vendored::protoc_bin_path().expect("bundled protoc");
    std::env::set_var("PROTOC", bundled_protoc);

    let root = Path::new("proto");
    let mut protos = Vec::new();
    collect(&root.join("oaa"), &mut protos)?;
    protos.sort();
    for proto_path in &protos {
        println!("cargo:rerun-if-changed={}", proto_path.display());
    }
    prost_build::compile_protos(&protos, &[root])?;
    Ok(())
}
