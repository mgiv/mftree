//! Low-resolution preview snapshots and their per-drive on-disk cache.
//!
//! A full scan can hold millions of nodes. The preview keeps a bounded, breadth-first slice of
//! the largest branches so the desktop app can paint a treemap instantly at startup or when
//! switching to a drive that is still being indexed.

use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::model::{Node, ScanResult, TopFile};

/// Bump when the cache layout or preview shape changes.
pub const PREVIEW_VERSION: u32 = 1;
/// Maximum retained nodes per preview (including the root).
pub const PREVIEW_MAX_NODES: usize = 4096;
/// Deepest folder level included in a preview (the root is depth 0).
pub const PREVIEW_MAX_DEPTH: u16 = 5;
/// Children kept per folder below the root.
pub const PREVIEW_PER_DIR: usize = 64;
/// Children kept directly under the root.
pub const PREVIEW_ROOT_CHILDREN: usize = 256;
/// Largest retained files listed in the preview's Top files view.
pub const PREVIEW_TOP_FILES: usize = 300;

#[derive(Serialize)]
struct PreviewFileRef<'a> {
    version: u32,
    drive_root: &'a str,
    saved_at_unix: u64,
    result: &'a ScanResult,
}

#[derive(Deserialize)]
struct PreviewFile {
    version: u32,
    drive_root: String,
    #[allow(dead_code)]
    saved_at_unix: u64,
    result: ScanResult,
}

/// Build a low-resolution preview of `result`: the root plus breadth-first levels of the
/// largest children, capped by depth, node count and children per folder. Every retained node
/// keeps its original totals, so sizes, shares and file/folder counts stay exact.
pub fn build_preview(result: &ScanResult) -> ScanResult {
    build_preview_with_limits(
        result,
        PREVIEW_MAX_NODES,
        PREVIEW_MAX_DEPTH,
        PREVIEW_PER_DIR,
        PREVIEW_ROOT_CHILDREN,
        PREVIEW_TOP_FILES,
    )
}

fn build_preview_with_limits(
    result: &ScanResult,
    max_nodes: usize,
    max_depth: u16,
    per_dir: usize,
    root_children: usize,
    top_files: usize,
) -> ScanResult {
    if result.nodes.is_empty() || result.root as usize >= result.nodes.len() {
        return result.clone();
    }
    let max_nodes = max_nodes.max(1);
    let mut selected_old: Vec<u32> = Vec::with_capacity(max_nodes.min(result.nodes.len()));
    let mut parents_new: Vec<u32> = Vec::with_capacity(max_nodes.min(result.nodes.len()));
    selected_old.push(result.root);
    parents_new.push(0);
    let mut scope_new = (result.scope == result.root).then_some(0);
    let mut frontier: Vec<(u32, u32)> = vec![(result.root, 0)];

    for depth in 1..=max_depth {
        if selected_old.len() >= max_nodes || frontier.is_empty() {
            break;
        }
        let cap = if depth == 1 { root_children } else { per_dir };
        let mut candidates: Vec<(u32, u32, u64, u64)> = Vec::new();
        for &(old_dir, new_dir) in &frontier {
            let kids = result.children_of(old_dir);
            if kids.is_empty() || cap == 0 {
                continue;
            }
            let picked: Vec<u32> = if kids.len() <= cap {
                kids.to_vec()
            } else {
                let mut v = kids.to_vec();
                v.select_nth_unstable_by(cap - 1, |&a, &b| node_order(result, a, b));
                v.truncate(cap);
                v
            };
            for id in picked {
                let n = &result.nodes[id as usize];
                candidates.push((id, new_dir, n.allocated, n.logical));
            }
        }
        if candidates.is_empty() {
            break;
        }
        candidates.sort_unstable_by(|a, b| {
            b.2.cmp(&a.2)
                .then_with(|| b.3.cmp(&a.3))
                .then_with(|| a.0.cmp(&b.0))
        });
        let remaining = max_nodes - selected_old.len();
        let take = candidates.len().min(remaining);
        let mut next_frontier = Vec::new();
        for &(old_id, parent_new, _, _) in candidates.iter().take(take) {
            let new_id = selected_old.len() as u32;
            selected_old.push(old_id);
            parents_new.push(parent_new);
            if old_id == result.scope {
                scope_new = Some(new_id);
            }
            if result.nodes[old_id as usize].is_dir && depth < max_depth {
                next_frontier.push((old_id, new_id));
            }
        }
        frontier = next_frontier;
    }

    let mut nodes: Vec<Node> = Vec::with_capacity(selected_old.len());
    for (new_id, &old_id) in selected_old.iter().enumerate() {
        let old = &result.nodes[old_id as usize];
        nodes.push(Node {
            name: old.name.clone(),
            parent: parents_new[new_id],
            first_child: 0,
            child_count: 0,
            logical: old.logical,
            allocated: old.allocated,
            files: old.files,
            folders: old.folders,
            is_dir: old.is_dir,
        });
    }
    let mut child_lists: Vec<Vec<u32>> = vec![Vec::new(); nodes.len()];
    for (new_id, &parent) in parents_new.iter().enumerate().skip(1) {
        if let Some(list) = child_lists.get_mut(parent as usize) {
            list.push(new_id as u32);
        }
    }
    let mut children: Vec<u32> = Vec::with_capacity(nodes.len().saturating_sub(1));
    for (id, list) in child_lists.iter().enumerate() {
        nodes[id].first_child = children.len() as u32;
        nodes[id].child_count = list.len() as u32;
        children.extend_from_slice(list);
    }

    let mut files: Vec<(u32, u32)> = selected_old
        .iter()
        .enumerate()
        .filter(|&(_, &old)| !result.nodes[old as usize].is_dir)
        .map(|(new_id, &old_id)| (new_id as u32, old_id))
        .collect();
    files.sort_unstable_by(|a, b| node_order(result, a.1, b.1).then_with(|| a.0.cmp(&b.0)));
    files.truncate(top_files);
    let top_files = files
        .into_iter()
        .map(|(new_id, old_id)| TopFile {
            node: new_id,
            path: result.path_string(old_id).into_boxed_str(),
        })
        .collect();

    ScanResult {
        nodes,
        children,
        top_files,
        root: 0,
        scope: scope_new.unwrap_or(0),
        meta: result.meta.clone(),
    }
}

fn node_order(result: &ScanResult, a: u32, b: u32) -> Ordering {
    let (na, nb) = (&result.nodes[a as usize], &result.nodes[b as usize]);
    nb.allocated
        .cmp(&na.allocated)
        .then_with(|| nb.logical.cmp(&na.logical))
        .then_with(|| na.name.cmp(&nb.name))
}

/// Directory holding the per-drive preview cache. Override with `MFTREE_CACHE_DIR`.
pub fn cache_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("MFTREE_CACHE_DIR").filter(|s| !s.is_empty()) {
        return PathBuf::from(dir);
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|s| !s.is_empty()) {
        let mut p = PathBuf::from(local);
        p.push("mgiv");
        p.push("MFTree");
        p.push("previews");
        return p;
    }
    std::env::temp_dir().join("mftree-previews")
}

fn cache_file(dir: &Path, root: &str) -> PathBuf {
    let id: String = root.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    let id = if id.is_empty() {
        "drive".to_string()
    } else {
        id.to_ascii_uppercase()
    };
    dir.join(format!("{id}.json"))
}

/// Persist a preview for `root` into the default cache directory. Best effort.
pub fn save_preview(root: &str, preview: &ScanResult) {
    let _ = save_preview_to(&cache_dir(), root, preview);
}

/// Load a cached preview for `root`. Rejects stale serials, mismatched volumes and corrupt files.
pub fn load_preview(root: &str, expected_serial: u32) -> Option<ScanResult> {
    load_preview_from(&cache_dir(), root, expected_serial)
}

pub fn save_preview_to(dir: &Path, root: &str, preview: &ScanResult) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let saved_at_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let file = PreviewFileRef {
        version: PREVIEW_VERSION,
        drive_root: root,
        saved_at_unix,
        result: preview,
    };
    let bytes = serde_json::to_vec(&file).map_err(|e| e.to_string())?;
    let final_path = cache_file(dir, root);
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_path = dir.join(format!(
        ".{}.{}.{}.tmp",
        file_id(root),
        std::process::id(),
        stamp
    ));
    fs::write(&tmp_path, &bytes).map_err(|e| e.to_string())?;
    if let Err(err) = fs::rename(&tmp_path, &final_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err.to_string());
    }
    Ok(())
}

fn file_id(root: &str) -> String {
    let id: String = root.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    if id.is_empty() {
        "drive".to_string()
    } else {
        id.to_ascii_uppercase()
    }
}

pub fn load_preview_from(dir: &Path, root: &str, expected_serial: u32) -> Option<ScanResult> {
    let bytes = fs::read(cache_file(dir, root)).ok()?;
    let file: PreviewFile = serde_json::from_slice(&bytes).ok()?;
    if file.version != PREVIEW_VERSION {
        return None;
    }
    if !file.drive_root.eq_ignore_ascii_case(root) {
        return None;
    }
    if !file.result.meta.volume_root.eq_ignore_ascii_case(root) {
        return None;
    }
    if expected_serial != 0
        && file.result.meta.serial != 0
        && file.result.meta.serial as u32 != expected_serial
    {
        return None;
    }
    if !result_is_valid(&file.result) {
        return None;
    }
    Some(file.result)
}

fn result_is_valid(r: &ScanResult) -> bool {
    if r.nodes.is_empty() {
        return false;
    }
    let n = r.nodes.len();
    if r.root as usize >= n || r.scope as usize >= n {
        return false;
    }
    for node in &r.nodes {
        let start = node.first_child as usize;
        let Some(end) = start.checked_add(node.child_count as usize) else {
            return false;
        };
        if end > r.children.len() {
            return false;
        }
    }
    if r.children.iter().any(|&c| c as usize >= n) {
        return false;
    }
    if r.top_files.iter().any(|t| t.node as usize >= n) {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scanner::demo::demo_result;
    use crate::scanner::model::{Engine, RawEntry, ScanMeta, build_tree};

    fn entry(
        rec: u32,
        parent: u32,
        name: &str,
        logical: u64,
        allocated: u64,
        is_dir: bool,
    ) -> RawEntry {
        RawEntry {
            rec,
            parent_rec: parent,
            name: name.into(),
            logical,
            allocated,
            is_dir,
        }
    }

    fn sample_tree() -> ScanResult {
        let mut raw = vec![entry(0, 0, "C:", 0, 0, true)];
        let mut rec = 1u32;
        let mut parent = 1u32;
        raw.push(entry(rec, 0, "Windows", 0, 0, true));
        rec += 1;
        let windows = parent;
        parent = 2;
        raw.push(entry(rec, 0, "Users", 0, 0, true));
        rec += 1;
        let users = parent;
        parent = 3;
        raw.push(entry(rec, 0, "Small", 0, 0, true));
        rec += 1;
        let small = parent;
        let _ = (windows, users, small);
        // Nested inside Windows: 20 files with descending sizes, plus a deep branch.
        for i in 0..20u32 {
            raw.push(entry(
                rec,
                1,
                &format!("win-{i:02}.dll"),
                100_000 - i as u64 * 1000,
                4096 * (100 - i as u64 * 3),
                false,
            ));
            rec += 1;
        }
        raw.push(entry(rec, 0, "DeepDir", 0, 0, true));
        let deep_dir = rec;
        rec += 1;
        raw.push(entry(rec, 1, "System32", 0, 0, true));
        let system32 = rec;
        rec += 1;
        raw.push(entry(rec, 1, "More", 0, 0, true));
        let more = rec;
        rec += 1;
        raw.push(entry(rec, 0, "Movie", 0, 0, true));
        let movie_dir = rec;
        rec += 1;
        raw.push(entry(rec, 2, "movie.mkv", 700_000, 704_512, false));
        rec += 1;
        raw.push(entry(rec, 2, "notes.txt", 120, 4096, false));
        rec += 1;
        raw.push(entry(rec, 3, "tiny.tmp", 1, 4096, false));
        rec += 1;
        // Deep chain: C:DeepDirSystem32MoreLevel4Level5Level6leaf.bin
        let mut p = deep_dir;
        for depth in 4..=7 {
            raw.push(entry(rec, p, &format!("Level{depth}"), 0, 0, true));
            p = rec;
            rec += 1;
        }
        raw.push(entry(rec, p, "leaf.bin", 50_000, 53_248, false));
        let _ = (system32, more, movie_dir);
        let meta = ScanMeta {
            engine: Engine::NtfsMft,
            volume_root: "C:\\".into(),
            requested_path: "C:\\".into(),
            serial: 42,
            ..ScanMeta::default()
        };
        build_tree(raw, 0, "C:".into(), meta, &[])
    }

    #[test]
    fn preview_preserves_totals_and_caps_levels() {
        let full = sample_tree();
        let preview = build_preview_with_limits(&full, 12, 2, 4, 4, 5);
        assert!(preview.nodes.len() <= 12);
        assert!(preview.nodes.len() < full.nodes.len());
        assert_eq!(preview.nodes[0].allocated, full.nodes[0].allocated);
        assert_eq!(preview.nodes[0].logical, full.nodes[0].logical);
        assert_eq!(preview.nodes[0].files, full.nodes[0].files);
        assert_eq!(preview.nodes[0].folders, full.nodes[0].folders);
        assert_eq!(preview.scope, 0);
        // Each folder keeps at most its cap and children offsets are all valid.
        assert!(preview.children_of(0).len() <= 4);
        for node in &preview.nodes {
            if node.is_dir && node.parent != 0 {
                assert!(node.child_count as usize <= 4);
            }
            for &c in &preview.children[..] {
                assert!((c as usize) < preview.nodes.len());
            }
        }
        // Depth is capped at two levels below the root.
        for id in 0..preview.nodes.len() {
            let chain = preview.ancestor_chain(id as u32);
            assert!(chain.len() <= 3, "node {id} at depth {}", chain.len() - 1);
        }
        // Top files are ranked by allocated size and keep real paths.
        assert!(!preview.top_files.is_empty());
        assert!(preview.top_files.len() <= 5);
        for pair in preview.top_files.windows(2) {
            let a = &preview.nodes[pair[0].node as usize];
            let b = &preview.nodes[pair[1].node as usize];
            assert!(a.allocated >= b.allocated);
        }
        assert!(preview.top_files.iter().all(|t| t.path.starts_with("C:\\")));
    }

    #[test]
    fn preview_keeps_everything_when_limits_are_generous() {
        let full = sample_tree();
        let preview = build_preview_with_limits(&full, 10_000, 32, 1000, 1000, 1500);
        assert_eq!(preview.nodes.len(), full.nodes.len());
        assert_eq!(preview.children.len(), full.children.len());
        assert_eq!(preview.top_files.len(), full.top_files.len());
        assert_eq!(preview.nodes[0].allocated, full.nodes[0].allocated);
    }

    #[test]
    fn preview_tracks_a_scoped_folder() {
        let mut full = sample_tree();
        assert!(full.set_scope_by_components(&["Movie".into()]));
        let preview = build_preview_with_limits(&full, 100, 5, 64, 64, 10);
        let scope = &preview.nodes[preview.scope as usize];
        assert_eq!(&*scope.name, "Movie");
        assert_eq!(scope.allocated, full.nodes[full.scope as usize].allocated);
    }

    #[test]
    fn preview_of_demo_fits_the_budget() {
        let full = demo_result();
        let preview = build_preview(&full);
        assert!(preview.nodes.len() <= PREVIEW_MAX_NODES);
        assert!(preview.nodes.len() < full.nodes.len());
        assert_eq!(preview.nodes[0].allocated, full.nodes[0].allocated);
        assert!(preview.top_files.len() <= PREVIEW_TOP_FILES);
    }

    #[test]
    fn preview_cache_roundtrips_and_rejects_bad_files() {
        let dir = std::env::temp_dir().join(format!(
            "mftree-preview-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut full = sample_tree();
        full.meta.serial = 42;
        let preview = build_preview_with_limits(&full, 12, 2, 4, 4, 5);
        save_preview_to(&dir, "C:\\", &preview).unwrap();
        let loaded = load_preview_from(&dir, "C:\\", 42).expect("cached preview loads");
        assert_eq!(loaded.nodes.len(), preview.nodes.len());
        assert_eq!(loaded.nodes[0].allocated, preview.nodes[0].allocated);
        assert_eq!(loaded.top_files.len(), preview.top_files.len());
        // Different volume serial, different root, and corrupt JSON are all rejected.
        assert!(load_preview_from(&dir, "C:\\", 7).is_none());
        assert!(load_preview_from(&dir, "D:\\", 42).is_none());
        fs::write(cache_file(&dir, "C:\\"), b"{not json").unwrap();
        assert!(load_preview_from(&dir, "C:\\", 42).is_none());
        let _ = fs::remove_dir_all(&dir);
    }
}
