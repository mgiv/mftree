//! Collapsible storage tree: every expanded directory contributes its children in sorted order
//! to a flat, virtualized list. Sizes, share bars and item counts align in columns.

use std::borrow::Cow;

use rune::{El, GrowthSpec, ScrollSpec, TextStyle, col, el, row, text};

use super::State;
use super::actions::{self, MenuTarget};
use super::theme::{P, category_color, dir_color};
use super::widgets::{node_icon, tree_chevron};
use crate::format::{classify_file, format_count, format_pct, human_bytes};

const ROW_H: f32 = 38.0;
const ITEMS_W: f32 = 78.0;
const BAR_W: f32 = 150.0;

pub(crate) fn view(s: &State) -> El {
    let Some(result) = s.result.clone() else {
        return el().w_full().h_full();
    };
    let selected_key = s
        .selected
        .filter(|&id| s.tree_rows.iter().any(|r| r.id == id))
        .map(|id| format!("tr-{id}"));

    let header = row()
        .w_full()
        .h(34.0)
        .px(12.0)
        .gap(5.0)
        .items_center()
        .child(text("NAME").font(TextStyle::new(10.0, 650.0).tracking(0.9)).color(P.muted).grow(1.0).shrink().pl(50.0))
        .child(row().w(ITEMS_W).justify_end().child(text("ITEMS").font(TextStyle::new(10.0, 650.0).tracking(0.9)).color(P.muted)))
        .child(el().w(5.0).h(1.0))
        .child(text("SHARE").font(TextStyle::new(10.0, 650.0).tracking(0.9)).color(P.muted).w(BAR_W))
        .child(el().w(8.0).h(1.0))
        .child(row().w(50.0).justify_end().child(text("%").font(TextStyle::new(10.0, 650.0).tracking(0.9)).color(P.muted)))
        .child(el().w(8.0).h(1.0))
        .child(row().w(84.0).justify_end().child(text("SIZE").font(TextStyle::new(10.0, 650.0).tracking(0.9)).color(P.muted)));

    let rows_result = result.clone();
    let rows = col()
        .key("tree-rows")
        .w_full()
        .growth(GrowthSpec::default())
        .reveal_selected(true)
        .virtual_rows(
            s.tree_rows.len(),
            ROW_H,
            |state: &State, i| {
                let id = state.tree_rows.get(i).map(|r| r.id).unwrap_or(0);
                Cow::Owned(format!("tr-{id}"))
            },
            move |state: &State, i| row_el(state, &rows_result, i),
        )
        .virtual_rows_version(s.tree_version)
        .virtual_selected_row(selected_key.as_deref());

    col()
        .w_full()
        .h_full()
        .child(header)
        .child(el().w_full().h(1.0).fill(P.border))
        .child(
            col()
                .key("tree-scroll")
                .w_full()
                .grow(1.0)
                .shrink()
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(rows),
        )
}

fn row_el(s: &State, result: &crate::scanner::ScanResult, index: usize) -> El {
    let Some(tr) = s.tree_rows.get(index) else {
        return el().h(ROW_H);
    };
    let id = tr.id;
    let node = &result.nodes[id as usize];
    let parent = if (node.parent as usize) < result.nodes.len() { node.parent } else { result.root };
    let parent_size = result.nodes[parent as usize].size(s.metric);
    let size = node.size(s.metric);
    let frac = if parent_size > 0 { (size as f64 / parent_size as f64) as f32 } else { 0.0 };
    let frac = if id == result.root { 1.0 } else { frac };
    let denom = if id == result.root { size } else { parent_size };
    let pct = format_pct(size, denom);
    let selected = s.selected == Some(id);
    let has_children = node.is_dir && node.child_count > 0;
    let salt = (id as usize).wrapping_add(index) ^ parent as usize;
    let bar_color = if node.is_dir {
        dir_color(&node.name, salt)
    } else {
        category_color(classify_file(&node.name).palette_index())
    };
    let items = if node.is_dir {
        format_count(node.files as u64 + node.subfolders() as u64)
    } else {
        "—".to_string()
    };

    let mut r = row()
        .w_full()
        .h(ROW_H)
        .px(12.0)
        .gap(5.0)
        .items_center()
        .fill(if selected { P.panel_hi } else if node.is_dir { P.panel } else { P.panel.mix(P.inset, 0.25) })
        // Keep border width and selection rail constant so clicking never shifts the row.
        .border(1.0, if selected { P.accent.alpha(0.38) } else { P.border.alpha(0.0) })
        .role("treeitem")
        .label(format!(
            "{}{} {}",
            if node.is_dir { "Folder " } else { "File " },
            node.name,
            human_bytes(size)
        ))
        .focus_selected(selected)
        .on_press(move |s: &mut State| {
            s.selected = Some(id);
        })
        .on_double_press(move |s: &mut State| {
            s.selected = Some(id);
            if s.result.as_ref().is_some_and(|r| r.nodes[id as usize].is_dir && r.nodes[id as usize].child_count > 0) {
                s.toggle_expanded(id);
            }
        })
        .on_secondary_press(move |s: &mut State, press: rune::PointerPress, tx: &mut rune::Tx| {
            s.selected = Some(id);
            actions::open_menu(s, MenuTarget::Node(id), press, tx);
        });
    if !selected {
        r = r.hover(P.panel_hi.alpha(0.72));
    }
    r = r.child(el().absolute(0.0, 0.0).w(3.0).h(ROW_H).fill(if selected { P.accent } else { P.accent.alpha(0.0) }));

    // Indent guides.
    let indent = tr.depth as f32 * 15.0;
    let mut prefix = row().w(indent).h(ROW_H).items_center().justify_end();
    if tr.depth > 0 {
        prefix = prefix.child(el().w(1.0).h(ROW_H).fill(P.border));
    }
    r = r.child(prefix);

    // Expand / collapse target.
    let mut chev = el().size(20.0, 20.0).center();
    if has_children {
        chev = chev
            .radius(5.0)
            .hover(P.panel_hi)
            .press(P.inset)
            .role("button")
            .label(format!("{} {}", if tr.expanded { "Collapse" } else { "Expand" }, node.name))
            .on_press(move |s: &mut State| {
                s.selected = Some(id);
                s.toggle_expanded(id);
            })
            .child(tree_chevron(tr.expanded, true, if tr.expanded { P.text_soft } else { P.muted }));
    } else {
        chev = chev.child(el().size(13.0, 1.0));
    }
    r = r
        .child(chev)
        .child(el().size(24.0, 24.0).center().child(node_icon(node.is_dir, &node.name, tr.expanded, salt)))
        .child(
            text(node.name.to_string())
                .font(TextStyle::new(12.8, if selected { 640.0 } else if node.is_dir { 570.0 } else { 480.0 }))
                .color(if selected { P.text } else if node.is_dir { P.text } else { P.text_soft })
                .truncate()
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        )
        .child(row().w(ITEMS_W).justify_end().child(text(items).font(TextStyle::new(11.0, 500.0).features("'tnum' 1")).color(P.muted)))
        .child(el().w(5.0).h(1.0))
        .child(
            el().w(BAR_W).h(5.0).radius(2.5).fill(P.inset).child(
                el().w_frac(frac.clamp(0.0, 1.0)).h(5.0).radius(2.5).fill(if selected { bar_color.mix(P.text, 0.15) } else { bar_color.mix(P.panel, 0.12) }),
            ),
        )
        .child(el().w(8.0).h(1.0))
        .child(row().w(50.0).justify_end().child(text(pct).font(TextStyle::new(11.5, 500.0).features("'tnum' 1")).color(P.muted)))
        .child(el().w(8.0).h(1.0))
        .child(row().w(84.0).justify_end().child(
            text(human_bytes(size)).font(TextStyle::new(12.5, if selected { 670.0 } else { 540.0 }).features("'tnum' 1")).color(if selected { P.accent } else { P.text_soft }),
        ));
    r
}