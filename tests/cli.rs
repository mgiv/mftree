//! Process-level checks for the command-line interface (no GUI is launched here).

use std::path::PathBuf;
use std::process::{Command, Output};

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

fn temp_path(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("mftree-cli-test-{}-{name}", std::process::id()))
}

#[test]
fn help_and_version_exit_zero() {
    for args in [
        &["--help"][..],
        &["-h"][..],
        &["help"][..],
        &["help", "scan"][..],
        &["help", "drives"][..],
        &["scan", "--help"][..],
        &["drives", "-h"][..],
    ] {
        let output = mftree(args);
        assert_eq!(
            output.status.code(),
            Some(0),
            "{args:?}: {}",
            stderr(&output)
        );
        let text = stdout(&output);
        assert!(
            text.contains("USAGE"),
            "{args:?} should print usage:\n{text}"
        );
    }
    let version = mftree(&["version"]);
    assert_eq!(version.status.code(), Some(0));
    assert!(stdout(&version).starts_with("mftree "));
    assert_eq!(stdout(&mftree(&["--version"])), stdout(&version));
    assert_eq!(stdout(&mftree(&["-V"])), stdout(&version));
}

#[test]
fn unknown_commands_and_options_are_usage_errors() {
    let output = mftree(&["frobnicate"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("unknown command: frobnicate"));
    assert!(stdout(&output).is_empty());

    for args in [
        &["--nope"][..],
        &["-x"][..],
        &["scan", "--nope"][..],
        &["scan", "--walk", "--mft"][..],
        &["scan", "--top", "0"][..],
        &["scan", "--top=501"][..],
        &["scan", "--top"][..],
        &["scan", "--top", "abc"][..],
        &["scan", "a", "b"][..],
        &["drives", "--nope"][..],
        &["drives", "extra"][..],
        &["help", "nope"][..],
        &["version", "extra"][..],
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
    }
}

#[test]
fn walk_scan_prints_text_and_json_reports() {
    let base = temp_path("scan");
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("nested")).unwrap();
    std::fs::write(base.join("nested").join("alpha.bin"), vec![1u8; 8192]).unwrap();
    std::fs::write(base.join("beta.txt"), b"hello").unwrap();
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
    assert!(text.contains("SIZE") && text.contains("SHARE") && text.contains("PATH"));
    assert!(
        text.contains("... and 1 more"),
        "top=1 should report omitted rows:\n{text}"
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
    let json_text = stdout(&output);
    assert_eq!(
        json_text.trim().lines().count(),
        1,
        "json output should be one line"
    );
    let v: serde_json::Value = serde_json::from_str(&json_text).expect("valid JSON");
    assert_eq!(v["ok"], true);
    assert_eq!(v["engine"], "directory_walk");
    assert_eq!(v["scope"]["files"], 2);
    assert_eq!(v["scope"]["folders"], 1);
    assert_eq!(v["top_dirs"].as_array().unwrap().len(), 1);
    assert!(v["top_dirs"][0]["share_of_scope_pct"].is_number());
    assert!(v["top_files"][0]["share_of_scope_pct"].is_number());
    assert_eq!(v["top_files"].as_array().unwrap().len(), 1);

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
fn missing_path_fails_with_exit_one_and_json_error() {
    let missing = temp_path("missing");
    let _ = std::fs::remove_dir_all(&missing);
    let path = missing.to_str().unwrap();

    let output = mftree(&["scan", path, "--walk"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(stderr(&output).contains("Scan failed for"));

    let output = mftree(&["scan", path, "--walk", "--json"]);
    assert_eq!(output.status.code(), Some(1));
    let v: serde_json::Value = serde_json::from_slice(&output.stdout).expect("valid JSON error");
    assert_eq!(v["ok"], false);
    assert_eq!(v["path"], path);
    assert!(v["error"].as_str().unwrap().contains("Cannot"));
}

#[test]
fn drives_text_and_json_are_consistent() {
    let text = mftree(&["drives"]);
    assert_eq!(text.status.code(), Some(0), "stderr: {}", stderr(&text));
    let text = stdout(&text);
    let first_line = text.lines().next().unwrap_or_default();
    assert!(
        first_line.starts_with("DRIVE") || text.contains("No mounted drives"),
        "unexpected drives heading: {text}"
    );

    let json_output = mftree(&["drives", "--json"]);
    assert_eq!(
        json_output.status.code(),
        Some(0),
        "stderr: {}",
        stderr(&json_output)
    );
    let json_text = stdout(&json_output);
    assert_eq!(
        json_text.trim().lines().count(),
        1,
        "drives --json should be one line"
    );
    let drives: Vec<serde_json::Value> =
        serde_json::from_str(&json_text).expect("valid JSON array");
    for drive in &drives {
        let name = drive["name"].as_str().unwrap();
        assert!(drive["root"].as_str().unwrap().starts_with(name));
        assert!(drive["free_bytes"].as_u64().unwrap() <= drive["total_bytes"].as_u64().unwrap());
        assert!(
            text.contains(name),
            "text table should mention {name}:\n{text}"
        );
    }
}
