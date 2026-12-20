//! Scan-based query commands: ls, top, search and tree.

use std::cmp::Ordering;

use serde_json::{Value, json};

use crate::format::{
    FileCategory, classify_file, contains_ignore_case, extension_of, format_count, format_pct,
    human_bytes,
};
use crate::scanner::{
    EngineChoice, Metric, Node, ScanResult, default_scan_path, normalize_scan_path,
};

use super::{
    CliFailure, EXIT_OK, Invocation, ScanError, engine_slug, execute_scan, flag_parts, flag_value,
    items_label, metric_slug, parse_bounded, parse_metric, print_scope_summary, print_table,
    reject_inline, scope_json, scope_node, set_engine, set_optional_path, share_of_scope,
    usage_error, wants_json,
};

pub(crate) const LS_HELP: &str = r#"List the direct children of a folder, largest first.

USAGE
  mftree ls [path] [options]

  Without a path the first NTFS drive is scanned. Output is limited to 25 rows
  by default; use --limit N or --all to see more.

OPTIONS
  --json                      Print one JSON object on stdout
  --walk | --mft              Scanner choice
  --sort size|name|items      Order: largest (default), name A-Z, most items first
  --metric allocated|logical  Size metric for --sort size, SIZE and SHARE (default allocated)
  --limit N, --limit=N        Rows to show (1-10000, default 25)
  --all                       Show every matching child (overrides --limit)
  --dirs | --files            Show only folders or only files
  --                          Treat the next argument as the path, even if it starts with -
  -h, --help                  Show this help

JSON
  ok, command, scope, engine, engine_note, metric, sort, total_children,
  returned, truncated, entries[] with name, path, is_dir, category, allocated,
  logical, size, share_of_scope_pct, files, folders.
"#;

pub(crate) const TOP_HELP: &str = r#"List the largest files under a path.

USAGE
  mftree top [path] [options]

OPTIONS
  --json                      Print one JSON object on stdout
  --walk | --mft              Scanner choice
  --metric allocated|logical  Ranking metric (default allocated)
  --limit N, --limit=N        Files to show (1-1500, default 25)
  --category list             Only these categories (slugs, comma-separated, repeatable)
  --ext list                  Only these extensions (comma-separated, repeatable)
  --min-size SIZE             Minimum size under --metric (e.g. 100MB)
  --max-size SIZE             Maximum size under --metric
  --                          Treat the next argument as the path, even if it starts with -
  -h, --help                  Show this help

  Sizes accept B, KB, MB, GB or TB suffixes (binary units, case-insensitive).

JSON
  ok, command, scope, engine, engine_note, metric, total_files, total_matches,
  returned, truncated, filters, files[] with name, path, category, allocated,
  logical, size, share_of_scope_pct.

EXAMPLE
  mftree top D:\Games --walk --json --limit 10 --category video --min-size 500MB
"#;

pub(crate) const SEARCH_HELP: &str = r#"Find files and folders whose name or path contains a query (case-insensitive).

USAGE
  mftree search <query> [path] [options]      (alias: mftree find)

  Matches under path (default: the first NTFS drive) are ranked by size. Use --
  before a query that starts with -.

OPTIONS
  --json                      Print one JSON object on stdout
  --in name|path              Match the item name (default) or the full path
  --walk | --mft              Scanner choice
  --metric allocated|logical  Ranking metric (default allocated)
  --limit N, --limit=N        Matches to show (1-1500, default 25)
  --dirs | --files            Only folders or only files
  --category list             Only these categories (slugs, comma-separated, repeatable)
  --ext list                  Only these extensions (comma-separated, repeatable)
  --min-size SIZE             Minimum size under --metric (e.g. 100MB)
  --max-size SIZE             Maximum size under --metric
  -h, --help                  Show this help

JSON
  ok, command, query, in, scope, engine, engine_note, metric, total_matches,
  returned, truncated, filters, matches[] (same fields as ls entries).

EXAMPLE
  mftree search node_modules D:\ --walk --json --in name --limit 10
"#;

pub(crate) const TREE_HELP: &str = r#"Show a folder hierarchy of bounded depth and width.

USAGE
  mftree tree [path] [options]

OPTIONS
  --json                      Print one JSON object on stdout
  --walk | --mft              Scanner choice
  --depth N                   Levels below path to expand (0-32, default 2; 0 shows only the root)
  --limit N, --limit=N        Children shown per folder (1-500, default 10)
  --metric allocated|logical  Size metric for ranking and sizes (default allocated)
  -h, --help                  Show this help

  Folders are sorted largest first. Output stops after 20000 nodes to keep
  responses bounded; the JSON and text reports flag when that happens.

JSON
  ok, command, scope, engine, engine_note, metric, depth, limit, budget_exhausted,
  root{name, path, is_dir, category, allocated, logical, size,
  share_of_scope_pct, files, folders, children_total, children_shown, truncated,
  depth_limited, children[]}. File nodes omit the children_* fields.
"#;

const LS_DEFAULT_LIMIT: usize = 25;
const LS_MAX_LIMIT: usize = 10_000;
const TOP_LIMIT_DEFAULT: usize = 25;
const TOP_LIMIT_MAX: usize = 1500;
const SEARCH_LIMIT_DEFAULT: usize = 25;
const SEARCH_LIMIT_MAX: usize = 1500;
const TREE_DEPTH_DEFAULT: usize = 2;
const TREE_DEPTH_MAX: usize = 32;
const TREE_LIMIT_DEFAULT: usize = 10;
const TREE_LIMIT_MAX: usize = 500;
const TREE_NODE_BUDGET: usize = 20_000;

// ---------------------------------------------------------------------------
// Shared parse helpers
// ---------------------------------------------------------------------------

struct CommonBuilder {
    path: Option<String>,
    json: bool,
    engine: Option<EngineChoice>,
}

impl CommonBuilder {
    fn new() -> Self {
        Self {
            path: None,
            json: false,
            engine: None,
        }
    }

    /// Handle --json, --walk and --mft. Returns Ok(true) when the flag was consumed.
    fn flag(&mut self, name: &str, inline: Option<&str>) -> Result<bool, String> {
        match name {
            "--json" => {
                reject_inline(name, inline)?;
                self.json = true;
                Ok(true)
            }
            "--walk" => {
                reject_inline(name, inline)?;
                set_engine(&mut self.engine, EngineChoice::Walk)?;
                Ok(true)
            }
            "--mft" => {
                reject_inline(name, inline)?;
                set_engine(&mut self.engine, EngineChoice::Mft)?;
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    fn finish(self) -> (String, bool, EngineChoice) {
        let path = normalize_scan_path(&self.path.unwrap_or_else(default_scan_path));
        (path, self.json, self.engine.unwrap_or(EngineChoice::Auto))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Dirs,
    Files,
}

impl Kind {
    fn matches(self, node: &Node) -> bool {
        match self {
            Kind::Dirs => node.is_dir,
            Kind::Files => !node.is_dir,
        }
    }
}

fn set_kind(slot: &mut Option<Kind>, kind: Kind) -> Result<(), String> {
    match slot {
        Some(existing) if *existing != kind => Err("--dirs and --files cannot be combined".into()),
        _ => {
            *slot = Some(kind);
            Ok(())
        }
    }
}

/// Shared scan + scope verification for the query commands.
fn scan_scope(
    command: &'static str,
    path: &str,
    engine: EngineChoice,
    json_mode: bool,
) -> Result<ScanResult, CliFailure> {
    let result = execute_scan(path, engine, json_mode)
        .map_err(|err| CliFailure::from_scan(command, err, json!({"path": path})))?;
    ensure_scope(&result, path)
        .map_err(|err| CliFailure::from_scan(command, err, json!({"path": path})))?;
    Ok(result)
}

/// The MFT scanner silently falls back to the volume root when the requested scope path is
/// missing or is not a folder; check that the scan really landed on the requested path.
fn ensure_scope(result: &ScanResult, requested: &str) -> Result<(), ScanError> {
    let actual = result.path_string(result.scope);
    let trim = |s: &str| s.trim_end_matches(['\\', '/']).to_string();
    let a = trim(&actual);
    let b = trim(requested);
    let same = if cfg!(windows) {
        a.eq_ignore_ascii_case(&b)
    } else {
        a == b
    };
    if same {
        Ok(())
    } else {
        Err(ScanError {
            code: "path_not_found",
            message: format!("Not a folder inside the scan: {requested}"),
            hint: Some(
                "Check the path, or run mftree drives to list available drives.".to_string(),
            ),
        })
    }
}

fn cmp_names(a: &str, b: &str) -> Ordering {
    let mut ai = a.bytes();
    let mut bi = b.bytes();
    loop {
        match (ai.next(), bi.next()) {
            (Some(x), Some(y)) => {
                let lx = x.to_ascii_lowercase();
                let ly = y.to_ascii_lowercase();
                if lx != ly {
                    return lx.cmp(&ly);
                }
            }
            (None, None) => return a.cmp(b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
        }
    }
}

fn sort_by_metric(result: &ScanResult, ids: &mut [u32], metric: Metric) {
    ids.sort_unstable_by(|&a, &b| {
        let na = &result.nodes[a as usize];
        let nb = &result.nodes[b as usize];
        nb.size(metric)
            .cmp(&na.size(metric))
            .then_with(|| nb.allocated.cmp(&na.allocated))
            .then_with(|| nb.logical.cmp(&na.logical))
            .then_with(|| cmp_names(&na.name, &nb.name))
    });
}

fn category_of(node: &Node) -> FileCategory {
    if node.is_dir {
        FileCategory::Folder
    } else {
        classify_file(&node.name)
    }
}

fn node_json(
    result: &ScanResult,
    id: u32,
    scope_size: u64,
    metric: Metric,
    with_counts: bool,
) -> Value {
    let n = &result.nodes[id as usize];
    let size = n.size(metric);
    let mut v = json!({
        "name": n.name.as_ref(),
        "path": result.path_string(id),
        "is_dir": n.is_dir,
        "category": category_of(n).slug(),
        "allocated": n.allocated,
        "logical": n.logical,
        "size": size,
        "share_of_scope_pct": share_of_scope(size, scope_size),
    });
    if with_counts {
        v["files"] = json!(n.files);
        v["folders"] = json!(n.subfolders());
    }
    v
}

// ---------------------------------------------------------------------------
// Filters and size parsing
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq)]
struct Filters {
    categories: Vec<FileCategory>,
    extensions: Vec<String>,
    min_size: Option<u64>,
    max_size: Option<u64>,
}

impl Filters {
    fn is_empty(&self) -> bool {
        self.categories.is_empty()
            && self.extensions.is_empty()
            && self.min_size.is_none()
            && self.max_size.is_none()
    }

    fn validate(&self) -> Result<(), String> {
        if let (Some(min), Some(max)) = (self.min_size, self.max_size)
            && min > max
        {
            return Err(format!(
                "--min-size ({min} bytes) cannot exceed --max-size ({max} bytes)"
            ));
        }
        Ok(())
    }

    fn matches(&self, node: &Node, size: u64) -> bool {
        if !self.categories.is_empty() && !self.categories.contains(&category_of(node)) {
            return false;
        }
        if !self.extensions.is_empty() {
            if node.is_dir {
                return false;
            }
            let ext = extension_of(&node.name).to_ascii_lowercase();
            if ext.is_empty() || !self.extensions.iter().any(|e| e == &ext) {
                return false;
            }
        }
        if let Some(min) = self.min_size
            && size < min
        {
            return false;
        }
        if let Some(max) = self.max_size
            && size > max
        {
            return false;
        }
        true
    }

    fn json(&self) -> Value {
        json!({
            "categories": self.categories.iter().map(|c| c.slug()).collect::<Vec<_>>(),
            "extensions": self.extensions.clone(),
            "min_size": self.min_size,
            "max_size": self.max_size,
        })
    }

    fn summary(&self) -> Option<String> {
        let mut parts: Vec<String> = Vec::new();
        if !self.categories.is_empty() {
            let cats: Vec<&str> = self.categories.iter().map(|c| c.slug()).collect();
            parts.push(format!("category={}", cats.join(",")));
        }
        if !self.extensions.is_empty() {
            parts.push(format!("ext={}", self.extensions.join(",")));
        }
        if let Some(min) = self.min_size {
            parts.push(format!("size>={}", human_bytes(min)));
        }
        if let Some(max) = self.max_size {
            parts.push(format!("size<={}", human_bytes(max)));
        }
        (!parts.is_empty()).then(|| parts.join(" · "))
    }
}

fn category_slugs() -> String {
    FileCategory::ALL
        .iter()
        .map(|c| c.slug())
        .collect::<Vec<_>>()
        .join(", ")
}

fn add_categories(list: &mut Vec<FileCategory>, value: &str, flag: &str) -> Result<(), String> {
    let mut added = 0usize;
    for part in value.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let Some(cat) = FileCategory::from_slug(part) else {
            return Err(format!(
                "unknown {flag} value: {part} (valid: {})",
                category_slugs()
            ));
        };
        if !list.contains(&cat) {
            list.push(cat);
        }
        added += 1;
    }
    if added == 0 {
        return Err(format!(
            "{flag} needs a category name (valid: {})",
            category_slugs()
        ));
    }
    Ok(())
}

fn add_extensions(list: &mut Vec<String>, value: &str, flag: &str) -> Result<(), String> {
    let mut added = 0usize;
    for part in value.split(',') {
        let ext = part.trim().trim_start_matches('.').to_ascii_lowercase();
        if ext.is_empty() {
            continue;
        }
        if !list.contains(&ext) {
            list.push(ext);
        }
        added += 1;
    }
    if added == 0 {
        return Err(format!("{flag} needs at least one file extension"));
    }
    Ok(())
}

pub(crate) fn parse_size_bytes(input: &str) -> Result<u64, String> {
    let s = input.trim();
    if s.is_empty() {
        return Err("size cannot be empty".into());
    }
    let split = s
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(s.len());
    let (num, unit) = s.split_at(split);
    if num.is_empty() || num == "." {
        return Err(format!(
            "invalid size: {input} (use bytes or a suffix like KB, MB, GB, TB)"
        ));
    }
    let value: f64 = num.parse().map_err(|_| format!("invalid size: {input}"))?;
    if !value.is_finite() || value < 0.0 {
        return Err(format!("invalid size: {input}"));
    }
    let multiplier: u64 = match unit.trim().to_ascii_lowercase().as_str() {
        "" | "b" | "byte" | "bytes" => 1,
        "k" | "kb" | "kib" => 1024,
        "m" | "mb" | "mib" => 1024 * 1024,
        "g" | "gb" | "gib" => 1024 * 1024 * 1024,
        "t" | "tb" | "tib" => 1024u64 * 1024 * 1024 * 1024,
        _ => {
            return Err(format!(
                "unknown size unit in: {input} (use B, KB, MB, GB or TB)"
            ));
        }
    };
    let bytes = value * multiplier as f64;
    if !bytes.is_finite() || bytes > u64::MAX as f64 {
        return Err(format!("size is too large: {input}"));
    }
    Ok(bytes.round() as u64)
}

/// Handle --category, --ext, --min-size and --max-size shared by top and search.
fn filter_flag(
    args: &[String],
    index: &mut usize,
    name: &str,
    inline: Option<&str>,
    filters: &mut Filters,
) -> Result<bool, String> {
    match name {
        "--category" => {
            let value = flag_value(args, index, inline, "--category")?;
            add_categories(&mut filters.categories, &value, "--category")?;
            Ok(true)
        }
        "--ext" => {
            let value = flag_value(args, index, inline, "--ext")?;
            add_extensions(&mut filters.extensions, &value, "--ext")?;
            Ok(true)
        }
        "--min-size" => {
            let value = flag_value(args, index, inline, "--min-size")?;
            filters.min_size = Some(parse_size_bytes(&value)?);
            Ok(true)
        }
        "--max-size" => {
            let value = flag_value(args, index, inline, "--max-size")?;
            filters.max_size = Some(parse_size_bytes(&value)?);
            Ok(true)
        }
        _ => Ok(false),
    }
}

// ---------------------------------------------------------------------------
// ls
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
enum LsSort {
    Size,
    Name,
    Items,
}

fn parse_ls_sort(value: &str) -> Result<LsSort, String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "size" | "largest" => Ok(LsSort::Size),
        "name" => Ok(LsSort::Name),
        "items" | "most-items" => Ok(LsSort::Items),
        _ => Err(format!(
            "invalid --sort value: {value} (expected size, name or items)"
        )),
    }
}

fn sort_slug(sort: LsSort) -> &'static str {
    match sort {
        LsSort::Size => "size",
        LsSort::Name => "name",
        LsSort::Items => "items",
    }
}

#[derive(Debug, PartialEq)]
struct LsArgs {
    path: String,
    json: bool,
    engine: EngineChoice,
    sort: LsSort,
    metric: Metric,
    limit: Option<usize>,
    kind: Option<Kind>,
}

fn parse_ls_args(args: &[String]) -> Result<Invocation<LsArgs>, String> {
    let mut common = CommonBuilder::new();
    let mut sort = LsSort::Size;
    let mut metric = Metric::Allocated;
    let mut limit = Some(LS_DEFAULT_LIMIT);
    let mut kind: Option<Kind> = None;
    let mut positional_only = false;
    let mut i = 0usize;
    while i < args.len() {
        let arg = &args[i];
        if positional_only {
            set_optional_path(&mut common.path, arg)?;
        } else {
            let (name, inline) = flag_parts(arg);
            if common.flag(name, inline)? {
                // consumed
            } else {
                match name {
                    "--" if inline.is_none() => positional_only = true,
                    "--sort" => sort = parse_ls_sort(&flag_value(args, &mut i, inline, "--sort")?)?,
                    "--metric" => {
                        metric = parse_metric(&flag_value(args, &mut i, inline, "--metric")?)?
                    }
                    "--limit" => {
                        let value = flag_value(args, &mut i, inline, "--limit")?;
                        limit = Some(parse_bounded(&value, "--limit", 1, LS_MAX_LIMIT)?);
                    }
                    "--all" => {
                        reject_inline(name, inline)?;
                        limit = None;
                    }
                    "--dirs" => {
                        reject_inline(name, inline)?;
                        set_kind(&mut kind, Kind::Dirs)?;
                    }
                    "--files" => {
                        reject_inline(name, inline)?;
                        set_kind(&mut kind, Kind::Files)?;
                    }
                    "-h" | "--help" if inline.is_none() => return Ok(Invocation::Help),
                    _ if name.starts_with('-') && name != "-" => {
                        return Err(format!("unknown option: {arg}"));
                    }
                    _ => set_optional_path(&mut common.path, arg)?,
                }
            }
        }
        i += 1;
    }
    let (path, json, engine) = common.finish();
    Ok(Invocation::Run(LsArgs {
        path,
        json,
        engine,
        sort,
        metric,
        limit,
        kind,
    }))
}

pub(crate) fn run_ls(args: &[String]) -> i32 {
    let json_mode = wants_json(args);
    let parsed = match parse_ls_args(args) {
        Ok(Invocation::Help) => {
            println!("{LS_HELP}");
            return EXIT_OK;
        }
        Ok(Invocation::Run(v)) => v,
        Err(message) => return usage_error("ls", json_mode, &message, "mftree ls --help"),
    };
    match execute_ls(&parsed) {
        Ok(()) => EXIT_OK,
        Err(failure) => failure.report(parsed.json),
    }
}

fn execute_ls(args: &LsArgs) -> Result<(), CliFailure> {
    let result = scan_scope("ls", &args.path, args.engine, args.json)?;
    let scope = scope_node(&result);
    let scope_size = scope.size(args.metric);
    let mut ids: Vec<u32> = result
        .children_of(result.scope)
        .iter()
        .copied()
        .filter(|&id| {
            args.kind
                .is_none_or(|kind| kind.matches(&result.nodes[id as usize]))
        })
        .collect();
    let total = ids.len();
    match args.sort {
        LsSort::Size => sort_by_metric(&result, &mut ids, args.metric),
        LsSort::Name => ids.sort_unstable_by(|&a, &b| {
            cmp_names(
                &result.nodes[a as usize].name,
                &result.nodes[b as usize].name,
            )
        }),
        LsSort::Items => ids.sort_unstable_by(|&a, &b| {
            let na = &result.nodes[a as usize];
            let nb = &result.nodes[b as usize];
            let ia = na.files.saturating_add(na.subfolders());
            let ib = nb.files.saturating_add(nb.subfolders());
            ib.cmp(&ia)
                .then_with(|| nb.size(args.metric).cmp(&na.size(args.metric)))
                .then_with(|| cmp_names(&na.name, &nb.name))
        }),
    }
    let shown = args.limit.map_or(total, |limit| total.min(limit));
    let shown_ids = &ids[..shown];
    if args.json {
        let entries: Vec<Value> = shown_ids
            .iter()
            .map(|&id| node_json(&result, id, scope_size, args.metric, true))
            .collect();
        let out = json!({
            "ok": true,
            "command": "ls",
            "scope": scope_json(&result),
            "engine": engine_slug(result.meta.engine),
            "engine_note": result.meta.engine_note,
            "metric": metric_slug(args.metric),
            "sort": sort_slug(args.sort),
            "total_children": total,
            "returned": entries.len(),
            "truncated": entries.len() < total,
            "entries": entries,
        });
        println!("{out}");
        return Ok(());
    }
    print_scope_summary(&result);
    if total == 0 {
        let empty = match args.kind {
            Some(Kind::Dirs) => "(no folders)",
            Some(Kind::Files) => "(no files)",
            None => "(empty)",
        };
        println!("List:      {empty}");
        return Ok(());
    }
    let list_desc = if shown < total {
        format!("showing {shown} of {total} children")
    } else {
        format!("{total} {}", if total == 1 { "child" } else { "children" })
    };
    println!(
        "List:      {list_desc} · sorted by {} ({})",
        sort_slug(args.sort),
        metric_slug(args.metric)
    );
    let rows: Vec<Vec<String>> = shown_ids
        .iter()
        .map(|&id| {
            let n = &result.nodes[id as usize];
            let size = n.size(args.metric);
            vec![
                human_bytes(size),
                format_pct(size, scope_size),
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
    if shown < total {
        println!("  ... and {} more", format_count((total - shown) as u64));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// top
// ---------------------------------------------------------------------------

#[derive(Debug, PartialEq)]
struct TopArgs {
    path: String,
    json: bool,
    engine: EngineChoice,
    metric: Metric,
    limit: usize,
    filters: Filters,
}

fn parse_top_args(args: &[String]) -> Result<Invocation<TopArgs>, String> {
    let mut common = CommonBuilder::new();
    let mut metric = Metric::Allocated;
    let mut limit = TOP_LIMIT_DEFAULT;
    let mut filters = Filters::default();
    let mut positional_only = false;
    let mut i = 0usize;
    while i < args.len() {
        let arg = &args[i];
        if positional_only {
            set_optional_path(&mut common.path, arg)?;
        } else {
            let (name, inline) = flag_parts(arg);
            let known = common.flag(name, inline)?
                || filter_flag(args, &mut i, name, inline, &mut filters)?;
            if !known {
                match name {
                    "--" if inline.is_none() => positional_only = true,
                    "--metric" => {
                        metric = parse_metric(&flag_value(args, &mut i, inline, "--metric")?)?
                    }
                    "--limit" => {
                        let value = flag_value(args, &mut i, inline, "--limit")?;
                        limit = parse_bounded(&value, "--limit", 1, TOP_LIMIT_MAX)?;
                    }
                    "-h" | "--help" if inline.is_none() => return Ok(Invocation::Help),
                    _ if name.starts_with('-') && name != "-" => {
                        return Err(format!("unknown option: {arg}"));
                    }
                    _ => set_optional_path(&mut common.path, arg)?,
                }
            }
        }
        i += 1;
    }
    filters.validate()?;
    let (path, json, engine) = common.finish();
    Ok(Invocation::Run(TopArgs {
        path,
        json,
        engine,
        metric,
        limit,
        filters,
    }))
}

pub(crate) fn run_top(args: &[String]) -> i32 {
    let json_mode = wants_json(args);
    let parsed = match parse_top_args(args) {
        Ok(Invocation::Help) => {
            println!("{TOP_HELP}");
            return EXIT_OK;
        }
        Ok(Invocation::Run(v)) => v,
        Err(message) => return usage_error("top", json_mode, &message, "mftree top --help"),
    };
    match execute_top(&parsed) {
        Ok(()) => EXIT_OK,
        Err(failure) => failure.report(parsed.json),
    }
}

fn execute_top(args: &TopArgs) -> Result<(), CliFailure> {
    let result = scan_scope("top", &args.path, args.engine, args.json)?;
    let scope = scope_node(&result);
    let scope_size = scope.size(args.metric);
    let all_files = scope.files as usize;
    let (ids, total_matches): (Vec<u32>, usize) =
        if args.metric == Metric::Allocated && args.filters.is_empty() {
            // The scanner already keeps the largest files in scope ranked by allocated size.
            let take = result.top_files.len().min(args.limit);
            let ids = result.top_files[..take].iter().map(|f| f.node).collect();
            (ids, all_files)
        } else {
            let mut collected: Vec<u32> = Vec::new();
            let mut stack = vec![result.scope];
            while let Some(id) = stack.pop() {
                let node = &result.nodes[id as usize];
                if node.is_dir {
                    stack.extend_from_slice(result.children_of(id));
                } else if args.filters.matches(node, node.size(args.metric)) {
                    collected.push(id);
                }
            }
            let total = collected.len();
            sort_by_metric(&result, &mut collected, args.metric);
            collected.truncate(args.limit);
            (collected, total)
        };
    if args.json {
        let files: Vec<Value> = ids
            .iter()
            .map(|&id| {
                let n = &result.nodes[id as usize];
                let size = n.size(args.metric);
                json!({
                    "name": n.name.as_ref(),
                    "path": result.path_string(id),
                    "category": classify_file(&n.name).slug(),
                    "allocated": n.allocated,
                    "logical": n.logical,
                    "size": size,
                    "share_of_scope_pct": share_of_scope(size, scope_size),
                })
            })
            .collect();
        let out = json!({
            "ok": true,
            "command": "top",
            "scope": scope_json(&result),
            "engine": engine_slug(result.meta.engine),
            "engine_note": result.meta.engine_note,
            "metric": metric_slug(args.metric),
            "total_files": all_files,
            "total_matches": total_matches,
            "returned": files.len(),
            "truncated": files.len() < total_matches,
            "filters": args.filters.json(),
            "files": files,
        });
        println!("{out}");
        return Ok(());
    }
    println!(
        "Largest files in {} ({})",
        result.path_string(result.scope),
        metric_slug(args.metric)
    );
    if let Some(summary) = args.filters.summary() {
        println!("Filter:    {summary}");
    }
    if ids.is_empty() {
        let empty = if all_files == 0 {
            "(no files)"
        } else {
            "(no matching files)"
        };
        println!("  {empty}");
        return Ok(());
    }
    let rows: Vec<Vec<String>> = ids
        .iter()
        .map(|&id| {
            let n = &result.nodes[id as usize];
            let size = n.size(args.metric);
            vec![
                human_bytes(size),
                format_pct(size, scope_size),
                classify_file(&n.name).slug().to_string(),
                result.path_string(id),
            ]
        })
        .collect();
    print_table(
        &["SIZE", "SHARE", "CATEGORY", "PATH"],
        &rows,
        &[true, true, false, false],
    );
    if ids.len() < total_matches {
        println!(
            "  ... and {} more",
            format_count((total_matches - ids.len()) as u64)
        );
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// search
// ---------------------------------------------------------------------------

#[derive(Debug, PartialEq)]
struct SearchArgs {
    query: String,
    in_path: bool,
    path: String,
    json: bool,
    engine: EngineChoice,
    metric: Metric,
    limit: usize,
    kind: Option<Kind>,
    filters: Filters,
}

fn set_search_positional(
    query: &mut Option<String>,
    path: &mut Option<String>,
    arg: &str,
) -> Result<(), String> {
    if query.is_none() {
        *query = Some(arg.to_string());
        Ok(())
    } else {
        set_optional_path(path, arg)
    }
}

fn parse_search_args(args: &[String]) -> Result<Invocation<SearchArgs>, String> {
    let mut common = CommonBuilder::new();
    let mut query: Option<String> = None;
    let mut in_path = false;
    let mut metric = Metric::Allocated;
    let mut limit = SEARCH_LIMIT_DEFAULT;
    let mut kind: Option<Kind> = None;
    let mut filters = Filters::default();
    let mut positional_only = false;
    let mut i = 0usize;
    while i < args.len() {
        let arg = &args[i];
        if positional_only {
            set_search_positional(&mut query, &mut common.path, arg)?;
        } else {
            let (name, inline) = flag_parts(arg);
            let known = common.flag(name, inline)?
                || filter_flag(args, &mut i, name, inline, &mut filters)?;
            if !known {
                match name {
                    "--" if inline.is_none() => positional_only = true,
                    "--in" => {
                        let value = flag_value(args, &mut i, inline, "--in")?;
                        in_path = match value.trim().to_ascii_lowercase().as_str() {
                            "name" => false,
                            "path" => true,
                            _ => {
                                return Err(format!(
                                    "invalid --in value: {value} (expected name or path)"
                                ));
                            }
                        };
                    }
                    "--metric" => {
                        metric = parse_metric(&flag_value(args, &mut i, inline, "--metric")?)?
                    }
                    "--limit" => {
                        let value = flag_value(args, &mut i, inline, "--limit")?;
                        limit = parse_bounded(&value, "--limit", 1, SEARCH_LIMIT_MAX)?;
                    }
                    "--dirs" => {
                        reject_inline(name, inline)?;
                        set_kind(&mut kind, Kind::Dirs)?;
                    }
                    "--files" => {
                        reject_inline(name, inline)?;
                        set_kind(&mut kind, Kind::Files)?;
                    }
                    "-h" | "--help" if inline.is_none() => return Ok(Invocation::Help),
                    _ if name.starts_with('-') && name != "-" => {
                        return Err(format!("unknown option: {arg}"));
                    }
                    _ => set_search_positional(&mut query, &mut common.path, arg)?,
                }
            }
        }
        i += 1;
    }
    filters.validate()?;
    let raw_query = query.ok_or_else(|| "missing search query".to_string())?;
    let query = raw_query.trim().to_string();
    if query.is_empty() {
        return Err("search query cannot be empty".into());
    }
    let (path, json, engine) = common.finish();
    Ok(Invocation::Run(SearchArgs {
        query,
        in_path,
        path,
        json,
        engine,
        metric,
        limit,
        kind,
        filters,
    }))
}

pub(crate) fn run_search(args: &[String]) -> i32 {
    let json_mode = wants_json(args);
    let parsed = match parse_search_args(args) {
        Ok(Invocation::Help) => {
            println!("{SEARCH_HELP}");
            return EXIT_OK;
        }
        Ok(Invocation::Run(v)) => v,
        Err(message) => return usage_error("search", json_mode, &message, "mftree search --help"),
    };
    match execute_search(&parsed) {
        Ok(()) => EXIT_OK,
        Err(failure) => failure.report(parsed.json),
    }
}

#[derive(Clone, Copy)]
struct PathFrame {
    id: u32,
    next: usize,
    path_len: usize,
}

fn execute_search(args: &SearchArgs) -> Result<(), CliFailure> {
    let result = scan_scope("search", &args.path, args.engine, args.json)?;
    let scope = scope_node(&result);
    let scope_size = scope.size(args.metric);
    let mut hits: Vec<u32> = Vec::new();
    if args.in_path {
        // Depth-first walk that keeps the current path in one buffer.
        let path_query = args.query.replace('/', "\\");
        let scope_path = result.path_string(result.scope);
        let mut path = scope_path.clone();
        let mut frames: Vec<PathFrame> = vec![PathFrame {
            id: result.scope,
            next: 0,
            path_len: scope_path.len(),
        }];
        while let Some(frame) = frames.last().copied() {
            let children = result.children_of(frame.id);
            if frame.next >= children.len() {
                frames.pop();
                path.truncate(frame.path_len);
                continue;
            }
            if let Some(top) = frames.last_mut() {
                top.next = frame.next + 1;
            }
            let child = children[frame.next];
            let parent_len = path.len();
            path.push('\\');
            path.push_str(&result.nodes[child as usize].name);
            let node = &result.nodes[child as usize];
            if contains_ignore_case(&path, &path_query)
                && args.kind.is_none_or(|kind| kind.matches(node))
                && args.filters.matches(node, node.size(args.metric))
            {
                hits.push(child);
            }
            if node.is_dir && node.child_count > 0 {
                frames.push(PathFrame {
                    id: child,
                    next: 0,
                    path_len: parent_len,
                });
            } else {
                path.truncate(parent_len);
            }
        }
    } else {
        let mut stack = vec![result.scope];
        while let Some(id) = stack.pop() {
            for &child in result.children_of(id) {
                let node = &result.nodes[child as usize];
                if contains_ignore_case(&node.name, &args.query)
                    && args.kind.is_none_or(|kind| kind.matches(node))
                    && args.filters.matches(node, node.size(args.metric))
                {
                    hits.push(child);
                }
                if node.is_dir {
                    stack.push(child);
                }
            }
        }
    }
    let total = hits.len();
    sort_by_metric(&result, &mut hits, args.metric);
    hits.truncate(args.limit);
    if args.json {
        let matches: Vec<Value> = hits
            .iter()
            .map(|&id| node_json(&result, id, scope_size, args.metric, true))
            .collect();
        let out = json!({
            "ok": true,
            "command": "search",
            "query": args.query,
            "in": if args.in_path { "path" } else { "name" },
            "scope": scope_json(&result),
            "engine": engine_slug(result.meta.engine),
            "engine_note": result.meta.engine_note,
            "metric": metric_slug(args.metric),
            "total_matches": total,
            "returned": matches.len(),
            "truncated": matches.len() < total,
            "filters": args.filters.json(),
            "matches": matches,
        });
        println!("{out}");
        return Ok(());
    }
    let scope_path = result.path_string(result.scope);
    let where_in = if args.in_path { "paths" } else { "names" };
    if total == 0 {
        println!(
            "No matches for \"{}\" in {where_in} under {scope_path}",
            args.query
        );
    } else {
        println!(
            "{total} {} for \"{}\" in {where_in} under {scope_path}",
            if total == 1 { "match" } else { "matches" },
            args.query
        );
    }
    if let Some(summary) = args.filters.summary() {
        println!("Filter:    {summary}");
    }
    if total > 0 {
        let rows: Vec<Vec<String>> = hits
            .iter()
            .map(|&id| {
                let n = &result.nodes[id as usize];
                let size = n.size(args.metric);
                vec![
                    human_bytes(size),
                    format_pct(size, scope_size),
                    category_of(n).slug().to_string(),
                    result.path_string(id),
                ]
            })
            .collect();
        print_table(
            &["SIZE", "SHARE", "CATEGORY", "PATH"],
            &rows,
            &[true, true, false, false],
        );
        if hits.len() < total {
            println!(
                "  ... and {} more",
                format_count((total - hits.len()) as u64)
            );
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// tree
// ---------------------------------------------------------------------------

#[derive(Debug, PartialEq)]
struct TreeArgs {
    path: String,
    json: bool,
    engine: EngineChoice,
    metric: Metric,
    depth: usize,
    limit: usize,
}

fn parse_tree_args(args: &[String]) -> Result<Invocation<TreeArgs>, String> {
    let mut common = CommonBuilder::new();
    let mut metric = Metric::Allocated;
    let mut depth = TREE_DEPTH_DEFAULT;
    let mut limit = TREE_LIMIT_DEFAULT;
    let mut positional_only = false;
    let mut i = 0usize;
    while i < args.len() {
        let arg = &args[i];
        if positional_only {
            set_optional_path(&mut common.path, arg)?;
        } else {
            let (name, inline) = flag_parts(arg);
            if common.flag(name, inline)? {
                // consumed
            } else {
                match name {
                    "--" if inline.is_none() => positional_only = true,
                    "--depth" => {
                        let value = flag_value(args, &mut i, inline, "--depth")?;
                        depth = parse_bounded(&value, "--depth", 0, TREE_DEPTH_MAX)?;
                    }
                    "--limit" => {
                        let value = flag_value(args, &mut i, inline, "--limit")?;
                        limit = parse_bounded(&value, "--limit", 1, TREE_LIMIT_MAX)?;
                    }
                    "--metric" => {
                        metric = parse_metric(&flag_value(args, &mut i, inline, "--metric")?)?
                    }
                    "-h" | "--help" if inline.is_none() => return Ok(Invocation::Help),
                    _ if name.starts_with('-') && name != "-" => {
                        return Err(format!("unknown option: {arg}"));
                    }
                    _ => set_optional_path(&mut common.path, arg)?,
                }
            }
        }
        i += 1;
    }
    let (path, json, engine) = common.finish();
    Ok(Invocation::Run(TreeArgs {
        path,
        json,
        engine,
        metric,
        depth,
        limit,
    }))
}

pub(crate) fn run_tree(args: &[String]) -> i32 {
    let json_mode = wants_json(args);
    let parsed = match parse_tree_args(args) {
        Ok(Invocation::Help) => {
            println!("{TREE_HELP}");
            return EXIT_OK;
        }
        Ok(Invocation::Run(v)) => v,
        Err(message) => return usage_error("tree", json_mode, &message, "mftree tree --help"),
    };
    match execute_tree(&parsed) {
        Ok(()) => EXIT_OK,
        Err(failure) => failure.report(parsed.json),
    }
}

struct TreeBudget {
    remaining: usize,
    exhausted: bool,
}

fn plural(n: u64, singular: &str, plural: &str) -> String {
    format!(
        "{} {}",
        format_count(n),
        if n == 1 { singular } else { plural }
    )
}

fn tree_node_json(
    result: &ScanResult,
    id: u32,
    scope_size: u64,
    metric: Metric,
    depth_left: usize,
    limit: usize,
    budget: &mut TreeBudget,
) -> Value {
    let node = &result.nodes[id as usize];
    let size = node.size(metric);
    let mut obj = json!({
        "name": node.name.as_ref(),
        "path": result.path_string(id),
        "is_dir": node.is_dir,
        "category": category_of(node).slug(),
        "allocated": node.allocated,
        "logical": node.logical,
        "size": size,
        "share_of_scope_pct": share_of_scope(size, scope_size),
        "files": node.files,
        "folders": node.subfolders(),
    });
    if !node.is_dir {
        return obj;
    }
    let children = result.children_of(id);
    let total = children.len();
    let mut ids: Vec<u32> = children.to_vec();
    if metric == Metric::Logical && ids.len() > 1 {
        sort_by_metric(result, &mut ids, metric);
    }
    let mut kids: Vec<Value> = Vec::new();
    if depth_left > 0 {
        let target = total.min(limit);
        for &child in ids.iter().take(target) {
            if budget.remaining == 0 {
                budget.exhausted = true;
                break;
            }
            budget.remaining -= 1;
            kids.push(tree_node_json(
                result,
                child,
                scope_size,
                metric,
                depth_left - 1,
                limit,
                budget,
            ));
        }
    }
    obj["children_total"] = json!(total);
    obj["children_shown"] = json!(kids.len());
    obj["truncated"] = json!(kids.len() < total);
    obj["depth_limited"] = json!(depth_left == 0 && total > 0);
    obj["children"] = Value::Array(kids);
    obj
}

#[allow(clippy::too_many_arguments)]
fn render_tree_text(
    result: &ScanResult,
    id: u32,
    metric: Metric,
    depth_left: usize,
    limit: usize,
    indent: usize,
    budget: &mut TreeBudget,
    out: &mut String,
) {
    let node = &result.nodes[id as usize];
    let size = node.size(metric);
    let pad = "  ".repeat(indent);
    let metric_label = metric_slug(metric);
    if indent == 0 {
        out.push_str(&format!(
            "{pad}{}  {} {metric_label} · {} · {}\n",
            result.path_string(id),
            human_bytes(size),
            plural(node.files as u64, "file", "files"),
            plural(node.subfolders() as u64, "folder", "folders"),
        ));
    } else if node.is_dir {
        let subs = node.subfolders();
        let mut detail = format!(
            "{} {metric_label} · {}",
            human_bytes(size),
            plural(node.files as u64, "file", "files")
        );
        if subs > 0 {
            detail.push_str(&format!(", {}", plural(subs as u64, "folder", "folders")));
        }
        out.push_str(&format!("{pad}{}\\  {detail}\n", node.name));
    } else {
        out.push_str(&format!(
            "{pad}{}  {} {metric_label}\n",
            node.name,
            human_bytes(size)
        ));
    }
    if !node.is_dir || depth_left == 0 {
        return;
    }
    let children = result.children_of(id);
    if children.is_empty() {
        return;
    }
    let mut ids: Vec<u32> = children.to_vec();
    if metric == Metric::Logical && ids.len() > 1 {
        sort_by_metric(result, &mut ids, metric);
    }
    let target = ids.len().min(limit);
    let mut rendered = 0usize;
    for &child in ids.iter().take(target) {
        if budget.remaining == 0 {
            budget.exhausted = true;
            break;
        }
        budget.remaining -= 1;
        render_tree_text(
            result,
            child,
            metric,
            depth_left - 1,
            limit,
            indent + 1,
            budget,
            out,
        );
        rendered += 1;
    }
    if rendered < ids.len() {
        out.push_str(&format!(
            "{}  ... and {} more\n",
            "  ".repeat(indent + 1),
            format_count((ids.len() - rendered) as u64)
        ));
    }
}

fn execute_tree(args: &TreeArgs) -> Result<(), CliFailure> {
    let result = scan_scope("tree", &args.path, args.engine, args.json)?;
    let scope = scope_node(&result);
    let scope_size = scope.size(args.metric);
    let mut budget = TreeBudget {
        remaining: TREE_NODE_BUDGET.saturating_sub(1),
        exhausted: false,
    };
    if args.json {
        let root = tree_node_json(
            &result,
            result.scope,
            scope_size,
            args.metric,
            args.depth,
            args.limit,
            &mut budget,
        );
        let out = json!({
            "ok": true,
            "command": "tree",
            "scope": scope_json(&result),
            "engine": engine_slug(result.meta.engine),
            "engine_note": result.meta.engine_note,
            "metric": metric_slug(args.metric),
            "depth": args.depth,
            "limit": args.limit,
            "budget_exhausted": budget.exhausted,
            "root": root,
        });
        println!("{out}");
    } else {
        let mut text = String::new();
        render_tree_text(
            &result,
            result.scope,
            args.metric,
            args.depth,
            args.limit,
            0,
            &mut budget,
            &mut text,
        );
        print!("{text}");
        if budget.exhausted {
            println!(
                "  (tree output stopped at {TREE_NODE_BUDGET} nodes; lower --depth or --limit)"
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owned(args: &[&str]) -> Vec<String> {
        args.iter().map(|s| s.to_string()).collect()
    }

    fn file_node(name: &str, logical: u64, allocated: u64) -> Node {
        Node {
            name: name.into(),
            parent: 0,
            first_child: 0,
            child_count: 0,
            logical,
            allocated,
            files: 1,
            folders: 0,
            is_dir: false,
        }
    }

    #[test]
    fn size_parser_accepts_units_and_rejects_garbage() {
        assert_eq!(parse_size_bytes("1024"), Ok(1024));
        assert_eq!(parse_size_bytes("1 KB"), Ok(1024));
        assert_eq!(parse_size_bytes("1.5MB"), Ok(1_572_864));
        assert_eq!(parse_size_bytes("2gib"), Ok(2 * 1024 * 1024 * 1024));
        assert_eq!(parse_size_bytes("0"), Ok(0));
        assert!(parse_size_bytes("").is_err());
        assert!(parse_size_bytes("abc").is_err());
        assert!(parse_size_bytes("-5MB").is_err());
        assert!(parse_size_bytes("10XB").is_err());
        assert!(parse_size_bytes("10.5.2MB").is_err());
    }

    #[test]
    fn filters_match_category_extension_and_size() {
        let movie = file_node("clip.MP4", 100, 4096);
        let notes = file_node("notes.txt", 50, 50);
        let folder = Node {
            name: "folder".into(),
            parent: 0,
            first_child: 0,
            child_count: 0,
            logical: 200,
            allocated: 8192,
            files: 3,
            folders: 1,
            is_dir: true,
        };
        let video = Filters {
            categories: vec![FileCategory::Video],
            ..Filters::default()
        };
        assert!(video.matches(&movie, 4096));
        assert!(!video.matches(&notes, 50));
        assert!(!video.matches(&folder, 8192));
        let ext = Filters {
            extensions: vec!["txt".into()],
            ..Filters::default()
        };
        assert!(ext.matches(&notes, 50));
        assert!(!ext.matches(&movie, 4096));
        assert!(!ext.matches(&folder, 8192));
        let size = Filters {
            min_size: Some(60),
            max_size: Some(5000),
            ..Filters::default()
        };
        assert!(size.matches(&movie, 4096));
        assert!(!size.matches(&notes, 50));
        assert!(
            Filters {
                min_size: Some(10),
                max_size: Some(5),
                ..Filters::default()
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn ls_parser_handles_equals_conflicts_and_all() {
        let Ok(Invocation::Run(opts)) = parse_ls_args(&owned(&[
            "D:\\Games",
            "--limit=5",
            "--sort",
            "name",
            "--metric",
            "logical",
            "--dirs",
        ])) else {
            panic!("expected run");
        };
        assert_eq!(opts.path, "D:\\Games");
        assert_eq!(opts.limit, Some(5));
        assert_eq!(opts.sort, LsSort::Name);
        assert_eq!(opts.metric, Metric::Logical);
        assert_eq!(opts.kind, Some(Kind::Dirs));
        assert!(!opts.json);
        assert!(parse_ls_args(&owned(&["--dirs", "--files"])).is_err());
        assert!(parse_ls_args(&owned(&["--limit", "0"])).is_err());
        assert!(parse_ls_args(&owned(&["--sort", "nope"])).is_err());
        assert!(parse_ls_args(&owned(&["--nope"])).is_err());
        let Ok(Invocation::Run(opts)) = parse_ls_args(&owned(&["--all", "C:\\"])) else {
            panic!("expected run");
        };
        assert_eq!(opts.limit, None);
    }

    #[test]
    fn top_parser_collects_filters() {
        let Ok(Invocation::Run(opts)) = parse_top_args(&owned(&[
            "D:\\",
            "--json",
            "--limit=10",
            "--category",
            "video,archive",
            "--category",
            "code",
            "--ext",
            ".MKV,zip",
            "--min-size",
            "500MB",
            "--max-size=2GB",
        ])) else {
            panic!("expected run");
        };
        assert!(opts.json);
        assert_eq!(opts.limit, 10);
        assert_eq!(
            opts.filters.categories,
            vec![
                FileCategory::Video,
                FileCategory::Archive,
                FileCategory::Code
            ]
        );
        assert_eq!(
            opts.filters.extensions,
            vec!["mkv".to_string(), "zip".to_string()]
        );
        assert_eq!(opts.filters.min_size, Some(500 * 1024 * 1024));
        assert_eq!(opts.filters.max_size, Some(2 * 1024 * 1024 * 1024));
        assert!(parse_top_args(&owned(&["--category", "nope"])).is_err());
        assert!(parse_top_args(&owned(&["--min-size", "2GB", "--max-size", "1GB"])).is_err());
        assert!(parse_top_args(&owned(&["--limit", "1501"])).is_err());
    }

    #[test]
    fn search_parser_positions_query_and_path() {
        let Ok(Invocation::Run(opts)) = parse_search_args(&owned(&[
            "node_modules",
            "D:\\",
            "--in=path",
            "--files",
            "--ext",
            "js",
            "--limit",
            "5",
        ])) else {
            panic!("expected run");
        };
        assert_eq!(opts.query, "node_modules");
        assert_eq!(opts.path, "D:\\");
        assert!(opts.in_path);
        assert_eq!(opts.kind, Some(Kind::Files));
        assert_eq!(opts.limit, 5);
        assert!(parse_search_args(&owned(&[])).is_err());
        assert!(parse_search_args(&owned(&["   "])).is_err());
        assert!(parse_search_args(&owned(&["q", "--in", "nope"])).is_err());
        assert!(parse_search_args(&owned(&["q", "--dirs", "--files"])).is_err());
        let Ok(Invocation::Run(opts)) = parse_search_args(&owned(&["--", "-dash-query", "C:\\"]))
        else {
            panic!("expected run");
        };
        assert_eq!(opts.query, "-dash-query");
        assert_eq!(opts.path, "C:\\");
    }

    #[test]
    fn tree_parser_validates_depth_and_limit() {
        let Ok(Invocation::Run(opts)) = parse_tree_args(&owned(&[
            "C:\\",
            "--depth=3",
            "--limit",
            "5",
            "--metric",
            "logical",
        ])) else {
            panic!("expected run");
        };
        assert_eq!(opts.depth, 3);
        assert_eq!(opts.limit, 5);
        assert_eq!(opts.metric, Metric::Logical);
        assert!(parse_tree_args(&owned(&["--depth", "33"])).is_err());
        assert!(parse_tree_args(&owned(&["--limit", "0"])).is_err());
        let Ok(Invocation::Run(opts)) = parse_tree_args(&owned(&["--depth", "0"])) else {
            panic!("expected run");
        };
        assert_eq!(opts.depth, 0);
    }

    #[test]
    fn node_json_has_documented_fields() {
        let demo = crate::demo_result();
        let scope_size = scope_node(&demo).allocated;
        let id = demo.children_of(demo.scope)[0];
        let v = node_json(&demo, id, scope_size, Metric::Allocated, true);
        assert!(v["name"].is_string());
        assert!(v["path"].is_string());
        assert!(v["is_dir"].is_boolean());
        assert!(v["category"].is_string());
        assert!(v["allocated"].is_u64());
        assert!(v["logical"].is_u64());
        assert!(v["size"].is_u64());
        assert!(v["share_of_scope_pct"].is_number());
        assert!(v["files"].is_u64());
        assert!(v["folders"].is_u64());
        let logical = node_json(&demo, id, scope_size, Metric::Logical, false);
        assert_eq!(logical["size"], logical["logical"]);
        assert!(logical.get("files").is_none());
    }
}
