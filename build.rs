//! Embeds the icon, manifest and version info with LLVM's windres (part of LLVM-MinGW).
use std::process::Command;
fn main() {
    println!("cargo:rerun-if-changed=res");
    let out = format!("{}/app.o", std::env::var("OUT_DIR").unwrap());
    let ok = ["x86_64-w64-mingw32-windres", "windres"]
        .iter()
        .any(|w| Command::new(w).args(["--include-dir", "res", "res/app.rc", "-O", "coff", "-o", &out]).status().is_ok_and(|s| s.success()));
    assert!(ok, "windres was not found: put LLVM-MinGW's bin folder on PATH");
    println!("cargo:rustc-link-arg-bins={out}");
}
