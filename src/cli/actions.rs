//! File actions exposed on the command line: open, reveal and delete.

use serde_json::json;

use crate::scanner::{normalize_scan_path, sys};

use super::{
    CliFailure, EXIT_OK, EXIT_USAGE, Invocation, flag_parts, reject_inline, usage_error, wants_json,
};

pub(crate) const OPEN_HELP: &str = r#"Open a file with its default program, or a folder in Explorer.

USAGE
  mftree open <path> [--json]

OPTIONS
  --json      Print one JSON object on stdout
  -h, --help  Show this help

JSON
  ok, command, action ("open"), path.
"#;

pub(crate) const REVEAL_HELP: &str = r#"Show a file or folder in Explorer with the item selected.

USAGE
  mftree reveal <path> [--json]

OPTIONS
  --json      Print one JSON object on stdout
  -h, --help  Show this help

JSON
  ok, command, action ("reveal"), path.
"#;

pub(crate) const DELETE_HELP: &str = r#"Recycle or permanently delete a file or folder.

USAGE
  mftree delete <path> [options]      (alias: mftree rm)

OPTIONS
  --recycle     Move to the Recycle Bin (default)
  --permanent   Delete immediately, without the Recycle Bin
  --dry-run     Report what would happen without touching the file system
  --yes         Required to actually delete; without it the command refuses
  --json        Print one JSON object on stdout
  -h, --help    Show this help

  Drive roots such as C:\ are always refused. Paths of 260+ characters cannot
  use the Recycle Bin; pass --permanent for those. Without --yes the command
  exits 2 with error.code confirmation_required, so nothing is deleted by
  accident; use --dry-run to preview safely.

JSON
  ok, command, dry_run, path, mode, exists, target_type (file|directory|symlink),
  would_delete (dry-run) or deleted (after a real delete).
"#;

#[derive(Clone, Copy, Debug, PartialEq)]
enum FileAction {
    Open,
    Reveal,
}

struct PathCmdArgs {
    path: String,
    json: bool,
}

fn set_single_path(slot: &mut Option<String>, arg: &str) -> Result<(), String> {
    if slot.is_some() {
        return Err(format!("unexpected argument: {arg}"));
    }
    *slot = Some(arg.to_string());
    Ok(())
}

fn parse_path_cmd_args(args: &[String]) -> Result<Invocation<PathCmdArgs>, String> {
    let mut json_out = false;
    let mut path: Option<String> = None;
    let mut positional_only = false;
    let mut i = 0usize;
    while i < args.len() {
        let arg = &args[i];
        if positional_only {
            set_single_path(&mut path, arg)?;
        } else {
            let (name, inline) = flag_parts(arg);
            match name {
                "--json" => {
                    reject_inline(name, inline)?;
                    json_out = true;
                }
                "--" if inline.is_none() => positional_only = true,
                "-h" | "--help" if inline.is_none() => return Ok(Invocation::Help),
                _ if name.starts_with('-') && name != "-" => {
                    return Err(format!("unknown option: {arg}"));
                }
                _ => set_single_path(&mut path, arg)?,
            }
        }
        i += 1;
    }
    let raw = path.ok_or_else(|| "missing path".to_string())?;
    let trimmed = raw.trim().trim_matches('"').trim();
    if trimmed.is_empty() {
        return Err("path cannot be empty".into());
    }
    Ok(Invocation::Run(PathCmdArgs {
        path: normalize_scan_path(trimmed),
        json: json_out,
    }))
}

pub(crate) fn run_open(args: &[String]) -> i32 {
    run_file_action("open", args, FileAction::Open)
}

pub(crate) fn run_reveal(args: &[String]) -> i32 {
    run_file_action("reveal", args, FileAction::Reveal)
}

fn run_file_action(command: &'static str, args: &[String], action: FileAction) -> i32 {
    let json_mode = wants_json(args);
    let help = match action {
        FileAction::Open => OPEN_HELP,
        FileAction::Reveal => REVEAL_HELP,
    };
    let parsed = match parse_path_cmd_args(args) {
        Ok(Invocation::Help) => {
            println!("{help}");
            return EXIT_OK;
        }
        Ok(Invocation::Run(v)) => v,
        Err(message) => {
            return usage_error(
                command,
                json_mode,
                &message,
                &format!("mftree {command} --help"),
            );
        }
    };
    if std::fs::symlink_metadata(&parsed.path).is_err() {
        let failure = CliFailure::new(
            command,
            "path_not_found",
            format!("Path not found: {}", parsed.path),
        )
        .hint("Check the path; relative paths resolve against the current directory.")
        .extra(json!({"path": parsed.path}));
        return failure.report(parsed.json);
    }
    let outcome = match action {
        FileAction::Open => sys::open_path(&parsed.path),
        FileAction::Reveal => sys::reveal_path(&parsed.path),
    };
    match outcome {
        Ok(()) => {
            let verb = match action {
                FileAction::Open => "open",
                FileAction::Reveal => "reveal",
            };
            if parsed.json {
                println!(
                    "{}",
                    json!({"ok": true, "command": command, "action": verb, "path": parsed.path})
                );
            } else {
                match action {
                    FileAction::Open => println!("Opened {}", parsed.path),
                    FileAction::Reveal => println!("Revealed {} in Explorer", parsed.path),
                }
            }
            EXIT_OK
        }
        Err(message) => CliFailure::new(command, "action_failed", message)
            .extra(json!({"path": parsed.path}))
            .report(parsed.json),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum DeleteMode {
    Recycle,
    Permanent,
}

impl DeleteMode {
    fn slug(self) -> &'static str {
        match self {
            DeleteMode::Recycle => "recycle",
            DeleteMode::Permanent => "permanent",
        }
    }
}

#[derive(Debug, PartialEq)]
struct DeleteArgs {
    path: String,
    json: bool,
    mode: DeleteMode,
    yes: bool,
    dry_run: bool,
}

fn set_mode(slot: &mut Option<DeleteMode>, mode: DeleteMode) -> Result<(), String> {
    match slot {
        Some(existing) if *existing != mode => {
            Err("--recycle and --permanent cannot be combined".into())
        }
        _ => {
            *slot = Some(mode);
            Ok(())
        }
    }
}

fn parse_delete_args(args: &[String]) -> Result<Invocation<DeleteArgs>, String> {
    let mut json_out = false;
    let mut path: Option<String> = None;
    let mut mode: Option<DeleteMode> = None;
    let mut yes = false;
    let mut dry_run = false;
    let mut positional_only = false;
    let mut i = 0usize;
    while i < args.len() {
        let arg = &args[i];
        if positional_only {
            set_single_path(&mut path, arg)?;
        } else {
            let (name, inline) = flag_parts(arg);
            match name {
                "--json" => {
                    reject_inline(name, inline)?;
                    json_out = true;
                }
                "--recycle" => {
                    reject_inline(name, inline)?;
                    set_mode(&mut mode, DeleteMode::Recycle)?;
                }
                "--permanent" => {
                    reject_inline(name, inline)?;
                    set_mode(&mut mode, DeleteMode::Permanent)?;
                }
                "--yes" => {
                    reject_inline(name, inline)?;
                    yes = true;
                }
                "--dry-run" => {
                    reject_inline(name, inline)?;
                    dry_run = true;
                }
                "--" if inline.is_none() => positional_only = true,
                "-h" | "--help" if inline.is_none() => return Ok(Invocation::Help),
                _ if name.starts_with('-') && name != "-" => {
                    return Err(format!("unknown option: {arg}"));
                }
                _ => set_single_path(&mut path, arg)?,
            }
        }
        i += 1;
    }
    let raw = path.ok_or_else(|| "missing path".to_string())?;
    let trimmed = raw.trim().trim_matches('"').trim();
    if trimmed.is_empty() {
        return Err("path cannot be empty".into());
    }
    Ok(Invocation::Run(DeleteArgs {
        path: normalize_scan_path(trimmed),
        json: json_out,
        mode: mode.unwrap_or(DeleteMode::Recycle),
        yes,
        dry_run,
    }))
}

/// True for drive roots such as C:\, C:/ or \\server\share that must never be deleted.
pub(crate) fn is_drive_root(path: &str) -> bool {
    let trimmed = path.trim().trim_end_matches(['\\', '/']);
    if trimmed.is_empty() {
        return true;
    }
    let normalized = trimmed.replace('/', "\\");
    let bytes = normalized.as_bytes();
    if bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return true;
    }
    if let Some(rest) = normalized.strip_prefix("\\\\") {
        let parts: Vec<&str> = rest.split('\\').filter(|s| !s.is_empty()).collect();
        if parts.len() <= 2 {
            return true;
        }
    }
    false
}

fn target_type_of(meta: &std::fs::Metadata) -> &'static str {
    if meta.file_type().is_symlink() {
        "symlink"
    } else if meta.is_dir() {
        "directory"
    } else {
        "file"
    }
}

pub(crate) fn run_delete(args: &[String]) -> i32 {
    let json_mode = wants_json(args);
    let parsed = match parse_delete_args(args) {
        Ok(Invocation::Help) => {
            println!("{DELETE_HELP}");
            return EXIT_OK;
        }
        Ok(Invocation::Run(v)) => v,
        Err(message) => return usage_error("delete", json_mode, &message, "mftree delete --help"),
    };
    if is_drive_root(&parsed.path) {
        let failure = CliFailure::new(
            "delete",
            "unsafe_target",
            format!("Refusing to delete a drive root: {}", parsed.path),
        )
        .hint("Pass a file or folder inside the drive.")
        .extra(json!({"path": parsed.path, "mode": parsed.mode.slug()}));
        return failure.report(parsed.json);
    }
    let meta = match std::fs::symlink_metadata(&parsed.path) {
        Ok(meta) => Some(meta),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => {
            let failure = CliFailure::new(
                "delete",
                "path_not_found",
                format!("Cannot inspect {}: {err}", parsed.path),
            )
            .extra(json!({"path": parsed.path}));
            return failure.report(parsed.json);
        }
    };
    let target_type = meta.as_ref().map(target_type_of);
    if parsed.dry_run {
        let exists = meta.is_some();
        if parsed.json {
            println!(
                "{}",
                json!({
                    "ok": true,
                    "command": "delete",
                    "dry_run": true,
                    "path": parsed.path,
                    "mode": parsed.mode.slug(),
                    "exists": exists,
                    "target_type": target_type,
                    "would_delete": exists,
                })
            );
        } else if exists {
            let verb = match parsed.mode {
                DeleteMode::Recycle => "move to Recycle Bin",
                DeleteMode::Permanent => "permanently delete",
            };
            println!(
                "Would {verb}: {} ({})",
                parsed.path,
                target_type.unwrap_or("unknown")
            );
        } else {
            println!("Not found: {}", parsed.path);
        }
        return EXIT_OK;
    }
    if meta.is_none() {
        let failure = CliFailure::new(
            "delete",
            "path_not_found",
            format!("Path not found: {}", parsed.path),
        )
        .extra(json!({"path": parsed.path, "mode": parsed.mode.slug()}));
        return failure.report(parsed.json);
    }
    if !parsed.yes {
        let failure = CliFailure::new(
            "delete",
            "confirmation_required",
            format!("Refusing to delete {} without --yes", parsed.path),
        )
        .hint("Re-run with --yes to delete, or add --dry-run to preview without changing anything.")
        .extra(json!({"path": parsed.path, "mode": parsed.mode.slug(), "target_type": target_type}))
        .with_exit(EXIT_USAGE);
        return failure.report(parsed.json);
    }
    let outcome = match parsed.mode {
        DeleteMode::Recycle => sys::recycle_path(&parsed.path),
        DeleteMode::Permanent => sys::delete_path_permanently(&parsed.path),
    };
    match outcome {
        Ok(()) => {
            if parsed.json {
                println!(
                    "{}",
                    json!({
                        "ok": true,
                        "command": "delete",
                        "dry_run": false,
                        "path": parsed.path,
                        "mode": parsed.mode.slug(),
                        "exists": false,
                        "target_type": target_type,
                        "deleted": true,
                    })
                );
            } else {
                let verb = match parsed.mode {
                    DeleteMode::Recycle => "Recycled",
                    DeleteMode::Permanent => "Deleted permanently",
                };
                println!(
                    "{verb}: {} ({})",
                    parsed.path,
                    target_type.unwrap_or("unknown")
                );
            }
            EXIT_OK
        }
        Err(message) => {
            let mut failure = CliFailure::new("delete", "delete_failed", message)
                .extra(json!({"path": parsed.path, "mode": parsed.mode.slug()}));
            if parsed.mode == DeleteMode::Recycle {
                failure = failure.hint(
                    "Paths of 260+ characters and some volumes cannot use the Recycle Bin; retry with --permanent.",
                );
            }
            failure.report(parsed.json)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owned(args: &[&str]) -> Vec<String> {
        args.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn drive_roots_are_refused_but_nested_paths_are_not() {
        assert!(is_drive_root("C:\\"));
        assert!(is_drive_root("C:/"));
        assert!(is_drive_root("c:"));
        assert!(is_drive_root("\\\\server\\share"));
        assert!(is_drive_root("\\\\server\\share\\"));
        assert!(is_drive_root("//server/share"));
        assert!(is_drive_root("\\"));
        assert!(is_drive_root("/"));
        assert!(!is_drive_root("C:\\Users"));
        assert!(!is_drive_root("C:\\temp\\x"));
        assert!(!is_drive_root("\\\\server\\share\\folder"));
    }

    #[test]
    fn delete_parser_defaults_to_recycle_and_validates_flags() {
        let Ok(Invocation::Run(opts)) = parse_delete_args(&owned(&["C:\\temp\\x", "--json"]))
        else {
            panic!("expected run");
        };
        assert_eq!(opts.mode, DeleteMode::Recycle);
        assert!(!opts.yes);
        assert!(!opts.dry_run);
        assert!(opts.json);
        assert_eq!(opts.path, "C:\\temp\\x");
        let Ok(Invocation::Run(opts)) = parse_delete_args(&owned(&[
            "--permanent",
            "--yes",
            "--dry-run",
            "C:\\temp\\y",
        ])) else {
            panic!("expected run");
        };
        assert_eq!(opts.mode, DeleteMode::Permanent);
        assert!(opts.yes);
        assert!(opts.dry_run);
        assert!(parse_delete_args(&owned(&["C:\\x", "--recycle", "--permanent"])).is_err());
        assert!(parse_delete_args(&owned(&["--yes"])).is_err());
        assert!(parse_delete_args(&owned(&[""])).is_err());
        assert!(parse_delete_args(&owned(&["a", "b"])).is_err());
        assert!(parse_delete_args(&owned(&["--nope"])).is_err());
    }

    #[test]
    fn path_command_parser_requires_exactly_one_path() {
        let Ok(Invocation::Run(opts)) =
            parse_path_cmd_args(&owned(&["--json", "C:\\temp\\file.txt"]))
        else {
            panic!("expected run");
        };
        assert!(opts.json);
        assert_eq!(opts.path, "C:\\temp\\file.txt");
        assert!(parse_path_cmd_args(&owned(&[])).is_err());
        assert!(parse_path_cmd_args(&owned(&["a", "b"])).is_err());
        assert!(parse_path_cmd_args(&owned(&["   "])).is_err());
        assert!(parse_path_cmd_args(&owned(&["--nope"])).is_err());
        assert!(matches!(
            parse_path_cmd_args(&owned(&["--help"])),
            Ok(Invocation::Help)
        ));
    }
}
