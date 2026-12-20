//! Rune application: state, scanning lifecycle, navigation and keyboard routing.

mod actions;
mod browser;
mod chrome;
mod files;
mod theme;
mod treemap;
mod tree;
mod widgets;

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use rune::{App, AppSpec, Cx, El, Key, KeyEvent, TextEdit, Tx, Waker};

use crate::scanner::demo::demo_result;
use crate::scanner::preview::{build_preview, load_preview, save_preview};
use crate::scanner::{
    DriveInfo, Metric, ScanOptions, ScanProgress, ScanResult, default_scan_path, is_elevated,
    list_drives, normalize_scan_path, relaunch_elevated, scan_path, sys,
};

/// Canonical uppercase key for a drive root ("C:\\").
pub(crate) fn drive_key(path: &str) -> String {
    sys::volume_root_of(path).unwrap_or_else(|| path.to_string()).to_ascii_uppercase()
}

/// Sentinel selection id for the leading ".." parent-folder row in Browser listings.
pub(crate) const PARENT_ROW: u32 = u32::MAX;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ViewMode {
    Treemap,
    Browser,
    Tree,
    Files,
}

impl ViewMode {
    pub(crate) const ALL: [ViewMode; 4] = [ViewMode::Treemap, ViewMode::Browser, ViewMode::Tree, ViewMode::Files];

    pub(crate) fn label(self) -> &'static str {
        match self {
            ViewMode::Treemap => "Treemap",
            ViewMode::Browser => "Browser",
            ViewMode::Tree => "Tree",
            ViewMode::Files => "Top files",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum SortMode {
    SizeDesc,
    NameAsc,
    ItemsDesc,
}

impl SortMode {
    pub(crate) const ALL: [SortMode; 3] = [SortMode::SizeDesc, SortMode::NameAsc, SortMode::ItemsDesc];

    pub(crate) fn label(self) -> &'static str {
        match self {
            SortMode::SizeDesc => "Largest",
            SortMode::NameAsc => "Name",
            SortMode::ItemsDesc => "Most items",
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct TreeRow {
    pub id: u32,
    pub depth: u16,
    pub expanded: bool,
}

pub(crate) enum ScanStatus {
    Idle,
    Scanning {
        path: String,
        progress: ScanProgress,
        started: Instant,
    },
    Failed {
        path: String,
        message: String,
    },
}

/// Per-drive indexing lifecycle. A drive stays `Ready` in memory until explicitly rescanned.
#[derive(Clone)]
pub(crate) enum DriveState {
    Queued,
    Scanning {
        progress: ScanProgress,
        started: Instant,
        generation: u64,
    },
    Ready,
    Failed {
        message: String,
    },
}

#[derive(Clone)]
pub(crate) struct DriveSlot {
    pub(crate) path: String,
    pub(crate) state: DriveState,
}

enum ScanEventKind {
    Progress(ScanProgress),
    Done {
        outcome: Result<Box<ScanResult>, String>,
        preview: Option<Arc<ScanResult>>,
    },
}

struct ScanEvent {
    drive: String,
    generation: u64,
    kind: ScanEventKind,
}

/// Folder state remembered per drive so switching back restores where you were.
#[derive(Clone)]
struct SavedView {
    current: u32,
    selected: Option<u32>,
    history: Vec<(u32, Option<u32>)>,
    expanded: HashSet<u32>,
}

pub struct State {
    pub(crate) result: Option<Arc<ScanResult>>,
    /// Folder currently shown by Treemap and Browser.
    pub(crate) current: u32,
    pub(crate) selected: Option<u32>,
    pub(crate) view: ViewMode,
    pub(crate) metric: Metric,
    /// Treemap option: show every item in the current folder instead of a "+N more" tile.
    pub(crate) show_all: bool,
    pub(crate) sort: SortMode,
    history: Vec<(u32, Option<u32>)>,
    pub(crate) expanded: HashSet<u32>,
    pub(crate) browser_order: Vec<u32>,
    pub(crate) tree_rows: Vec<TreeRow>,
    pub(crate) files_order: Vec<usize>,
    pub(crate) browser_version: u64,
    pub(crate) tree_version: u64,
    pub(crate) files_version: u64,
    pub(crate) search: TextEdit,
    pub(crate) active_query: String,
    pub(crate) search_results: Vec<u32>,
    pub(crate) search_total: usize,
    pub(crate) search_capped: bool,
    pub(crate) drives: Vec<DriveInfo>,
    pub(crate) target_path: String,
    pub(crate) active_root: String,
    pub(crate) status: ScanStatus,
    scan_tx: mpsc::Sender<ScanEvent>,
    scan_rx: mpsc::Receiver<ScanEvent>,
    waker: Option<Waker>,
    scan_gen: u64,
    drive_slots: HashMap<String, DriveSlot>,
    drive_results: HashMap<String, Arc<ScanResult>>,
    drive_previews: HashMap<String, Arc<ScanResult>>,
    drive_views: HashMap<String, SavedView>,
    bg_queue: VecDeque<String>,
    bg_active: Option<String>,
    /// True while `result` is a cached low-resolution preview or a previous view shown
    /// while the active drive is (re)indexing.
    pub(crate) preview_active: bool,
    /// True when the shown preview is the cached low-resolution summary rather than a
    /// previous full result kept on screen during a rescan.
    pub(crate) preview_low_res: bool,
    /// Write accepted previews to the per-drive cache (disabled in unit tests).
    persist_previews: bool,
    pub(crate) elevated: bool,
    pub(crate) notice: Option<String>,
    /// When the user last entered/left a folder; used to swallow the trailing click of a
    /// double-click that opened a folder (it would otherwise land on the new ".." row).
    last_nav: Option<Instant>,
    pub(crate) pending_delete: Option<actions::PendingDelete>,
    delete_rx: Option<Receiver<actions::DeleteOutcome>>,
    pub(crate) feedback: Option<actions::Toast>,
    resume: Option<actions::ResumeState>,
    /// When the last context-menu pick resolved; swallows trailing key events from the menu.
    pub(crate) menu_closed: Option<Instant>,
}

impl Default for State {
    fn default() -> Self {
        let drives = list_drives();
        let target = std::env::var("MFTREE_PATH").ok().filter(|s| !s.trim().is_empty()).unwrap_or_else(default_scan_path);
        let target = normalize_scan_path(&target);
        let active_root = sys::volume_root_of(&target).unwrap_or_else(|| target.clone());
        let (scan_tx, scan_rx) = mpsc::channel::<ScanEvent>();
        Self {
            result: None,
            current: 0,
            selected: None,
            view: ViewMode::Treemap,
            metric: Metric::Allocated,
            show_all: false,
            sort: SortMode::SizeDesc,
            history: Vec::new(),
            expanded: HashSet::new(),
            browser_order: Vec::new(),
            tree_rows: Vec::new(),
            files_order: Vec::new(),
            browser_version: 1,
            tree_version: 1,
            files_version: 1,
            search: TextEdit::new(""),
            active_query: String::new(),
            search_results: Vec::new(),
            search_total: 0,
            search_capped: false,
            drives,
            target_path: target,
            active_root,
            status: ScanStatus::Idle,
            scan_tx,
            scan_rx,
            waker: None,
            scan_gen: 0,
            drive_slots: HashMap::new(),
            drive_results: HashMap::new(),
            drive_previews: HashMap::new(),
            drive_views: HashMap::new(),
            bg_queue: VecDeque::new(),
            bg_active: None,
            preview_active: false,
            preview_low_res: false,
            persist_previews: true,
            elevated: is_elevated(),
            notice: None,
            last_nav: None,
            pending_delete: None,
            delete_rx: None,
            feedback: None,
            resume: None,
            menu_closed: None,
        }
    }
}

pub(crate) fn cmp_names(a: &str, b: &str) -> std::cmp::Ordering {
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
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (None, None) => return a.cmp(b),
        }
    }
}

impl State {
    pub(crate) fn can_go_up(&self) -> bool {
        self.result.as_ref().is_some_and(|r| self.current != r.root)
    }

    pub(crate) fn can_go_back(&self) -> bool {
        !self.history.is_empty()
    }

    /// Parent folder shown as the leading ".." row in Browser directory listings.
    pub(crate) fn browser_parent_row(&self) -> Option<u32> {
        let result = self.result.as_ref()?;
        if !self.active_query.is_empty() || self.current == result.root {
            return None;
        }
        let node = result.nodes.get(self.current as usize)?;
        if !node.is_dir || node.parent == self.current {
            return None;
        }
        Some(node.parent)
    }

    /// True just after a folder change. Browser rows ignore the second click of a double-click
    /// so with single-click folder entry it cannot immediately trigger the new ".." row.
    pub(crate) fn nav_backswing(&self) -> bool {
        self.last_nav.is_some_and(|t| t.elapsed() < Duration::from_millis(350))
    }

    fn mark_nav(&mut self) {
        self.last_nav = Some(Instant::now());
    }

    fn sort_ids(&self, ids: &mut [u32]) {
        let Some(result) = &self.result else { return };
        let metric = self.metric;
        let sort = self.sort;
        ids.sort_unstable_by(|&a, &b| {
            let (na, nb) = (&result.nodes[a as usize], &result.nodes[b as usize]);
            let primary = match sort {
                SortMode::SizeDesc => nb
                    .size(metric)
                    .cmp(&na.size(metric))
                    .then_with(|| nb.allocated.cmp(&na.allocated)),
                SortMode::NameAsc => cmp_names(&na.name, &nb.name),
                SortMode::ItemsDesc => (nb.files.saturating_add(nb.subfolders()))
                    .cmp(&(na.files.saturating_add(na.subfolders())))
                    .then_with(|| nb.size(metric).cmp(&na.size(metric))),
            };
            primary.then_with(|| cmp_names(&na.name, &nb.name))
        });
    }

    fn ordered_children(&self, id: u32) -> Vec<u32> {
        let Some(result) = &self.result else { return Vec::new() };
        let mut ids = result.children_of(id).to_vec();
        self.sort_ids(&mut ids);
        ids
    }

    /// Children ordered largest-first for the active metric, ignoring Browser's sort choice.
    pub(crate) fn size_order(&self, id: u32) -> Vec<u32> {
        let Some(result) = &self.result else { return Vec::new() };
        let mut ids = result.children_of(id).to_vec();
        let metric = self.metric;
        ids.sort_unstable_by(|&a, &b| {
            let (na, nb) = (&result.nodes[a as usize], &result.nodes[b as usize]);
            nb.size(metric)
                .cmp(&na.size(metric))
                .then_with(|| nb.allocated.cmp(&na.allocated))
                .then_with(|| cmp_names(&na.name, &nb.name))
        });
        ids
    }

    pub(crate) fn rebuild_browser_order(&mut self) {
        self.browser_version = self.browser_version.wrapping_add(1);
        if self.active_query.is_empty() {
            self.browser_order = self.ordered_children(self.current);
        } else {
            self.browser_order = self.search_results.clone();
        }
    }

    pub(crate) fn rebuild_tree_rows(&mut self) {
        self.tree_version = self.tree_version.wrapping_add(1);
        self.tree_rows.clear();
        let Some(result) = self.result.clone() else { return };
        let mut stack: Vec<(u32, u16)> = vec![(result.root, 0)];
        let mut guard = 0usize;
        while let Some((id, depth)) = stack.pop() {
            guard += 1;
            if guard > result.nodes.len() + 16 {
                break;
            }
            let node = &result.nodes[id as usize];
            let expanded = node.is_dir && node.child_count > 0 && self.expanded.contains(&id);
            self.tree_rows.push(TreeRow { id, depth, expanded });
            if expanded {
                let mut kids = result.children_of(id).to_vec();
                self.sort_ids(&mut kids);
                for child in kids.into_iter().rev() {
                    stack.push((child, depth.saturating_add(1)));
                }
            }
        }
    }

    fn rebuild_files_order(&mut self) {
        self.files_version = self.files_version.wrapping_add(1);
        let Some(result) = &self.result else {
            self.files_order.clear();
            return;
        };
        let mut order: Vec<usize> = (0..result.top_files.len()).collect();
        let metric = self.metric;
        order.sort_unstable_by(|&a, &b| {
            let na = &result.nodes[result.top_files[a].node as usize];
            let nb = &result.nodes[result.top_files[b].node as usize];
            nb.size(metric)
                .cmp(&na.size(metric))
                .then_with(|| cmp_names(&na.name, &nb.name))
        });
        self.files_order = order;
    }

    pub(crate) fn rebuild_all(&mut self) {
        self.rebuild_browser_order();
        self.rebuild_tree_rows();
        self.rebuild_files_order();
    }

    /// Re-run the global search when the trimmed query text changed. Returns true when it did.
    fn sync_search(&mut self) -> bool {
        let q = self.search.text.trim().to_string();
        if q == self.active_query {
            return false;
        }
        self.active_query = q;
        self.recompute_search();
        true
    }

    fn sort_hit_ids(&self, hits: &mut [u32]) {
        let Some(result) = &self.result else { return };
        let metric = self.metric;
        hits.sort_unstable_by(|&a, &b| {
            let (na, nb) = (&result.nodes[a as usize], &result.nodes[b as usize]);
            nb.size(metric)
                .cmp(&na.size(metric))
                .then_with(|| nb.allocated.cmp(&na.allocated))
                .then_with(|| cmp_names(&na.name, &nb.name))
        });
    }

    fn recompute_search(&mut self) {
        self.search_results.clear();
        self.search_total = 0;
        self.search_capped = false;
        if self.active_query.is_empty() {
            self.selected = None;
            self.rebuild_browser_order();
            return;
        }
        let Some(result) = self.result.clone() else {
            self.rebuild_browser_order();
            return;
        };
        const LIMIT: usize = 1500;
        let query = self.active_query.clone();
        let mut hits: Vec<u32> = Vec::new();
        let mut total = 0usize;
        for (idx, node) in result.nodes.iter().enumerate().skip(1) {
            if crate::format::contains_ignore_case(&node.name, &query) {
                total += 1;
                hits.push(idx as u32);
            }
        }
        let _ = &result;
        self.sort_hit_ids(&mut hits);
        self.search_capped = total > LIMIT;
        hits.truncate(LIMIT);
        self.search_total = total;
        self.search_results = hits;
        self.selected = None;
        self.view = ViewMode::Browser;
        self.rebuild_browser_order();
    }

    pub(crate) fn clear_search(&mut self, tx: &mut Tx) {
        self.search.replace_text("");
        self.active_query.clear();
        self.search_results.clear();
        self.search_total = 0;
        self.search_capped = false;
        self.selected = None;
        self.rebuild_browser_order();
        tx.blur();
    }

    fn clear_search_silent(&mut self) {
        if !self.active_query.is_empty() || !self.search.text.is_empty() {
            self.search.replace_text("");
            self.active_query.clear();
            self.search_results.clear();
            self.search_total = 0;
            self.search_capped = false;
        }
    }

    fn apply_volume_meta(&mut self, meta: &crate::scanner::ScanMeta) {
        for d in &mut self.drives {
            if d.root.eq_ignore_ascii_case(&meta.volume_root) {
                if meta.total_bytes > 0 {
                    d.total_bytes = meta.total_bytes;
                }
                d.free_bytes = meta.free_bytes;
                if !meta.file_system.is_empty() {
                    d.file_system = meta.file_system.clone();
                }
                if !meta.volume_label.is_empty() {
                    d.label = meta.volume_label.clone();
                }
            }
        }
    }

    fn install_result(&mut self, res: Arc<ScanResult>, resume: Option<actions::ResumeState>) {
        let scope = res.scope;
        let root = res.root;
        let chain = res.ancestor_chain(scope);
        let meta = res.meta.clone();
        if !meta.volume_root.is_empty() {
            self.active_root = meta.volume_root.clone();
        }
        if !meta.requested_path.is_empty() {
            self.target_path = meta.requested_path.clone();
        }
        self.apply_volume_meta(&meta);
        self.notice = meta.engine_note.clone();
        self.elevated = self.elevated || meta.elevated;
        self.result = Some(res);
        self.current = scope;
        self.selected = None;
        self.history.clear();
        self.clear_search_silent();
        self.expanded.clear();
        self.expanded.insert(root);
        for id in chain {
            self.expanded.insert(id);
        }
        self.status = ScanStatus::Idle;
        self.preview_active = false;
        self.preview_low_res = false;
        if let Some(resume) = resume {
            if let Some(new_result) = self.result.clone() {
                let mut cur = new_result.root;
                let mut resolved = true;
                for name in &resume.chain {
                    let found = new_result.children_of(cur).iter().copied().find(|&cid| {
                        let n = &new_result.nodes[cid as usize];
                        n.is_dir && n.name.eq_ignore_ascii_case(name)
                    });
                    match found {
                        Some(next) => cur = next,
                        None => {
                            resolved = false;
                            break;
                        }
                    }
                }
                if resolved && cur != new_result.root {
                    self.current = cur;
                    for id in new_result.ancestor_chain(cur) {
                        self.expanded.insert(id);
                    }
                }
            }
            if !resume.search.is_empty() {
                self.search.replace_text(&resume.search);
                self.active_query = resume.search;
                self.recompute_search();
            }
        }
        self.rebuild_all();
    }

    fn adopt_result(&mut self, res: Arc<ScanResult>) {
        let resume = self.resume.take();
        self.install_result(res, resume);
    }

    fn current_resume(&self) -> Option<actions::ResumeState> {
        let result = self.result.as_ref()?;
        let chain: Vec<String> = result
            .ancestor_chain(self.current)
            .into_iter()
            .skip(1)
            .map(|id| result.nodes[id as usize].name.to_string())
            .collect();
        let search = self.active_query.clone();
        if chain.is_empty() && search.is_empty() {
            None
        } else {
            Some(actions::ResumeState { chain, search })
        }
    }

    fn reset_display_blank(&mut self) {
        self.result = None;
        self.preview_active = false;
        self.preview_low_res = false;
        self.selected = None;
        self.history.clear();
        self.clear_search_silent();
        self.expanded.clear();
        self.tree_rows.clear();
        self.browser_order.clear();
        self.files_order.clear();
        self.notice = None;
    }

    /// Show a low-resolution cached snapshot without changing the drive's scan state.
    fn install_preview(&mut self, preview: Arc<ScanResult>) {
        let root = preview.root;
        let scope = preview.scope;
        let chain = preview.ancestor_chain(scope);
        self.result = Some(preview);
        self.current = scope;
        self.selected = None;
        self.history.clear();
        self.clear_search_silent();
        self.expanded.clear();
        self.expanded.insert(root);
        for id in chain {
            self.expanded.insert(id);
        }
        self.notice = None;
        self.preview_active = true;
        self.preview_low_res = true;
        self.rebuild_all();
    }

    fn load_previews(&mut self) {
        self.drive_previews.clear();
        for d in &self.drives {
            if let Some(preview) = load_preview(&d.root, d.serial) {
                self.drive_previews.insert(drive_key(&d.root), Arc::new(preview));
            }
        }
    }

    fn is_active_key(&self, key: &str) -> bool {
        drive_key(&self.active_root) == key
    }

    pub(crate) fn drive_state(&self, root: &str) -> Option<&DriveState> {
        self.drive_slots.get(&drive_key(root)).map(|slot| &slot.state)
    }

    fn save_current_view(&mut self) {
        if self.result.is_none() || self.preview_active {
            return;
        }
        let key = drive_key(&self.active_root);
        self.drive_views.insert(
            key,
            SavedView {
                current: self.current,
                selected: self.selected,
                history: self.history.clone(),
                expanded: self.expanded.clone(),
            },
        );
    }

    fn restore_saved_view(&mut self, key: &str) {
        let Some(view) = self.drive_views.get(key).cloned() else { return };
        let Some(result) = self.result.as_ref() else { return };
        let n = result.nodes.len();
        if (view.current as usize) < n {
            self.current = view.current;
        }
        self.selected = view.selected.filter(|&id| id == PARENT_ROW || (id as usize) < n);
        self.history = view
            .history
            .into_iter()
            .filter(|(id, sel)| {
                (*id as usize) < n
                    && match sel {
                        Some(s) => *s == PARENT_ROW || (*s as usize) < n,
                        None => true,
                    }
            })
            .collect();
        self.expanded = view.expanded.into_iter().filter(|&id| (id as usize) < n).collect();
        self.expanded.insert(result.root);
        for id in result.ancestor_chain(self.current) {
            self.expanded.insert(id);
        }
        self.rebuild_all();
    }

    fn sync_active_status(&mut self) {
        let key = drive_key(&self.active_root);
        self.status = match self.drive_slots.get(&key) {
            Some(slot) => match &slot.state {
                DriveState::Scanning { progress, started, .. } => ScanStatus::Scanning {
                    path: slot.path.clone(),
                    progress: progress.clone(),
                    started: *started,
                },
                DriveState::Failed { message } => ScanStatus::Failed {
                    path: slot.path.clone(),
                    message: message.clone(),
                },
                DriveState::Queued | DriveState::Ready => ScanStatus::Idle,
            },
            None => ScanStatus::Idle,
        };
        if !matches!(self.status, ScanStatus::Scanning { .. }) {
            self.preview_active = false;
            self.preview_low_res = false;
        }
    }

    /// Start scanning every drive: the initial drive immediately, then the rest one by one in
    /// the background. Drives that already have an in-memory result are never re-indexed just
    /// because the user switches between them.
    pub(crate) fn begin_indexing(&mut self) {
        if !self.drive_slots.is_empty() || !self.bg_queue.is_empty() {
            return;
        }
        self.load_previews();
        let target = normalize_scan_path(&self.target_path);
        let key = drive_key(&target);
        let display_root = sys::volume_root_of(&target).unwrap_or_else(|| target.clone());
        self.active_root = display_root;
        self.target_path = target.clone();
        if let Some(preview) = self.drive_previews.get(&key).cloned() {
            self.install_preview(preview);
        }
        if let Err(message) = self.launch_scan(&key, &target, false) {
            self.reset_display_blank();
            if let Some(slot) = self.drive_slots.get_mut(&key) {
                slot.state = DriveState::Failed { message };
            }
        } else {
            self.preview_active = self.result.is_some();
        }
        self.sync_active_status();
        let mut queued = Vec::new();
        for d in self.drives.clone() {
            let k = drive_key(&d.root);
            if k == key || self.drive_slots.contains_key(&k) || self.drive_results.contains_key(&k) {
                continue;
            }
            self.drive_slots.insert(
                k.clone(),
                DriveSlot {
                    path: d.root.clone(),
                    state: DriveState::Queued,
                },
            );
            queued.push(k);
        }
        for k in queued {
            self.bg_queue.push_back(k);
        }
        self.advance_background_queue();
    }

    fn launch_scan(&mut self, key: &str, path: &str, background: bool) -> Result<(), String> {
        self.scan_gen = self.scan_gen.wrapping_add(1);
        let generation = self.scan_gen;
        let initial = ScanProgress {
            phase: "Opening the volume",
            fraction: None,
            detail: path.to_string(),
        };
        let started = Instant::now();
        let slot = self.drive_slots.entry(key.to_string()).or_insert_with(|| DriveSlot {
            path: path.to_string(),
            state: DriveState::Queued,
        });
        slot.path = path.to_string();
        slot.state = DriveState::Scanning {
            progress: initial,
            started,
            generation,
        };
        let tx = self.scan_tx.clone();
        let waker = self.waker.clone();
        let worker_key = key.to_string();
        let worker_path = path.to_string();
        let spawn = std::thread::Builder::new()
            .name("mftree-scan".into())
            .spawn(move || {
                use std::sync::Mutex;
                let last = Mutex::new(Instant::now() - Duration::from_millis(40));
                let progress_tx = tx.clone();
                let progress_waker = waker.clone();
                let progress_key = worker_key.clone();
                let progress = move |p: ScanProgress| {
                    let Ok(mut slot) = last.lock() else { return };
                    if slot.elapsed() >= Duration::from_millis(45) {
                        *slot = Instant::now();
                        let _ = progress_tx.send(ScanEvent {
                            drive: progress_key.clone(),
                            generation,
                            kind: ScanEventKind::Progress(p),
                        });
                        if let Some(wake) = &progress_waker {
                            wake();
                        }
                    }
                };
                // Each drive scan gets its own Rayon pool. Sharing the global pool lets a big
                // drive's recursive walk starve a smaller background drive until the first
                // finishes, which would make switching drives wait on an already-running scan.
                let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).max(1);
                let threads = if background {
                    (cores / 2).clamp(1, 8).min(cores)
                } else {
                    cores
                };
                let run_scan = || scan_path(&worker_path, &ScanOptions::default(), &progress);
                let outcome = match rayon::ThreadPoolBuilder::new()
                    .num_threads(threads)
                    .thread_name(move |i| if background { format!("mftree-bg-{i}") } else { format!("mftree-walk-{i}") })
                    .build()
                {
                    Ok(pool) => pool.install(run_scan),
                    Err(_) => run_scan(),
                };
                let (outcome, preview) = match outcome {
                    Ok(result) => {
                        let preview = Arc::new(build_preview(&result));
                        (Ok(Box::new(result)), Some(preview))
                    }
                    Err(message) => (Err(message), None),
                };
                let _ = tx.send(ScanEvent {
                    drive: worker_key,
                    generation,
                    kind: ScanEventKind::Done { outcome, preview },
                });
                if let Some(wake) = &waker {
                    wake();
                }
            });
        if spawn.is_err() {
            let message = "Could not start the scanner thread".to_string();
            if let Some(slot) = self.drive_slots.get_mut(key) {
                slot.state = DriveState::Failed {
                    message: message.clone(),
                };
            }
            return Err(message);
        }
        Ok(())
    }

    fn advance_background_queue(&mut self) {
        if self.bg_active.is_some() {
            return;
        }
        while let Some(key) = self.bg_queue.pop_front() {
            let Some(slot) = self.drive_slots.get(&key) else { continue };
            if !matches!(slot.state, DriveState::Queued) {
                continue;
            }
            let path = slot.path.clone();
            self.bg_active = Some(key.clone());
            if let Err(message) = self.launch_scan(&key, &path, true) {
                if let Some(slot) = self.drive_slots.get_mut(&key) {
                    slot.state = DriveState::Failed { message };
                }
                self.bg_active = None;
                continue;
            }
            break;
        }
    }

    fn switch_to_scanning_drive(&mut self, key: &str, display_root: &str) {
        let slot_path = self
            .drive_slots
            .get(key)
            .map(|slot| slot.path.clone())
            .unwrap_or_else(|| display_root.to_string());
        self.active_root = display_root.to_string();
        self.target_path = slot_path;
        if let Some(preview) = self.drive_previews.get(key).cloned() {
            self.install_preview(preview);
        } else {
            self.reset_display_blank();
        }
    }

    /// Switch the visible drive. An already indexed drive is shown from memory; one that is
    /// indexing (or waiting behind another drive) starts or joins its index without discarding
    /// a cached preview.
    pub(crate) fn select_drive(&mut self, root: &str) {
        let key = drive_key(root);
        let current_key = drive_key(&self.active_root);
        if key == current_key && self.result.is_some() {
            return;
        }
        let display_root = sys::volume_root_of(root).unwrap_or_else(|| root.to_string());
        let state = self.drive_slots.get(&key).map(|slot| slot.state.clone());
        match state {
            Some(DriveState::Scanning { .. }) => {
                self.save_current_view();
                self.bg_queue.retain(|k| k != &key);
                self.switch_to_scanning_drive(&key, &display_root);
                self.sync_active_status();
            }
            Some(DriveState::Ready) if self.drive_results.contains_key(&key) => {
                self.save_current_view();
                let Some(result) = self.drive_results.get(&key).cloned() else { return };
                self.active_root = display_root;
                self.resume = None;
                self.install_result(result, None);
                self.restore_saved_view(&key);
            }
            Some(DriveState::Failed { .. }) => {
                self.save_current_view();
                let slot_path = self
                    .drive_slots
                    .get(&key)
                    .map(|slot| slot.path.clone())
                    .unwrap_or_else(|| display_root.clone());
                self.active_root = display_root;
                self.target_path = slot_path;
                self.reset_display_blank();
                self.sync_active_status();
            }
            Some(DriveState::Queued) | Some(DriveState::Ready) | None => {
                self.save_current_view();
                self.bg_queue.retain(|k| k != &key);
                let slot_path = self
                    .drive_slots
                    .get(&key)
                    .map(|slot| slot.path.clone())
                    .unwrap_or_else(|| display_root.clone());
                self.active_root = display_root;
                self.target_path = slot_path.clone();
                if let Some(preview) = self.drive_previews.get(&key).cloned() {
                    self.install_preview(preview);
                } else {
                    self.reset_display_blank();
                }
                if let Err(message) = self.launch_scan(&key, &slot_path, false) {
                    self.reset_display_blank();
                    if let Some(slot) = self.drive_slots.get_mut(&key) {
                        slot.state = DriveState::Failed { message };
                    }
                } else {
                    self.preview_active = self.result.is_some();
                }
                self.sync_active_status();
                self.advance_background_queue();
            }
        }
    }

    /// Explicit re-index of a drive (Rescan, F5, delete refresh, failed retry). Keeps the current
    /// view or cached preview on screen while the new index builds.
    pub(crate) fn rescan_path(&mut self, path: &str) {
        let path = normalize_scan_path(path);
        let key = drive_key(&path);
        let display_root = sys::volume_root_of(&path).unwrap_or_else(|| path.clone());
        let same_drive = key == drive_key(&self.active_root);
        if !same_drive {
            self.save_current_view();
            self.reset_display_blank();
        }
        self.active_root = display_root;
        self.target_path = path.clone();
        self.bg_queue.retain(|k| k != &key);
        if self.bg_active.as_deref() == Some(key.as_str()) {
            self.bg_active = None;
        }
        self.drive_views.remove(&key);
        if self.result.is_some() && same_drive {
            self.preview_active = true;
        } else if let Some(preview) = self.drive_previews.get(&key).cloned() {
            self.install_preview(preview);
        }
        if let Err(message) = self.launch_scan(&key, &path, false) {
            self.reset_display_blank();
            if let Some(slot) = self.drive_slots.get_mut(&key) {
                slot.state = DriveState::Failed { message };
            }
        } else {
            self.preview_active = self.result.is_some();
        }
        self.sync_active_status();
        self.advance_background_queue();
    }

    fn handle_scan_event(&mut self, event: ScanEvent) -> bool {
        let key = event.drive;
        let Some(slot) = self.drive_slots.get(&key) else { return false };
        let generation = match &slot.state {
            DriveState::Scanning { generation, .. } => *generation,
            _ => return false,
        };
        if generation != event.generation {
            return false;
        }
        match event.kind {
            ScanEventKind::Progress(p) => {
                if let Some(DriveState::Scanning { progress, .. }) =
                    self.drive_slots.get_mut(&key).map(|slot| &mut slot.state)
                {
                    *progress = p.clone();
                }
                if self.is_active_key(&key)
                    && let ScanStatus::Scanning { progress, .. } = &mut self.status
                {
                    *progress = p;
                }
                true
            }
            ScanEventKind::Done { outcome, preview } => {
                if let Some(preview) = preview {
                    let root = preview.meta.volume_root.clone();
                    let requested = preview.meta.requested_path.clone();
                    if self.persist_previews
                        && !root.is_empty()
                        && sys::components_below_root(&requested).is_empty()
                    {
                        save_preview(&root, &preview);
                    }
                    self.drive_previews.insert(key.clone(), preview);
                }
                let is_active = self.is_active_key(&key);
                if self.bg_active.as_deref() == Some(key.as_str()) {
                    self.bg_active = None;
                }
                self.drive_views.remove(&key);
                match outcome {
                    Ok(result) => {
                        let arc = Arc::new(*result);
                        let meta = arc.meta.clone();
                        self.apply_volume_meta(&meta);
                        self.drive_results.insert(key.clone(), arc.clone());
                        if let Some(slot) = self.drive_slots.get_mut(&key) {
                            slot.state = DriveState::Ready;
                        }
                        if is_active {
                            let resume = self.current_resume();
                            self.resume = resume;
                            self.adopt_result(arc);
                        }
                    }
                    Err(message) => {
                        if let Some(slot) = self.drive_slots.get_mut(&key) {
                            slot.state = DriveState::Failed { message };
                        }
                        if is_active {
                            self.reset_display_blank();
                            self.sync_active_status();
                        }
                    }
                }
                self.advance_background_queue();
                true
            }
        }
    }

    pub(crate) fn navigate(&mut self, id: u32, tx: &mut Tx) {
        let Some(result) = self.result.clone() else { return };
        if !result.nodes[id as usize].is_dir || id == self.current {
            return;
        }
        self.history.push((self.current, self.selected));
        if self.history.len() > 128 {
            self.history.remove(0);
        }
        let had_search = !self.active_query.is_empty() || !self.search.text.is_empty();
        self.current = id;
        self.selected = None;
        self.expanded.insert(id);
        for anc in result.ancestor_chain(id) {
            self.expanded.insert(anc);
        }
        self.clear_search_silent();
        self.rebuild_browser_order();
        self.rebuild_tree_rows();
        if had_search {
            // The list this search had switched away from needs a fresh version too.
            self.browser_version = self.browser_version.wrapping_add(1);
        }
        self.mark_nav();
        tx.scroll_to("browser-scroll", 0.0, 0.0);
    }

    pub(crate) fn go_up(&mut self, tx: &mut Tx) {
        let Some(result) = self.result.clone() else { return };
        if self.current == result.root {
            return;
        }
        let parent = result.nodes[self.current as usize].parent;
        self.navigate(parent, tx);
    }

    pub(crate) fn go_back(&mut self, tx: &mut Tx) {
        let Some((id, sel)) = self.history.pop() else { return };
        let Some(result) = self.result.clone() else { return };
        let id = if (id as usize) < result.nodes.len() { id } else { result.root };
        self.current = id;
        self.selected = sel;
        self.clear_search_silent();
        for anc in result.ancestor_chain(id) {
            self.expanded.insert(anc);
        }
        self.rebuild_browser_order();
        self.rebuild_tree_rows();
        self.mark_nav();
        tx.scroll_to("browser-scroll", 0.0, 0.0);
    }

    /// Open a directory, or reveal a file's containing folder in Browser.
    pub(crate) fn open_node(&mut self, id: u32, tx: &mut Tx) {
        let Some(result) = self.result.clone() else { return };
        if id == 0 || id as usize >= result.nodes.len() {
            return;
        }
        if result.nodes[id as usize].is_dir {
            self.navigate(id, tx);
        } else {
            self.reveal_in_browser(id, tx);
        }
    }

    pub(crate) fn reveal_in_browser(&mut self, id: u32, tx: &mut Tx) {
        let Some(result) = self.result.clone() else { return };
        if id == 0 || id as usize >= result.nodes.len() {
            return;
        }
        let parent = result.nodes[id as usize].parent;
        self.history.push((self.current, self.selected));
        self.view = ViewMode::Browser;
        self.clear_search_silent();
        self.current = parent;
        self.selected = Some(id);
        for anc in result.ancestor_chain(parent) {
            self.expanded.insert(anc);
        }
        self.rebuild_browser_order();
        self.rebuild_tree_rows();
        tx.blur();
    }

    /// Show a folder in Browser with a specific child selected (used by the footer shortcut).
    pub(crate) fn reveal_child_in_browser(&mut self, parent: u32, child: u32, tx: &mut Tx) {
        let Some(result) = self.result.clone() else { return };
        if parent as usize >= result.nodes.len() || child as usize >= result.nodes.len() {
            return;
        }
        if self.current != parent {
            self.navigate(parent, tx);
        }
        self.clear_search_silent();
        self.view = ViewMode::Browser;
        self.selected = Some(child);
        self.rebuild_browser_order();
        self.rebuild_tree_rows();
        self.mark_nav();
        tx.blur();
    }

    pub(crate) fn set_view(&mut self, view: ViewMode, tx: &mut Tx) {
        if self.view == view {
            return;
        }
        if self.selected == Some(PARENT_ROW) {
            self.selected = None;
        }
        if view != ViewMode::Browser && !self.active_query.is_empty() {
            self.clear_search_silent();
            tx.blur();
            self.selected = None;
            self.rebuild_browser_order();
        }
        self.view = view;
        if view == ViewMode::Tree {
            if let Some(result) = &self.result {
                for anc in result.ancestor_chain(self.current) {
                    self.expanded.insert(anc);
                }
            }
            self.rebuild_tree_rows();
        }
    }

    pub(crate) fn toggle_show_all(&mut self) {
        self.show_all = !self.show_all;
    }

    pub(crate) fn swap_metric(&mut self) {
        self.metric = self.metric.swap();
        if !self.active_query.is_empty() {
            // Search hits are ranked by size, so they must be re-ranked for the new metric.
            let mut hits = std::mem::take(&mut self.search_results);
            self.sort_hit_ids(&mut hits);
            self.search_results = hits;
        }
        self.rebuild_all();
    }

    pub(crate) fn set_sort(&mut self, sort: SortMode) {
        self.sort = sort;
        self.rebuild_browser_order();
        self.rebuild_tree_rows();
    }

    pub(crate) fn toggle_expanded(&mut self, id: u32) {
        if self.expanded.contains(&id) {
            self.expanded.remove(&id);
        } else {
            self.expanded.insert(id);
        }
        self.rebuild_tree_rows();
    }

    pub(crate) fn elevate(&mut self) {
        if relaunch_elevated() {
            std::process::exit(0);
        } else {
            self.notice = Some("Administrator elevation was cancelled".into());
        }
    }
}

fn setup(state: &mut State, waker: Waker) {
    state.waker = Some(waker);
}

fn poll(state: &mut State, now: f64, tx: &mut Tx) -> bool {
    let mut changed = state.sync_search();
    if state.feedback.as_ref().is_some_and(|f| now >= f.until) {
        state.feedback = None;
        changed = true;
    }
    if actions::poll_delete(state, tx) {
        changed = true;
    }
    while let Ok(event) = state.scan_rx.try_recv() {
        if state.handle_scan_event(event) {
            changed = true;
        }
    }
    if changed {
        tx.instant();
    }
    changed
}

fn set_view_key(state: &mut State, view: ViewMode, tx: &mut Tx) -> bool {
    state.set_view(view, tx);
    true
}

fn activate_selected(state: &mut State, tx: &mut Tx) -> bool {
    if state.view == ViewMode::Browser && state.selected == Some(PARENT_ROW) {
        state.go_up(tx);
        return true;
    }
    let Some(id) = state.selected else { return false };
    if id == PARENT_ROW {
        return false;
    }
    state.open_node(id, tx);
    true
}

fn move_selection(state: &mut State, delta: i32, tx: &mut Tx) -> bool {
    let _ = tx;
    let Some(result) = state.result.clone() else { return false };
    match state.view {
        ViewMode::Treemap => {
            let ids = state.size_order(state.current);
            if ids.is_empty() {
                return false;
            }
            let pos = state.selected.and_then(|sel| ids.iter().position(|&x| x == sel));
            let next = match pos {
                Some(i) => (i as i32 + delta).clamp(0, ids.len() as i32 - 1) as usize,
                None => if delta >= 0 { 0 } else { ids.len() - 1 },
            };
            state.selected = Some(ids[next]);
            true
        }
        ViewMode::Browser => {
            let has_parent = state.browser_parent_row().is_some();
            let offset = usize::from(has_parent);
            let ids = &state.browser_order;
            let total = ids.len() + offset;
            if total == 0 {
                return false;
            }
            let pos = match state.selected {
                Some(PARENT_ROW) if has_parent => Some(0),
                Some(sel) => ids.iter().position(|&x| x == sel).map(|i| i + offset),
                None => None,
            };
            let next = match pos {
                Some(i) => (i as i32 + delta).clamp(0, total as i32 - 1) as usize,
                None => if delta >= 0 { 0 } else { total - 1 },
            };
            state.selected = Some(if next < offset { PARENT_ROW } else { ids[next - offset] });
            true
        }
        ViewMode::Tree => {
            if state.tree_rows.is_empty() {
                return false;
            }
            let rows = &state.tree_rows;
            let pos = state.selected.and_then(|sel| rows.iter().position(|r| r.id == sel));
            let next = match pos {
                Some(i) => (i as i32 + delta).clamp(0, rows.len() as i32 - 1) as usize,
                None => if delta >= 0 { 0 } else { rows.len() - 1 },
            };
            state.selected = Some(rows[next].id);
            true
        }
        ViewMode::Files => {
            if state.files_order.is_empty() {
                return false;
            }
            let pos = state
                .selected
                .and_then(|sel| state.files_order.iter().position(|&idx| result.top_files[idx].node == sel));
            let next = match pos {
                Some(i) => (i as i32 + delta).clamp(0, state.files_order.len() as i32 - 1) as usize,
                None => if delta >= 0 { 0 } else { state.files_order.len() - 1 },
            };
            state.selected = Some(result.top_files[state.files_order[next]].node);
            true
        }
    }
}

fn on_key(state: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if state.pending_delete.is_some() {
        return false;
    }
    if state.menu_closed.is_some_and(|t| t.elapsed() < Duration::from_millis(180)) {
        return false;
    }
    let cmd = ev.mods.cmd || ev.mods.ctrl;
    // Global shortcuts that work even while the search field has focus.
    if ev.is_command('f') || ev.key == Key::Text("/".into()) {
        tx.focus("search-field", true);
        return true;
    }
    if ev.key == Key::Function(5) {
        let path = state.target_path.clone();
        state.rescan_path(&path);
        return true;
    }
    if ev.key == Key::Escape {
        if !state.search.text.is_empty() || !state.active_query.is_empty() {
            state.clear_search(tx);
            return true;
        }
        if state.selected.is_some() {
            state.selected = None;
            return true;
        }
        return false;
    }
    if state.result.is_none() {
        return false;
    }
    match &ev.key {
        Key::Text(t) if !cmd && !ev.mods.alt && t.len() == 1 => {
            match t.as_bytes()[0] {
                b'1' => return set_view_key(state, ViewMode::Treemap, tx),
                b'2' => return set_view_key(state, ViewMode::Browser, tx),
                b'3' => return set_view_key(state, ViewMode::Tree, tx),
                b'4' => return set_view_key(state, ViewMode::Files, tx),
                b'j' => return move_selection(state, 1, tx),
                b'k' => return move_selection(state, -1, tx),
                b'a' if state.view == ViewMode::Treemap => {
                    state.toggle_show_all();
                    return true;
                }
                _ => {}
            }
        }
        Key::Down => return move_selection(state, 1, tx),
        Key::Up => return move_selection(state, -1, tx),
        Key::Home => {
            state.selected = None;
            if move_selection(state, 1, tx) {
                return true;
            }
        }
        Key::End => return move_selection(state, i32::MAX / 2, tx),
        Key::Enter => {
            if state.view == ViewMode::Tree {
                if let Some(id) = state.selected {
                    if let Some(result) = &state.result {
                        let node = &result.nodes[id as usize];
                        if node.is_dir && node.child_count > 0 {
                            state.toggle_expanded(id);
                            return true;
                        }
                    }
                    state.open_node(id, tx);
                    return true;
                }
                return false;
            }
            return activate_selected(state, tx);
        }
        Key::Delete => {
            let target = if state.view == ViewMode::Browser && state.selected == Some(PARENT_ROW) {
                None
            } else {
                state.selected
            };
            if let Some(id) = target {
                actions::request_delete(state, id, false, tx);
                return true;
            }
            return false;
        }
        Key::Backspace => {
            if state.view == ViewMode::Browser && state.active_query.is_empty() {
                state.go_up(tx);
                return true;
            }
        }
        Key::Left => {
            if state.view == ViewMode::Tree {
                if let Some(sel) = state.selected {
                    if state.expanded.contains(&sel) {
                        state.toggle_expanded(sel);
                        return true;
                    }
                }
                state.go_up(tx);
                return true;
            }
            if state.view == ViewMode::Browser && state.active_query.is_empty() {
                state.go_up(tx);
                return true;
            }
        }
        Key::Right => {
            if state.view == ViewMode::Tree {
                if let Some(sel) = state.selected {
                    if let Some(result) = &state.result {
                        if result.nodes[sel as usize].is_dir && result.nodes[sel as usize].child_count > 0 {
                            if !state.expanded.contains(&sel) {
                                state.toggle_expanded(sel);
                            }
                            return true;
                        }
                    }
                }
                return false;
            }
            if state.view == ViewMode::Browser {
                return activate_selected(state, tx);
            }
        }
        _ => {}
    }
    false
}

// --- Scenes for headless snapshots and tests -----------------------------------------------------

fn demo_drives() -> Vec<DriveInfo> {
    vec![
        DriveInfo {
            name: "C:".into(),
            root: "C:\\".into(),
            label: "Windows".into(),
            file_system: "NTFS".into(),
            serial: 0x7B52_10F8,
            total_bytes: 647_456_878_592,
            free_bytes: 52_606_648_320,
            removable: false,
        },
        DriveInfo {
            name: "D:".into(),
            root: "D:\\".into(),
            label: "Data".into(),
            file_system: "NTFS".into(),
            serial: 0x4A1D_9C3E,
            total_bytes: 342_611_718_144,
            free_bytes: 100_394_123_264,
            removable: false,
        },
    ]
}

fn load_demo(state: &mut State) {
    state.drives = demo_drives();
    state.elevated = true;
    state.adopt_result(Arc::new(demo_result()));
}

fn scene_demo(state: &mut State) {
    load_demo(state);
    state.view = ViewMode::Treemap;
    state.selected = state.browser_order.first().copied();
}

fn scene_browser(state: &mut State) {
    load_demo(state);
    state.view = ViewMode::Browser;
    state.selected = state.browser_order.first().copied();
}

fn scene_deep(state: &mut State) {
    load_demo(state);
    let r = state.result.clone().unwrap();
    let path: Vec<String> = ["ProgramData", "Microsoft", "Search", "Data", "Applications", "Windows"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    if let Some(id) = r.find_dir(&path) {
        for anc in r.ancestor_chain(id) {
            state.expanded.insert(anc);
        }
        state.current = id;
        state.view = ViewMode::Browser;
        state.selected = None;
        state.rebuild_browser_order();
        state.rebuild_tree_rows();
    }
}

fn scene_browser_cyberpunk(state: &mut State) {
    load_demo(state);
    let r = state.result.clone().unwrap();
    if let Some(id) = r.find_dir(&["Games".into(), "Cyberpunk 2077".into()]) {
        state.view = ViewMode::Browser;
        state.current = id;
        for anc in r.ancestor_chain(id) {
            state.expanded.insert(anc);
        }
        state.rebuild_browser_order();
        state.rebuild_tree_rows();
        state.selected = state.browser_order.first().copied();
    }
}

fn scene_cyberpunk(state: &mut State) {
    load_demo(state);
    let r = state.result.clone().unwrap();
    if let Some(id) = r.find_dir(&["Games".into(), "Cyberpunk 2077".into()]) {
        state.view = ViewMode::Treemap;
        state.current = id;
        for anc in r.ancestor_chain(id) {
            state.expanded.insert(anc);
        }
        state.rebuild_browser_order();
        state.rebuild_tree_rows();
        state.selected = state.browser_order.first().copied();
    }
}

fn scene_tree(state: &mut State) {
    load_demo(state);
    let r = state.result.clone().unwrap();
    state.view = ViewMode::Tree;
    if let Some(id) = r.find_dir(&["Games".into(), "Cyberpunk 2077".into()]) {
        for anc in r.ancestor_chain(id) {
            state.expanded.insert(anc);
        }
        state.expanded.insert(id);
        state.expanded.insert(r.find_dir(&["Games".into(), "Cyberpunk 2077".into(), "archive".into(), "pc".into(), "content".into()]).unwrap_or(id));
        state.rebuild_tree_rows();
        state.selected = Some(id);
    }
}

fn scene_files(state: &mut State) {
    load_demo(state);
    state.view = ViewMode::Files;
    if let Some(&idx) = state.files_order.first() {
        state.selected = state.result.as_ref().map(|r| r.top_files[idx].node);
    }
}

fn scene_browser_search(state: &mut State) {
    load_demo(state);
    state.search.replace_text("archive");
    state.active_query = "archive".into();
    state.recompute_search();
    state.selected = state.search_results.first().copied();
}

fn scene_delete(state: &mut State) {
    load_demo(state);
    state.view = ViewMode::Browser;
    if let Some(&id) = state.browser_order.first() {
        state.selected = Some(id);
        actions::request_delete(state, id, false, &mut Tx::default());
    }
}

fn scene_scanning(state: &mut State) {
    state.drives = demo_drives();
    state.result = None;
    state.preview_active = false;
    state.preview_low_res = false;
    state.target_path = "C:\\".into();
    state.active_root = "C:\\".into();
    state.elevated = true;
    state.status = ScanStatus::Scanning {
        path: "C:\\".into(),
        progress: ScanProgress {
            phase: "Reading the Master File Table",
            fraction: Some(0.64),
            detail: "2,256,000 of 3,482,113 records · 2.3 GB".into(),
        },
        started: Instant::now(),
    };
}

fn scene_preview(state: &mut State) {
    load_demo(state);
    state.view = ViewMode::Treemap;
    state.selected = state.browser_order.first().copied();
    state.preview_active = true;
    state.preview_low_res = true;
    let c_progress = ScanProgress {
        phase: "Reading the Master File Table",
        fraction: Some(0.42),
        detail: "1,480,000 of 3,482,113 records · 1.5 GB".into(),
    };
    let d_progress = ScanProgress {
        phase: "Reading the Master File Table",
        fraction: Some(0.74),
        detail: "31,000 of 44,214 records".into(),
    };
    let now = Instant::now();
    state.status = ScanStatus::Scanning {
        path: "C:\\".into(),
        progress: c_progress.clone(),
        started: now,
    };
    state.drive_slots.insert(
        drive_key("C:\\"),
        DriveSlot {
            path: "C:\\".into(),
            state: DriveState::Scanning {
                progress: c_progress,
                started: now,
                generation: 1,
            },
        },
    );
    state.drive_slots.insert(
        drive_key("D:\\"),
        DriveSlot {
            path: "D:\\".into(),
            state: DriveState::Scanning {
                progress: d_progress,
                started: now,
                generation: 2,
            },
        },
    );
}

fn scene_show_all(state: &mut State) {
    load_demo(state);
    state.view = ViewMode::Treemap;
    state.show_all = true;
    state.selected = state.browser_order.first().copied();
}

fn view(state: &State, cx: &mut Cx<State>) -> El {
    chrome::view(state, cx)
}

/// Launch the desktop app. `on_ready` starts the first scan after frame 1 is on screen.
pub fn run() {
    // Window, taskbar and Alt+Tab icon: use the embedded exe resource when the build script
    // linked one, otherwise hand Rune the 256 px PNG (needs Rune's png feature).
    #[cfg(all(windows, has_icon_resource))]
    rune::set_app_icon_resource(1);
    #[cfg(not(all(windows, has_icon_resource)))]
    {
        let _ = rune::set_app_icon(include_bytes!("../../assets/icon-256.png").to_vec());
    }
    let spec = AppSpec::<State> {
        min_size: Some((1200.0, 700.0)),
        scenes: &[
            ("demo", scene_demo),
            ("browser", scene_browser),
            ("cyberpunk", scene_cyberpunk),
            ("browser-cyberpunk", scene_browser_cyberpunk),
            ("tree", scene_tree),
            ("files", scene_files),
            ("search", scene_browser_search),
            ("scanning", scene_scanning),
            ("preview", scene_preview),
            ("show-all", scene_show_all),
            ("deep", scene_deep),
            ("delete", scene_delete),
        ],
        setup: Some(setup),
        poll: Some(poll),
        on_key: Some(on_key),
        ..AppSpec::new("MFTree", (1440.0, 900.0), State::default, view)
    };
    // Our own launch flags are not Rune options; strip them before Rune parses argv.
    let args: Vec<String> = std::env::args()
        .skip(1)
        .filter(|a| a != "--elevated" && a != "--no-elevate")
        .collect();
    let app = App::new(spec).args(args);
    let handle = app.handle();
    app.on_ready(move |_| {
        handle.update(|s, tx| {
            tx.instant();
            if s.result.is_none() {
                s.begin_indexing();
            }
        });
    })
    .run();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state_with_drives() -> State {
        State {
            drives: demo_drives(),
            persist_previews: false,
            elevated: true,
            ..State::default()
        }
    }

    fn demo_for(root: &str) -> Arc<ScanResult> {
        let mut result = demo_result();
        result.meta.volume_root = root.to_string();
        result.meta.requested_path = root.to_string();
        result.meta.serial = 0;
        Arc::new(result)
    }

    fn first_root_folder(result: &ScanResult) -> u32 {
        result
            .children_of(result.root)
            .iter()
            .copied()
            .find(|&id| result.nodes[id as usize].is_dir)
            .expect("demo root has folders")
    }

    #[test]
    fn cached_drives_switch_without_reindexing_and_restore_their_folder() {
        let mut state = state_with_drives();
        let c = demo_for("C:\\");
        let d = demo_for("D:\\");
        for (root, arc) in [("C:\\", c.clone()), ("D:\\", d.clone())] {
            let key = drive_key(root);
            state.drive_results.insert(key.clone(), arc.clone());
            state.drive_slots.insert(
                key,
                DriveSlot {
                    path: root.to_string(),
                    state: DriveState::Ready,
                },
            );
        }
        state.install_result(c.clone(), None);
        let folder = first_root_folder(&c);
        state.current = folder;
        state.selected = Some(folder);
        state.expanded.insert(folder);
        let generation = state.scan_gen;

        state.select_drive("D:\\");
        assert_eq!(drive_key(&state.active_root), drive_key("D:\\"));
        assert_eq!(state.result.as_ref().unwrap().meta.volume_root, "D:\\");
        assert_eq!(state.scan_gen, generation, "switching to a cached drive must not start a scan");
        assert!(state.bg_queue.is_empty());
        assert!(state.bg_active.is_none());
        assert!(matches!(state.drive_state("C:\\"), Some(DriveState::Ready)));
        assert!(matches!(state.drive_state("D:\\"), Some(DriveState::Ready)));
        assert!(!state.preview_active);

        state.select_drive("C:\\");
        assert_eq!(drive_key(&state.active_root), drive_key("C:\\"));
        assert_eq!(state.current, folder, "returning to a drive restores its folder");
        assert_eq!(state.selected, Some(folder));
        assert_eq!(state.scan_gen, generation);
    }

    #[test]
    fn background_completion_updates_the_drive_cache_without_touching_the_active_view() {
        let mut state = state_with_drives();
        let c = demo_for("C:\\");
        let d = demo_for("D:\\");
        let c_key = drive_key("C:\\");
        let d_key = drive_key("D:\\");
        state.drive_results.insert(c_key.clone(), c.clone());
        state.drive_slots.insert(
            c_key.clone(),
            DriveSlot {
                path: "C:\\".to_string(),
                state: DriveState::Ready,
            },
        );
        state.install_result(c.clone(), None);
        let folder = first_root_folder(&c);
        state.current = folder;
        let d_preview = Arc::new(build_preview(&d));
        state.drive_slots.insert(
            d_key.clone(),
            DriveSlot {
                path: "D:\\".to_string(),
                state: DriveState::Scanning {
                    progress: ScanProgress {
                        phase: "Reading",
                        fraction: Some(0.5),
                        detail: String::new(),
                    },
                    started: Instant::now(),
                    generation: 7,
                },
            },
        );
        state.bg_active = Some(d_key.clone());
        let generation = state.scan_gen;

        let changed = state.handle_scan_event(ScanEvent {
            drive: d_key.clone(),
            generation: 7,
            kind: ScanEventKind::Done {
                outcome: Ok(Box::new((*d).clone())),
                preview: Some(d_preview.clone()),
            },
        });
        assert!(changed);
        // The visible C: result and its folder were left alone.
        assert_eq!(drive_key(&state.active_root), c_key);
        assert_eq!(state.result.as_ref().unwrap().meta.volume_root, "C:\\");
        assert_eq!(state.current, folder);
        assert!(!state.preview_active);
        // D: is cached in memory with its preview and ready for instant switching.
        assert!(matches!(state.drive_state("D:\\"), Some(DriveState::Ready)));
        assert!(state.drive_results.contains_key(&d_key));
        assert!(state.drive_previews.contains_key(&d_key));
        assert!(state.bg_active.is_none());
        assert_eq!(state.scan_gen, generation, "a background result never starts a new scan");

        // Switching to D: now uses the cache immediately.
        state.select_drive("D:\\");
        assert_eq!(drive_key(&state.active_root), d_key);
        assert_eq!(state.result.as_ref().unwrap().nodes.len(), d.nodes.len());
        assert_eq!(state.scan_gen, generation);
    }

    #[test]
    fn active_drive_completion_replaces_the_preview_and_keeps_the_folder() {
        let mut state = state_with_drives();
        let d = demo_for("D:\\");
        let d_key = drive_key("D:\\");
        let preview = Arc::new(build_preview(&d));
        state.active_root = "D:\\".into();
        state.target_path = "D:\\".into();
        state.install_preview(preview.clone());
        let folder = first_root_folder(&preview);
        let folder_name = preview.nodes[folder as usize].name.to_string();
        state.current = folder;
        state.status = ScanStatus::Scanning {
            path: "D:\\".into(),
            progress: ScanProgress {
                phase: "Reading",
                fraction: Some(0.75),
                detail: String::new(),
            },
            started: Instant::now(),
        };
        state.drive_slots.insert(
            d_key.clone(),
            DriveSlot {
                path: "D:\\".to_string(),
                state: DriveState::Scanning {
                    progress: ScanProgress {
                        phase: "Reading",
                        fraction: Some(0.75),
                        detail: String::new(),
                    },
                    started: Instant::now(),
                    generation: 3,
                },
            },
        );
        assert!(state.preview_active);
        assert!(state.preview_low_res);

        assert!(state.handle_scan_event(ScanEvent {
            drive: d_key,
            generation: 3,
            kind: ScanEventKind::Done {
                outcome: Ok(Box::new((*d).clone())),
                preview: None,
            },
        }));
        assert!(!state.preview_active);
        assert!(!state.preview_low_res);
        assert!(matches!(state.status, ScanStatus::Idle));
        let result = state.result.as_ref().unwrap();
        assert_eq!(result.nodes.len(), d.nodes.len());
        assert_eq!(&*result.nodes[state.current as usize].name, folder_name);
        assert_eq!(drive_key(&state.active_root), drive_key("D:\\"));
    }

    #[test]
    fn preview_mode_omits_delete_from_context_menus() {
        let result = demo_result();
        let file = result
            .nodes
            .iter()
            .enumerate()
            .find(|(id, n)| *id != 0 && !n.is_dir)
            .map(|(id, _)| id as u32)
            .unwrap();
        let live = actions::build_menu_with(&result, actions::MenuTarget::Node(file), true);
        assert!(live.find("delete-recycle").is_some());
        let preview = actions::build_menu_with(&result, actions::MenuTarget::Node(file), false);
        assert!(preview.find("delete-recycle").is_none());
        assert!(preview.find("copy-path").is_some());
    }
}
