//! Compiles the kernel side with clang, for the program to carry inside.
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=src/bpf");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("linux") {
        return;
    }
    let object = PathBuf::from(std::env::var_os("OUT_DIR").unwrap_or_default()).join("aftersync.bpf.o");
    let arch = match std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("aarch64") => "arm64",
        _ => "x86",
    };
    let triple = Command::new("cc")
        .arg("-dumpmachine")
        .output()
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned())
        .unwrap_or_default();
    let done = Command::new(std::env::var("CLANG").unwrap_or_else(|_| "clang".to_owned()))
        .args(["-g", "-O2", "-mcpu=v4", "-target", "bpf", "-Wall", "-Werror", "-Wno-missing-declarations"])
        .arg(format!("-D__TARGET_ARCH_{arch}"))
        .arg(format!("-I/usr/include/{triple}"))
        .args(["-c", "src/bpf/aftersync.bpf.c", "-o"])
        .arg(&object)
        .status();
    match done {
        Ok(status) if status.success() => {}
        other => panic!(
            "clang did not compile the kernel side ({other:?}); it needs clang and libbpf's headers (clang, libbpf-dev)"
        ),
    }
}
