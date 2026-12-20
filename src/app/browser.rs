//! ncdu/gdu-style directory browser: one folder per level, a leading ".." row, proportional
//! size bars, single-click folder entry, keyboard navigation via the state's cached order, and
//! a global search mode over the whole scan.

use std::borrow::Cow;

use rune::{El, GrowthSpec, ScrollSpec, TextStyle, col, el, row, text};

use super::State;
use super::actions::{self, MenuTarget};
use super::theme::{ICON_FOLDER, ICON_SEARCH, ICON_UP, P, category_color, dir_color};
use super::widgets::{glyph, node_icon_wrap, size_readout, txt};
use super::PARENT_ROW;
use crate::format::{classify_file, extension_of, format_count, format_pct, human_bytes};

const ROW_H: f32 = 46.0;
const BAR_W: f32 = 184.0;
const PCT_W: f32 = 50.0;
const SIZE_W: f32 = 84.0;

fn row_key(state: &State, id: u32) -> String {
    if state.active_query.is_empty() {
        format!("br-{}-{id}", state.current)
    } else {
        format!("sr-{id}")
    }
}

fn parent_key(state: &State) -> String {
    format!("br-parent-{}", state.current)
}

pub(crate) fn view(s: &State) -> El {
    let Some(result) = s.result.clone() else {
        return el().w_full().h_full();
    };
    let searching = !s.active_query.is_empty();
    let has_parent = s.browser_parent_row().is_some();
    let total_rows = s.browser_order.len() + usize::from(has_parent);
    if total_rows == 0 {
        return empty_state(s, &result, searching);
    }

    let header = list_header(searching);
    let rows_result = result.clone();
    let rows = col()
        .key("browser-rows")
        .w_full()
        .growth(GrowthSpec::default())
        .reveal_selected(true)
        .virtual_rows(
            total_rows,
            ROW_H,
            |state: &State, i| {
                let has_parent = state.browser_parent_row().is_some();
                if has_parent && i == 0 {
                    Cow::Owned(parent_key(state))
                } else {
                    let id = state
                        .browser_order
                        .get(i.saturating_sub(usize::from(has_parent)))
                        .copied()
                        .unwrap_or(0);
                    Cow::Owned(row_key(state, id))
                }
            },
            move |state: &State, i| {
                let has_parent = state.browser_parent_row().is_some();
                if has_parent && i == 0 {
                    return parent_row_el(state, &rows_result);
                }
                let idx = i.saturating_sub(usize::from(has_parent));
                let Some(&id) = state.browser_order.get(idx) else {
                    return el().h(ROW_H);
                };
                row_el(state, &rows_result, id, idx)
            },
        )
        .virtual_rows_version((s.browser_version, searching, s.current))
        .virtual_selected_row(selected_key(s).as_deref());

    let mut scroll = col()
        .key("browser-scroll")
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .child(rows);
    if s.browser_order.is_empty() {
        scroll = scroll.child(
            col()
                .w_full()
                .padding(26.0)
                .items_center()
                .gap(5.0)
                .child(txt("This folder is empty", 13.0, 560.0, P.text_soft))
                .child(txt("Go up with .. or Backspace.", 11.5, 460.0, P.muted)),
        );
    }

    col()
        .w_full()
        .h_full()
        .child(header)
        .child(el().w_full().h(1.0).fill(P.border))
        .child(scroll)
}

fn selected_key(state: &State) -> Option<String> {
    if state.selected == Some(PARENT_ROW) {
        return state.browser_parent_row().map(|_| parent_key(state));
    }
    let selected = state.selected?;
    if state.browser_order.contains(&selected) {
        Some(row_key(state, selected))
    } else {
        None
    }
}

fn list_header(searching: bool) -> El {
    let name_label = if searching { "MATCH" } else { "NAME" };
    row()
        .w_full()
        .h(34.0)
        .px(14.0)
        .gap(10.0)
        .items_center()
        .child(el().size(24.0, 1.0))
        .child(text(name_label).font(TextStyle::new(10.0, 650.0).tracking(0.9)).color(P.muted).grow(1.0).shrink())
        .child(text("SHARE").font(TextStyle::new(10.0, 650.0).tracking(0.9)).color(P.muted).w(BAR_W))
        .child(
            row().gap(8.0)
                .child(row().w(PCT_W).justify_end().child(text("%").font(TextStyle::new(10.0, 650.0).tracking(0.9)).color(P.muted)))
                .child(row().w(SIZE_W).justify_end().child(text("SIZE").font(TextStyle::new(10.0, 650.0).tracking(0.9)).color(P.muted))),
        )
}

fn parent_row_el(s: &State, result: &crate::scanner::ScanResult) -> El {
    let selected = s.selected == Some(PARENT_ROW);
    let parent = s.browser_parent_row().unwrap_or(result.root);
    let parent_name = result.nodes[parent as usize].name.to_string();
    let mut r = row()
        .w_full()
        .h(ROW_H)
        .px(14.0)
        .gap(10.0)
        .items_center()
        .fill(if selected { P.panel_hi } else { P.panel })
        .border(1.0, if selected { P.accent.alpha(0.38) } else { P.border.alpha(0.0) })
        .role("button")
        .label(format!("Parent folder {parent_name}"))
        .focus_selected(selected)
        .on_press(|s: &mut State, tx: &mut rune::Tx| {
            if s.nav_backswing() {
                return;
            }
            s.go_up(tx);
        })
        .on_secondary_press(|s: &mut State, press: rune::PointerPress, tx: &mut rune::Tx| {
            s.selected = Some(PARENT_ROW);
            if let Some(parent) = s.browser_parent_row() {
                actions::open_menu(s, MenuTarget::Parent(parent), press, tx);
            }
        });
    if !selected {
        r = r.hover(P.panel_hi.alpha(0.72));
    }
    r.child(el().absolute(0.0, 0.0).w(3.0).h(ROW_H).fill(if selected { P.accent } else { P.accent.alpha(0.0) }))
        .child(el().size(24.0, 24.0).center().child(glyph(&ICON_UP, 15.0, P.muted)))
        .child(
            col().grow(1.0).shrink().min_w(0.0).gap(2.0)
                .child(text("..").font(TextStyle::new(14.0, 650.0)).color(if selected { P.text } else { P.text_soft }))
                .child(text(format!("Parent folder · {parent_name}")).font(TextStyle::new(10.8, 480.0)).color(P.muted).truncate().w_full()),
        )
        .child(el().w(BAR_W).h(6.0).radius(3.0).fill(P.inset))
        .child(el().w(PCT_W).h(1.0))
        .child(el().w(8.0).h(1.0))
        .child(el().w(SIZE_W).h(1.0))
}

fn row_el(s: &State, result: &crate::scanner::ScanResult, id: u32, index: usize) -> El {
    let node = &result.nodes[id as usize];
    let searching = !s.active_query.is_empty();
    let selected = s.selected == Some(id);
    let is_dir = node.is_dir;
    let size = node.size(s.metric);
    let parent = if node.parent as usize >= result.nodes.len() { result.root } else { node.parent };
    let denom = if searching {
        result.nodes[result.root as usize].size(s.metric)
    } else if id == s.current {
        size
    } else {
        result.nodes[s.current as usize].size(s.metric)
    };
    let frac = if denom > 0 { (size as f64 / denom as f64) as f32 } else { 0.0 };
    let bar_color = if node.is_dir {
        dir_color(&node.name, (id as usize).wrapping_add(index) ^ parent as usize)
    } else {
        category_color(classify_file(&node.name).palette_index())
    };
    let pct = format_pct(size, denom);
    let row_fill = P.panel.mix(bar_color, 0.035 + 0.20 * frac.clamp(0.0, 1.0));
    let fill = if selected { P.panel_hi } else { row_fill };

    let subtitle = if searching {
        format!("in {}", parent_location(result, id))
    } else if node.is_dir {
        format!(
            "{} files · {} folders",
            format_count(node.files as u64),
            format_count(node.subfolders() as u64)
        )
    } else {
        let ext = extension_of(&node.name);
        let cat = classify_file(&node.name).label();
        if ext.is_empty() {
            format!("{cat} file")
        } else {
            format!("{} file · {}", cat, ext.to_ascii_uppercase())
        }
    };

    // Keep the border and selection rail in the DOM at all times; only their colours change.
    // Adding/removing them or switching border width made rows jump on click.
    let mut r = row()
        .w_full()
        .h(ROW_H)
        .px(14.0)
        .gap(10.0)
        .items_center()
        .fill(fill)
        .border(1.0, if selected { P.accent.alpha(0.38) } else { P.border.alpha(0.0) })
        .role("button")
        .label(format!("{} {} {}", if node.is_dir { "Folder" } else { "File" }, node.name, human_bytes(size)))
        .focus_selected(selected)
        .on_press(move |s: &mut State, tx: &mut rune::Tx| {
            if is_dir {
                // Single click enters a folder. The short guard swallows the second click of a
                // double-click, which would otherwise land on the new ".." row and bounce back.
                if s.nav_backswing() {
                    return;
                }
                s.selected = None;
                s.open_node(id, tx);
            } else {
                s.selected = Some(id);
            }
        })
        .on_double_press(move |s: &mut State, tx: &mut rune::Tx| {
            if is_dir {
                return;
            }
            s.selected = Some(id);
            s.open_node(id, tx);
        })
        .on_secondary_press(move |s: &mut State, press: rune::PointerPress, tx: &mut rune::Tx| {
            s.selected = Some(id);
            actions::open_menu(s, MenuTarget::Node(id), press, tx);
        });

    if !selected {
        r = r.hover(P.panel_hi.alpha(0.72));
    }
    r.child(el().absolute(0.0, 0.0).w(3.0).h(ROW_H).fill(if selected { P.accent } else { P.accent.alpha(0.0) }))
        .child(node_icon_wrap(node.is_dir, &node.name, false, (id as usize).wrapping_add(index) ^ parent as usize))
        .child(
            col().grow(1.0).shrink().min_w(0.0).gap(2.0)
                .child(
                    text(node.name.to_string())
                        .font(TextStyle::new(13.0, if selected || node.is_dir { 600.0 } else { 520.0 }))
                        .color(if selected { P.text } else { P.text_soft })
                        .truncate()
                        .w_full(),
                )
                .child(text(subtitle).font(TextStyle::new(10.8, 480.0)).color(P.muted).truncate().w_full()),
        )
        .child(
            el().w(BAR_W).h(6.0).radius(3.0).fill(P.inset).child(
                el().w_frac(frac.clamp(0.0, 1.0)).h(6.0).radius(3.0).fill(if selected { bar_color.mix(P.text, 0.15) } else { bar_color.mix(P.panel, 0.12) }),
            ),
        )
        .child(size_readout(size, Some(&pct), selected))
}

fn parent_location(result: &crate::scanner::ScanResult, id: u32) -> String {
    let chain = result.ancestor_chain(id);
    let parts: Vec<&str> = chain
        .iter()
        .take(chain.len().saturating_sub(1))
        .map(|&nid| &*result.nodes[nid as usize].name)
        .collect();
    if parts.is_empty() {
        String::new()
    } else {
        parts.join("\\")
    }
}

fn empty_state(s: &State, result: &crate::scanner::ScanResult, searching: bool) -> El {
    let (icon_box, title, detail) = if searching {
        (
            el().size(46.0, 46.0).radius(13.0).fill(P.inset).center().child(glyph(&ICON_SEARCH, 22.0, P.muted)),
            format!("No matches for “{}”", s.active_query),
            "Search checks every file and folder on the scanned volume.".to_string(),
        )
    } else {
        let node = &result.nodes[s.current as usize];
        (
            el().size(46.0, 46.0).radius(13.0).fill(P.inset).center().child(glyph(&ICON_FOLDER, 22.0, P.muted)),
            format!("{} is empty", node.name),
            "No files or subfolders here.".to_string(),
        )
    };
    col()
        .w_full()
        .h_full()
        .center()
        .gap(8.0)
        .child(icon_box)
        .child(txt(title, 15.0, 620.0, P.text))
        .child(txt(detail, 12.0, 450.0, P.muted))
}
