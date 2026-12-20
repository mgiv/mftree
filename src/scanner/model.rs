//! Compact retained scan tree shared by the MFT reader, the fallback walker and the UI.

use serde::{Deserialize, Serialize};

/// Which engine produced a scan.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Engine {
    /// Direct raw read of the NTFS Master File Table.
    NtfsMft,
    /// Parallel directory-by-directory walk (portable fallback).
    DirectoryWalk,
}

impl Engine {
    pub fn label(self) -> &'static str {
        match self {
            Engine::NtfsMft => "NTFS MFT",
            Engine::DirectoryWalk => "Directory walk",
        }
    }

    pub fn short(self) -> &'static str {
        match self {
            Engine::NtfsMft => "MFT",
            Engine::DirectoryWalk => "Walk",
        }
    }
}

/// Which size figure the user is currently inspecting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Metric {
    /// Clusters actually allocated on disk (what the volume loses).
    Allocated,
    /// Logical file length (what the file reports).
    Logical,
}

impl Metric {
    pub fn swap(self) -> Self {
        match self {
            Metric::Allocated => Metric::Logical,
            Metric::Logical => Metric::Allocated,
        }
    }
}

/// One retained directory or file. Children of a directory are a contiguous range in
/// `ScanResult::children`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Node {
    pub name: Box<str>,
    pub parent: u32,
    /// Start offset in `ScanResult::children`.
    pub first_child: u32,
    pub child_count: u32,
    /// Recursive logical bytes (own bytes for a file).
    pub logical: u64,
    /// Recursive allocated bytes (own bytes for a file).
    pub allocated: u64,
    /// Recursive file count.
    pub files: u32,
    /// Recursive folder count, including this directory itself.
    pub folders: u32,
    pub is_dir: bool,
}

impl Node {
    pub fn size(&self, metric: Metric) -> u64 {
        match metric {
            Metric::Allocated => self.allocated,
            Metric::Logical => self.logical,
        }
    }

    /// Directories under this node, excluding itself.
    pub fn subfolders(&self) -> u32 {
        if self.is_dir { self.folders.saturating_sub(1) } else { 0 }
    }
}

/// One entry of the flat top-files list, with its full path precomputed once.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TopFile {
    pub node: u32,
    pub path: Box<str>,
}

/// Volume and scan metadata.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScanMeta {
    pub engine: Engine,
    pub volume_root: String,
    pub volume_name: String,
    pub volume_label: String,
    pub file_system: String,
    pub serial: u64,
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub bytes_per_cluster: u32,
    pub elapsed_ms: f64,
    pub scan_ms: f64,
    pub records_total: u64,
    pub records_live: u64,
    pub records_corrupt: u64,
    pub mft_read_bytes: u64,
    pub allocated_is_estimate: bool,
    pub elevated: bool,
    /// Why a different engine than requested was used (for example no elevation for MFT).
    pub engine_note: Option<String>,
    /// The path the user asked to scan.
    pub requested_path: String,
    pub error_count: u64,
    /// First few errors, capped so a pathological tree cannot bloat state or JSON.
    pub errors: Vec<String>,
    pub orphan_files: u64,
}

impl Default for ScanMeta {
    fn default() -> Self {
        Self {
            engine: Engine::DirectoryWalk,
            volume_root: String::new(),
            volume_name: String::new(),
            volume_label: String::new(),
            file_system: String::new(),
            serial: 0,
            total_bytes: 0,
            free_bytes: 0,
            bytes_per_cluster: 4096,
            elapsed_ms: 0.0,
            scan_ms: 0.0,
            records_total: 0,
            records_live: 0,
            records_corrupt: 0,
            mft_read_bytes: 0,
            allocated_is_estimate: false,
            elevated: false,
            engine_note: None,
            requested_path: String::new(),
            error_count: 0,
            errors: Vec::new(),
            orphan_files: 0,
        }
    }
}

/// A complete scan result. Cheap to share behind an `Arc`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScanResult {
    pub nodes: Vec<Node>,
    pub children: Vec<u32>,
    pub top_files: Vec<TopFile>,
    /// The tree root (always node 0, the scanned volume).
    pub root: u32,
    /// The folder the scan was scoped to; equals `root` for whole-volume scans.
    pub scope: u32,
    pub meta: ScanMeta,
}

impl ScanResult {
    #[inline]
    pub fn node(&self, id: u32) -> &Node {
        &self.nodes[id as usize]
    }

    #[inline]
    pub fn children_of(&self, id: u32) -> &[u32] {
        let n = &self.nodes[id as usize];
        let start = n.first_child as usize;
        &self.children[start..start + n.child_count as usize]
    }

    pub fn size(&self, id: u32, metric: Metric) -> u64 {
        self.nodes[id as usize].size(metric)
    }

    /// Node ids from the tree root down to `id`, inclusive.
    pub fn ancestor_chain(&self, id: u32) -> Vec<u32> {
        let mut chain = Vec::with_capacity(12);
        let mut cur = id;
        let mut guard = 0usize;
        loop {
            chain.push(cur);
            if cur == self.root || guard > 4096 {
                break;
            }
            let parent = self.nodes[cur as usize].parent;
            if parent == cur {
                break;
            }
            cur = parent;
            guard += 1;
        }
        chain.reverse();
        chain
    }

    /// Full filesystem path of a node, built on demand for detail panels and search hits.
    pub fn path_string(&self, id: u32) -> String {
        let chain = self.ancestor_chain(id);
        let mut out = String::new();
        if self.meta.engine == Engine::NtfsMft {
            out.push_str(&self.meta.volume_root.trim_end_matches(['\\', '/']));
            if self.meta.volume_root.is_empty() {
                out.push_str(&self.nodes[0].name);
            }
        } else {
            let root_path = self.meta.requested_path.trim_end_matches(['\\', '/']);
            if root_path.is_empty() {
                out.push_str(&self.nodes[0].name);
            } else {
                out.push_str(root_path);
            }
        }
        for &nid in chain.iter().skip(1) {
            out.push('\\');
            out.push_str(&self.nodes[nid as usize].name);
        }
        out
    }

    /// Relative path from the displayed scope ("" for the scope itself).
    pub fn relative_path(&self, id: u32, scope: u32) -> String {
        let chain = self.ancestor_chain(id);
        let mut parts: Vec<&str> = Vec::new();
        let mut inside = false;
        for nid in chain {
            if nid == scope {
                inside = true;
                continue;
            }
            if inside {
                parts.push(&self.nodes[nid as usize].name);
            }
        }
        parts.join("\\")
    }

    /// Find a descendant folder by path components relative to the tree root.
    pub fn find_dir(&self, components: &[String]) -> Option<u32> {
        let mut cur = self.root;
        for comp in components {
            let mut found = None;
            for &child in self.children_of(cur) {
                let n = &self.nodes[child as usize];
                if n.is_dir && n.name.eq_ignore_ascii_case(comp) {
                    found = Some(child);
                    break;
                }
            }
            cur = found?;
        }
        Some(cur)
    }

    /// Apply the requested scope path (relative components below the volume root).
    pub fn set_scope_by_components(&mut self, components: &[String]) -> bool {
        match self.find_dir(components) {
            Some(id) => {
                self.scope = id;
                true
            }
            None => {
                self.scope = self.root;
                false
            }
        }
    }
}

/// A flat entry produced by a scanner before tree aggregation.
#[derive(Clone, Debug)]
pub(crate) struct RawEntry {
    pub rec: u32,
    pub parent_rec: u32,
    pub name: Box<str>,
    pub logical: u64,
    pub allocated: u64,
    pub is_dir: bool,
}

/// Build the retained tree, aggregate totals bottom-up, sort children and collect top files.
pub(crate) fn build_tree(
    raw: Vec<RawEntry>,
    root_rec: u32,
    root_name: String,
    mut meta: ScanMeta,
    scope_components: &[String],
) -> ScanResult {
    if raw.is_empty() {
        return empty_result(root_name, meta);
    }
    let max_rec = raw.iter().map(|e| e.rec).max().unwrap_or(0);
    let mut rec_to_node = vec![u32::MAX; max_rec as usize + 1];
    let root_pos = raw.iter().position(|e| e.rec == root_rec).unwrap_or(0);
    let root_rec_num = raw[root_pos].rec;

    let mut nodes: Vec<Node> = Vec::with_capacity(raw.len());
    // Node 0 is the root, regardless of where it sits in `raw`.
    nodes.push(Node {
        name: root_name.into_boxed_str(),
        parent: 0,
        first_child: 0,
        child_count: 0,
        logical: 0,
        allocated: 0,
        files: 0,
        folders: 1,
        is_dir: true,
    });
    rec_to_node[root_rec_num as usize] = 0;

    // Move each raw record's name straight into its node (no second allocation) and remember
    // the parent MFT record number until all record numbers have node ids.
    let mut parent_recs: Vec<u32> = Vec::with_capacity(raw.len().saturating_sub(1));
    for (i, entry) in raw.into_iter().enumerate() {
        if i == root_pos {
            continue;
        }
        let id = nodes.len() as u32;
        if (entry.rec as usize) < rec_to_node.len() {
            rec_to_node[entry.rec as usize] = id;
        }
        let (files, folders) = if entry.is_dir { (0, 1) } else { (1, 0) };
        nodes.push(Node {
            name: entry.name,
            parent: u32::MAX,
            first_child: 0,
            child_count: 0,
            logical: if entry.is_dir { 0 } else { entry.logical },
            allocated: if entry.is_dir { 0 } else { entry.allocated },
            files,
            folders,
            is_dir: entry.is_dir,
        });
        parent_recs.push(entry.parent_rec);
    }
    let n = nodes.len();

    // Resolve every parent and count children per node.
    let mut child_counts: Vec<u32> = vec![0; n];
    let mut orphan_files = 0u64;
    for (i, &parent_rec) in parent_recs.iter().enumerate() {
        let id = (i + 1) as u32;
        let mut parent = if (parent_rec as usize) < rec_to_node.len() {
            rec_to_node[parent_rec as usize]
        } else {
            u32::MAX
        };
        if parent == u32::MAX || parent == id {
            parent = 0;
            orphan_files += 1;
        }
        nodes[id as usize].parent = parent;
        child_counts[parent as usize] += 1;
    }
    drop(parent_recs);
    drop(rec_to_node);
    meta.orphan_files = orphan_files;

    // One flat CSR-style child array: starts[id]..starts[id + 1] holds node id's children.
    let mut starts: Vec<u32> = Vec::with_capacity(n + 1);
    let mut total_children = 0u32;
    for &count in &child_counts {
        starts.push(total_children);
        total_children = total_children.saturating_add(count);
    }
    starts.push(total_children);
    let mut children: Vec<u32> = vec![0u32; total_children as usize];
    let mut cursor: Vec<u32> = starts[..n].to_vec();
    for id in 1u32..n as u32 {
        let parent = nodes[id as usize].parent as usize;
        let pos = cursor[parent] as usize;
        children[pos] = id;
        cursor[parent] = (pos + 1) as u32;
    }
    drop(cursor);
    drop(child_counts);

    // Bottom-up totals: a DFS preorder reversed guarantees children before parents.
    let mut order: Vec<u32> = Vec::with_capacity(n);
    let mut stack: Vec<u32> = vec![0];
    while let Some(id) = stack.pop() {
        order.push(id);
        let s = starts[id as usize] as usize;
        let e = starts[id as usize + 1] as usize;
        stack.extend_from_slice(&children[s..e]);
    }
    for &id in order.iter().rev() {
        if id == 0 {
            continue;
        }
        let parent = nodes[id as usize].parent;
        let (logical, allocated, files, folders) = {
            let node = &nodes[id as usize];
            (node.logical, node.allocated, node.files, node.folders)
        };
        let p = &mut nodes[parent as usize];
        p.logical = p.logical.saturating_add(logical);
        p.allocated = p.allocated.saturating_add(allocated);
        p.files = p.files.saturating_add(files);
        p.folders = p.folders.saturating_add(folders);
    }

    // Totals are final now, so children can be stored largest-allocated first. The UI re-sorts
    // only when the user asks for another metric or order.
    for id in 0..n {
        let s = starts[id] as usize;
        let e = starts[id + 1] as usize;
        if e - s > 1 {
            children[s..e].sort_unstable_by(|&a, &b| {
                let (na, nb) = (&nodes[a as usize], &nodes[b as usize]);
                nb.allocated
                    .cmp(&na.allocated)
                    .then_with(|| nb.logical.cmp(&na.logical))
                    .then_with(|| na.name.cmp(&nb.name))
            });
        }
    }
    for (id, node) in nodes.iter_mut().enumerate() {
        node.first_child = starts[id];
        node.child_count = starts[id + 1] - starts[id];
    }
    drop(starts);
    drop(order);

    let mut result = ScanResult {
        nodes,
        children,
        top_files: Vec::new(),
        root: 0,
        scope: 0,
        meta,
    };

    let _ = result.set_scope_by_components(scope_components);
    // Collect the largest files inside the requested scope only (the whole volume for drive scans).
    const TOP_FILES: usize = 1500;
    let scope_id = result.scope;
    let mut file_ids: Vec<u32> = Vec::new();
    let mut stack: Vec<u32> = vec![scope_id];
    while let Some(id) = stack.pop() {
        let node = &result.nodes[id as usize];
        if node.is_dir {
            stack.extend_from_slice(result.children_of(id));
        } else {
            file_ids.push(id);
        }
    }
    if file_ids.len() > TOP_FILES {
        file_ids.select_nth_unstable_by(TOP_FILES - 1, |&a, &b| {
            let (na, nb) = (&result.nodes[a as usize], &result.nodes[b as usize]);
            nb.allocated
                .cmp(&na.allocated)
                .then_with(|| nb.logical.cmp(&na.logical))
                .then_with(|| na.name.cmp(&nb.name))
        });
        file_ids.truncate(TOP_FILES);
    }
    file_ids.sort_unstable_by(|&a, &b| {
        let (na, nb) = (&result.nodes[a as usize], &result.nodes[b as usize]);
        nb.allocated
            .cmp(&na.allocated)
            .then_with(|| nb.logical.cmp(&na.logical))
            .then_with(|| na.name.cmp(&nb.name))
    });
    result.top_files = file_ids
        .into_iter()
        .map(|node| TopFile {
            node,
            path: result.path_string(node).into_boxed_str(),
        })
        .collect();
    result
}

fn empty_result(root_name: String, meta: ScanMeta) -> ScanResult {
    ScanResult {
        nodes: vec![Node {
            name: root_name.into_boxed_str(),
            parent: 0,
            first_child: 0,
            child_count: 0,
            logical: 0,
            allocated: 0,
            files: 0,
            folders: 1,
            is_dir: true,
        }],
        children: Vec::new(),
        top_files: Vec::new(),
        root: 0,
        scope: 0,
        meta,
    }
}

/// Live progress sent from a scanner worker to the UI.
#[derive(Clone, Debug)]
pub struct ScanProgress {
    pub phase: &'static str,
    /// 0.0..=1.0, or None when the total is unknown.
    pub fraction: Option<f32>,
    pub detail: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(rec: u32, parent: u32, name: &str, logical: u64, allocated: u64, is_dir: bool) -> RawEntry {
        RawEntry {
            rec,
            parent_rec: parent,
            name: name.into(),
            logical,
            allocated,
            is_dir,
        }
    }

    #[test]
    fn totals_sorting_and_paths() {
        let raw = vec![
            entry(0, 0, "C:", 0, 0, true),
            entry(1, 0, "Windows", 0, 0, true),
            entry(2, 1, "System32", 0, 0, true),
            entry(3, 2, "kernel.dll", 5_000, 8_192, false),
            entry(4, 0, "Users", 0, 0, true),
            entry(5, 4, "movie.mkv", 100_000, 104_576, false),
            entry(6, 0, "swapfile.sys", 1_000, 4_096, false),
        ];
        let meta = ScanMeta {
            engine: Engine::NtfsMft,
            volume_root: "C:\\".into(),
            ..ScanMeta::default()
        };
        let r = build_tree(raw, 0, "C:".into(), meta, &[]);
        assert_eq!(r.nodes[0].allocated, 8_192 + 104_576 + 4_096);
        assert_eq!(r.nodes[0].logical, 5_000 + 100_000 + 1_000);
        assert_eq!(r.nodes[0].files, 3);
        assert_eq!(r.nodes[0].folders, 4);
        let top: Vec<&str> = r.children_of(0).iter().map(|&id| &*r.nodes[id as usize].name).collect();
        assert_eq!(top, vec!["Users", "Windows", "swapfile.sys"]);
        assert_eq!(r.path_string(3), "C:\\Windows\\System32\\kernel.dll");
        assert_eq!(r.top_files[0].path.as_ref(), "C:\\Users\\movie.mkv");
        assert_eq!(r.find_dir(&["windows".into(), "SYSTEM32".into()]), Some(2));
    }

    #[test]
    fn orphans_attach_to_root_and_missing_scope_falls_back() {
        let raw = vec![
            entry(5, 5, "C:", 0, 0, true),
            entry(9, 12345, "lost.bin", 10, 20, false),
        ];
        let r = build_tree(raw, 5, "C:".into(), ScanMeta::default(), &["nope".into()]);
        assert_eq!(r.nodes[0].allocated, 20);
        assert_eq!(r.children_of(0), &[1]);
        assert_eq!(r.scope, 0);
        assert_eq!(r.meta.orphan_files, 1);
    }
}