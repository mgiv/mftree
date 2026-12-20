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
    println!("cargo:rerun-if-changed=Cargo.toml");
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
    let version = env::var("CARGO_PKG_VERSION").expect("CARGO_PKG_VERSION");
    let rc_text = embed_versions(&manifest_dir, &version);
    let rc_path = out_dir.join("mftree.generated.rc");
    if let Err(err) = std::fs::write(&rc_path, rc_text) {
        println!("cargo:warning=could not write generated mftree.rc: {err}");
        return;
    }
    let output = Command::new(&rc)
        .arg("/nologo")
        .arg("/fo")
        .arg(&res)
        .arg(&rc_path)
        .current_dir(&manifest_dir)
        .output();
    match output {
        Ok(out) if out.status.success() => {
            println!("cargo:rustc-link-arg-bin=mftree={}", res.display());
            println!("cargo:rustc-cfg=has_icon_resource");
        }
        Ok(out) => {
            let detail = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout).trim(),
                String::from_utf8_lossy(&out.stderr).trim()
            );
            println!(
                "cargo:warning=rc.exe failed ({}); building without an embedded icon resource: {}",
                out.status,
                detail.trim()
            );
        }
        Err(err) => {
            println!("cargo:warning=could not run rc.exe ({err}); building without an embedded icon resource");
        }
    }
}

/// Fill the version and icon placeholders from Cargo.toml's package version so FileVersion,
/// ProductVersion and the exe metadata can never drift from `mftree version`.
fn embed_versions(manifest_dir: &Path, version: &str) -> String {
    let template = std::fs::read_to_string(manifest_dir.join("mftree.rc")).unwrap_or_default();
    let mut nums = version.split('.').map(|part| {
        part.chars()
            .take_while(|c| c.is_ascii_digit())
            .collect::<String>()
            .parse::<u32>()
            .unwrap_or(0)
    });
    let comma = format!(
        "{},{},{},0",
        nums.next().unwrap_or(0),
        nums.next().unwrap_or(0),
        nums.next().unwrap_or(0)
    );
    // RC treats backslashes in string literals as escapes; forward slashes work in paths.
    let icon = manifest_dir
        .join("assets")
        .join("mftree.ico")
        .to_string_lossy()
        .replace('\\', "/");
    template
        .replace("@VERSION_COMMA@", &comma)
        .replace("@VERSION@", version)
        .replace("@ICON@", &icon)
}
