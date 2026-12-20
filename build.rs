//! Embeds the application icon and version info into the Windows executable with rc.exe.
//! The build still succeeds without an embedded resource (the app then falls back to the PNG
//! icon at runtime via Rune's set_app_icon).

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn find_rc() -> Option<PathBuf> {
    if let Ok(path) = env::var("PATH") {
        for dir in env::split_paths(&path) {
            let candidate = dir.join("rc.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    for var in ["WindowsSdkVerBinPath", "WindowsSdkBinPath"] {
        if let Some(base) = env::var_os(var) {
            let base = PathBuf::from(base);
            for candidate in [base.join("x64").join("rc.exe"), base.join("rc.exe")] {
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    let kits = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut versions: Vec<PathBuf> = std::fs::read_dir(kits)
        .ok()?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|p| p.is_dir())
        .collect();
    versions.sort();
    for version in versions.into_iter().rev() {
        let candidate = version.join("x64").join("rc.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn main() {
    println!("cargo:rustc-check-cfg=cfg(has_icon_resource)");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=mftree.rc");
    println!("cargo:rerun-if-changed=assets/mftree.ico");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let Some(rc) = find_rc() else {
        println!("cargo:warning=rc.exe was not found; building without an embedded icon resource");
        return;
    };
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let res = out_dir.join("mftree.res");
    let output = Command::new(&rc)
        .arg("/nologo")
        .arg("/fo")
        .arg(&res)
        .arg(manifest_dir.join("mftree.rc"))
        .current_dir(&manifest_dir)
        .output();
    match output {
        Ok(out) if out.status.success() => {
            println!("cargo:rustc-link-arg-bin=mftree={}", res.display());
            println!("cargo:rustc-cfg=has_icon_resource");
        }
        Ok(out) => {
            println!(
                "cargo:warning=rc.exe failed ({}); building without an embedded icon resource: {}",
                out.status,
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Err(err) => {
            println!("cargo:warning=could not run rc.exe ({err}); building without an embedded icon resource");
        }
    }
}
