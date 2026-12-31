use std::env;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=linker.ld");
    println!("cargo:rerun-if-changed=src/main.rs");
    // The kernel linker script belongs to this package alone.
    // It used to be passed from the workspace .cargo/config.toml
    // for every x86_64-unknown-none build, which also forced it
    // onto the aera-sh user binary (D75) and broke that link;
    // each binary now passes its own script from its build.rs.
    if env::var("TARGET").as_deref() == Ok("x86_64-unknown-none") {
        let script = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("linker.ld");
        println!("cargo:rustc-link-arg-bins=-T{}", script.display());
    }
}
