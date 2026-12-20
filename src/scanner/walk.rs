//! Portable parallel directory walker used when raw NTFS access is unavailable.
//!
//! Each directory lists itself once with `read_dir`, then hands its subdirectories to Rayon for
//! work-stealing traversal. Reparse points (junctions, symlinks, cloud placeholders) are skipped
//! so cycles are impossible and files are counted once per name.

use super::model::{Engine, RawEntry, ScanMeta, ScanProgress, ScanResult, build_tree};
use super::sys;
use std::fs::{self, ReadDir};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Instant;
use rayon::prelude::*;

type ProgressFn<'a> = &'a (dyn Fn(ScanProgress) + Send + Sync);

struct LocalNode {
    name: String,
    is_dir: bool,
    logical: u64,
    allocated: u64,
    children: Vec<LocalNode>,
}

struct Ctx<'a> {
    cluster: u64,
    progress: ProgressFn<'a>,
    entries: AtomicU64,
    started: Instant,
    last_report_ms: AtomicU64,
    error_count: AtomicU64,
    errors: Mutex<Vec<String>>,
}

impl Ctx<'_> {
    fn note_error(&self, path: &Path, err: &dyn std::fmt::Display) {
        self.error_count.fetch_add(1, Ordering::Relaxed);
        let mut errors = self.errors.lock().unwrap_or_else(|e| e.into_inner());
        if errors.len() < 12 {
            errors.push(format!("{}: {err}", path.display()));
        }
    }

    fn tick(&self) {
        let count = self.entries.fetch_add(1, Ordering::Relaxed) + 1;
        let now_ms = self.started.elapsed().as_millis() as u64;
        let last = self.last_report_ms.load(Ordering::Relaxed);
        if now_ms.saturating_sub(last) >= 80
            && self
                .last_report_ms
                .compare_exchange(last, now_ms, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
        {
            (self.progress)(ScanProgress {
                phase: "Walking directories",
                fraction: None,
                detail: format!("{} items", crate::format::format_count(count)),
            });
        }
    }
}

fn is_reparse(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        let _ = meta;
        false
    }
}

fn round_up(size: u64, cluster: u64) -> u64 {
    if size == 0 || cluster == 0 {
        return 0;
    }
    size.checked_next_multiple_of(cluster).unwrap_or(size)
}

fn visit(path: &Path, name: String, ctx: &Ctx<'_>, depth: usize) -> LocalNode {
    ctx.tick();
    let mut children: Vec<LocalNode> = Vec::new();
    let mut subdirs: Vec<(PathBuf, String)> = Vec::new();
    let mut logical = 0u64;
    let mut allocated = 0u64;

    if depth > 512 {
        ctx.note_error(path, &"directory nesting deeper than 512 levels");
    } else {
        match fs::read_dir(path) {
            Ok(iter) => {
                collect_entries(iter, &mut children, &mut subdirs, ctx);
            }
            Err(err) => ctx.note_error(path, &err),
        }
    }

    if !subdirs.is_empty() {
        let found: Vec<LocalNode> = subdirs
            .into_par_iter()
            .map(|(child_path, child_name)| visit(&child_path, child_name, ctx, depth + 1))
            .collect();
        for child in &found {
            logical = logical.saturating_add(child.logical);
            allocated = allocated.saturating_add(child.allocated);
        }
        children.extend(found);
    }
    for child in &children {
        if !child.is_dir {
            logical = logical.saturating_add(child.logical);
            allocated = allocated.saturating_add(child.allocated);
        }
    }

    LocalNode {
        name,
        is_dir: true,
        logical,
        allocated,
        children,
    }
}

fn collect_entries(
    iter: ReadDir,
    files: &mut Vec<LocalNode>,
    subdirs: &mut Vec<(PathBuf, String)>,
    ctx: &Ctx<'_>,
) {
    for item in iter {
        let Ok(entry) = item else {
            ctx.error_count.fetch_add(1, Ordering::Relaxed);
            continue;
        };
        let path = entry.path();
        let Ok(ft) = entry.file_type() else {
            ctx.error_count.fetch_add(1, Ordering::Relaxed);
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if ft.is_dir() {
            match entry.metadata() {
                Ok(meta) if is_reparse(&meta) => continue,
                Ok(_) => subdirs.push((path, name)),
                Err(err) => ctx.note_error(&path, &err),
            }
        } else if ft.is_file() {
            match entry.metadata() {
                Ok(meta) => {
                    if is_reparse(&meta) {
                        continue;
                    }
                    ctx.tick();
                    let size = meta.len();
                    let alloc = round_up(size, ctx.cluster);
                    files.push(LocalNode {
                        name,
                        is_dir: false,
                        logical: size,
                        allocated: alloc,
                        children: Vec::new(),
                    });
                }
                Err(err) => ctx.note_error(&path, &err),
            }
        }
    }
}

fn flatten(node: LocalNode, parent_rec: u32, out: &mut Vec<RawEntry>, next: &mut u32) -> u32 {
    let rec = *next;
    *next += 1;
    out.push(RawEntry {
        rec,
        parent_rec,
        name: node.name.into_boxed_str(),
        logical: node.logical,
        allocated: node.allocated,
        is_dir: node.is_dir,
    });
    for child in node.children {
        flatten(child, rec, out, next);
    }
    rec
}

fn root_display_name(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if let Some(root) = sys::volume_root_of(&raw) {
        if sys::components_below_root(&raw).is_empty() {
            return root.trim_end_matches(['\\', '/']).to_string();
        }
    }
    if path.parent().is_none() || raw == "/" {
        return raw.into_owned();
    }
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| raw.into_owned())
}

/// Walk `requested_path` in parallel. Returns `Err` only when the root itself cannot be read.
pub fn walk(requested_path: &str, progress: ProgressFn<'_>) -> Result<ScanResult, String> {
    let started = Instant::now();
    let raw_path = Path::new(requested_path);
    let meta_root = fs::metadata(raw_path)
        .map_err(|e| format!("Cannot open {requested_path}: {e}"))?;
    if !meta_root.is_dir() {
        return Err(format!("{requested_path} is not a directory"));
    }
    let volume_root = sys::volume_root_of(requested_path).unwrap_or_else(|| requested_path.to_string());
    let info = sys::volume_details(&volume_root);
    let cluster = if info.bytes_per_cluster > 0 { info.bytes_per_cluster as u64 } else { 4096 };

    let clean = requested_path.trim_end_matches(['\\', '/']);
    let clean = if clean.is_empty() { requested_path } else { clean };
    let root_name = root_display_name(raw_path);

    (progress)(ScanProgress {
        phase: "Walking directories",
        fraction: None,
        detail: "starting parallel walk".into(),
    });

    let ctx = Ctx {
        cluster,
        progress,
        entries: AtomicU64::new(0),
        started,
        last_report_ms: AtomicU64::new(0),
        error_count: AtomicU64::new(0),
        errors: Mutex::new(Vec::new()),
    };

    // Read the root once; failure is fatal, unlike a failure under a child directory.
    let iter = fs::read_dir(raw_path).map_err(|e| format!("Cannot read {requested_path}: {e}"))?;
    let mut files: Vec<LocalNode> = Vec::new();
    let mut subdirs: Vec<(PathBuf, String)> = Vec::new();
    ctx.tick();
    collect_entries(iter, &mut files, &mut subdirs, &ctx);
    let found: Vec<LocalNode> = subdirs
        .into_par_iter()
        .map(|(child_path, child_name)| visit(&child_path, child_name, &ctx, 1))
        .collect();
    let mut children = found;
    children.extend(files);
    let total_logical: u64 = children.iter().map(|c| c.logical).sum();
    let total_allocated: u64 = children.iter().map(|c| c.allocated).sum();
    let root = LocalNode {
        name: root_name.clone(),
        is_dir: true,
        logical: total_logical,
        allocated: total_allocated,
        children,
    };
    let mut raw = Vec::with_capacity(ctx.entries.load(Ordering::Relaxed) as usize + 4);
    let mut next = 0u32;
    flatten(root, 0, &mut raw, &mut next);
    let live = raw.len() as u64;
    // Flatten computes directory sizes bottom-up from children; keep root parent self-referential.
    if let Some(first) = raw.first_mut() {
        first.parent_rec = 0;
    }

    let error_count = ctx.error_count.load(Ordering::Relaxed);
    let errors = ctx.errors.into_inner().unwrap_or_else(|e| e.into_inner());
    let meta = ScanMeta {
        engine: Engine::DirectoryWalk,
        volume_root: volume_root.clone(),
        volume_name: info.label.clone(),
        volume_label: info.label,
        file_system: info.file_system,
        serial: info.serial,
        total_bytes: info.total_bytes,
        free_bytes: info.free_bytes,
        bytes_per_cluster: cluster as u32,
        elapsed_ms: started.elapsed().as_secs_f64() * 1000.0,
        scan_ms: started.elapsed().as_secs_f64() * 1000.0,
        records_total: live,
        records_live: live,
        records_corrupt: 0,
        mft_read_bytes: 0,
        allocated_is_estimate: true,
        elevated: sys::is_elevated(),
        engine_note: None,
        requested_path: clean.to_string(),
        error_count,
        errors,
        orphan_files: 0,
    };
    (progress)(ScanProgress {
        phase: "Building the storage tree",
        fraction: Some(0.98),
        detail: format!("{} entries", crate::format::format_count(live)),
    });
    Ok(build_tree(raw, 0, root_name, meta, &[]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walks_a_temporary_tree_and_skips_nothing_regular() {
        let base = std::env::temp_dir().join(format!("mftree-walk-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("a/b")).unwrap();
        fs::create_dir_all(base.join("c")).unwrap();
        fs::write(base.join("a/one.bin"), vec![1u8; 5000]).unwrap();
        fs::write(base.join("a/b/two.bin"), vec![2u8; 123]).unwrap();
        fs::write(base.join("c/three.bin"), vec![3u8; 9000]).unwrap();
        let progress = |_p: ScanProgress| {};
        let result = walk(base.to_str().unwrap(), &progress).unwrap();
        assert_eq!(result.nodes[0].logical, 5000 + 123 + 9000);
        assert_eq!(result.nodes[0].files, 3);
        assert_eq!(result.nodes[0].subfolders(), 3);
        let names: Vec<&str> = result
            .children_of(result.root)
            .iter()
            .map(|&id| &*result.nodes[id as usize].name)
            .collect();
        // c is larger logically while both tie in allocated clusters, so c sorts first.
        assert_eq!(names, vec!["c", "a"]);
        assert_eq!(result.meta.engine, Engine::DirectoryWalk);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn missing_root_is_an_error() {
        let missing = std::env::temp_dir().join("mftree-definitely-not-here-987654");
        let progress = |_p: ScanProgress| {};
        assert!(walk(missing.to_str().unwrap(), &progress).is_err());
    }
}