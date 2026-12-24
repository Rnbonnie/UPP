//! Compiles the Wayland window backend (native/upp_wl.c) against wayland-client and xkbcommon.
use std::{env, path::PathBuf, process::Command};

fn pkg_config(flag: &str) -> Vec<String> {
    let out = Command::new("pkg-config")
        .args([flag, "wayland-client", "wayland-cursor", "xkbcommon"])
        .output()
        .expect("pkg-config not found; build through furry_femboy/linux/scripts/nix-run.sh");
    assert!(out.status.success(), "pkg-config {flag}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).split_whitespace().map(str::to_string).collect()
}

fn main() {
    println!("cargo:rerun-if-changed=native");
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let lib = out.join("libupp_wl.a");
    let cflags = pkg_config("--cflags");
    let mut objects = Vec::new();
    // libX11 is loaded at run time by upp_x11.c, so X11 is not a build dependency.
    for source in ["upp_wl", "upp_x11"] {
        let obj = out.join(format!("{source}.o"));
        let status = Command::new("cc")
            .args(["-c", "-O2", "-fPIC", "-Wall", "-Wextra", "-Werror", "-std=c11"])
            .args(&cflags)
            .arg(format!("native/{source}.c"))
            .arg("-o")
            .arg(&obj)
            .status()
            .expect("cc not found");
        assert!(status.success(), "compiling native/{source}.c failed");
        objects.push(obj);
    }
    let _ = std::fs::remove_file(&lib);
    assert!(Command::new("ar").arg("rcs").arg(&lib).args(&objects).status().unwrap().success());
    println!("cargo:rustc-link-lib=dl");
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
