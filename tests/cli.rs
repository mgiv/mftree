//! Process-level checks for the command-line interface (no GUI is launched here).

use std::path::PathBuf;
use std::process::{Command, Output};

use serde_json::Value;

fn mftree(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_mftree"))
        .args(args)
        .output()
        .expect("run mftree")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn json(output: &Output) -> Value {
    let text = stdout(output);
    assert_eq!(
        text.trim().lines().count(),
        1,
        "expected one JSON line on stdout, got:\n{text}"
    );
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("invalid JSON ({e}): {text}"))
}

fn temp_path(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("mftree-cli-test-{}-{name}", std::process::id()))
}

/// Synthetic tree used by the ls/top/search/tree tests. All sizes are multiples of 4096 bytes
/// except tiny.txt (10 bytes), so allocated == logical on the usual 4096-byte NTFS cluster.
fn make_fixture(name: &str) -> PathBuf {
    let base = temp_path(name);
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("zdir").join("nested")).unwrap();
    std::fs::create_dir_all(base.join("adir").join("target_dir")).unwrap();
    std::fs::create_dir_all(base.join("emptydir")).unwrap();
    std::fs::write(base.join("zdir").join("game.mkv"), vec![0u8; 40_960]).unwrap();
    std::fs::write(base.join("zdir").join("data.bin"), vec![0u8; 32_768]).unwrap();
    std::fs::write(
        base.join("zdir").join("nested").join("target_file.bin"),
        vec![0u8; 16_384],
    )
    .unwrap();
    std::fs::write(
        base.join("adir").join("target_dir").join("notes.txt"),
        vec![0u8; 8_192],
    )
    .unwrap();
    std::fs::write(base.join("mid.bin"), vec![0u8; 8_192]).unwrap();
    std::fs::write(base.join("tiny.txt"), b"0123456789").unwrap();
    base
}

fn entry_names(value: &Value, field: &str, list: &str) -> Vec<String> {
    value[list]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry[field].as_str().unwrap().to_string())
        .collect()
}

// ---------------------------------------------------------------------------
// Help, version and usage errors
// ---------------------------------------------------------------------------

#[test]
fn help_topics_and_version_exit_zero() {
    for args in [
        &["--help"][..],
        &["-h"][..],
        &["help"][..],
        &["help", "agent"][..],
        &["help", "scan"][..],
        &["help", "drives"][..],
        &["help", "ls"][..],
        &["help", "top"][..],
        &["help", "search"][..],
        &["help", "find"][..],
        &["help", "tree"][..],
        &["help", "delete"][..],
        &["help", "rm"][..],
        &["help", "open"][..],
        &["help", "reveal"][..],
        &["scan", "--help"][..],
        &["drives", "-h"][..],
        &["ls", "--help"][..],
        &["top", "-h"][..],
        &["search", "--help"][..],
        &["tree", "--help"][..],
        &["delete", "--help"][..],
        &["open", "--help"][..],
        &["reveal", "--help"][..],
    ] {
        let output = mftree(args);
        assert_eq!(
            output.status.code(),
            Some(0),
            "{args:?}: {}",
            stderr(&output)
        );
        let text = stdout(&output);
        let is_agent_guide = args == ["help", "agent"];
        assert!(
            text.contains("USAGE") || is_agent_guide,
            "{args:?} should print usage:\n{text}"
        );
        assert!(
            stderr(&output).is_empty(),
            "{args:?} should not write to stderr"
        );
    }
    let help = stdout(&mftree(&["--help"]));
    for needle in [
        "mftree ls",
        "mftree top",
        "mftree search",
        "mftree tree",
        "mftree delete",
        "mftree help agent",
    ] {
        assert!(help.contains(needle), "main help should mention {needle}");
    }
    let agent = stdout(&mftree(&["help", "agent"]));
    for needle in [
        "CONTRACT",
        "confirmation_required",
        "unsafe_target",
        "SAFE WORKFLOW",
    ] {
        assert!(
            agent.contains(needle),
            "agent guide should mention {needle}"
        );
    }

    let version = mftree(&["version"]);
    assert_eq!(version.status.code(), Some(0));
    assert_eq!(
        stdout(&version).trim(),
        concat!("mftree ", env!("CARGO_PKG_VERSION"))
    );
    assert_eq!(stdout(&mftree(&["--version"])), stdout(&version));
    assert_eq!(stdout(&mftree(&["-V"])), stdout(&version));
    let version_json = mftree(&["version", "--json"]);
    assert_eq!(version_json.status.code(), Some(0));
    let v = json(&version_json);
    assert_eq!(v["ok"], true);
    assert_eq!(v["name"], "mftree");
    assert_eq!(v["version"], env!("CARGO_PKG_VERSION"));
}

#[test]
fn unknown_commands_and_usage_errors_are_reported() {
    let output = mftree(&["frobnicate"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("unknown command: frobnicate"));
    assert!(stdout(&output).is_empty());

    // With --json, usage errors are still one JSON object on stdout.
    for (args, command) in [
        (&["frobnicate", "--json"][..], "mftree"),
        (&["--nope", "--json"][..], "mftree"),
        (&["scan", "--top", "0", "--json"][..], "scan"),
        (&["scan", "--walk", "--mft", "--json"][..], "scan"),
        (&["scan", "--top", "--json"][..], "scan"),
        (&["ls", "--limit", "0", "--json"][..], "ls"),
        (&["ls", "--dirs", "--files", "--json"][..], "ls"),
        (&["ls", "--sort", "nope", "--json"][..], "ls"),
        (
            &["top", "--min-size", "2GB", "--max-size", "1GB", "--json"][..],
            "top",
        ),
        (&["top", "--category", "nope", "--json"][..], "top"),
        (&["top", "--ext", "", "--json"][..], "top"),
        (&["top", "--dirs", "--json"][..], "top"),
        (&["search", "--json"][..], "search"),
        (&["search", "q", "--in", "bad", "--json"][..], "search"),
        (
            &["search", "q", "--dirs", "--files", "--json"][..],
            "search",
        ),
        (&["tree", "--depth", "40", "--json"][..], "tree"),
        (&["tree", "--limit", "0", "--json"][..], "tree"),
        (&["delete", "--json"][..], "delete"),
        (
            &["delete", "C:\\x", "--recycle", "--permanent", "--json"][..],
            "delete",
        ),
        (&["open", "--json"][..], "open"),
        (&["reveal", "--json", "a", "b"][..], "reveal"),
        (&["drives", "--json", "--nope"][..], "drives"),
        (&["drives", "extra", "--json"][..], "drives"),
        (&["help", "nope", "--json"][..], "help"),
        (&["version", "extra", "--json"][..], "version"),
    ] {
        let output = mftree(args);
        assert_eq!(
            output.status.code(),
            Some(2),
            "{args:?} should be a usage error: {}",
            stdout(&output)
        );
        let v = json(&output);
        assert_eq!(v["ok"], false, "{args:?}");
        assert_eq!(v["error"]["code"], "usage", "{args:?}: {v}");
        assert_eq!(v["command"], command, "{args:?}");
        assert!(
            !v["error"]["message"].as_str().unwrap().is_empty(),
            "{args:?}"
        );
        assert!(v["error"]["hint"].is_string(), "{args:?}");
        assert!(
            stderr(&output).is_empty(),
            "{args:?} json usage errors should not write stderr"
        );
    }

    // Without --json, usage errors go to stderr and stdout stays clean.
    for args in [
        &["--nope"][..],
        &["-x"][..],
        &["scan", "--nope"][..],
        &["scan", "--json=1"][..],
        &["scan", "a", "b"][..],
        &["ls", "--limit", "0"][..],
        &["search", ""][..],
        &["delete", "C:\\x", "--permanent", "--recycle"][..],
        &["open"][..],
    ] {
        let output = mftree(args);
        assert_eq!(
            output.status.code(),
            Some(2),
            "{args:?} should be a usage error"
        );
        assert!(
            !stderr(&output).is_empty(),
            "{args:?} should explain the error"
        );
        assert!(
            stdout(&output).is_empty(),
            "{args:?} should keep stdout clean"
        );
    }
}

// ---------------------------------------------------------------------------
// scan and drives
// ---------------------------------------------------------------------------

#[test]
fn walk_scan_prints_text_and_json_reports() {
    let base = make_fixture("scan");
    let path = base.to_str().unwrap();

    let output = mftree(&["scan", path, "--walk", "--top", "1"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let text = stdout(&output);
    assert!(text.contains(path), "report should name the scope:\n{text}");
    assert!(text.contains("Engine:    Directory walk"));
    assert!(text.contains("Largest children"));
    assert!(text.contains("Largest files"));
    assert!(
        text.contains("SIZE")
            && text.contains("SHARE")
            && text.contains("ITEMS")
            && text.contains("NAME")
    );
    assert!(text.contains("PATH"));
    assert!(
        text.contains("... and 4 more"),
        "top=1 should report omitted children:\n{text}"
    );
    assert!(
        text.contains("... and 5 more"),
        "top=1 should report omitted files:\n{text}"
    );
    assert!(
        !text.contains("Walking directories"),
        "progress belongs on stderr"
    );

    let output = mftree(&["scan", "--walk", "--json", "--top=1", path]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert!(
        stderr(&output).is_empty(),
        "json mode must not print progress: {}",
        stderr(&output)
    );
    let v = json(&output);
    assert_eq!(v["ok"], true);
    assert_eq!(v["engine"], "directory_walk");
    assert_eq!(v["scope"]["path"], path);
    assert_eq!(v["scope"]["files"], 6);
    assert_eq!(v["scope"]["folders"], 5);
    assert_eq!(v["scope"]["allocated_bytes"], 110_592);
    assert_eq!(v["scope"]["logical_bytes"], 106_506);
    assert_eq!(v["top_dirs"].as_array().unwrap().len(), 1);
    assert_eq!(v["top_dirs"][0]["name"], "zdir");
    assert_eq!(v["top_dirs"][0]["category"], "folder");
    assert_eq!(v["top_dirs"][0]["is_dir"], true);
    assert!(v["top_dirs"][0]["share_of_scope_pct"].is_number());
    assert_eq!(v["top_files"].as_array().unwrap().len(), 1);
    assert_eq!(v["top_files"][0]["name"], "game.mkv");
    assert_eq!(v["top_files"][0]["category"], "video");
    assert!(v["top_files"][0]["share_of_scope_pct"].is_number());
    let categories = v["categories"].as_array().unwrap();
    assert_eq!(categories[0]["category"], "other"); // .bin files
    assert!(categories.iter().any(|c| c["category"] == "video"));
    assert!(categories.iter().any(|c| c["category"] == "document"));
    let category_allocated: u64 = categories
        .iter()
        .map(|c| c["allocated"].as_u64().unwrap())
        .sum();
    assert_eq!(
        category_allocated,
        v["scope"]["allocated_bytes"].as_u64().unwrap()
    );

    let output = mftree(&["scan", "--walk", "--", path]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "-- should end option parsing: {}",
        stderr(&output)
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn missing_paths_fail_with_structured_errors() {
    let missing = temp_path("missing");
    let _ = std::fs::remove_dir_all(&missing);
    let path = missing.to_str().unwrap();

    let output = mftree(&["scan", path, "--walk"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(stderr(&output).contains("Scan failed for"));

    for args in [
        vec!["scan", path, "--walk", "--json"],
        vec!["ls", path, "--walk", "--json"],
        vec!["top", path, "--walk", "--json"],
        vec!["search", "x", path, "--walk", "--json"],
        vec!["tree", path, "--walk", "--json"],
    ] {
        let output = mftree(&args);
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert!(stderr(&output).is_empty(), "{args:?}");
        let v = json(&output);
        assert_eq!(v["ok"], false, "{args:?}");
        assert_eq!(v["error"]["code"], "path_not_found", "{args:?}: {v}");
        assert_eq!(v["path"], path, "{args:?}");
        assert!(
            v["error"]["message"].as_str().unwrap().contains("Cannot"),
            "{args:?}: {v}"
        );
        assert!(v["error"]["hint"].is_null(), "{args:?}");
    }

    // A file path is not a folder for ls.
    let base = make_fixture("notdir");
    let file = base.join("mid.bin");
    let output = mftree(&["ls", file.to_str().unwrap(), "--walk", "--json"]);
    assert_eq!(output.status.code(), Some(1));
    let v = json(&output);
    assert_eq!(v["error"]["code"], "not_a_directory");
    assert_eq!(v["command"], "ls");
    assert_eq!(v["path"], file.to_str().unwrap());
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn drives_text_and_json_are_consistent() {
    let text = mftree(&["drives"]);
    assert_eq!(text.status.code(), Some(0), "stderr: {}", stderr(&text));
    let text = stdout(&text);
    let first_line = text.lines().next().unwrap_or_default();
    assert!(
        first_line.trim_start().starts_with("DRIVE") || text.contains("No mounted drives"),
        "unexpected drives heading: {text}"
    );

    let json_output = mftree(&["drives", "--json"]);
    assert_eq!(
        json_output.status.code(),
        Some(0),
        "stderr: {}",
        stderr(&json_output)
    );
    let v = json(&json_output);
    assert_eq!(v["ok"], true);
    let drives = v["drives"].as_array().expect("drives array");
    for drive in drives {
        let name = drive["name"].as_str().unwrap();
        assert!(drive["root"].as_str().unwrap().starts_with(name));
        assert!(drive["free_bytes"].as_u64().unwrap() <= drive["total_bytes"].as_u64().unwrap());
        assert!(
            text.contains(name),
            "text table should mention {name}:\n{text}"
        );
    }
}

// ---------------------------------------------------------------------------
// ls
// ---------------------------------------------------------------------------

#[test]
fn ls_lists_children_sorted_filtered_and_truncated() {
    let base = make_fixture("ls");
    let path = base.to_str().unwrap();

    let output = mftree(&["ls", path, "--walk", "--json", "--limit", "2"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let v = json(&output);
    assert_eq!(v["ok"], true);
    assert_eq!(v["command"], "ls");
    assert_eq!(v["engine"], "directory_walk");
    assert_eq!(v["metric"], "allocated");
    assert_eq!(v["sort"], "size");
    assert_eq!(v["scope"]["path"], path);
    assert_eq!(v["scope"]["files"], 6);
    assert_eq!(v["scope"]["folders"], 5);
    assert_eq!(v["scope"]["allocated_bytes"], 110_592);
    assert_eq!(v["total_children"], 5);
    assert_eq!(v["returned"], 2);
    assert_eq!(v["truncated"], true);
    assert_eq!(entry_names(&v, "name", "entries"), vec!["zdir", "adir"]);
    let zdir = &v["entries"][0];
    assert_eq!(zdir["is_dir"], true);
    assert_eq!(zdir["category"], "folder");
    assert_eq!(zdir["allocated"], 90_112);
    assert_eq!(zdir["logical"], 90_112);
    assert_eq!(zdir["size"], 90_112);
    assert_eq!(zdir["files"], 3);
    assert_eq!(zdir["folders"], 1);
    assert_eq!(zdir["path"], base.join("zdir").to_str().unwrap());
    let share = zdir["share_of_scope_pct"].as_f64().unwrap();
    assert!((share - 81.48).abs() < 0.02, "unexpected share {share}");
    let adir = &v["entries"][1];
    assert_eq!(adir["is_dir"], true);
    assert_eq!(adir["category"], "folder");

    // sort=name, limit 1
    let v = json(&mftree(&[
        "ls",
        path,
        "--walk",
        "--json",
        "--sort",
        "name",
        "--limit=1",
    ]));
    assert_eq!(v["sort"], "name");
    assert_eq!(entry_names(&v, "name", "entries"), vec!["adir"]);
    assert_eq!(v["truncated"], true);

    // --dirs and --files
    let v = json(&mftree(&["ls", path, "--walk", "--json", "--dirs"]));
    assert_eq!(v["total_children"], 3);
    assert_eq!(
        entry_names(&v, "name", "entries"),
        vec!["zdir", "adir", "emptydir"]
    );
    let v = json(&mftree(&["ls", path, "--walk", "--json", "--files"]));
    assert_eq!(v["total_children"], 2);
    assert_eq!(
        entry_names(&v, "name", "entries"),
        vec!["mid.bin", "tiny.txt"]
    );
    assert_eq!(v["entries"][0]["is_dir"], false);
    assert_eq!(v["entries"][0]["category"], "other");
    assert_eq!(v["entries"][0]["files"], 1);
    assert_eq!(v["entries"][1]["category"], "document");

    // --sort items: folders by recursive files+folders, then size
    let v = json(&mftree(&[
        "ls", path, "--walk", "--json", "--sort", "items",
    ]));
    assert_eq!(
        entry_names(&v, "name", "entries"),
        vec!["zdir", "adir", "mid.bin", "tiny.txt", "emptydir"]
    );

    // --all, and metric=logical changes tiny.txt's size/share (10 logical vs 4096 allocated)
    let v = json(&mftree(&[
        "ls", path, "--walk", "--json", "--all", "--metric", "logical",
    ]));
    assert_eq!(v["metric"], "logical");
    assert_eq!(v["returned"], 5);
    assert_eq!(v["truncated"], false);
    let tiny = v["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["name"] == "tiny.txt")
        .unwrap();
    assert_eq!(
        v["entries"].as_array().unwrap().last().unwrap()["name"],
        "emptydir"
    );
    assert_eq!(tiny["allocated"], 4096);
    assert_eq!(tiny["logical"], 10);
    assert_eq!(tiny["size"], 10);
    assert_eq!(tiny["category"], "document");

    // text report
    let output = mftree(&["ls", path, "--walk", "--limit", "2"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let text = stdout(&output);
    assert!(text.contains(path));
    assert!(text.contains("Engine:    Directory walk"));
    assert!(text.contains("List:      showing 2 of 5 children · sorted by size (allocated)"));
    assert!(
        text.contains("SIZE")
            && text.contains("SHARE")
            && text.contains("ITEMS")
            && text.contains("NAME")
    );
    assert!(text.contains("zdir\\"));
    assert!(text.contains("... and 3 more"));

    // empty folder
    let empty = base.join("emptydir");
    let v = json(&mftree(&[
        "ls",
        empty.to_str().unwrap(),
        "--walk",
        "--json",
    ]));
    assert_eq!(v["total_children"], 0);
    assert_eq!(v["entries"].as_array().unwrap().len(), 0);
    assert_eq!(v["truncated"], false);
    let output = mftree(&["ls", empty.to_str().unwrap(), "--walk"]);
    assert!(stdout(&output).contains("(empty)"));

    let _ = std::fs::remove_dir_all(&base);
}

// ---------------------------------------------------------------------------
// top
// ---------------------------------------------------------------------------

#[test]
fn top_ranks_and_filters_files() {
    let base = make_fixture("top");
    let path = base.to_str().unwrap();

    let output = mftree(&["top", path, "--walk", "--json", "--limit", "2"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let v = json(&output);
    assert_eq!(v["ok"], true);
    assert_eq!(v["command"], "top");
    assert_eq!(v["metric"], "allocated");
    assert_eq!(v["total_files"], 6);
    assert_eq!(v["total_matches"], 6);
    assert_eq!(v["returned"], 2);
    assert_eq!(v["truncated"], true);
    assert_eq!(v["filters"]["categories"].as_array().unwrap().len(), 0);
    assert_eq!(v["filters"]["extensions"].as_array().unwrap().len(), 0);
    assert!(v["filters"]["min_size"].is_null());
    assert_eq!(
        entry_names(&v, "name", "files"),
        vec!["game.mkv", "data.bin"]
    );
    assert_eq!(v["files"][0]["category"], "video");
    assert_eq!(v["files"][0]["allocated"], 40_960);
    assert_eq!(v["files"][0]["logical"], 40_960);
    assert_eq!(v["files"][0]["size"], 40_960);
    assert_eq!(v["files"][1]["category"], "other");
    assert_eq!(
        v["files"][1]["path"],
        base.join("zdir").join("data.bin").to_str().unwrap()
    );
    let share = v["files"][0]["share_of_scope_pct"].as_f64().unwrap();
    assert!((share - 37.04).abs() < 0.02, "unexpected share {share}");

    // category filter
    let v = json(&mftree(&[
        "top",
        path,
        "--walk",
        "--json",
        "--category",
        "video",
    ]));
    assert_eq!(v["total_matches"], 1);
    assert_eq!(v["total_files"], 6);
    assert_eq!(entry_names(&v, "name", "files"), vec!["game.mkv"]);
    assert_eq!(v["filters"]["categories"][0], "video");

    // extension filter (case-insensitive, dot stripped)
    let v = json(&mftree(&[
        "top", path, "--walk", "--json", "--ext", ".TXT,bin", "--ext", "mkv",
    ]));
    assert_eq!(
        v["filters"]["extensions"],
        serde_json::json!(["txt", "bin", "mkv"])
    );
    assert_eq!(v["total_matches"], 6);
    assert_eq!(
        entry_names(&v, "name", "files"),
        vec![
            "game.mkv",
            "data.bin",
            "target_file.bin",
            "mid.bin",
            "notes.txt",
            "tiny.txt"
        ]
    );

    // category + extension combine with AND
    let v = json(&mftree(&[
        "top",
        path,
        "--walk",
        "--json",
        "--category",
        "document",
        "--ext",
        "txt",
    ]));
    assert_eq!(v["total_matches"], 2);
    assert_eq!(
        entry_names(&v, "name", "files"),
        vec!["notes.txt", "tiny.txt"]
    );
    let v = json(&mftree(&[
        "top",
        path,
        "--walk",
        "--json",
        "--category",
        "document",
        "--ext",
        "bin",
    ]));
    assert_eq!(v["total_matches"], 0);
    assert_eq!(v["returned"], 0);
    assert_eq!(v["truncated"], false);
    let output = mftree(&[
        "top",
        path,
        "--walk",
        "--category",
        "document",
        "--ext",
        "bin",
    ]);
    assert!(stdout(&output).contains("(no matching files)"));

    // size filters use the active metric: tiny.txt is 4096 allocated but 10 logical
    let v = json(&mftree(&[
        "top",
        path,
        "--walk",
        "--json",
        "--min-size",
        "100",
    ]));
    assert_eq!(v["total_matches"], 6);
    let v = json(&mftree(&[
        "top",
        path,
        "--walk",
        "--json",
        "--metric",
        "logical",
        "--min-size",
        "100",
    ]));
    assert_eq!(v["metric"], "logical");
    assert_eq!(v["total_matches"], 5);
    assert!(!entry_names(&v, "name", "files").contains(&"tiny.txt".to_string()));
    let v = json(&mftree(&[
        "top",
        path,
        "--walk",
        "--json",
        "--max-size",
        "8KB",
    ]));
    assert_eq!(
        entry_names(&v, "name", "files"),
        vec!["mid.bin", "notes.txt", "tiny.txt"]
    );
    let v = json(&mftree(&[
        "top",
        path,
        "--walk",
        "--json",
        "--min-size",
        "32KB",
        "--max-size",
        "40KB",
    ]));
    assert_eq!(
        entry_names(&v, "name", "files"),
        vec!["game.mkv", "data.bin"]
    );

    // metric=logical ranking
    let v = json(&mftree(&[
        "top", path, "--walk", "--json", "--metric", "logical", "--limit", "3",
    ]));
    assert_eq!(
        entry_names(&v, "name", "files"),
        vec!["game.mkv", "data.bin", "target_file.bin"]
    );
    assert_eq!(v["files"][2]["size"], 16_384);

    // text report
    let output = mftree(&["top", path, "--walk", "--limit", "1"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let text = stdout(&output);
    assert!(text.contains("Largest files in"));
    assert!(
        text.contains("SIZE")
            && text.contains("SHARE")
            && text.contains("CATEGORY")
            && text.contains("PATH")
    );
    assert!(text.contains("game.mkv"));
    assert!(text.contains("... and 5 more"));
    let text = stdout(&mftree(&["top", path, "--walk", "--category", "video"]));
    assert!(text.contains("Filter:    category=video"));

    let _ = std::fs::remove_dir_all(&base);
}

// ---------------------------------------------------------------------------
// search
// ---------------------------------------------------------------------------

#[test]
fn search_finds_names_paths_and_filters() {
    let base = make_fixture("search");
    let path = base.to_str().unwrap();

    let output = mftree(&["search", "  target  ", path, "--walk", "--json"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let v = json(&output);
    assert_eq!(v["ok"], true);
    assert_eq!(v["command"], "search");
    assert_eq!(v["query"], "target");
    assert_eq!(v["in"], "name");
    assert_eq!(v["metric"], "allocated");
    assert_eq!(v["total_matches"], 2);
    assert_eq!(v["returned"], 2);
    assert_eq!(v["truncated"], false);
    assert_eq!(
        entry_names(&v, "name", "matches"),
        vec!["target_file.bin", "target_dir"]
    );
    assert_eq!(v["matches"][0]["category"], "other");
    assert_eq!(v["matches"][0]["allocated"], 16_384);
    assert_eq!(
        v["matches"][0]["path"],
        base.join("zdir")
            .join("nested")
            .join("target_file.bin")
            .to_str()
            .unwrap()
    );
    assert_eq!(v["matches"][1]["is_dir"], true);
    assert_eq!(v["matches"][1]["category"], "folder");
    assert_eq!(v["matches"][1]["allocated"], 8192);
    assert_eq!(v["matches"][1]["files"], 1);

    // case-insensitive match
    let v = json(&mftree(&[
        "search",
        "TARGET_FILE",
        path,
        "--walk",
        "--json",
    ]));
    assert_eq!(v["total_matches"], 1);
    assert_eq!(entry_names(&v, "name", "matches"), vec!["target_file.bin"]);

    // --in path matches descendants too (target_dir\notes.txt)
    let v = json(&mftree(&[
        "search", "target", path, "--walk", "--json", "--in", "path",
    ]));
    assert_eq!(v["in"], "path");
    assert_eq!(v["total_matches"], 3);
    let mut names = entry_names(&v, "name", "matches");
    names.sort();
    assert_eq!(names, vec!["notes.txt", "target_dir", "target_file.bin"]);

    // --in path with a folder name finds the folder and everything inside it
    let v = json(&mftree(&[
        "search",
        "zdir",
        path,
        "--walk",
        "--json",
        "--in=path",
    ]));
    assert_eq!(v["total_matches"], 5);
    let v = json(&mftree(&[
        "search", "zdir", path, "--walk", "--json", "--in", "path", "--dirs",
    ]));
    assert_eq!(v["total_matches"], 2);
    assert_eq!(entry_names(&v, "name", "matches"), vec!["zdir", "nested"]);

    // --files + --ext
    let v = json(&mftree(&[
        "search", "data", path, "--walk", "--json", "--files", "--ext", "bin",
    ]));
    assert_eq!(v["total_matches"], 1);
    assert_eq!(entry_names(&v, "name", "matches"), vec!["data.bin"]);

    // --dirs with a name query
    let v = json(&mftree(&[
        "search", "dir", path, "--walk", "--json", "--dirs",
    ]));
    assert_eq!(v["total_matches"], 4);
    assert_eq!(
        entry_names(&v, "name", "matches"),
        vec!["zdir", "adir", "target_dir", "emptydir"]
    );

    // no matches
    let v = json(&mftree(&[
        "search",
        "nomatch-xyz",
        path,
        "--walk",
        "--json",
    ]));
    assert_eq!(v["total_matches"], 0);
    assert_eq!(v["matches"].as_array().unwrap().len(), 0);
    assert_eq!(v["truncated"], false);
    let output = mftree(&["search", "nomatch-xyz", path, "--walk"]);
    assert!(stdout(&output).contains("No matches for \"nomatch-xyz\" in names under"));

    // alias find and text table
    let output = mftree(&["find", "target", path, "--walk", "--limit", "1"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let text = stdout(&output);
    assert!(text.contains("2 matches for \"target\" in names under"));
    assert!(
        text.contains("SIZE")
            && text.contains("SHARE")
            && text.contains("CATEGORY")
            && text.contains("PATH")
    );
    assert!(text.contains("target_file.bin"));
    assert!(text.contains("... and 1 more"));

    let _ = std::fs::remove_dir_all(&base);
}

// ---------------------------------------------------------------------------
// tree
// ---------------------------------------------------------------------------

#[test]
fn tree_reports_depth_limits_and_shape() {
    let base = make_fixture("tree");
    let path = base.to_str().unwrap();

    let output = mftree(&[
        "tree", path, "--walk", "--json", "--depth", "2", "--limit", "2",
    ]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let v = json(&output);
    assert_eq!(v["ok"], true);
    assert_eq!(v["command"], "tree");
    assert_eq!(v["metric"], "allocated");
    assert_eq!(v["depth"], 2);
    assert_eq!(v["limit"], 2);
    assert_eq!(v["budget_exhausted"], false);
    let root = &v["root"];
    assert_eq!(root["is_dir"], true);
    assert_eq!(root["path"], path);
    assert_eq!(root["allocated"], 110_592);
    assert_eq!(root["files"], 6);
    assert_eq!(root["folders"], 5);
    assert_eq!(root["children_total"], 5);
    assert_eq!(root["children_shown"], 2);
    assert_eq!(root["truncated"], true);
    assert_eq!(root["depth_limited"], false);
    assert_eq!(entry_names(root, "name", "children"), vec!["zdir", "adir"]);
    let zdir = &root["children"][0];
    assert_eq!(zdir["children_total"], 3);
    assert_eq!(zdir["children_shown"], 2);
    assert_eq!(zdir["truncated"], true);
    assert_eq!(zdir["depth_limited"], false);
    assert_eq!(
        entry_names(zdir, "name", "children"),
        vec!["game.mkv", "data.bin"]
    );
    assert_eq!(zdir["children"][0]["category"], "video");
    assert!(
        zdir["children"][0].get("children").is_none(),
        "file nodes omit children fields"
    );

    // depth 2, generous limit: the folders at the depth boundary are flagged depth_limited
    let v = json(&mftree(&[
        "tree", path, "--walk", "--json", "--depth", "2", "--limit", "5",
    ]));
    let root = &v["root"];
    assert_eq!(root["children_shown"], 5);
    assert_eq!(root["truncated"], false);
    let zdir = &root["children"][0];
    assert_eq!(
        entry_names(zdir, "name", "children"),
        vec!["game.mkv", "data.bin", "nested"]
    );
    let nested = &zdir["children"][2];
    assert_eq!(nested["is_dir"], true);
    assert_eq!(nested["depth_limited"], true);
    assert_eq!(nested["children_total"], 1);
    assert_eq!(nested["children_shown"], 0);
    assert_eq!(nested["truncated"], true);
    assert_eq!(nested["children"].as_array().unwrap().len(), 0);
    let adir = &root["children"][1];
    assert_eq!(entry_names(adir, "name", "children"), vec!["target_dir"]);
    assert_eq!(adir["children"][0]["depth_limited"], true);
    let emptydir = &root["children"][4];
    assert_eq!(emptydir["name"], "emptydir");
    assert_eq!(emptydir["children_total"], 0);
    assert_eq!(emptydir["truncated"], false);
    assert_eq!(emptydir["depth_limited"], false);

    // depth 0 shows only the root
    let v = json(&mftree(&["tree", path, "--walk", "--json", "--depth", "0"]));
    let root = &v["root"];
    assert_eq!(root["depth_limited"], true);
    assert_eq!(root["children_total"], 5);
    assert_eq!(root["children_shown"], 0);
    assert_eq!(root["children"].as_array().unwrap().len(), 0);

    // depth 1 with limit 1: the single shown folder is already at the depth boundary
    let v = json(&mftree(&[
        "tree", path, "--walk", "--json", "--depth", "1", "--limit", "1",
    ]));
    let root = &v["root"];
    assert_eq!(root["children_shown"], 1);
    assert_eq!(root["truncated"], true);
    assert_eq!(root["children"][0]["name"], "zdir");
    assert_eq!(root["children"][0]["depth_limited"], true);
    assert_eq!(root["children"][0]["children_shown"], 0);

    // metric=logical reorders children and uses logical sizes
    let v = json(&mftree(&[
        "tree", path, "--walk", "--json", "--metric", "logical", "--depth", "1", "--limit", "5",
    ]));
    assert_eq!(v["metric"], "logical");
    let root = &v["root"];
    assert_eq!(
        entry_names(root, "name", "children"),
        vec!["zdir", "adir", "mid.bin", "tiny.txt", "emptydir"]
    );
    assert_eq!(root["children"][0]["size"], 90_112);
    let tiny = root["children"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "tiny.txt")
        .unwrap();
    assert_eq!(tiny["size"], 10);
    assert_eq!(tiny["allocated"], 4096);

    // text report
    let output = mftree(&["tree", path, "--walk", "--depth", "1", "--limit", "2"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let text = stdout(&output);
    assert!(text.contains(path));
    assert!(text.contains("allocated"));
    assert!(text.contains("  zdir\\"));
    assert!(
        text.contains("... and 3 more"),
        "root should report remaining children:\n{text}"
    );
    let output = mftree(&["tree", path, "--walk", "--depth", "2", "--limit", "1"]);
    let text = stdout(&output);
    assert!(
        text.contains("... and"),
        "truncated folders should print a footer:\n{text}"
    );

    let _ = std::fs::remove_dir_all(&base);
}

// ---------------------------------------------------------------------------
// delete, open, reveal
// ---------------------------------------------------------------------------

#[test]
fn delete_dry_run_confirmation_and_real_deletes() {
    let base = temp_path("delete");
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("folder")).unwrap();
    std::fs::write(base.join("folder").join("inner.txt"), b"inner").unwrap();
    let file = base.join("file.txt");
    std::fs::write(&file, b"hello").unwrap();
    let file_s = file.to_str().unwrap();
    let folder_s = base.join("folder").to_str().unwrap().to_string();

    // dry run reports the plan and changes nothing
    let output = mftree(&["delete", file_s, "--dry-run", "--json"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let v = json(&output);
    assert_eq!(v["ok"], true);
    assert_eq!(v["command"], "delete");
    assert_eq!(v["dry_run"], true);
    assert_eq!(v["path"], file_s);
    assert_eq!(v["mode"], "recycle");
    assert_eq!(v["exists"], true);
    assert_eq!(v["target_type"], "file");
    assert_eq!(v["would_delete"], true);
    assert!(file.exists(), "dry run must not delete anything");

    let v = json(&mftree(&[
        "delete",
        &folder_s,
        "--permanent",
        "--dry-run",
        "--json",
    ]));
    assert_eq!(v["mode"], "permanent");
    assert_eq!(v["target_type"], "directory");
    assert_eq!(v["would_delete"], true);
    assert!(base.join("folder").exists());

    let missing = base.join("never-existed").to_str().unwrap().to_string();
    let v = json(&mftree(&["delete", &missing, "--dry-run", "--json"]));
    assert_eq!(v["ok"], true);
    assert_eq!(v["exists"], false);
    assert_eq!(v["would_delete"], false);
    assert!(v["target_type"].is_null());

    // without --yes nothing is deleted, even with --permanent
    let output = mftree(&["delete", file_s, "--permanent", "--json"]);
    assert_eq!(output.status.code(), Some(2));
    let v = json(&output);
    assert_eq!(v["ok"], false);
    assert_eq!(v["command"], "delete");
    assert_eq!(v["error"]["code"], "confirmation_required");
    assert_eq!(v["path"], file_s);
    assert!(v["error"]["hint"].is_string());
    assert!(file.exists(), "a refused delete must not touch the file");

    let output = mftree(&["delete", file_s, "--permanent"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("Refusing to delete"));
    assert!(stderr(&output).contains("Hint:"));
    assert!(stdout(&output).is_empty());
    assert!(file.exists());

    // permanent delete of a file
    let output = mftree(&["delete", file_s, "--permanent", "--yes", "--json"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let v = json(&output);
    assert_eq!(v["ok"], true);
    assert_eq!(v["dry_run"], false);
    assert_eq!(v["deleted"], true);
    assert_eq!(v["mode"], "permanent");
    assert_eq!(v["target_type"], "file");
    assert_eq!(v["exists"], false);
    assert!(!file.exists());

    // permanent delete of a folder tree via the rm alias
    let output = mftree(&["rm", &folder_s, "--permanent", "--yes", "--json"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let v = json(&output);
    assert_eq!(v["deleted"], true);
    assert_eq!(v["target_type"], "directory");
    assert!(!base.join("folder").exists());

    // recycle delete
    let recycle = base.join("recycle-me.tmp");
    std::fs::write(&recycle, b"bye").unwrap();
    let output = mftree(&["delete", recycle.to_str().unwrap(), "--yes", "--json"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let v = json(&output);
    assert_eq!(v["deleted"], true);
    assert_eq!(v["mode"], "recycle");
    assert!(!recycle.exists());

    // missing path on a real delete
    let output = mftree(&["delete", &missing, "--permanent", "--yes", "--json"]);
    assert_eq!(output.status.code(), Some(1));
    let v = json(&output);
    assert_eq!(v["error"]["code"], "path_not_found");
    assert_eq!(v["path"], missing);

    // drive roots are always refused (never touched)
    for root in ["C:\\", "C:/"] {
        for extra in [
            &["--permanent", "--yes", "--json"][..],
            &["--dry-run", "--json"][..],
        ] {
            let mut args = vec!["delete", root];
            args.extend_from_slice(extra);
            let output = mftree(&args);
            assert_eq!(output.status.code(), Some(1), "{args:?}");
            let v = json(&output);
            assert_eq!(v["ok"], false);
            assert_eq!(v["error"]["code"], "unsafe_target", "{args:?}");
        }
    }
    assert!(std::path::Path::new("C:\\").exists());

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn open_and_reveal_validate_paths_without_touching_the_desktop() {
    let missing = temp_path("open-missing");
    let _ = std::fs::remove_dir_all(&missing);
    let missing_s = missing.to_str().unwrap();

    for command in ["open", "reveal"] {
        let output = mftree(&[command, missing_s, "--json"]);
        assert_eq!(output.status.code(), Some(1), "{command}");
        let v = json(&output);
        assert_eq!(v["ok"], false);
        assert_eq!(v["command"], command);
        assert_eq!(v["error"]["code"], "path_not_found");
        assert_eq!(v["path"], missing_s);

        let output = mftree(&[command, missing_s]);
        assert_eq!(output.status.code(), Some(1));
        assert!(stderr(&output).contains("Path not found"));
        assert!(stdout(&output).is_empty());
    }
}
