//! Command-line interface for scripting, agents and benchmarking.
//!   mftree scan [path] [--json] [--walk|--mft] [--top N]
//!   mftree ls [path] / top [path] / search <query> [path] / tree [path]
//!   mftree drives [--json]
//!   mftree delete <path> | open <path> | reveal <path>
//!   mftree help [command|agent] | mftree version [--json]
//! Bare mftree, mftree gui, or Rune tooling flags launch the GUI.

mod actions;
mod query;

use std::io::{IsTerminal, Write};
use std::sync::Mutex;
use std::time::Instant;

use serde_json::{Value, json};

use crate::format::{
    FileCategory, classify_file, format_count, format_elapsed, format_pct, human_bytes,
};
use crate::scanner::{
    DriveInfo, Engine, EngineChoice, Metric, Node, ScanOptions, ScanProgress, ScanResult,
    default_scan_path, list_drives, normalize_scan_path, scan_path,
};

pub(crate) const EXIT_OK: i32 = 0;
pub(crate) const EXIT_FAILED: i32 = 1;
pub(crate) const EXIT_USAGE: i32 = 2;

const TOP_DEFAULT: usize = 25;
const TOP_MAX: usize = 500;
/// Progress stays quiet for the first 150 ms so fast scans do not flash a line.
const PROGRESS_DELAY_MS: u64 = 150;
/// Minimum interval between live terminal progress redraws.
const PROGRESS_INTERVAL_MS: u64 = 60;

const HELP: &str = r#"MFTree — fast NTFS storage analyser (desktop app + agent-ready CLI)

USAGE
  mftree [gui options]              Open the desktop app (asks for elevation once)
  mftree scan [path] [options]      Summarise a drive or folder
  mftree ls [path] [options]        List a folder's children, largest first
  mftree top [path] [options]       Largest files under a path
  mftree search <query> [path]      Find files and folders by name or path
  mftree tree [path] [options]      Show a bounded folder hierarchy
  mftree drives [--json]            List mounted drives
  mftree delete <path> [options]    Recycle or permanently delete a path
  mftree open <path>                Open a file or folder in its default app
  mftree reveal <path>              Show a file or folder in Explorer
  mftree help [command|agent]       Show help for a command, or the agent guide
  mftree version [--json]           Print the version

AGENT QUICK START
  Add --json to any command for exactly one JSON object on stdout, including
  failures (ok:false with error.code, error.message and an optional error.hint).
  Lists are bounded by --limit / --top and report total_* plus truncated.
  Run "mftree help agent" for the full agent contract and recipes.

SCAN OPTIONS (scan, ls, top, search, tree)
  --json            Machine-readable output on stdout; progress is suppressed
  --walk            Force the parallel directory walker
  --mft             Require the NTFS MFT reader (fails instead of falling back)
  -h, --help        Show help for the command

  The MFT reader needs an elevated terminal; Auto mode falls back to the walker
  and records why in engine_note. The CLI never asks for elevation itself.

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
  0 success · 1 operation failed · 2 invalid usage

EXAMPLES
  mftree scan D:\ --mft --top 10
  mftree ls C:\Users --walk --json --limit 20
  mftree search node_modules D:\ --json
  mftree help agent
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

OUTPUT
  Text: scope header, aligned Largest children (SIZE SHARE ITEMS NAME) and
  Largest files (SIZE SHARE PATH) tables, with ... and N more footers.
  JSON: ok, engine, volume, scope, timings, record counters, mft_read_bytes,
  engine_note, errors, top_dirs, top_files (entries carry category and
  share_of_scope_pct) and categories (allocated/logical/files per file category).

EXIT CODES
  0 success · 1 scan failed · 2 invalid usage

EXAMPLES
  mftree scan D:\ --mft --top 10
  mftree scan C:\Users --walk
  mftree scan --json --top 5
"#;

const AGENT_HELP: &str = r#"MFTree agent guide

CONTRACT
  * Every command is non-interactive. Nothing waits on stdin.
  * With --json, stdout carries exactly one JSON object and progress is
    suppressed. Diagnostics go to stderr in text mode only.
  * Success: {"ok": true, ...}. Failure: {"ok": false, "command": "...",
    "error": {"code": "...", "message": "...", "hint": "..."}} (hint optional).
  * Exit codes: 0 success, 1 operation failed, 2 invalid usage (including a
    delete without --yes).
  * Byte counts are raw integers (allocated, logical, size). Lists are bounded
    by --limit/--top and report total_* plus returned and truncated, so nothing
    is silently cut. All scan-based commands accept --json, --walk and --mft.
  * Auto engine tries the NTFS MFT on NTFS volumes and falls back to the
    directory walker (engine_note says why). Reading the MFT needs an elevated
    terminal: run through gsudo (gsudo mftree ...) or pass --walk.

COMMANDS
  scan   [path]                Overview: totals, top children, top files, categories
  ls     [path]                Direct children ranked by size/name/items (--dirs --files)
  top    [path]                Largest files with filters (--category --ext --min-size --max-size)
  search <query> [path]        Name/path substring search ranked by size (--in name|path)
  tree   [path]                Nested hierarchy bounded by --depth and --limit
  drives                       Mounted drives with free/used bytes
  delete <path> --yes          Recycle (default) or --permanent delete; preview with --dry-run
  open   <path>                Open a file or folder in its default app
  reveal <path>                Show an item in Explorer
  help   [command|agent]       Help text (this page: mftree help agent)

COMMON OPTIONS
  --json                       One JSON object on stdout (all commands)
  --walk | --mft               Scanner choice (scan, ls, top, search, tree)
  --metric allocated|logical   Ranking metric for ls/top/search/tree (default allocated)
  --limit N, --limit=N         Row cap (ls/top/search default 25; tree per folder 10)
  --category video,archive     Filter by category slug (top/search; repeatable)
  --ext mkv,mp4                Filter by extension (top/search; repeatable, no dot needed)
  --min-size 100MB --max-size 2GB   Size filter using the active metric (top/search)
  --dirs | --files             Restrict ls/search to folders or files
  --                           End of options; following arguments are paths/queries

SAFE WORKFLOW
  1. mftree scan D:\ --json --top 5
  2. mftree ls "D:\Games" --json --limit 10
  3. mftree top "D:\Games" --json --limit 10 --category video
  4. mftree search node_modules D:\ --json --in name --limit 10
  5. mftree tree "D:\Games" --json --depth 2 --limit 5
  6. mftree delete "D:\Games\old-build" --dry-run --json
     mftree delete "D:\Games\old-build" --recycle --yes --json

  delete never prompts: it refuses without --yes (exit 2, code
  confirmation_required) and always refuses drive roots (code unsafe_target).
  Paths of 260+ characters cannot use the Recycle Bin; use --permanent.

CATEGORIES
  folder, video, image, audio, archive, code, document, executable, database,
  font, disk_image, other
"#;

const DRIVES_HELP: &str = r#"List mounted drives with free and used space.

USAGE
  mftree drives [options]

OPTIONS
  --json      Print one JSON object: {"ok": true, "drives": [...]} on stdout
  -h, --help  Show this help
"#;

/// Intercept CLI subcommands. Returns Some(exit_code) when the process should exit, or None
/// when the GUI should start. Rune's own flags (--snap, --scene, ...) fall through, while
/// unknown commands and options are usage errors instead of accidentally opening the app.
pub fn maybe_run() -> Option<i32> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let first = args.first().map(String::as_str)?;
    let rest = &args[1..];
    match first {
        "gui" => None,
        "scan" => Some(run_scan(rest)),
        "ls" => Some(query::run_ls(rest)),
        "top" => Some(query::run_top(rest)),
        "search" | "find" => Some(query::run_search(rest)),
        "tree" => Some(query::run_tree(rest)),
        "drives" => Some(run_drives(rest)),
        "delete" | "rm" => Some(actions::run_delete(rest)),
        "open" => Some(actions::run_open(rest)),
        "reveal" => Some(actions::run_reveal(rest)),
        "help" | "--help" | "-h" => Some(run_help(rest)),
        "version" | "--version" | "-V" => Some(run_version(rest)),
        flag if is_gui_flag(flag) => None,
        arg if arg.starts_with('-') => Some(top_level_usage_error(
            &format!("unknown option: {arg}"),
            &args,
        )),
        command => Some(top_level_usage_error(
            &format!("unknown command: {command}"),
            &args,
        )),
    }
}

fn top_level_usage_error(message: &str, args: &[String]) -> i32 {
    if wants_json(args) {
        println!(
            "{}",
            error_json(
                "mftree",
                "usage",
                message,
                Some("Run mftree --help for usage."),
                Value::Null
            )
        );
    } else {
        eprintln!("mftree: {message}\nTry: mftree --help");
    }
    EXIT_USAGE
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
    let json_mode = wants_json(args);
    let mut json_out = false;
    for arg in args {
        match arg.as_str() {
            "--json" => json_out = true,
            "-h" | "--help" => {
                println!("USAGE: mftree version [--json]");
                return EXIT_OK;
            }
            other => {
                return usage_error(
                    "version",
                    json_mode,
                    &format!("unexpected argument: {other}"),
                    "mftree version [--json]",
                );
            }
        }
    }
    if json_out {
        println!(
            "{}",
            json!({"ok": true, "command": "version", "name": "mftree", "version": env!("CARGO_PKG_VERSION")})
        );
    } else {
        println!("mftree {}", env!("CARGO_PKG_VERSION"));
    }
    EXIT_OK
}

fn run_help(args: &[String]) -> i32 {
    let json_mode = wants_json(args);
    let mut iter = args.iter().map(String::as_str);
    let topic = iter.next();
    if let Some(extra) = iter.next() {
        return usage_error(
            "help",
            json_mode,
            &format!("unexpected argument: {extra}"),
            "mftree help [command]",
        );
    }
    match topic {
        None | Some("mftree") => println!("{HELP}"),
        Some("scan") => println!("{SCAN_HELP}"),
        Some("drives") => println!("{DRIVES_HELP}"),
        Some("ls") => println!("{}", query::LS_HELP),
        Some("top") => println!("{}", query::TOP_HELP),
        Some("search") | Some("find") => println!("{}", query::SEARCH_HELP),
        Some("tree") => println!("{}", query::TREE_HELP),
        Some("delete") | Some("rm") => println!("{}", actions::DELETE_HELP),
        Some("open") => println!("{}", actions::OPEN_HELP),
        Some("reveal") => println!("{}", actions::REVEAL_HELP),
        Some("agent") => println!("{AGENT_HELP}"),
        Some(other) => {
            return usage_error(
                "help",
                json_mode,
                &format!("unknown help topic: {other}"),
                "mftree help",
            );
        }
    }
    EXIT_OK
}

// ---------------------------------------------------------------------------
// Shared argument helpers
// ---------------------------------------------------------------------------

pub(crate) enum Invocation<T> {
    Help,
    Run(T),
}

/// Split --flag=value into its name and inline value; other arguments keep a None value.
pub(crate) fn flag_parts(arg: &str) -> (&str, Option<&str>) {
    if arg.starts_with("--")
        && let Some((name, value)) = arg.split_once('=')
    {
        return (name, Some(value));
    }
    (arg, None)
}

/// Value of an option, either inline (--flag=value) or the next argument.
pub(crate) fn flag_value(
    args: &[String],
    index: &mut usize,
    inline: Option<&str>,
    flag: &str,
) -> Result<String, String> {
    if let Some(value) = inline {
        return Ok(value.to_string());
    }
    *index += 1;
    args.get(*index)
        .cloned()
        .ok_or_else(|| format!("{flag} needs a value"))
}

pub(crate) fn reject_inline(flag: &str, inline: Option<&str>) -> Result<(), String> {
    if inline.is_some() {
        Err(format!("{flag} does not take a value"))
    } else {
        Ok(())
    }
}

pub(crate) fn parse_bounded(
    value: &str,
    flag: &str,
    min: usize,
    max: usize,
) -> Result<usize, String> {
    let n = value
        .parse::<usize>()
        .map_err(|_| format!("invalid {flag} value: {value} (expected {min}-{max})"))?;
    if !(min..=max).contains(&n) {
        return Err(format!("{flag} must be between {min} and {max} (got {n})"));
    }
    Ok(n)
}

pub(crate) fn set_engine(
    slot: &mut Option<EngineChoice>,
    engine: EngineChoice,
) -> Result<(), String> {
    match slot {
        Some(existing) if *existing != engine => Err("--walk and --mft cannot be combined".into()),
        _ => {
            *slot = Some(engine);
            Ok(())
        }
    }
}

pub(crate) fn set_optional_path(slot: &mut Option<String>, arg: &str) -> Result<(), String> {
    if slot.is_some() {
        return Err(format!("unexpected argument: {arg}"));
    }
    *slot = Some(arg.to_string());
    Ok(())
}

/// True when --json appears before any -- separator.
pub(crate) fn wants_json(args: &[String]) -> bool {
    args.iter()
        .take_while(|a| a.as_str() != "--")
        .any(|a| a == "--json")
}

// ---------------------------------------------------------------------------
// JSON contract helpers
// ---------------------------------------------------------------------------

pub(crate) fn error_json(
    command: &str,
    code: &str,
    message: &str,
    hint: Option<&str>,
    extra: Value,
) -> Value {
    let mut error = json!({"code": code, "message": message});
    if let Some(hint) = hint {
        error["hint"] = json!(hint);
    }
    let mut object = serde_json::Map::new();
    object.insert("ok".to_string(), json!(false));
    object.insert("command".to_string(), json!(command));
    object.insert("error".to_string(), error);
    if let Value::Object(extra) = extra {
        for (key, value) in extra {
            object.insert(key, value);
        }
    }
    Value::Object(object)
}

pub(crate) fn usage_error(command: &str, json_mode: bool, message: &str, hint: &str) -> i32 {
    if json_mode {
        println!(
            "{}",
            error_json(command, "usage", message, Some(hint), Value::Null)
        );
    } else {
        eprintln!("mftree {command}: {message}\nTry: {hint}");
    }
    EXIT_USAGE
}

/// A runtime failure for a command, reported as JSON or text by CliFailure::report.
pub(crate) struct CliFailure {
    pub command: &'static str,
    pub code: &'static str,
    pub message: String,
    pub hint: Option<String>,
    pub extra: Value,
    pub exit_code: i32,
}

impl CliFailure {
    pub(crate) fn new(
        command: &'static str,
        code: &'static str,
        message: impl Into<String>,
    ) -> Self {
        Self {
            command,
            code,
            message: message.into(),
            hint: None,
            extra: Value::Null,
            exit_code: EXIT_FAILED,
        }
    }

    pub(crate) fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    pub(crate) fn extra(mut self, extra: Value) -> Self {
        self.extra = extra;
        self
    }

    pub(crate) fn with_exit(mut self, exit_code: i32) -> Self {
        self.exit_code = exit_code;
        self
    }

    pub(crate) fn from_scan(command: &'static str, err: ScanError, extra: Value) -> Self {
        Self {
            command,
            code: err.code,
            message: err.message,
            hint: err.hint,
            extra,
            exit_code: EXIT_FAILED,
        }
    }

    pub(crate) fn report(self, json_mode: bool) -> i32 {
        if json_mode {
            println!(
                "{}",
                error_json(
                    self.command,
                    self.code,
                    &self.message,
                    self.hint.as_deref(),
                    self.extra
                )
            );
        } else {
            eprintln!("mftree {}: {}", self.command, self.message);
            if let Some(hint) = &self.hint {
                eprintln!("Hint: {hint}");
            }
        }
        self.exit_code
    }
}

// ---------------------------------------------------------------------------
// Scan execution shared by every scan-based command
// ---------------------------------------------------------------------------

pub(crate) struct ScanError {
    pub code: &'static str,
    pub message: String,
    pub hint: Option<String>,
}

pub(crate) fn engine_slug(engine: Engine) -> &'static str {
    match engine {
        Engine::NtfsMft => "ntfs_mft",
        Engine::DirectoryWalk => "directory_walk",
    }
}

pub(crate) fn metric_slug(metric: Metric) -> &'static str {
    match metric {
        Metric::Allocated => "allocated",
        Metric::Logical => "logical",
    }
}

pub(crate) fn parse_metric(value: &str) -> Result<Metric, String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "allocated" | "alloc" => Ok(Metric::Allocated),
        "logical" | "log" => Ok(Metric::Logical),
        _ => Err(format!(
            "invalid --metric value: {value} (expected allocated or logical)"
        )),
    }
}

pub(crate) fn scope_node(result: &ScanResult) -> &Node {
    &result.nodes[result.scope as usize]
}

/// Percentage of a scope total, rounded to two decimals for JSON stability.
pub(crate) fn share_of_scope(part: u64, total: u64) -> f64 {
    if total == 0 {
        0.0
    } else {
        (part as f64 * 10_000.0 / total as f64).round() / 100.0
    }
}

pub(crate) fn scope_json(result: &ScanResult) -> Value {
    let node = scope_node(result);
    json!({
        "path": result.path_string(result.scope),
        "allocated_bytes": node.allocated,
        "logical_bytes": node.logical,
        "files": node.files,
        "folders": node.subfolders(),
        "allocated_is_estimate": result.meta.allocated_is_estimate,
    })
}

pub(crate) fn items_label(node: &Node) -> String {
    if !node.is_dir {
        return "file".to_string();
    }
    let mut items = format!(
        "{} {}",
        format_count(node.files as u64),
        if node.files == 1 { "file" } else { "files" }
    );
    let subfolders = node.subfolders();
    if subfolders > 0 {
        items = format!(
            "{items}, {} {}",
            format_count(subfolders as u64),
            if subfolders == 1 { "folder" } else { "folders" }
        );
    }
    items
}

/// Aligned plain-text table: two-space indent, two spaces between columns.
pub(crate) fn print_table(headers: &[&str], rows: &[Vec<String>], right_align: &[bool]) {
    let cols = headers.len();
    let char_len = |s: &str| s.chars().count();
    let mut widths: Vec<usize> = headers.iter().map(|h| char_len(h)).collect();
    for row in rows {
        for (i, cell) in row.iter().enumerate().take(cols) {
            widths[i] = widths[i].max(char_len(cell));
        }
    }
    let render = |cells: Vec<String>| -> String {
        let mut line = String::from("  ");
        for i in 0..cols {
            if i > 0 {
                line.push_str("  ");
            }
            let cell = &cells[i];
            let pad = widths[i].saturating_sub(char_len(cell));
            if right_align[i] {
                line.push_str(&" ".repeat(pad));
                line.push_str(cell);
            } else {
                line.push_str(cell);
                if i + 1 < cols {
                    line.push_str(&" ".repeat(pad));
                }
            }
        }
        line
    };
    let header_cells: Vec<String> = headers.iter().map(|h| (*h).to_string()).collect();
    println!("{}", render(header_cells));
    for row in rows {
        println!("{}", render(row.clone()));
    }
}

fn engine_summary_label(meta: &crate::scanner::ScanMeta) -> String {
    match meta.engine {
        Engine::NtfsMft => format!(
            "NTFS MFT ({} read, {} total)",
            format_elapsed(meta.scan_ms),
            format_elapsed(meta.elapsed_ms)
        ),
        Engine::DirectoryWalk => format!("Directory walk ({})", format_elapsed(meta.elapsed_ms)),
    }
}

/// Scope header shared by the scan and ls text reports.
pub(crate) fn print_scope_summary(result: &ScanResult) {
    let meta = &result.meta;
    let node = scope_node(result);
    println!("{}", result.path_string(result.scope));
    println!("Engine:    {}", engine_summary_label(meta));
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
}

pub(crate) fn execute_scan(
    path: &str,
    engine: EngineChoice,
    json_mode: bool,
) -> Result<ScanResult, ScanError> {
    let progress = ProgressPrinter::new(json_mode);
    let options = ScanOptions { engine };
    let on_progress = |p: ScanProgress| progress.emit(p);
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        scan_path(path, &options, &on_progress)
    }));
    progress.finish();
    match outcome {
        Ok(Ok(result)) => Ok(result),
        Ok(Err(message)) => Err(classify_scan_error(engine, message)),
        Err(_) => Err(ScanError {
            code: "scan_failed",
            message: "internal scanner error".to_string(),
            hint: None,
        }),
    }
}

fn classify_scan_error(engine: EngineChoice, message: String) -> ScanError {
    let lower = message.to_ascii_lowercase();
    if engine == EngineChoice::Mft && lower.contains("administrator") {
        return ScanError {
            code: "elevation_required",
            message,
            hint: Some(
                "Run the command from an elevated terminal (for example through gsudo), or drop --mft / pass --walk."
                    .to_string(),
            ),
        };
    }
    let code = if lower.contains("cannot open") || lower.contains("cannot find") {
        "path_not_found"
    } else if lower.contains("is not a directory") {
        "not_a_directory"
    } else {
        "scan_failed"
    };
    ScanError {
        code,
        message,
        hint: None,
    }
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

// ---------------------------------------------------------------------------
// scan
// ---------------------------------------------------------------------------

#[derive(Debug, PartialEq)]
struct ScanArgs {
    path: String,
    json: bool,
    top: usize,
    engine: EngineChoice,
}

fn parse_scan_args(args: &[String]) -> Result<Invocation<ScanArgs>, String> {
    let mut path: Option<String> = None;
    let mut json_out = false;
    let mut top = TOP_DEFAULT;
    let mut engine: Option<EngineChoice> = None;
    let mut positional_only = false;
    let mut i = 0usize;
    while i < args.len() {
        let arg = &args[i];
        if positional_only {
            set_optional_path(&mut path, arg)?;
        } else {
            let (name, inline) = flag_parts(arg);
            match name {
                "--" if inline.is_none() => positional_only = true,
                "--json" => {
                    reject_inline(name, inline)?;
                    json_out = true;
                }
                "--walk" => {
                    reject_inline(name, inline)?;
                    set_engine(&mut engine, EngineChoice::Walk)?;
                }
                "--mft" => {
                    reject_inline(name, inline)?;
                    set_engine(&mut engine, EngineChoice::Mft)?;
                }
                "--top" => {
                    let value = flag_value(args, &mut i, inline, "--top")?;
                    top = parse_bounded(&value, "--top", 1, TOP_MAX)?;
                }
                "-h" | "--help" if inline.is_none() => return Ok(Invocation::Help),
                _ if name.starts_with('-') && name != "-" => {
                    return Err(format!("unknown option: {arg}"));
                }
                _ => set_optional_path(&mut path, arg)?,
            }
        }
        i += 1;
    }
    let path = normalize_scan_path(&path.unwrap_or_else(default_scan_path));
    Ok(Invocation::Run(ScanArgs {
        path,
        json: json_out,
        top,
        engine: engine.unwrap_or(EngineChoice::Auto),
    }))
}

fn run_scan(args: &[String]) -> i32 {
    let json_mode = wants_json(args);
    let parsed = match parse_scan_args(args) {
        Ok(Invocation::Help) => {
            println!("{SCAN_HELP}");
            return EXIT_OK;
        }
        Ok(Invocation::Run(opts)) => opts,
        Err(message) => return usage_error("scan", json_mode, &message, "mftree scan --help"),
    };
    let result = match execute_scan(&parsed.path, parsed.engine, parsed.json) {
        Ok(result) => result,
        Err(err) => {
            if parsed.json {
                println!(
                    "{}",
                    error_json(
                        "scan",
                        err.code,
                        &err.message,
                        err.hint.as_deref(),
                        json!({"path": parsed.path})
                    )
                );
            } else {
                eprintln!("Scan failed for {}: {}", parsed.path, err.message);
                if let Some(hint) = &err.hint {
                    eprintln!("Hint: {hint}");
                }
            }
            return EXIT_FAILED;
        }
    };
    if parsed.json {
        println!("{}", scan_json(&result, parsed.top as u64));
    } else {
        print_scan_text(&result, parsed.top as u64);
    }
    EXIT_OK
}

fn category_breakdown(result: &ScanResult, scope_size: u64) -> Vec<Value> {
    let mut totals: Vec<(u64, u64, u64)> = vec![(0, 0, 0); FileCategory::ALL.len()];
    let mut stack = vec![result.scope];
    while let Some(id) = stack.pop() {
        let node = &result.nodes[id as usize];
        if node.is_dir {
            stack.extend_from_slice(result.children_of(id));
        } else {
            let idx = classify_file(&node.name).palette_index();
            totals[idx].0 = totals[idx].0.saturating_add(node.allocated);
            totals[idx].1 = totals[idx].1.saturating_add(node.logical);
            totals[idx].2 += 1;
        }
    }
    let mut rows: Vec<(FileCategory, u64, u64, u64)> = FileCategory::ALL
        .iter()
        .filter_map(|&cat| {
            let (allocated, logical, files) = totals[cat.palette_index()];
            (files > 0).then_some((cat, allocated, logical, files))
        })
        .collect();
    rows.sort_unstable_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| b.2.cmp(&a.2))
            .then_with(|| a.0.slug().cmp(b.0.slug()))
    });
    rows.into_iter()
        .map(|(cat, allocated, logical, files)| {
            json!({
                "category": cat.slug(),
                "allocated": allocated,
                "logical": logical,
                "files": files,
                "share_of_scope_pct": share_of_scope(allocated, scope_size),
            })
        })
        .collect()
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
            let category = if n.is_dir {
                FileCategory::Folder
            } else {
                classify_file(&n.name)
            };
            json!({
                "name": n.name.as_ref(),
                "is_dir": n.is_dir,
                "path": result.path_string(id),
                "category": category.slug(),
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
                "category": classify_file(&n.name).slug(),
                "allocated": n.allocated,
                "logical": n.logical,
                "share_of_scope_pct": share_of_scope(n.allocated, node.allocated),
            })
        })
        .collect();
    json!({
        "ok": true,
        "engine": engine_slug(m.engine),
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
        "categories": category_breakdown(result, node.allocated),
    })
}

fn print_scan_text(result: &ScanResult, top: u64) {
    let node = scope_node(result);
    let top_n = top as usize;
    print_scope_summary(result);

    let children = result.children_of(result.scope);
    println!();
    println!("Largest children");
    if children.is_empty() {
        println!("  (empty)");
    } else {
        let shown = children.len().min(top_n);
        let rows: Vec<Vec<String>> = children[..shown]
            .iter()
            .map(|&id| {
                let n = &result.nodes[id as usize];
                vec![
                    human_bytes(n.allocated),
                    format_pct(n.allocated, node.allocated),
                    items_label(n),
                    format!("{}{}", n.name, if n.is_dir { "\\" } else { "" }),
                ]
            })
            .collect();
        print_table(
            &["SIZE", "SHARE", "ITEMS", "NAME"],
            &rows,
            &[true, true, false, false],
        );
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
        let rows: Vec<Vec<String>> = result
            .top_files
            .iter()
            .take(shown_files)
            .map(|f| {
                let n = &result.nodes[f.node as usize];
                vec![
                    human_bytes(n.allocated),
                    format_pct(n.allocated, node.allocated),
                    f.path.to_string(),
                ]
            })
            .collect();
        print_table(&["SIZE", "SHARE", "PATH"], &rows, &[true, true, false]);
        let remaining = (node.files as usize).saturating_sub(shown_files);
        if remaining > 0 {
            println!("  ... and {} more", format_count(remaining as u64));
        }
    }
}

// ---------------------------------------------------------------------------
// drives
// ---------------------------------------------------------------------------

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
    let json_mode = wants_json(args);
    let mut json_out = false;
    for arg in args {
        match arg.as_str() {
            "--json" => json_out = true,
            "-h" | "--help" => {
                println!("{DRIVES_HELP}");
                return EXIT_OK;
            }
            _ if arg.starts_with('-') => {
                return usage_error(
                    "drives",
                    json_mode,
                    &format!("unknown option: {arg}"),
                    "mftree drives --help",
                );
            }
            _ => {
                return usage_error(
                    "drives",
                    json_mode,
                    &format!("unexpected argument: {arg}"),
                    "mftree drives --help",
                );
            }
        }
    }
    let drives = list_drives();
    if json_out {
        let items: Vec<Value> = drives.iter().map(drive_json).collect();
        println!(
            "{}",
            json!({"ok": true, "command": "drives", "drives": items})
        );
        return EXIT_OK;
    }
    if drives.is_empty() {
        println!("No mounted drives found.");
        return EXIT_OK;
    }
    let rows: Vec<Vec<String>> = drives
        .iter()
        .map(|d| {
            vec![
                d.name.clone(),
                d.file_system.clone(),
                if d.label.is_empty() {
                    "-".to_string()
                } else {
                    d.label.clone()
                },
                human_bytes(d.free_bytes),
                human_bytes(d.total_bytes),
                format_pct(d.used_bytes(), d.total_bytes),
                if d.removable {
                    format!("{} (removable)", d.root)
                } else {
                    d.root.clone()
                },
            ]
        })
        .collect();
    print_table(
        &["DRIVE", "FS", "LABEL", "FREE", "TOTAL", "USED", "ROOT"],
        &rows,
        &[false, false, false, true, true, true, false],
    );
    EXIT_OK
}

/// Exposed for tests so JSON output stays shaped as documented.
pub fn scan_summary_json(result: &ScanResult) -> Value {
    scan_json(result, TOP_DEFAULT as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Invocation<ScanArgs>, String> {
        let owned: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        parse_scan_args(&owned)
    }

    fn run_args(args: &[&str]) -> ScanArgs {
        match parse(args) {
            Ok(Invocation::Run(opts)) => opts,
            _ => panic!("expected a scan invocation"),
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
        assert!(v["top_dirs"][0]["category"].is_string());
        assert!(v["top_files"][0]["share_of_scope_pct"].is_number());
        assert!(v["top_files"][0]["category"].is_string());
        let categories = v["categories"].as_array().unwrap();
        assert!(!categories.is_empty());
        let total_allocated: u64 = categories
            .iter()
            .map(|c| c["allocated"].as_u64().unwrap())
            .sum();
        assert_eq!(
            total_allocated,
            v["scope"]["allocated_bytes"].as_u64().unwrap()
        );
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
        assert!(parse(&["--json=1"]).is_err());
        assert!(parse(&["a", "b"]).is_err());
    }

    #[test]
    fn scan_parser_reports_help_and_respects_double_dash() {
        assert!(matches!(parse(&["--help"]), Ok(Invocation::Help)));
        assert!(matches!(parse(&["path", "-h"]), Ok(Invocation::Help)));
        assert!(matches!(parse(&["--", "--help"]), Ok(Invocation::Run(_))));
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

    #[test]
    fn argument_helpers_split_and_validate() {
        assert_eq!(flag_parts("--limit=5"), ("--limit", Some("5")));
        assert_eq!(flag_parts("--limit"), ("--limit", None));
        assert_eq!(flag_parts("C:\\a=b"), ("C:\\a=b", None));
        assert_eq!(parse_bounded("10", "--limit", 1, 20), Ok(10));
        assert!(parse_bounded("0", "--limit", 1, 20).is_err());
        assert!(parse_bounded("x", "--limit", 1, 20).is_err());
        assert!(reject_inline("--json", Some("1")).is_err());
        assert!(reject_inline("--json", None).is_ok());
        assert!(wants_json(&["--json".into(), "x".into()]));
        assert!(!wants_json(&["--".into(), "--json".into()]));
        assert!(!wants_json(&["x".into()]));
    }

    #[test]
    fn error_json_has_the_documented_envelope() {
        let v = error_json(
            "ls",
            "path_not_found",
            "gone",
            Some("check the path"),
            json!({"path": "C:\\x"}),
        );
        assert_eq!(v["ok"], false);
        assert_eq!(v["command"], "ls");
        assert_eq!(v["error"]["code"], "path_not_found");
        assert_eq!(v["error"]["message"], "gone");
        assert_eq!(v["error"]["hint"], "check the path");
        assert_eq!(v["path"], "C:\\x");
    }
}
