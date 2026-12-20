//! Window chrome: brand header, drive pills, navigation toolbar, view tabs, scan states and footer.

use rune::{Align, Color, Cx, El, TextStyle, col, el, row, text, text_input};

use super::theme::{
    ICON_ARROW_LEFT, ICON_BOLT, ICON_BROWSER, ICON_CHEVRON, ICON_CLOSE, ICON_DRIVE, ICON_FILES, ICON_FOLDER, ICON_REFRESH,
    ICON_SEARCH, ICON_SHIELD, ICON_TREEMAP, ICON_TREE, ICON_UP, P, tabular,
};
use super::widgets::{
    action_button, badge, glyph, hairline_h, hairline_v, icon_button, metric_switch, node_icon_wrap, num, stat_pair, txt,
};
use super::{DriveState, PARENT_ROW, ScanStatus, SortMode, State, ViewMode};
use crate::format::{classify_file, format_count, format_elapsed, format_pct, human_bytes};
use crate::scanner::{DriveInfo, Engine, Metric};

pub(crate) fn view(s: &State, cx: &mut Cx<State>) -> El {
    let [top, right, bottom, left] = cx.safe_area();
    let mut root = col()
        .w_full()
        .h_full()
        .pt(top)
        .pr(right)
        .pb(bottom)
        .pl(left)
        .gradient(P.bg_top, P.bg_bottom);
    root = root.child(header(s));
    root = root.child(hairline_h());
    if s.result.is_some() {
        root = root.child(toolbar(s));
        if s.preview_active {
            root = root.child(preview_banner(s));
        }
        root = root.child(workspace(s));
    } else {
        root = root.child(scan_screen(s));
    }
    if let Some(toast) = super::actions::toast(s) {
        root = root.child(toast);
    }
    if let Some(dialog) = super::actions::delete_dialog(s) {
        root = root.child(dialog);
    }
    root
}

fn view_icon(view: ViewMode) -> &'static rune::Icon {
    match view {
        ViewMode::Treemap => &ICON_TREEMAP,
        ViewMode::Browser => &ICON_BROWSER,
        ViewMode::Tree => &ICON_TREE,
        ViewMode::Files => &ICON_FILES,
    }
}

fn header(s: &State) -> El {
    let mut row_el = row().w_full().h(62.0).px(22.0).gap(10.0).items_center();

    // Brand mark: a tiny treemap of three rounded tiles.
    let logo = el()
        .size(34.0, 34.0)
        .radius(10.0)
        .gradient(P.accent, P.blue)
        .child(el().absolute(7.0, 7.0).size(11.0, 20.0).radius(3.0).fill(P.accent_ink.alpha(0.88)))
        .child(el().absolute(20.0, 7.0).size(8.0, 9.0).radius(2.5).fill(P.accent_ink.alpha(0.72)))
        .child(el().absolute(20.0, 18.0).size(8.0, 9.0).radius(2.5).fill(P.accent_ink.alpha(0.56)));
    row_el = row_el.child(row().gap(9.0).items_center().child(logo).child(
        text("MFTree").font(TextStyle::new(18.0, 720.0).tracking(-0.2)).color(P.text),
    ));
    row_el = row_el.child(hairline_v(26.0).ml(2.0));

    // View tabs sit at the very top of the window, beside the brand.
    if s.result.is_some() {
        row_el = row_el.child(view_tabs(s));
    }

    row_el = row_el.child(el().grow(1.0));

    // Compact drive pills.
    row_el = row_el.child(row().gap(6.0).items_center().children(s.drives.iter().map(|d| drive_pill(s, d))));

    if !s.elevated {
        row_el = row_el.child(icon_button(
            "elevate",
            &ICON_SHIELD,
            "Run as administrator to read the NTFS MFT",
            true,
            |s, _tx| s.elevate(),
        ));
    }
    row_el = row_el.child(engine_chip(s));
    let scanning = matches!(s.status, ScanStatus::Scanning { .. });
    let rescan = action_button("rescan", if scanning { "Refresh" } else { "Rescan" }, Some(&ICON_REFRESH), true, true, |s, _tx| {
        let path = s.target_path.clone();
        s.rescan_path(&path);
    });
    row_el.child(rescan)
}

fn view_tabs(s: &State) -> El {
    let mut tabs = row().gap(3.0).items_center();
    for (i, view) in ViewMode::ALL.iter().enumerate() {
        let active = s.view == *view;
        let v = *view;
        let fg = if active { P.text } else { P.muted };
        let icon_c = if active { P.accent } else { P.muted };
        let mut tab = row()
            .h(34.0)
            .px(11.0)
            .gap(6.0)
            .items_center()
            .radius(9.0)
            .role("tab")
            .focusable(true)
            .label(format!("{} ({})", view.label(), i + 1))
            .child(glyph(view_icon(v), 15.0, icon_c))
            .child(text(view.label()).font(TextStyle::new(13.0, if active { 650.0 } else { 520.0 })).color(fg));
        if active {
            tab = tab.fill(P.panel_hi).border(1.0, P.border_strong);
        } else {
            tab = tab.hover(P.panel_alt).press(P.panel).on_press(move |s: &mut State, tx: &mut rune::Tx| s.set_view(v, tx));
        }
        tabs = tabs.child(tab);
    }
    tabs
}

fn drive_pill(s: &State, d: &DriveInfo) -> El {
    let active = d.root.eq_ignore_ascii_case(&s.active_root);
    let root = d.root.clone();
    let used = d.used_bytes();
    let frac = if d.total_bytes > 0 { (used as f64 / d.total_bytes as f64) as f32 } else { 0.0 };
    let bar_color = if active { P.accent } else { P.blue };
    let bg = if active { P.panel_alt } else { P.panel.mix(P.bg_top, 0.45) };
    let border = if active { P.border_strong } else { P.border };
    let name_color = if active { P.text } else { P.text_soft };
    let state = s.drive_state(&d.root);
    let (status_text, status_color) = match state {
        Some(DriveState::Scanning { progress, .. }) => (
            match progress.fraction {
                Some(f) => format!("Indexing {:.0}%", f.clamp(0.0, 1.0) * 100.0),
                None => "Indexing".to_string(),
            },
            P.amber,
        ),
        Some(DriveState::Queued) => ("Queued".to_string(), P.blue),
        Some(DriveState::Failed { .. }) => ("Index failed".to_string(), P.red),
        _ => (String::new(), P.muted),
    };
    let sub = if !status_text.is_empty() {
        status_text
    } else if d.label.is_empty() {
        if d.file_system.is_empty() { "Local disk".to_string() } else { d.file_system.clone() }
    } else {
        d.label.clone()
    };
    let sub_color = status_color;
    let dot_color = match state {
        Some(DriveState::Scanning { .. }) => P.amber,
        Some(DriveState::Queued) => P.blue,
        Some(DriveState::Failed { .. }) => P.red,
        Some(DriveState::Ready) => P.green,
        None => P.muted.alpha(0.0),
    };
    let label = format!("Scan drive {} {}", d.name, d.label);
    row()
        .h(44.0)
        .px(10.0)
        .gap(8.0)
        .items_center()
        .radius(11.0)
        .fill(bg)
        .border(1.0, border)
        .role("button")
        .focusable(true)
        .label(label)
        .hover(P.panel_hi)
        .press(P.inset)
        .on_press(move |s: &mut State, _tx: &mut rune::Tx| s.select_drive(&root))
        .child(glyph(&ICON_DRIVE, 16.0, if active { P.accent } else { P.muted }))
        .child(
            col().w(108.0).gap(3.0)
                .child(row().w_full().gap(5.0).items_center().child(num(d.name.clone(), 12.5, 700.0, name_color)).child(
                    text(sub).font(TextStyle::new(10.0, 500.0)).color(sub_color).truncate().grow(1.0),
                ).child(el().size(6.0, 6.0).radius(3.0).fill(dot_color)))
                .child(el().w_full().h(3.0).radius(1.5).fill(P.inset).child(el().w_frac(frac).h(3.0).radius(1.5).fill(bar_color)))
                .child(row().w_full().justify_between().child(
                    text(format!("{} free", human_bytes(d.free_bytes))).font(TextStyle::new(9.8, 500.0)).color(P.muted),
                )),
        )
}

fn engine_chip(s: &State) -> El {
    let (dot, title, subtitle, amber) = if let ScanStatus::Scanning { progress, started, .. } = &s.status {
        (
            P.amber,
            if s.preview_active { "Indexing".to_string() } else { "Scanning".to_string() },
            format!("{} · {:.1} s", progress.phase, started.elapsed().as_secs_f32()),
            true,
        )
    } else if let Some(result) = &s.result {
        let m = &result.meta;
        match m.engine {
            Engine::NtfsMft => (
                P.green,
                "NTFS MFT".to_string(),
                format!("{} · {} records", format_elapsed(m.elapsed_ms), format_count(m.records_total)),
                false,
            ),
            Engine::DirectoryWalk => (
                P.amber,
                "Directory walk".to_string(),
                format!("{} · {} entries", format_elapsed(m.elapsed_ms), format_count(m.records_live)),
                true,
            ),
        }
    } else {
        (P.muted, "Idle".to_string(), "No volume loaded".to_string(), false)
    };
    let ring = if amber { P.amber.alpha(0.32) } else { P.accent.alpha(0.22) };
    el()
        .h(44.0)
        .px(11.0)
        .gap(9.0)
        .items_center()
        .radius(11.0)
        .fill(P.panel_alt)
        .border(1.0, P.border)
        .child(el().size(8.0, 8.0).radius(4.0).fill(dot).border(3.0, ring))
        .child(
            col().gap(2.0)
                .child(text(title).font(TextStyle::new(12.5, 650.0)).color(P.text).truncate())
                .child(text(subtitle).font(TextStyle::new(10.5, 500.0).features("'tnum' 1")).color(P.muted).truncate()),
        )
}

fn toolbar(s: &State) -> El {
    let result = s.result.as_ref().expect("toolbar needs a result");
    let mut bar = row().w_full().h(54.0).px(22.0).gap(9.0).items_center();

    bar = bar.child(icon_button("nav-back", &ICON_ARROW_LEFT, "Back", s.can_go_back(), |s, tx| s.go_back(tx)));
    bar = bar.child(icon_button("nav-up", &ICON_UP, "Up one folder", s.can_go_up(), |s, tx| s.go_up(tx)));

    // Breadcrumb trail: show every ancestor. Crumbs only shrink if the path truly outgrows the
    // bar, and the current folder never gives up width.
    let chain = result.ancestor_chain(s.current);
    let mut crumbs = row().h(28.0).items_center().gap(1.0).grow(1.0).shrink().min_w(0.0);
    for (pos, &id) in chain.iter().enumerate() {
        if pos > 0 {
            crumbs = crumbs.child(glyph(&ICON_CHEVRON, 12.0, P.faint).shrink_by(0.0));
        }
        let n = &result.nodes[id as usize];
        let is_last = id == s.current;
        let name = n.name.to_string();
        if is_last {
            crumbs = crumbs.child(crumb_current(name, id == result.root));
        } else {
            crumbs = crumbs.child(crumb_button(id, name, id == result.root));
        }
    }
    let crumb_bar = row()
        .key("breadcrumbs")
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .h(38.0)
        .px(6.0)
        .items_center()
        .radius(10.0)
        .fill(P.panel)
        .border(1.0, P.border)
        .clip_x()
        .child(crumbs);
    bar = bar.child(crumb_bar);

    // Search field with leading glyph and clear control.
    let has_query = !s.search.text.is_empty();
    let mut search_box = el()
        .key("search-wrap")
        .w(284.0)
        .h(38.0)
        .shrink()
        .child(
            text_input(&s.search, TextStyle::new(13.0, 450.0))
                .key("search-field")
                .label("Search this drive")
                .placeholder("Search this drive", P.muted)
                .color(P.text)
                .align_y(Align::Center)
                .w_full()
                .h_full()
                .pl(33.0)
                .pr(32.0)
                .radius(10.0)
                .fill(P.panel)
                .border(1.0, if has_query { P.accent.alpha(0.55) } else { P.border })
                .on_edit(|s: &mut State| &mut s.search)
                .on_submit(|s: &mut State, tx: &mut rune::Tx| {
                    s.sync_search();
                    if let Some(&id) = s.search_results.first() {
                        s.selected = Some(id);
                        s.open_node(id, tx);
                    }
                }),
        )
        .child(el().absolute(11.0, 11.5).child(glyph(&ICON_SEARCH, 15.0, P.muted)));
    if has_query {
        search_box = search_box.child(
            el()
                .key("search-clear")
                .absolute(250.0, 6.0)
                .size(26.0, 26.0)
                .radius(7.0)
                .center()
                .role("button")
                .label("Clear search")
                .focusable(true)
                .fill(P.panel_hi)
                .hover(P.border_strong)
                .press(P.inset)
                .on_press(|s: &mut State, tx: &mut rune::Tx| s.clear_search(tx))
                .child(glyph(&ICON_CLOSE, 11.0, P.text_soft)),
        );
    }
    bar = bar.child(search_box);
    if s.view == ViewMode::Treemap {
        bar = bar.child(all_tiles_toggle(s.show_all));
    }
    bar = bar.child(metric_switch(s.metric == Metric::Logical));
    bar
}

fn all_tiles_toggle(active: bool) -> El {
    let fg = if active { P.accent_ink } else { P.text_soft };
    let icon = if active { P.accent_ink } else { P.muted };
    row()
        .h(38.0)
        .px(11.0)
        .gap(6.0)
        .shrink()
        .items_center()
        .radius(10.0)
        .role("button")
        .focusable(true)
        .label(if active {
            "Show all items in this folder: on"
        } else {
            "Show all items in this folder: off"
        })
        .fill(if active { P.accent } else { P.panel })
        .border(1.0, if active { P.accent } else { P.border })
        .hover(if active { P.accent_deep } else { P.panel_hi })
        .press(P.inset)
        .on_press(|s: &mut State, _tx: &mut rune::Tx| s.toggle_show_all())
        .child(glyph(&ICON_TREEMAP, 14.0, icon))
        .child(text("Show all").font(TextStyle::new(12.0, 620.0)).color(fg))
}

fn crumb_button(id: u32, name: String, root: bool) -> El {
    row()
        .h(28.0)
        .px(7.0)
        .gap(5.0)
        .items_center()
        .radius(7.0)
        .shrink()
        .min_w(0.0)
        .role("button")
        .focusable(true)
        .label(format!("Open {name}"))
        .hover(P.panel_hi)
        .press(P.inset)
        .on_press(move |s: &mut State, tx: &mut rune::Tx| {
            if s.result.is_some() {
                s.navigate(id, tx);
            }
        })
        .child(glyph(if root { &ICON_DRIVE } else { &ICON_FOLDER }, 14.0, if root { P.accent } else { P.muted }).shrink_by(0.0))
        .child(text(name).font(TextStyle::new(12.5, 560.0)).color(P.text_soft).truncate().shrink().min_w(0.0))
}

fn crumb_current(name: String, root: bool) -> El {
    row()
        .h(28.0)
        .px(7.0)
        .gap(5.0)
        .items_center()
        .shrink_by(0.0)
        .child(glyph(if root { &ICON_DRIVE } else { &ICON_FOLDER }, 14.0, P.accent))
        .child(text(name).font(TextStyle::new(12.5, 680.0)).color(P.text).truncate().max_w(360.0))
}

fn workspace(s: &State) -> El {
    let result = s.result.as_ref().expect("workspace needs a result");
    let current = &result.nodes[s.current as usize];
    let cur_size = current.size(s.metric);

    // Context bar: sort controls on the left and the current view's summary on the right.
    let mut bar = row().w_full().h(40.0).px(18.0).items_center().gap(6.0);
    if matches!(s.view, ViewMode::Browser | ViewMode::Tree) {
        let mut sort_row = row().h(32.0).padding(2.0).gap(1.0).radius(9.0).fill(P.inset).border(1.0, P.border);
        for sort in SortMode::ALL {
            let active = s.sort == sort;
            let mut b = el()
                .h_full()
                .px(9.0)
                .radius(7.0)
                .center()
                .role("button")
                .focusable(true)
                .label(format!("Sort by {}", sort.label()))
                .child(text(sort.label()).font(TextStyle::new(11.5, if active { 650.0 } else { 500.0 })).color(if active { P.text } else { P.muted }));
            if active {
                b = b.fill(P.panel_hi).border(1.0, P.border_strong);
            } else {
                b = b.hover(P.panel_alt).on_press(move |s: &mut State, _tx: &mut rune::Tx| s.set_sort(sort));
            }
            sort_row = sort_row.child(b);
        }
        bar = bar.child(sort_row);
    }
    bar = bar.child(el().grow(1.0));

    if s.view == ViewMode::Browser && !s.active_query.is_empty() {
        let summary = if s.search_capped {
            format!("{} matches · top {} by size", format_count(s.search_total as u64), format_count(s.search_results.len() as u64))
        } else {
            format!("{} {}", format_count(s.search_total as u64), if s.search_total == 1 { "match" } else { "matches" })
        };
        bar = bar
            .child(badge("SEARCH", P.accent_ink, P.accent))
            .child(el().w(3.0).h(1.0))
            .child(text(summary).font(TextStyle::new(12.5, 550.0)).color(P.text_soft));
    } else if s.view == ViewMode::Files {
        bar = bar.child(
            row().gap(6.0).items_center()
                .child(text(format!("Top {}", format_count(result.top_files.len() as u64))).font(TextStyle::new(12.5, 600.0)).color(P.text_soft))
                .child(text("by size").font(TextStyle::new(12.5, 450.0)).color(P.muted)),
        );
    } else {
        bar = bar.child(
            row().gap(7.0).items_center()
                .child(text(human_bytes(cur_size)).font(tabular(13.0, 680.0)).color(P.text))
                .child(text("·").font(TextStyle::new(12.0, 500.0)).color(P.faint))
                .child(text(format!("{} files", format_count(current.files as u64))).font(tabular(12.0, 500.0)).color(P.muted))
                .child(text("·").font(TextStyle::new(12.0, 500.0)).color(P.faint))
                .child(text(format!("{} folders", format_count(current.subfolders() as u64))).font(tabular(12.0, 500.0)).color(P.muted)),
        );
    }

    let content: El = match s.view {
        ViewMode::Treemap => super::treemap::view(s),
        ViewMode::Browser => super::browser::view(s),
        ViewMode::Tree => super::tree::view(s),
        ViewMode::Files => super::files::view(s),
    };
    let card = el()
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .radius(14.0)
        .fill(P.panel)
        .border(1.0, P.border)
        .clip_rounded(14.0)
        .child(content);

    let footer = footer(s);
    col()
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .px(18.0)
        .pb(10.0)
        .gap(6.0)
        .child(bar)
        .child(card)
        .child(footer)
}

fn footer(s: &State) -> El {
    let result = s.result.as_ref().expect("footer needs a result");
    let mut left = row().gap(8.0).items_center().grow(1.0).shrink().min_w(0.0).clip_x();
    let selected_valid = if s.selected == Some(PARENT_ROW) {
        s.browser_parent_row().filter(|&id| (id as usize) < result.nodes.len())
    } else {
        s.selected.filter(|&id| (id as usize) < result.nodes.len())
    };
    if let Some(id) = selected_valid {
        let node = &result.nodes[id as usize];
        let size = node.size(s.metric);
        let parent_path = if node.is_dir {
            let chain = result.ancestor_chain(id);
            let mut parts: Vec<String> = chain[..chain.len().saturating_sub(1)]
                .iter()
                .skip(1)
                .map(|&nid| result.nodes[nid as usize].name.to_string())
                .collect();
            if parts.is_empty() {
                result.nodes[result.root as usize].name.to_string()
            } else {
                parts.insert(0, result.nodes[result.root as usize].name.to_string());
                parts.join("\\")
            }
        } else {
            result.path_string(node.parent)
        };
        let cat = if node.is_dir { "Folder".to_string() } else { format!("{} file", classify_file(&node.name).label()) };
        left = left
            .child(node_icon_wrap(node.is_dir, &node.name, false, 7))
            .child(text(node.name.to_string()).font(TextStyle::new(12.5, 650.0)).color(P.text).truncate().max_w(260.0))
            .child(text(format!("{cat} · in {parent_path}")).font(TextStyle::new(11.5, 450.0)).color(P.muted).truncate().shrink())
            .child(txt("·", 12.0, 500.0, P.faint))
            .child(num(human_bytes(size), 12.5, 680.0, P.accent));
        if node.is_dir && node.parent != id {
            let parent = node.parent;
            left = left.child(
                text("Open in Browser ›").font(TextStyle::new(11.5, 600.0)).color(P.blue)
                    .px(7.0).h(24.0).center_y().radius(6.0).hover(P.panel_hi)
                    .role("button").focusable(true).label(format!("Show {} in Browser", node.name))
                    .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                        s.reveal_child_in_browser(parent, id, tx);
                    }),
            );
        }
    } else {
        let used = result.meta.total_bytes.saturating_sub(result.meta.free_bytes);
        left = left
            .child(glyph(&ICON_DRIVE, 15.0, P.accent))
            .child(text(format!(
                "{} free of {} · {} used",
                human_bytes(result.meta.free_bytes),
                human_bytes(result.meta.total_bytes),
                format_pct(used, result.meta.total_bytes)
            )).font(tabular(12.0, 520.0)).color(P.text_soft).truncate())
            .child(text("·").color(P.faint))
            .child(text(format!("{} logical", human_bytes(result.nodes[result.root as usize].logical))).font(tabular(12.0, 500.0)).color(P.muted).truncate());
    }

    let mut right = row().gap(12.0).items_center();
    if let Some(note) = &s.notice {
        right = right.child(text(note.clone()).font(TextStyle::new(11.0, 500.0)).color(P.amber).truncate().max_w(320.0));
    }
    right = right
        .child(hint("↑↓", "select"))
        .child(hint("Enter", "open"))
        .child(hint("Backspace", "up"))
        .child(hint("1–4", "views"))
        .child(hint("F5", "rescan"));
    row().w_full().h(34.0).px(4.0).gap(10.0).items_center().child(left).child(right)
}

fn hint(keys: &str, action: &str) -> El {
    row().gap(5.0).items_center()
        .child(el().h(21.0).px(6.0).center().radius(5.0).fill(P.panel_alt).border(1.0, P.border).child(
            text(keys).font(TextStyle::new(10.5, 650.0).features("'tnum' 1")).color(P.text_soft),
        ))
        .child(text(action).font(TextStyle::new(11.0, 480.0)).color(P.muted))
}

fn preview_banner(s: &State) -> El {
    let (path, phase, frac, elapsed) = match &s.status {
        ScanStatus::Scanning { path, progress, started } => (
            path.clone(),
            progress.phase,
            progress.fraction.map(|f| f.clamp(0.0, 1.0)),
            started.elapsed().as_secs_f32(),
        ),
        _ => return el().h(0.0),
    };
    let pct = frac.map(|f| format!("{:.0}%", f * 100.0)).unwrap_or_else(|| "…".to_string());
    let fill = frac.unwrap_or(0.08).max(0.04);
    let message = if s.preview_low_res {
        format!("Showing a cached low-resolution summary while {path} is indexed")
    } else {
        format!("Showing the previous view while {path} is indexed")
    };
    row()
        .w_full()
        .h(38.0)
        .px(22.0)
        .gap(10.0)
        .items_center()
        .fill(P.amber.alpha(0.08))
        .border(1.0, P.amber.alpha(0.18))
        .child(badge("PREVIEW", P.amber, P.amber.alpha(0.16)))
        .child(
            text(message)
                .font(TextStyle::new(12.0, 550.0))
                .color(P.text_soft)
                .truncate()
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        )
        .child(
            text(format!("{phase} · {elapsed:.1} s"))
                .font(TextStyle::new(11.0, 500.0))
                .color(P.muted)
                .truncate()
                .max_w(280.0),
        )
        .child(
            el().w(150.0).h(6.0).radius(3.0).fill(P.inset)
                .child(el().w_frac(fill).h(6.0).radius(3.0).gradient(P.amber, P.accent)),
        )
        .child(num(pct, 12.0, 650.0, P.amber))
}

fn scan_screen(s: &State) -> El {
    let body: El = match &s.status {
        ScanStatus::Scanning { path, progress, started } => scanning_card(path, progress, *started, s),
        ScanStatus::Failed { path, message } => failed_card(path, message, s),
        ScanStatus::Idle => {
            let p = s.target_path.clone();
            let card = col()
                .w(560.0)
                .padding(30.0)
                .gap(16.0)
                .radius(18.0)
                .fill(P.panel)
                .border(1.0, P.border)
                .items_start()
                .child(txt("No volume loaded", 22.0, 650.0, P.text))
                .child(txt(format!("Ready to scan {p}"), 13.0, 450.0, P.muted))
                .child(action_button("start-scan", "Scan now", Some(&ICON_BOLT), true, true, move |s, _tx| {
                    let path = p.clone();
                    s.rescan_path(&path);
                }));
            card
        }
    };
    col().w_full().grow(1.0).min_h(0.0).px(22.0).pb(22.0).items_center().justify_center().child(body)
}

fn scanning_card(path: &str, progress: &crate::scanner::ScanProgress, started: std::time::Instant, s: &State) -> El {
    let frac = progress.fraction.map(|f| f.clamp(0.0, 1.0));
    let big = match frac {
        Some(f) => format!("{:.0}%", f * 100.0),
        None => "…".to_string(),
    };
    let elapsed = started.elapsed().as_secs_f32();
    let mut card = col()
        .w(660.0)
        .padding(30.0)
        .gap(16.0)
        .radius(18.0)
        .fill(P.panel)
        .border(1.0, P.border)
        .shadow(18.0, 46.0, Color::BLACK.alpha(0.35))
        .child(
            row().w_full().gap(12.0).items_center()
                .child(el().size(40.0, 40.0).radius(12.0).fill(P.accent.alpha(0.14)).center().child(glyph(&ICON_DRIVE, 20.0, P.accent)))
                .child(
                    col().gap(3.0).grow(1.0).shrink().min_w(0.0)
                        .child(txt(progress.phase, 18.0, 650.0, P.text))
                        .child(text(path.to_string()).font(TextStyle::new(12.0, 500.0).mono()).color(P.muted).truncate()),
                )
                .child(badge(if s.elevated { "NTFS MFT" } else { "DIRECTORY WALK" }, if s.elevated { P.accent } else { P.amber }, if s.elevated { P.accent.alpha(0.12) } else { P.amber.alpha(0.12) })),
        )
        .child(
            row().w_full().items_end().gap(18.0)
                .child(text(big).font(TextStyle::new(54.0, 700.0).features("'tnum' 1")).color(P.text))
                .child(col().grow(1.0).gap(8.0).pb(12.0)
                    .child(el().w_full().h(8.0).radius(4.0).fill(P.inset).child(el().w_frac(frac.unwrap_or(0.18)).h(8.0).radius(4.0).gradient(P.accent, P.blue)))
                    .child(row().w_full().justify_between()
                        .child(text(progress.detail.clone()).font(TextStyle::new(12.5, 520.0)).color(P.text_soft).truncate())
                        .child(num(format!("{elapsed:.1} s"), 12.5, 550.0, P.muted)))),
        )
        .child(hairline_h())
        .child(
            row().w_full().gap(28.0)
                .child(stat_pair("ENGINE", if s.elevated { "NTFS Master File Table" } else { "Parallel directory walk" }.to_string(), P.text))
                .child(stat_pair("TARGET", s.active_root.clone(), P.text_soft))
                .child(stat_pair("ELAPSED", format!("{elapsed:.1} s"), P.text_soft)),
        );
    if !s.elevated {
        card = card.child(
            row().w_full().gap(10.0).items_center().padding(11.0).radius(10.0).fill(P.amber.alpha(0.08)).border(1.0, P.amber.alpha(0.25))
                .child(glyph(&ICON_SHIELD, 16.0, P.amber))
                .child(text("MFT access needs administrator. Falling back to a directory walk.").font(TextStyle::new(12.0, 520.0)).color(P.amber).grow(1.0))
                .child(action_button("elevate-scan", "Elevate", Some(&ICON_SHIELD), false, true, |s, _tx| s.elevate())),
        );
    }
    card
}

fn failed_card(path: &str, message: &str, s: &State) -> El {
    let p = path.to_string();
    col()
        .w(640.0)
        .padding(30.0)
        .gap(14.0)
        .radius(18.0)
        .fill(P.panel)
        .border(1.0, P.border)
        .child(
            row().gap(10.0).items_center()
                .child(el().size(38.0, 38.0).radius(11.0).fill(P.red.alpha(0.14)).center().child(txt("!", 20.0, 750.0, P.red)))
                .child(txt("Scan failed", 20.0, 650.0, P.text)),
        )
        .child(text(path.to_string()).font(TextStyle::new(12.5, 500.0).mono()).color(P.text_soft).w_full().wrap())
        .child(text(message.to_string()).font(TextStyle::new(13.0, 450.0)).color(P.muted).w_full().wrap())
        .child(action_button("retry-scan", "Try again", Some(&ICON_REFRESH), true, true, move |s, _tx| {
            let path = p.clone();
            s.rescan_path(&path);
        }))
        .child(if s.notice.is_some() {
            text(s.notice.clone().unwrap_or_default()).font(TextStyle::new(11.5, 500.0)).color(P.amber)
        } else {
            el().h(0.0)
        })
}

