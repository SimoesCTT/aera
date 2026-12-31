//! Pass the shell's own user-image linker script when building
//! for the bare-metal target, mirroring how the kernel package
//! passes its script. Host builds get no extra argument.

use std::env;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=linker.ld");
    if env::var("TARGET").as_deref() == Ok("x86_64-unknown-none") {
        let script = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("linker.ld");
        println!("cargo:rustc-link-arg-bins=-T{}", script.display());
    }
}
