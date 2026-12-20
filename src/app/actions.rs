//! Right-click context menus (native pop-up menus) and the node actions behind them:
//! open, reveal in Explorer, copy path/name, and delete via a confirmation dialog.

use std::sync::mpsc::{self, Receiver};

use rune::{Color, El, PopupAnchor, PopupItem, PopupMenu, TextStyle, Tx, col, el, row, text};

use super::State;
use super::theme::P;
use super::widgets::{action_button, node_icon_wrap, txt};
use crate::format::{classify_file, extension_of, format_count, human_bytes};
use crate::scanner::{Engine, ScanResult, sys};

/// What a context menu was opened on.
#[derive(Clone, Copy, Debug)]
pub(crate) enum MenuTarget {
    /// A real node in the scan tree (treemap tile, browser/tree/top-files row).
    Node(u32),
    /// The leading ".." parent-folder row in Browser.
    Parent(u32),
    /// A collapsed "+N more" treemap tile; holds its parent folder id.
    More(u32),
}

/// A delete awaiting confirmation (and possibly running on its worker thread).
#[derive(Clone, Debug)]
pub(crate) struct PendingDelete {
    pub path: String,
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub detail: String,
    pub permanent: bool,
    pub busy: bool,
    pub error: Option<String>,
}

/// Result sent back by the delete worker thread.
#[derive(Debug)]
pub(crate) struct DeleteOutcome {
    pub name: String,
    pub permanent: bool,
    pub result: Result<(), String>,
}

/// Transient status message shown above the footer.
#[derive(Clone, Debug)]
pub(crate) struct Toast {
    pub text: String,
    pub error: bool,
    pub until: f64,
}

/// Folder and search state carried across a rescan so deleting (or F5) refreshes in place.
#[derive(Clone, Debug, Default)]
pub(crate) struct ResumeState {
    pub chain: Vec<String>,
    pub search: String,
}

pub(crate) fn full_path(result: &ScanResult, id: u32) -> String {
    let mut path = result.path_string(id);
    // MFT's volume root renders as "C:"; ShellExecute wants "C:\\".
    if path.len() == 2 && path.as_bytes()[1] == b':' {
        path.push('\\');
    }
    path
}

#[cfg(test)]
pub(crate) fn build_menu(result: &ScanResult, target: MenuTarget) -> PopupMenu {
    build_menu_with(result, target, true)
}

pub(crate) fn build_menu_with(result: &ScanResult, target: MenuTarget, allow_delete: bool) -> PopupMenu {
    let id = match target {
        MenuTarget::Node(id) | MenuTarget::Parent(id) | MenuTarget::More(id) => id,
    };
    let Some(node) = result.nodes.get(id as usize) else {
        return PopupMenu::new();
    };
    match target {
        MenuTarget::Parent(_) => PopupMenu::new()
            .item(PopupItem::new("in-app", "Open in MFTree"))
            .item(PopupItem::new("open", "Open in Explorer"))
            .separator()
            .item(PopupItem::new("copy-path", "Copy path"))
            .item(PopupItem::new("copy-name", "Copy name")),
        MenuTarget::More(_) => PopupMenu::new()
            .item(PopupItem::new("more-open", "Open folder in MFTree"))
            .item(PopupItem::new("open", "Open in Explorer"))
            .separator()
            .item(PopupItem::new("copy-path", "Copy path")),
        MenuTarget::Node(_) => {
            let is_root = id == result.root || node.parent == id;
            let mut menu = PopupMenu::new();
            if node.is_dir {
                menu = menu
                    .item(PopupItem::new("in-app", "Open in MFTree"))
                    .item(PopupItem::new("open", "Open in Explorer"));
            } else {
                menu = menu
                    .item(PopupItem::new("open", "Open"))
                    .item(PopupItem::new("reveal", "Show in Explorer"))
                    .item(PopupItem::new("in-app", "Show in MFTree"));
            }
            menu = menu
                .separator()
                .item(PopupItem::new("copy-path", "Copy path"))
                .item(PopupItem::new("copy-name", "Copy name"));
            if !is_root && allow_delete {
                menu = menu
                    .separator()
                    .item(PopupItem::new("delete-recycle", "Move to Recycle Bin").destructive(true))
                    .item(PopupItem::new("delete-permanent", "Delete permanently…").destructive(true));
            }
            menu
        }
    }
}

pub(crate) fn open_menu(s: &State, target: MenuTarget, anchor: impl Into<PopupAnchor>, tx: &mut Tx) {
    let Some(result) = s.result.as_ref() else {
        return;
    };
    let menu = build_menu_with(result, target, !s.preview_active);
    if menu.entries().is_empty() {
        return;
    }
    tx.popup_menu(menu, anchor, move |s: &mut State, picked, tx| {
        handle_pick(s, target, picked, tx);
    });
}

pub(crate) fn handle_pick(s: &mut State, target: MenuTarget, picked: Option<&str>, tx: &mut Tx) {
    s.menu_closed = Some(std::time::Instant::now());
    let Some(action) = picked else { return };
    let Some(result) = s.result.clone() else { return };
    let (id, allow_delete) = match target {
        MenuTarget::Node(id) => (id, true),
        MenuTarget::Parent(id) => (id, false),
        MenuTarget::More(id) => (id, false),
    };
    if id as usize >= result.nodes.len() {
        return;
    }
    let is_dir = result.nodes[id as usize].is_dir;
    let name = result.nodes[id as usize].name.to_string();
    let path = full_path(&result, id);
    match action {
        "in-app" => {
            if is_dir {
                s.navigate(id, tx);
            } else {
                s.reveal_in_browser(id, tx);
            }
        }
        "more-open" => s.navigate(id, tx),
        "open" => {
            if let Err(message) = sys::open_path(&path) {
                show_toast(s, message, true, tx);
            }
        }
        "reveal" => {
            if let Err(message) = sys::reveal_path(&path) {
                show_toast(s, message, true, tx);
            }
        }
        "copy-path" => match sys::copy_text(&path) {
            Ok(()) => show_toast(s, "Path copied to clipboard", false, tx),
            Err(message) => show_toast(s, message, true, tx),
        },
        "copy-name" => match sys::copy_text(&name) {
            Ok(()) => show_toast(s, "Name copied to clipboard", false, tx),
            Err(message) => show_toast(s, message, true, tx),
        },
        "delete-recycle" if allow_delete => request_delete(s, id, false, tx),
        "delete-permanent" if allow_delete => request_delete(s, id, true, tx),
        _ => {}
    }
}

pub(crate) fn show_toast(s: &mut State, message: impl Into<String>, error: bool, tx: &mut Tx) {
    let until = tx.clock() + if error { 7.0 } else { 3.5 };
    s.feedback = Some(Toast {
        text: message.into(),
        error,
        until,
    });
    tx.wake_at(until);
    tx.instant();
}

/// Open the delete confirmation for a node.
pub(crate) fn request_delete(s: &mut State, id: u32, permanent: bool, tx: &mut Tx) {
    if s.preview_active {
        show_toast(s, "Preview only — wait for indexing to finish before deleting", true, tx);
        return;
    }
    let Some(result) = s.result.clone() else { return };
    let Some(node) = result.nodes.get(id as usize) else { return };
    if id == result.root || node.parent == id {
        return;
    }
    let name = node.name.to_string();
    let size = node.size(s.metric);
    let detail = if node.is_dir {
        format!(
            "{} files · {} folders",
            format_count(node.files as u64),
            format_count(node.subfolders() as u64)
        )
    } else {
        let ext = extension_of(&name);
        let cat = classify_file(&name).label();
        if ext.is_empty() {
            format!("{cat} file")
        } else {
            format!("{} file · {}", cat, ext.to_ascii_uppercase())
        }
    };
    s.pending_delete = Some(PendingDelete {
        path: full_path(&result, id),
        name,
        is_dir: node.is_dir,
        size,
        detail,
        permanent,
        busy: false,
        error: None,
    });
    tx.instant();
}

pub(crate) fn cancel_delete(s: &mut State, tx: &mut Tx) {
    if s.pending_delete.as_ref().is_some_and(|pd| pd.busy) {
        return;
    }
    if s.pending_delete.take().is_some() {
        tx.instant();
    }
}

/// Start the filesystem delete on a worker thread so a large folder cannot freeze the UI.
pub(crate) fn confirm_delete(s: &mut State, tx: &mut Tx) {
    let Some(pd) = s.pending_delete.as_mut() else { return };
    if pd.busy {
        return;
    }
    pd.busy = true;
    pd.error = None;
    let path = pd.path.clone();
    let name = pd.name.clone();
    let permanent = pd.permanent;
    let (done_tx, done_rx) = mpsc::channel::<DeleteOutcome>();
    s.delete_rx = Some(done_rx);
    let waker = s.waker.clone();
    let spawn = std::thread::Builder::new()
        .name("mftree-delete".into())
        .spawn(move || {
            let result = if permanent {
                sys::delete_path_permanently(&path)
            } else {
                sys::recycle_path(&path)
            };
            let _ = done_tx.send(DeleteOutcome { name, permanent, result });
            if let Some(wake) = &waker {
                wake();
            }
        });
    if spawn.is_err() {
        s.delete_rx = None;
        if let Some(pd) = s.pending_delete.as_mut() {
            pd.busy = false;
            pd.error = Some("Could not start the delete worker".into());
        }
    }
    tx.instant();
}

/// Drain the delete worker from poll. Returns true when state changed.
pub(crate) fn poll_delete(s: &mut State, tx: &mut Tx) -> bool {
    let Some(rx) = s.delete_rx.as_ref() else { return false };
    let outcome = match try_recv(rx) {
        Ok(outcome) => outcome,
        Err(RecvState::Empty) => return false,
        Err(RecvState::Disconnected) => {
            s.delete_rx = None;
            if let Some(pd) = s.pending_delete.as_mut() {
                pd.busy = false;
                pd.error = Some("The delete worker stopped unexpectedly".into());
            }
            return true;
        }
    };
    s.delete_rx = None;
    match outcome.result {
        Ok(()) => {
            s.pending_delete = None;
            let verb = if outcome.permanent {
                "Deleted permanently"
            } else {
                "Moved to Recycle Bin"
            };
            let auto_refresh = s.result.as_ref().is_some_and(|r| r.meta.engine == Engine::NtfsMft);
            if auto_refresh {
                show_toast(s, format!("{verb}: {}", outcome.name), false, tx);
                let mut target = s.target_path.clone();
                if !std::path::Path::new(&target).exists() {
                    target = s.active_root.clone();
                }
                s.rescan_path(&target);
            } else {
                show_toast(s, format!("{verb}: {} · press F5 to refresh", outcome.name), false, tx);
            }
        }
        Err(message) => {
            if let Some(pd) = s.pending_delete.as_mut() {
                pd.busy = false;
                pd.error = Some(message);
            }
        }
    }
    true
}

enum RecvState {
    Empty,
    Disconnected,
}

fn try_recv(rx: &Receiver<DeleteOutcome>) -> Result<DeleteOutcome, RecvState> {
    match rx.try_recv() {
        Ok(outcome) => Ok(outcome),
        Err(mpsc::TryRecvError::Empty) => Err(RecvState::Empty),
        Err(mpsc::TryRecvError::Disconnected) => Err(RecvState::Disconnected),
    }
}

/// Bottom-centre status pill (copied path, delete result, errors).
pub(crate) fn toast(s: &State) -> Option<El> {
    let feedback = s.feedback.as_ref()?;
    let dot = if feedback.error { P.red } else { P.accent };
    let border = if feedback.error { P.red.alpha(0.45) } else { P.accent.alpha(0.35) };
    Some(
        el().pin(Some(0.0), None, Some(0.0), Some(46.0))
            .h(38.0)
            .w_full()
            .justify_center()
            .child(
                el().key("toast")
                    .h(36.0)
                    .px(14.0)
                    .gap(8.0)
                    .center_y()
                    .radius(10.0)
                    .fill(P.panel_alt)
                    .border(1.0, border)
                    .shadow(8.0, 22.0, Color::BLACK.alpha(0.42))
                    .role("status")
                    .label(feedback.text.clone())
                    .child(el().size(7.0, 7.0).radius(3.5).fill(dot))
                    .child(
                        text(feedback.text.clone())
                            .font(TextStyle::new(12.5, 600.0))
                            .color(P.text)
                            .truncate()
                            .max_w(640.0),
                    ),
            ),
    )
}

/// Modal confirmation dialog shown while `State::pending_delete` is set.
pub(crate) fn delete_dialog(s: &State) -> Option<El> {
    let pd = s.pending_delete.as_ref()?;
    let title = match (pd.permanent, pd.is_dir) {
        (true, true) => "Delete folder permanently?",
        (true, false) => "Delete file permanently?",
        (false, true) => "Move folder to Recycle Bin?",
        (false, false) => "Move file to Recycle Bin?",
    };
    let body = if pd.permanent {
        if pd.is_dir {
            "This cannot be undone. The folder and everything inside it will be removed from the disk."
        } else {
            "This cannot be undone. The file will be removed from the disk."
        }
    } else if pd.is_dir {
        "The folder and its contents are sent to the Recycle Bin and can be restored from there."
    } else {
        "The file is sent to the Recycle Bin and can be restored from there."
    };
    let accent = if pd.permanent { P.red } else { P.amber };

    let details = row()
        .w_full()
        .gap(10.0)
        .items_center()
        .padding(11.0)
        .radius(10.0)
        .fill(P.inset)
        .border(1.0, P.border)
        .child(node_icon_wrap(pd.is_dir, &pd.name, false, 3))
        .child(
            col().grow(1.0).shrink().min_w(0.0).gap(2.0)
                .child(text(pd.name.clone()).font(TextStyle::new(13.0, 640.0)).color(P.text).truncate().w_full())
                .child(text(pd.detail.clone()).font(TextStyle::new(11.0, 500.0)).color(P.muted).truncate().w_full()),
        )
        .child(txt(human_bytes(pd.size), 12.5, 650.0, P.text_soft));

    let path_box = text(pd.path.clone())
        .font(TextStyle::new(11.5, 450.0).mono())
        .color(P.text_soft)
        .w_full()
        .max_h(70.0)
        .wrap();

    let cancel = action_button("delete-cancel", "Cancel", None, false, !pd.busy, |s, tx| cancel_delete(s, tx));
    let confirm_label = if pd.busy {
        "Deleting…"
    } else if pd.permanent {
        "Delete permanently"
    } else {
        "Move to Recycle Bin"
    };
    let mut confirm = el()
        .key("delete-confirm")
        .h(36.0)
        .px(14.0)
        .radius(9.0)
        .center_y()
        .role("button")
        .label(confirm_label.to_string())
        .focusable(!pd.busy)
        .fill(if pd.busy { P.red.alpha(0.35) } else { P.red })
        .border(1.0, P.red)
        .child(txt(confirm_label, 12.5, 650.0, if pd.busy { P.text_soft } else { P.bg_top }));
    if !pd.busy {
        confirm = confirm
            .hover(P.red.mix(Color::WHITE, 0.18))
            .press(P.red.mix(P.bg_top, 0.18))
            .on_press(|s: &mut State, tx: &mut Tx| confirm_delete(s, tx));
    }

    let mut dialog = col()
        .key("delete-dialog")
        .role("dialog")
        .label(title)
        .modal_tx(true, |s: &mut State, tx: &mut Tx| cancel_delete(s, tx))
        .w(540.0)
        .padding(22.0)
        .gap(14.0)
        .radius(16.0)
        .fill(P.panel_alt)
        .border(1.0, P.border_strong)
        .shadow(14.0, 42.0, Color::BLACK.alpha(0.5))
        .child(
            row().w_full().gap(11.0).items_center()
                .child(
                    el().size(38.0, 38.0)
                        .radius(11.0)
                        .fill(accent.alpha(0.14))
                        .center()
                        .child(txt("!", 20.0, 750.0, accent)),
                )
                .child(
                    col().grow(1.0).shrink().min_w(0.0).gap(2.0)
                        .child(text(title).font(TextStyle::new(17.0, 670.0)).color(P.text).truncate().w_full())
                        .child(text(if pd.permanent { "Permanent delete" } else { "Recycle Bin" }).font(TextStyle::new(11.0, 560.0)).color(accent)),
                ),
        )
        .child(details)
        .child(path_box)
        .child(text(body).font(TextStyle::new(12.5, 480.0).lh(18.0)).color(P.text_soft).w_full().wrap());
    if let Some(error) = &pd.error {
        dialog = dialog.child(
            row().w_full().gap(9.0).items_center().padding(10.0).radius(9.0)
                .fill(P.red.alpha(0.10))
                .border(1.0, P.red.alpha(0.35))
                .child(el().size(18.0, 18.0).center().child(txt("!", 13.0, 750.0, P.red)))
                .child(text(error.clone()).font(TextStyle::new(11.5, 520.0)).color(P.red).grow(1.0).shrink().min_w(0.0).wrap()),
        );
    }
    dialog = dialog.child(
        row().w_full().gap(8.0).items_center().justify_end()
            .child(cancel)
            .child(confirm),
    );

    Some(
        el().key("delete-backdrop")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .center()
            .fill(Color::BLACK.alpha(0.55))
            .child(dialog),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scanner::demo::demo_result;

    #[test]
    fn node_menu_lists_actions_and_omits_delete_on_root() {
        let result = demo_result();
        let file = result
            .nodes
            .iter()
            .enumerate()
            .find(|(id, n)| *id != 0 && !n.is_dir && n.parent != *id as u32)
            .map(|(id, _)| id as u32)
            .expect("demo has files");
        let menu = build_menu(&result, MenuTarget::Node(file));
        assert!(menu.find("open").is_some());
        assert!(menu.find("reveal").is_some());
        assert!(menu.find("in-app").is_some());
        assert!(menu.find("copy-path").is_some());
        assert!(menu.find("copy-name").is_some());
        assert!(menu.find("delete-recycle").is_some());
        assert!(menu.find("delete-permanent").is_some());

        let root_menu = build_menu(&result, MenuTarget::Node(result.root));
        assert!(root_menu.find("copy-path").is_some());
        assert!(root_menu.find("delete-recycle").is_none());
        assert!(root_menu.find("delete-permanent").is_none());
    }

    #[test]
    fn parent_and_more_menus_have_no_delete() {
        let result = demo_result();
        let folder = result
            .children_of(result.root)
            .iter()
            .copied()
            .find(|&id| result.nodes[id as usize].is_dir)
            .expect("demo root has folders");
        let parent = build_menu(&result, MenuTarget::Parent(folder));
        assert!(parent.find("in-app").is_some());
        assert!(parent.find("open").is_some());
        assert!(parent.find("copy-path").is_some());
        assert!(parent.find("delete-recycle").is_none());
        let more = build_menu(&result, MenuTarget::More(folder));
        assert!(more.find("more-open").is_some());
        assert!(more.find("copy-path").is_some());
        assert!(more.find("delete-recycle").is_none());
    }

    #[test]
    fn full_path_keeps_drive_roots_absolute() {
        let result = demo_result();
        assert_eq!(full_path(&result, result.root), "C:\\");
    }
}
