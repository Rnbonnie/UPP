//! Compiles the Wayland window backend (native/upp_wl.c) against wayland-client and xkbcommon.
use std::{env, path::PathBuf, process::Command};

fn pkg_config(flag: &str) -> Vec<String> {
    let out = Command::new("pkg-config")
        .args([flag, "wayland-client", "xkbcommon"])
        .output()
        .expect("pkg-config not found; build through furry_femboy/linux/scripts/nix-run.sh");
    assert!(out.status.success(), "pkg-config {flag}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).split_whitespace().map(str::to_string).collect()
}

fn main() {
    println!("cargo:rerun-if-changed=native");
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let obj = out.join("upp_wl.o");
    let lib = out.join("libupp_wl.a");
    let status = Command::new("cc")
        .args(["-c", "-O2", "-fPIC", "-Wall", "-Wextra", "-Werror", "-std=c11"])
        .args(pkg_config("--cflags"))
        .arg("native/upp_wl.c")
        .arg("-o")
        .arg(&obj)
        .status()
        .expect("cc not found");
    assert!(status.success(), "compiling native/upp_wl.c failed");
    let _ = std::fs::remove_file(&lib);
    assert!(Command::new("ar").arg("rcs").arg(&lib).arg(&obj).status().unwrap().success());
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=upp_wl");
    for arg in pkg_config("--libs") {
        if let Some(dir) = arg.strip_prefix("-L") {
            println!("cargo:rustc-link-search=native={dir}");
        } else if let Some(name) = arg.strip_prefix("-l") {
            println!("cargo:rustc-link-lib={name}");
        }
    }
}
