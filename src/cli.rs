//! Command-line interface for scripting and benchmarking:
//!   mftree scan [path] [--json] [--walk|--mft] [--top N]
//!   mftree drives [--json]
//!   mftree help [scan|drives]
//!   mftree version
//! Bare mftree, mftree gui, or Rune tooling flags launch the GUI.

use std::io::{IsTerminal, Write};
use std::sync::Mutex;
use std::time::Instant;

use serde_json::{Value, json};

use crate::format::{format_count, format_elapsed, format_pct, human_bytes};
use crate::scanner::{
    DriveInfo, Engine, EngineChoice, ScanOptions, ScanProgress, ScanResult, default_scan_path,
    list_drives, normalize_scan_path, scan_path,
};

const EXIT_OK: i32 = 0;
const EXIT_SCAN_FAILED: i32 = 1;
const EXIT_USAGE: i32 = 2;

const TOP_DEFAULT: usize = 25;
const TOP_MAX: usize = 500;
/// Progress stays quiet for the first 150 ms so fast scans do not flash a line.
const PROGRESS_DELAY_MS: u64 = 150;
/// Minimum interval between live terminal progress redraws.
const PROGRESS_INTERVAL_MS: u64 = 60;

const HELP: &str = r#"MFTree — fast NTFS storage analyser

USAGE
  mftree [gui options]           Open the desktop app (asks for elevation once)
  mftree scan [path] [options]   Scan a volume or folder and print a summary
  mftree drives [options]        List mounted drives
  mftree help [scan|drives]      Show help for a command
  mftree version                 Print the version

SCAN OPTIONS
  --json            Machine-readable output on stdout (no progress)
  --walk            Force the parallel directory walker
  --mft             Require the NTFS MFT reader (fails instead of falling back)
  --top N, --top=N  Rows in the largest-children and largest-files lists
                    (default 25, 1-500)
  --                Treat the next argument as the path, even if it starts with -
  -h, --help        Show scan help

DRIVES OPTIONS
  --json            Machine-readable output on stdout
  -h, --help        Show drives help

GUI OPTIONS (passed to Rune)
  --no-elevate      Skip UAC and start on the directory-walk fallback
  --snap out.png [--scene NAME] [--size WxH] [--theme dark]
  --tree out.json, --script script.json, --list-scenes
  Scenes: demo, browser, cyberpunk, browser-cyberpunk, tree, files, search,
          scanning, deep, delete

ENVIRONMENT
  MFTREE_PATH        Initial folder or drive for the desktop app
  MFTREE_NO_ELEVATE  Set to skip the UAC prompt (same as --no-elevate)

EXIT CODES
  0 success · 1 scan failed · 2 invalid usage

EXAMPLES
  mftree scan D:\ --mft --top 10
  mftree scan C:\Users --walk
  mftree scan --json --top 5
  mftree drives
"#;

const SCAN_HELP: &str = r#"Scan a volume or folder and print a size summary.

USAGE
  mftree scan [path] [options]

  Without a path the first NTFS drive is scanned. Relative paths, %VARIABLES% and
  bare drive letters (D:) are expanded.

OPTIONS
  --json            Print one JSON object on stdout; progress is suppressed
  --walk            Force the parallel directory walker
  --mft             Require the NTFS MFT reader (fails instead of falling back);
                    cannot be combined with --walk
  --top N, --top=N  Rows in the largest-children and largest-files lists
                    (default 25, 1-500)
  --                Treat the next argument as the path, even if it starts with -
  -h, --help        Show this help

  Auto mode tries the NTFS MFT on NTFS volumes and falls back to the directory walker
  when it is unavailable (for example without elevation), recording why in the output.
  The CLI never asks for elevation itself.

EXIT CODES
  0 success · 1 scan failed · 2 invalid usage

EXAMPLES
  mftree scan D:\ --mft --top 10
  mftree scan C:\Users --walk
  mftree scan --json --top 5
"#;

const DRIVES_HELP: &str = r#"List mounted drives with free and used space.

USAGE
  mftree drives [options]

OPTIONS
  --json      Print a JSON array on stdout
  -h, --help  Show this help
"#;

/// Intercept CLI subcommands. Returns Some(exit_code) when the process should exit, or None
/// when the GUI should start. Rune's own flags (--snap, --scene, ...) fall through, while
/// unknown commands and options are usage errors instead of accidentally opening the app.
pub fn maybe_run() -> Option<i32> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let first = args.first().map(String::as_str)?;
    match first {
        "gui" => None,
        "scan" => Some(run_scan(&args[1..])),
        "drives" => Some(run_drives(&args[1..])),
        "help" | "--help" | "-h" => Some(run_help(&args[1..])),
        "version" | "--version" | "-V" => Some(run_version(&args[1..])),
        flag if is_gui_flag(flag) => None,
        arg if arg.starts_with('-') => {
            eprintln!("mftree: unknown option: {arg}\nTry: mftree --help");
            Some(EXIT_USAGE)
        }
        command => {
            eprintln!("mftree: unknown command: {command}\nTry: mftree --help");
            Some(EXIT_USAGE)
        }
    }
}

/// Flags that belong to the desktop app (MFTree's own launch flags and Rune's tooling flags).
fn is_gui_flag(arg: &str) -> bool {
    const GUI_FLAGS: &[&str] = &[
        "--no-elevate",
        "--elevated",
        "--snap",
        "--scene",
        "--size",
        "--theme",
        "--tree",
        "--script",
        "--list-scenes",
        "--list-windows",
        "--list-stories",
        "--trace",
        "--playground",
        "--video",
        "--strip",
        "--bench",
        "--headless",
        "--frame-profile",
        "--keys",
        "--pointer",
        "--window",
    ];
    let name = arg.split_once('=').map_or(arg, |(name, _)| name);
    GUI_FLAGS.contains(&name)
}

fn run_version(args: &[String]) -> i32 {
    if let Some(extra) = args.first() {
        eprintln!("mftree version: unexpected argument: {extra}\nTry: mftree --help");
        return EXIT_USAGE;
    }
    println!("mftree {}", env!("CARGO_PKG_VERSION"));
    EXIT_OK
}

fn run_help(args: &[String]) -> i32 {
    let mut iter = args.iter().map(String::as_str);
    let topic = iter.next();
    if let Some(extra) = iter.next() {
        eprintln!("mftree help: unexpected argument: {extra}\nTry: mftree --help");
        return EXIT_USAGE;
    }
    match topic {
        None => println!("{HELP}"),
        Some("scan") => println!("{SCAN_HELP}"),
        Some("drives") => println!("{DRIVES_HELP}"),
        Some(other) => {
            eprintln!("mftree help: unknown topic: {other}\nTry: mftree --help");
            return EXIT_USAGE;
        }
    }
    EXIT_OK
}

#[derive(Debug, PartialEq)]
struct ScanArgs {
    path: String,
    json: bool,
    top: usize,
    engine: EngineChoice,
}

#[derive(Debug, PartialEq)]
enum ScanInvocation {
    Help,
    Run(ScanArgs),
}

fn set_scan_path(slot: &mut Option<String>, arg: &str) -> Result<(), String> {
    if slot.is_some() {
        return Err(format!("unexpected argument: {arg}"));
    }
    *slot = Some(arg.to_string());
    Ok(())
}

fn set_engine(slot: &mut Option<EngineChoice>, engine: EngineChoice) -> Result<(), String> {
    match slot {
        Some(existing) if *existing != engine => Err("--walk and --mft cannot be combined".into()),
        _ => {
            *slot = Some(engine);
            Ok(())
        }
    }
}

fn parse_top(value: &str) -> Result<usize, String> {
    let top = value
        .parse::<usize>()
        .map_err(|_| format!("invalid --top value: {value} (expected 1-{TOP_MAX})"))?;
    if !(1..=TOP_MAX).contains(&top) {
        return Err(format!("--top must be between 1 and {TOP_MAX} (got {top})"));
    }
    Ok(top)
}

fn parse_scan_args(args: &[String]) -> Result<ScanInvocation, String> {
    let mut path: Option<String> = None;
    let mut json_out = false;
    let mut top = TOP_DEFAULT;
    let mut engine: Option<EngineChoice> = None;
    let mut positional_only = false;
    let mut i = 0usize;
    while i < args.len() {
        let arg = &args[i];
        if positional_only {
            set_scan_path(&mut path, arg)?;
        } else if let Some(value) = arg.strip_prefix("--top=") {
            top = parse_top(value)?;
        } else {
            match arg.as_str() {
                "--" => positional_only = true,
                "--json" => json_out = true,
                "--walk" => set_engine(&mut engine, EngineChoice::Walk)?,
                "--mft" => set_engine(&mut engine, EngineChoice::Mft)?,
                "--top" => {
                    i += 1;
                    let Some(value) = args.get(i) else {
                        return Err(format!("--top needs a value (1-{TOP_MAX})"));
                    };
                    top = parse_top(value)?;
                }
                "-h" | "--help" => return Ok(ScanInvocation::Help),
                _ if arg.starts_with('-') => return Err(format!("unknown option: {arg}")),
                _ => set_scan_path(&mut path, arg)?,
            }
        }
        i += 1;
    }
    let path = normalize_scan_path(&path.unwrap_or_else(default_scan_path));
    Ok(ScanInvocation::Run(ScanArgs {
        path,
        json: json_out,
        top,
        engine: engine.unwrap_or(EngineChoice::Auto),
    }))
}

/// Prints progress to stderr: live redraws on a terminal, one line per phase when redirected.
/// Output is suppressed entirely for --json and for scans that finish in under 150 ms.
struct ProgressPrinter {
    json: bool,
    tty: bool,
    started: Instant,
    state: Mutex<ProgressState>,
}

#[derive(Default)]
struct ProgressState {
    last_phase: Option<&'static str>,
    last_emit_ms: u64,
    line_len: usize,
}

impl ProgressPrinter {
    fn new(json: bool) -> Self {
        Self {
            json,
            tty: std::io::stderr().is_terminal(),
            started: Instant::now(),
            state: Mutex::new(ProgressState::default()),
        }
    }

    fn emit(&self, progress: ScanProgress) {
        if self.json {
            return;
        }
        let elapsed_ms = self.started.elapsed().as_millis() as u64;
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if elapsed_ms < PROGRESS_DELAY_MS {
            return;
        }
        let phase_changed = state.last_phase != Some(progress.phase);
        if self.tty {
            if !phase_changed
                && elapsed_ms.saturating_sub(state.last_emit_ms) < PROGRESS_INTERVAL_MS
            {
                return;
            }
            state.last_phase = Some(progress.phase);
            state.last_emit_ms = elapsed_ms;
            let line = format!("  {}  {}", progress.phase, progress.detail);
            let len = line.chars().count();
            let pad = state.line_len.saturating_sub(len);
            let mut err = std::io::stderr().lock();
            let _ = write!(err, "\r{line}{}", " ".repeat(pad));
            let _ = err.flush();
            state.line_len = len;
        } else {
            if !phase_changed {
                return;
            }
            state.last_phase = Some(progress.phase);
            eprintln!("  {}  {}", progress.phase, progress.detail);
        }
    }

    /// Clear the live progress line (terminal only) before the final report is printed.
    fn finish(&self) {
        if self.json || !self.tty {
            return;
        }
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.line_len > 0 {
            let mut err = std::io::stderr().lock();
            let _ = write!(err, "\r{}\r", " ".repeat(state.line_len));
            let _ = err.flush();
            state.line_len = 0;
        }
    }
}

fn run_scan(args: &[String]) -> i32 {
    let opts = match parse_scan_args(args) {
        Ok(ScanInvocation::Help) => {
            println!("{SCAN_HELP}");
            return EXIT_OK;
        }
        Ok(ScanInvocation::Run(opts)) => opts,
        Err(message) => {
            eprintln!("mftree scan: {message}\nTry: mftree scan --help");
            return EXIT_USAGE;
        }
    };
    let path = opts.path;
    let progress = ProgressPrinter::new(opts.json);
    let options = ScanOptions {
        engine: opts.engine,
    };
    let on_progress = |p: ScanProgress| progress.emit(p);
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        scan_path(&path, &options, &on_progress)
    }));
    progress.finish();
    let result = match outcome {
        Ok(Ok(result)) => result,
        Ok(Err(message)) => {
            if opts.json {
                println!("{}", json!({"ok": false, "path": path, "error": message}));
            } else {
                eprintln!("Scan failed for {path}: {message}");
                if opts.engine == EngineChoice::Mft
                    && message.to_ascii_lowercase().contains("administrator")
                {
                    eprintln!(
                        "Hint: --mft needs an elevated terminal; drop --mft or use --walk for an unelevated scan."
                    );
                }
            }
            return EXIT_SCAN_FAILED;
        }
        Err(_) => {
            if opts.json {
                println!(
                    "{}",
                    json!({"ok": false, "path": path, "error": "scanner panicked"})
                );
            } else {
                eprintln!("Scan failed for {path}: internal scanner error");
            }
            return EXIT_SCAN_FAILED;
        }
    };
    if opts.json {
        println!("{}", scan_json(&result, opts.top as u64));
    } else {
        print_scan_text(&result, opts.top as u64);
    }
    EXIT_OK
}

fn scope_node(result: &ScanResult) -> &crate::scanner::Node {
    &result.nodes[result.scope as usize]
}

/// Percentage of a scope total, rounded to two decimals for JSON stability.
fn share_of_scope(part: u64, total: u64) -> f64 {
    if total == 0 {
        0.0
    } else {
        (part as f64 * 10_000.0 / total as f64).round() / 100.0
    }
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
                "share_of_scope_pct": share_of_scope(n.allocated, node.allocated),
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
                "share_of_scope_pct": share_of_scope(n.allocated, node.allocated),
            })
        })
        .collect();
    json!({
        "ok": true,
        "engine": match m.engine { Engine::NtfsMft => "ntfs_mft", Engine::DirectoryWalk => "directory_walk" },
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
    let meta = &result.meta;
    let node = scope_node(result);
    let scope_path = result.path_string(result.scope);
    let top_n = top as usize;

    println!("{scope_path}");
    let engine = match meta.engine {
        Engine::NtfsMft => format!(
            "NTFS MFT ({} read, {} total)",
            format_elapsed(meta.scan_ms),
            format_elapsed(meta.elapsed_ms)
        ),
        Engine::DirectoryWalk => format!("Directory walk ({})", format_elapsed(meta.elapsed_ms)),
    };
    println!("Engine:    {engine}");
    if meta.engine == Engine::NtfsMft {
        println!(
            "Records:   {} MFT records, {} live, {} corrupt",
            format_count(meta.records_total),
            format_count(meta.records_live),
            format_count(meta.records_corrupt)
        );
    }
    println!(
        "Size:      {} allocated ({}) · {} logical",
        human_bytes(node.allocated),
        if meta.allocated_is_estimate {
            "cluster estimate"
        } else {
            "on disk"
        },
        human_bytes(node.logical)
    );
    println!(
        "Contents:  {} files · {} folders",
        format_count(node.files as u64),
        format_count(node.subfolders() as u64)
    );
    if meta.total_bytes > 0 {
        println!(
            "Volume:    {} total, {} free ({} used)",
            human_bytes(meta.total_bytes),
            human_bytes(meta.free_bytes),
            format_pct(
                meta.total_bytes.saturating_sub(meta.free_bytes),
                meta.total_bytes
            )
        );
    }
    if let Some(note) = &meta.engine_note {
        println!("Note:      {note}");
    }
    if meta.error_count > 0 {
        println!(
            "Errors:    {} ({} shown)",
            format_count(meta.error_count),
            meta.errors.len()
        );
        for e in meta.errors.iter().take(3) {
            println!("           {e}");
        }
    }

    let children = result.children_of(result.scope);
    println!();
    println!("Largest children");
    if children.is_empty() {
        println!("  (empty)");
    } else {
        let shown = children.len().min(top_n);
        let rows: Vec<ChildRow> = children[..shown]
            .iter()
            .map(|&id| {
                let n = &result.nodes[id as usize];
                let items = if n.is_dir {
                    let mut items = format!(
                        "{} {}",
                        format_count(n.files as u64),
                        if n.files == 1 { "file" } else { "files" }
                    );
                    let subfolders = n.subfolders();
                    if subfolders > 0 {
                        items = format!(
                            "{items}, {} {}",
                            format_count(subfolders as u64),
                            if subfolders == 1 { "folder" } else { "folders" }
                        );
                    }
                    items
                } else {
                    "file".to_string()
                };
                ChildRow {
                    size: human_bytes(n.allocated),
                    share: format_pct(n.allocated, node.allocated),
                    items,
                    name: format!("{}{}", n.name, if n.is_dir { "\\" } else { "" }),
                }
            })
            .collect();
        let ws = rows
            .iter()
            .map(|r| r.size.len())
            .max()
            .unwrap_or(0)
            .max("SIZE".len());
        let wsh = rows
            .iter()
            .map(|r| r.share.len())
            .max()
            .unwrap_or(0)
            .max("SHARE".len());
        let wi = rows
            .iter()
            .map(|r| r.items.len())
            .max()
            .unwrap_or(0)
            .max("ITEMS".len());
        println!(
            "  {:>ws$}  {:>wsh$}  {:<wi$}  NAME",
            "SIZE",
            "SHARE",
            "ITEMS",
            ws = ws,
            wsh = wsh,
            wi = wi
        );
        for row in &rows {
            println!(
                "  {size:>ws$}  {share:>wsh$}  {items:<wi$}  {name}",
                size = row.size,
                share = row.share,
                items = row.items,
                name = row.name,
                ws = ws,
                wsh = wsh,
                wi = wi
            );
        }
        if shown < children.len() {
            println!(
                "  ... and {} more",
                format_count((children.len() - shown) as u64)
            );
        }
    }

    println!();
    println!("Largest files");
    let shown_files = result.top_files.len().min(top_n);
    if shown_files == 0 {
        println!("  (no files)");
    } else {
        let rows: Vec<FileRow<'_>> = result
            .top_files
            .iter()
            .take(shown_files)
            .map(|file| {
                let n = &result.nodes[file.node as usize];
                FileRow {
                    size: human_bytes(n.allocated),
                    share: format_pct(n.allocated, node.allocated),
                    path: file.path.as_ref(),
                }
            })
            .collect();
        let ws = rows
            .iter()
            .map(|r| r.size.len())
            .max()
            .unwrap_or(0)
            .max("SIZE".len());
        let wsh = rows
            .iter()
            .map(|r| r.share.len())
            .max()
            .unwrap_or(0)
            .max("SHARE".len());
        println!(
            "  {:>ws$}  {:>wsh$}  PATH",
            "SIZE",
            "SHARE",
            ws = ws,
            wsh = wsh
        );
        for row in &rows {
            println!(
                "  {size:>ws$}  {share:>wsh$}  {path}",
                size = row.size,
                share = row.share,
                path = row.path,
                ws = ws,
                wsh = wsh
            );
        }
        let remaining = (node.files as usize).saturating_sub(shown_files);
        if remaining > 0 {
            println!("  ... and {} more", format_count(remaining as u64));
        }
    }
}

struct ChildRow {
    size: String,
    share: String,
    items: String,
    name: String,
}

struct FileRow<'a> {
    size: String,
    share: String,
    path: &'a str,
}

struct DriveRow {
    name: String,
    fs: String,
    label: String,
    free: String,
    total: String,
    used: String,
    root: String,
}

fn drive_json(d: &DriveInfo) -> Value {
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
}

fn run_drives(args: &[String]) -> i32 {
    let mut json_out = false;
    for arg in args {
        match arg.as_str() {
            "--json" => json_out = true,
            "-h" | "--help" => {
                println!("{DRIVES_HELP}");
                return EXIT_OK;
            }
            _ if arg.starts_with('-') => {
                eprintln!("mftree drives: unknown option: {arg}\nTry: mftree drives --help");
                return EXIT_USAGE;
            }
            _ => {
                eprintln!("mftree drives: unexpected argument: {arg}\nTry: mftree drives --help");
                return EXIT_USAGE;
            }
        }
    }
    let drives = list_drives();
    if json_out {
        let items: Vec<Value> = drives.iter().map(drive_json).collect();
        println!(
            "{}",
            serde_json::to_string(&items).unwrap_or_else(|_| "[]".into())
        );
        return EXIT_OK;
    }
    if drives.is_empty() {
        println!("No mounted drives found.");
        return EXIT_OK;
    }
    let rows: Vec<DriveRow> = drives
        .iter()
        .map(|d| DriveRow {
            name: d.name.clone(),
            fs: d.file_system.clone(),
            label: if d.label.is_empty() {
                "-".to_string()
            } else {
                d.label.clone()
            },
            free: human_bytes(d.free_bytes),
            total: human_bytes(d.total_bytes),
            used: format_pct(d.used_bytes(), d.total_bytes),
            root: if d.removable {
                format!("{} (removable)", d.root)
            } else {
                d.root.clone()
            },
        })
        .collect();
    let wn = rows
        .iter()
        .map(|r| r.name.len())
        .max()
        .unwrap_or(0)
        .max("DRIVE".len());
    let wf = rows
        .iter()
        .map(|r| r.fs.len())
        .max()
        .unwrap_or(0)
        .max("FS".len());
    let wl = rows
        .iter()
        .map(|r| r.label.len())
        .max()
        .unwrap_or(0)
        .max("LABEL".len());
    let wfree = rows
        .iter()
        .map(|r| r.free.len())
        .max()
        .unwrap_or(0)
        .max("FREE".len());
    let wtotal = rows
        .iter()
        .map(|r| r.total.len())
        .max()
        .unwrap_or(0)
        .max("TOTAL".len());
    let wused = rows
        .iter()
        .map(|r| r.used.len())
        .max()
        .unwrap_or(0)
        .max("USED".len());
    let print_row = |row: &DriveRow| {
        println!(
            "{name:<wn$}  {fs:<wf$}  {label:<wl$}  {free:>wfree$}  {total:>wtotal$}  {used:>wused$}  {root}",
            name = row.name,
            fs = row.fs,
            label = row.label,
            free = row.free,
            total = row.total,
            used = row.used,
            root = row.root,
            wn = wn,
            wf = wf,
            wl = wl,
            wfree = wfree,
            wtotal = wtotal,
            wused = wused
        );
    };
    let header = DriveRow {
        name: "DRIVE".to_string(),
        fs: "FS".to_string(),
        label: "LABEL".to_string(),
        free: "FREE".to_string(),
        total: "TOTAL".to_string(),
        used: "USED".to_string(),
        root: "ROOT".to_string(),
    };
    print_row(&header);
    for row in &rows {
        print_row(row);
    }
    EXIT_OK
}

/// Exposed for tests so JSON output stays shaped as documented.
pub fn scan_summary_json(result: &ScanResult) -> Value {
    scan_json(result, TOP_DEFAULT as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<ScanInvocation, String> {
        let owned: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        parse_scan_args(&owned)
    }

    fn run_args(args: &[&str]) -> ScanArgs {
        match parse(args) {
            Ok(ScanInvocation::Run(opts)) => opts,
            other => panic!("expected a scan invocation, got {other:?}"),
        }
    }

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
        assert!(v["top_dirs"][0]["share_of_scope_pct"].is_number());
        assert!(v["top_files"][0]["share_of_scope_pct"].is_number());
    }

    #[test]
    fn scan_parser_accepts_options_in_any_order() {
        let opts = run_args(&["D:\\", "--json", "--walk", "--top", "10"]);
        assert_eq!(opts.path, "D:\\");
        assert!(opts.json);
        assert_eq!(opts.top, 10);
        assert_eq!(opts.engine, EngineChoice::Walk);
    }

    #[test]
    fn scan_parser_supports_top_equals_and_double_dash() {
        let opts = run_args(&["--top=5", "--mft", "--", "--odd-name"]);
        assert_eq!(opts.top, 5);
        assert_eq!(opts.engine, EngineChoice::Mft);
        assert!(opts.path.ends_with("--odd-name"));
        let defaults = run_args(&[]);
        assert!(!defaults.json);
        assert_eq!(defaults.top, TOP_DEFAULT);
        assert_eq!(defaults.engine, EngineChoice::Auto);
        assert!(!defaults.path.is_empty());
    }

    #[test]
    fn scan_parser_rejects_conflicts_and_bad_values() {
        assert!(parse(&["--nope"]).is_err());
        assert!(parse(&["-x"]).is_err());
        assert!(parse(&["--walk", "--mft"]).is_err());
        assert!(parse(&["--top", "0"]).is_err());
        assert!(parse(&["--top=501"]).is_err());
        assert!(parse(&["--top", "abc"]).is_err());
        assert!(parse(&["--top"]).is_err());
        assert!(parse(&["a", "b"]).is_err());
    }

    #[test]
    fn scan_parser_reports_help_and_respects_double_dash() {
        assert_eq!(parse(&["--help"]), Ok(ScanInvocation::Help));
        assert_eq!(parse(&["path", "-h"]), Ok(ScanInvocation::Help));
        let after_dash = parse(&["--", "--help"]).unwrap();
        assert!(matches!(after_dash, ScanInvocation::Run(_)));
    }

    #[test]
    fn gui_flags_are_recognised_and_typos_are_not() {
        assert!(is_gui_flag("--no-elevate"));
        assert!(is_gui_flag("--snap"));
        assert!(is_gui_flag("--snap=out.png"));
        assert!(is_gui_flag("--scene=demo"));
        assert!(!is_gui_flag("--jsno"));
        assert!(!is_gui_flag("--top=5"));
    }

    #[test]
    fn share_of_scope_rounds_to_two_decimals() {
        assert_eq!(share_of_scope(1, 3), 33.33);
        assert_eq!(share_of_scope(0, 0), 0.0);
        assert_eq!(share_of_scope(50, 200), 25.0);
    }
}
