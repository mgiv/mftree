//! Command-line interface for scripting and benchmarking:
//!   mftree scan [path] [--json] [--walk|--mft] [--top N]
//!   mftree drives [--json]
//! Bare `mftree` (or Rune flags such as `--snap`, `--scene`, `--script`) launches the GUI.

use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Instant;

use serde_json::{Value, json};

use crate::format::{format_count, format_elapsed, format_pct, human_bytes};
use crate::scanner::{
    EngineChoice, ScanOptions, ScanProgress, ScanResult, default_scan_path, list_drives,
    normalize_scan_path, scan_path,
};

const HELP: &str = "\
MFTree — fast NTFS storage analyser

USAGE
  mftree                         Open the desktop app (asks for elevation once)
  mftree scan [path] [options]   Scan a volume or folder and print a summary
  mftree drives [--json]         List mounted drives

SCAN OPTIONS
  --json          Machine-readable output (stable keys; no progress on stdout)
  --walk          Force the parallel directory walker
  --mft           Require the NTFS MFT reader (no walker fallback)
  --top N         Rows in top_dirs / top_files (default 25)
  -h, --help      Show this help

GUI OPTIONS (passed to Rune)
  --snap out.png [--scene NAME] [--size WxH] [--theme dark]
  --tree out.json, --script script.json, --list-scenes
  Scenes: demo, browser, cyberpunk, browser-cyberpunk, tree, files, search, scanning
";

/// Intercept CLI subcommands. Returns `Some(exit_code)` when the process should exit, or `None`
/// when the GUI should start. Rune's own flags (`--snap`, `--scene`, ...) fall through.
pub fn maybe_run() -> Option<i32> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let first = args.first().map(String::as_str)?;
    match first {
        "scan" => Some(run_scan(&args[1..])),
        "drives" => Some(run_drives(&args[1..])),
        "help" | "--help" | "-h" => {
            println!("{HELP}");
            Some(0)
        }
        "version" | "--version" | "-V" => {
            println!("mftree {}", env!("CARGO_PKG_VERSION"));
            Some(0)
        }
        "gui" => None,
        _ => None,
    }
}

fn parse_scan_args(args: &[String]) -> Result<(String, bool, u64, EngineChoice), String> {
    let mut path: Option<String> = None;
    let mut json_out = false;
    let mut top = 25usize;
    let mut engine = EngineChoice::Auto;
    let mut i = 0usize;
    while i < args.len() {
        let arg = &args[i];
        match arg.as_str() {
            "--json" => json_out = true,
            "--walk" => engine = EngineChoice::Walk,
            "--mft" => engine = EngineChoice::Mft,
            "--top" => {
                i += 1;
                let Some(v) = args.get(i) else { return Err("--top needs a number".into()) };
                top = v.parse::<usize>().map_err(|_| format!("invalid --top value: {v}"))?;
                top = top.clamp(1, 500);
            }
            "-h" | "--help" => {
                println!("{HELP}");
                std::process::exit(0);
            }
            _ if arg.starts_with("--") => return Err(format!("unknown option: {arg}")),
            _ => {
                if path.is_none() {
                    path = Some(arg.clone());
                } else {
                    return Err(format!("unexpected argument: {arg}"));
                }
            }
        }
        i += 1;
    }
    let path = path.unwrap_or_else(default_scan_path);
    Ok((normalize_scan_path(&path), json_out, top as u64, engine))
}

fn run_scan(args: &[String]) -> i32 {
    let (path, json_out, top, engine) = match parse_scan_args(args) {
        Ok(v) => v,
        Err(msg) => {
            eprintln!("mftree scan: {msg}\nTry: mftree scan --help");
            return 2;
        }
    };
    let last_phase = AtomicU8::new(255);
    let started = Instant::now();
    let progress = |p: ScanProgress| {
        if json_out {
            return;
        }
        // Print when the phase changes, at most once per distinct phase.
        let encoded: u8 = match p.phase {
            "Reading the Master File Table" => 1,
            "Building the storage tree" => 2,
            "Walking directories" => 3,
            _ => 4,
        };
        if last_phase.swap(encoded, Ordering::Relaxed) != encoded || started.elapsed().as_millis() < 150 {
            eprintln!("  {}  {}", p.phase, p.detail);
        }
    };
    // Print the opening line after the scanner starts; keep stderr clean enough for scripts.
    let options = ScanOptions { engine };
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| scan_path(&path, &options, &progress)));
    let result = match outcome {
        Ok(Ok(result)) => result,
        Ok(Err(message)) => {
            if json_out {
                println!("{}", json!({"ok": false, "path": path, "error": message}));
            } else {
                eprintln!("Scan failed for {path}: {message}");
            }
            return 1;
        }
        Err(_) => {
            if json_out {
                println!("{}", json!({"ok": false, "path": path, "error": "scanner panicked"}));
            } else {
                eprintln!("Scan failed for {path}: internal scanner error");
            }
            return 1;
        }
    };
    if json_out {
        println!("{}", scan_json(&result, top));
    } else {
        print_scan_text(&result, top);
    }
    0
}

fn scope_node(result: &ScanResult) -> &crate::scanner::Node {
    &result.nodes[result.scope as usize]
}

fn scan_json(result: &ScanResult, top: u64) -> Value {
    let m = &result.meta;
    let node = scope_node(result);
    let scope_path = result.path_string(result.scope);
    let top_n = top as usize;
    let top_dirs: Vec<Value> = result
        .children_of(result.scope)
        .iter()
        .take(top_n)
        .map(|&id| {
            let n = &result.nodes[id as usize];
            json!({
                "name": n.name.as_ref(),
                "is_dir": n.is_dir,
                "path": result.path_string(id),
                "allocated": n.allocated,
                "logical": n.logical,
                "files": n.files,
                "folders": n.subfolders(),
            })
        })
        .collect();
    let top_files: Vec<Value> = result
        .top_files
        .iter()
        .take(top_n)
        .map(|f| {
            let n = &result.nodes[f.node as usize];
            json!({
                "name": n.name.as_ref(),
                "path": f.path.as_ref(),
                "allocated": n.allocated,
                "logical": n.logical,
                "share_of_scope_pct": if node.allocated > 0 { (n.allocated as f64 * 100.0 / node.allocated as f64 * 100.0).round() / 100.0 } else { 0.0 },
            })
        })
        .collect();
    json!({
        "ok": true,
        "engine": match m.engine { crate::scanner::Engine::NtfsMft => "ntfs_mft", crate::scanner::Engine::DirectoryWalk => "directory_walk" },
        "volume": {
            "root": m.volume_root,
            "label": m.volume_label,
            "name": m.volume_name,
            "file_system": m.file_system,
            "serial": m.serial,
            "total_bytes": m.total_bytes,
            "free_bytes": m.free_bytes,
            "used_bytes": m.total_bytes.saturating_sub(m.free_bytes),
            "bytes_per_cluster": m.bytes_per_cluster,
        },
        "scope": {
            "path": scope_path,
            "requested_path": m.requested_path,
            "allocated_bytes": node.allocated,
            "logical_bytes": node.logical,
            "files": node.files,
            "folders": node.subfolders(),
        },
        "elapsed_ms": m.elapsed_ms,
        "scan_ms": m.scan_ms,
        "records_total": m.records_total,
        "records_live": m.records_live,
        "records_corrupt": m.records_corrupt,
        "mft_read_bytes": m.mft_read_bytes,
        "allocated_is_estimate": m.allocated_is_estimate,
        "elevated": m.elevated,
        "engine_note": m.engine_note,
        "error_count": m.error_count,
        "errors": m.errors,
        "orphan_files": m.orphan_files,
        "top_dirs": top_dirs,
        "top_files": top_files,
    })
}

fn print_scan_text(result: &ScanResult, top: u64) {
    let m = &result.meta;
    let node = scope_node(result);
    let scope_path = result.path_string(result.scope);
    println!("{}", scope_path);
    let engine = match m.engine {
        crate::scanner::Engine::NtfsMft => format!("NTFS MFT ({} read, {} total)", format_elapsed(m.scan_ms), format_elapsed(m.elapsed_ms)),
        crate::scanner::Engine::DirectoryWalk => format!("Directory walk ({})", format_elapsed(m.elapsed_ms)),
    };
    println!("Engine:    {engine}");
    if m.engine == crate::scanner::Engine::NtfsMft {
        println!(
            "Records:   {} MFT records, {} live, {} corrupt",
            format_count(m.records_total),
            format_count(m.records_live),
            format_count(m.records_corrupt)
        );
    }
    println!(
        "Size:      {} allocated ({}) · {} logical",
        human_bytes(node.allocated),
        if m.allocated_is_estimate { "cluster estimate" } else { "on disk" },
        human_bytes(node.logical)
    );
    println!("Contents:  {} files · {} folders", format_count(node.files as u64), format_count(node.subfolders() as u64));
    if m.total_bytes > 0 {
        println!(
            "Volume:    {} total, {} free ({} used)",
            human_bytes(m.total_bytes),
            human_bytes(m.free_bytes),
            format_pct(m.total_bytes.saturating_sub(m.free_bytes), m.total_bytes)
        );
    }
    if let Some(note) = &m.engine_note {
        println!("Note:      {note}");
    }
    if m.error_count > 0 {
        println!("Errors:    {} ({} shown)", format_count(m.error_count), m.errors.len());
        for e in m.errors.iter().take(3) {
            println!("           {e}");
        }
    }
    println!();
    println!("Largest children:");
    for &id in result.children_of(result.scope).iter().take(top as usize) {
        let n = &result.nodes[id as usize];
        let pct = format_pct(n.allocated, node.allocated.max(1));
        println!(
            "  {:>9}  {:>6}  {:>10}  {}{}",
            human_bytes(n.allocated),
            pct,
            format!("{} files", format_count(n.files as u64)),
            n.name,
            if n.is_dir { "\\" } else { "" }
        );
    }
    println!();
    println!("Largest files:");
    for f in result.top_files.iter().take(top as usize) {
        let n = &result.nodes[f.node as usize];
        println!("  {:>9}  {:>6}  {}", human_bytes(n.allocated), format_pct(n.allocated, node.allocated.max(1)), f.path);
    }
}

fn run_drives(args: &[String]) -> i32 {
    let json_out = args.iter().any(|a| a == "--json");
    if args.iter().any(|a| !matches!(a.as_str(), "--json" | "-h" | "--help")) {
        eprintln!("mftree drives: unknown option\nTry: mftree drives --json");
        return 2;
    }
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("USAGE: mftree drives [--json]");
        return 0;
    }
    let drives = list_drives();
    if json_out {
        let items: Vec<Value> = drives
            .iter()
            .map(|d| {
                json!({
                    "name": d.name,
                    "root": d.root,
                    "label": d.label,
                    "file_system": d.file_system,
                    "serial": d.serial,
                    "total_bytes": d.total_bytes,
                    "free_bytes": d.free_bytes,
                    "used_bytes": d.used_bytes(),
                    "removable": d.removable,
                    "ntfs": d.is_ntfs(),
                })
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&items).unwrap_or_else(|_| "[]".into()));
    } else {
        for d in &drives {
            println!(
                "{}  {} {:<8} {:>8} free of {:<8} {}",
                d.name,
                d.file_system,
                if d.label.is_empty() { "-" } else { &d.label },
                human_bytes(d.free_bytes),
                human_bytes(d.total_bytes),
                d.root
            );
        }
    }
    0
}

/// Exposed for tests so JSON output stays shaped as documented.
pub fn scan_summary_json(result: &ScanResult) -> Value {
    scan_json(result, 25)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_summary_has_stable_keys() {
        let demo = crate::demo_result();
        let v = scan_summary_json(&demo);
        assert_eq!(v["ok"], true);
        assert_eq!(v["engine"], "ntfs_mft");
        assert!(v["scope"]["allocated_bytes"].as_u64().unwrap() > 100 * 1024 * 1024 * 1024);
        assert!(v["top_dirs"].as_array().unwrap().len() >= 5);
        assert!(v["top_files"].as_array().unwrap().len() >= 10);
        assert_eq!(v["top_dirs"][0]["name"], "Users");
    }

    #[test]
    fn arg_parser_accepts_options_and_rejects_unknown() {
        let args = vec!["D:\\".to_string(), "--json".to_string(), "--walk".to_string(), "--top".to_string(), "10".to_string()];
        let (path, json, top, engine) = parse_scan_args(&args).unwrap();
        assert_eq!(path, "D:\\");
        assert!(json);
        assert_eq!(top, 10);
        assert!(engine == EngineChoice::Walk);
        assert!(parse_scan_args(&["--nope".to_string()]).is_err());
    }
}