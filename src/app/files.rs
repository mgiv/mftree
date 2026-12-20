//! Volume-wide top files: one virtualized ranking with type badges, parent path, share bar and
//! size. Enter or double-click reveals the file inside its folder in Browser.

use std::borrow::Cow;

use rune::{El, GrowthSpec, ScrollSpec, TextStyle, col, el, row, text};

use super::State;
use super::actions::{self, MenuTarget};
use super::theme::{ICON_FILES, P, category_color};
use super::widgets::{glyph, txt};
use crate::format::{classify_file, format_pct, human_bytes};

const ROW_H: f32 = 56.0;
const BAR_W: f32 = 160.0;
const PCT_W: f32 = 54.0;
const SIZE_W: f32 = 84.0;

pub(crate) fn view(s: &State) -> El {
    let Some(result) = s.result.clone() else {
        return el().w_full().h_full();
    };
    if s.files_order.is_empty() {
        return col()
            .w_full()
            .h_full()
            .center()
            .gap(8.0)
            .child(txt("No files found", 15.0, 620.0, P.text))
            .child(txt("This scan contains folders only.", 12.0, 450.0, P.muted));
    }

    let header = row()
        .w_full()
        .h(34.0)
        .px(14.0)
        .gap(10.0)
        .items_center()
        .child(el().w(34.0).h(1.0))
        .child(el().w(32.0).h(1.0))
        .child(text("FILE").font(TextStyle::new(10.0, 650.0).tracking(0.9)).color(P.muted).grow(1.0).shrink())
        .child(text("SHARE").font(TextStyle::new(10.0, 650.0).tracking(0.9)).color(P.muted).w(BAR_W))
        .child(row().w(PCT_W).justify_end().child(text("%").font(TextStyle::new(10.0, 650.0).tracking(0.9)).color(P.muted)))
        .child(row().w(SIZE_W).justify_end().child(text("SIZE").font(TextStyle::new(10.0, 650.0).tracking(0.9)).color(P.muted)));

    let selected_key = s.selected.and_then(|sel| {
        if s.files_order.iter().any(|&idx| result.top_files[idx].node == sel) {
            Some(format!("fr-{sel}"))
        } else {
            None
        }
    });

    let rows_result = result.clone();
    let rows = col()
        .key("files-rows")
        .w_full()
        .growth(GrowthSpec::default())
        .reveal_selected(true)
        .virtual_rows(
            s.files_order.len(),
            ROW_H,
            |state: &State, i| {
                let id = state
                    .files_order
                    .get(i)
                    .and_then(|&idx| state.result.as_ref().map(|r| r.top_files[idx].node))
                    .unwrap_or(0);
                Cow::Owned(format!("fr-{id}"))
            },
            move |state: &State, i| row_el(state, &rows_result, i),
        )
        .virtual_rows_version(s.files_version)
        .virtual_selected_row(selected_key.as_deref());

    col()
        .w_full()
        .h_full()
        .child(header)
        .child(el().w_full().h(1.0).fill(P.border))
        .child(
            col()
                .key("files-scroll")
                .w_full()
                .grow(1.0)
                .shrink()
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(rows),
        )
}

fn row_el(s: &State, result: &crate::scanner::ScanResult, index: usize) -> El {
    let Some(&top_idx) = s.files_order.get(index) else {
        return el().h(ROW_H);
    };
    let Some(entry) = result.top_files.get(top_idx) else {
        return el().h(ROW_H);
    };
    let id = entry.node;
    let node = &result.nodes[id as usize];
    let size = node.size(s.metric);
    let scope_size = result.nodes[result.scope as usize].size(s.metric);
    let frac = if scope_size > 0 { (size as f64 / scope_size as f64) as f32 } else { 0.0 };
    let selected = s.selected == Some(id);
    let cat = classify_file(&node.name);
    let color = category_color(cat.palette_index());
    let rank = index + 1;

    let path = parent_location(result, id);
    let mut r = row()
        .w_full()
        .h(ROW_H)
        .px(14.0)
        .gap(10.0)
        .items_center()
        .fill(if selected { P.panel_hi } else if index % 2 == 0 { P.panel } else { P.panel.mix(P.inset, 0.22) })
        .border(1.0, if selected { P.accent.alpha(0.38) } else { P.border.alpha(0.0) })
        .role("button")
        .label(format!("Number {rank} file {} in {} {} {} percent", node.name, path, human_bytes(size), format_pct(size, scope_size)))
        .focus_selected(selected)
        .on_press(move |s: &mut State| {
            s.selected = Some(id);
        })
        .on_double_press(move |s: &mut State, tx: &mut rune::Tx| {
            s.selected = Some(id);
            s.reveal_in_browser(id, tx);
        })
        .on_secondary_press(move |s: &mut State, press: rune::PointerPress, tx: &mut rune::Tx| {
            s.selected = Some(id);
            actions::open_menu(s, MenuTarget::Node(id), press, tx);
        });
    if !selected {
        r = r.hover(P.panel_hi.alpha(0.72));
    }
    r = r.child(el().absolute(0.0, 0.0).w(3.0).h(ROW_H).fill(if selected { P.accent } else { P.accent.alpha(0.0) }));

    let rank_color = if rank == 1 { P.amber } else if rank <= 3 { P.text_soft } else { P.muted };
    let ext = crate::format::extension_of(&node.name);
    let sub = if ext.is_empty() {
        format!("{} file · {}", cat.label(), path)
    } else {
        format!("{} file · {}", cat.label(), ext.to_ascii_uppercase())
    };

    r.child(row().w(34.0).justify_end().child(text(format!("#{rank}")).font(TextStyle::new(11.5, 650.0).features("'tnum' 1")).color(rank_color)))
        .child(
            el().size(32.0, 32.0)
                .radius(9.0)
                .fill(color.alpha(0.14))
                .border(1.0, color.alpha(0.25))
                .center()
                .child(glyph(&ICON_FILES, 16.0, color.mix(P.text, 0.10))),
        )
        .child(
            col().grow(1.0).shrink().min_w(0.0).gap(3.0)
                .child(text(node.name.to_string()).font(TextStyle::new(13.2, if selected { 640.0 } else { 560.0 })).color(if selected { P.text } else { P.text_soft }).truncate().w_full())
                .child(
                    row().gap(6.0).items_center().w_full().clip_x()
                        .child(text(sub).font(TextStyle::new(10.8, 520.0)).color(color.mix(P.text, 0.18)).truncate())
                        .child(glyph(&ICON_CHART_DOT, 3.0, P.faint))
                        .child(text(path).font(TextStyle::new(10.8, 450.0)).color(P.muted).truncate().grow(1.0).shrink().min_w(0.0)),
                ),
        )
        .child(el().w(BAR_W).h(6.0).radius(3.0).fill(P.inset).child(el().w_frac(frac.clamp(0.0, 1.0)).h(6.0).radius(3.0).fill(color.mix(P.panel, 0.08))))
        .child(row().w(PCT_W).justify_end().child(text(format_pct(size, scope_size)).font(TextStyle::new(12.0, 500.0).features("'tnum' 1")).color(P.muted)))
        .child(row().w(SIZE_W).justify_end().child(text(human_bytes(size)).font(TextStyle::new(13.0, if selected { 680.0 } else { 560.0 }).features("'tnum' 1")).color(if selected { P.accent } else { P.text_soft })))
}

static ICON_CHART_DOT: rune::Icon = rune::Icon {
    name: "mft-dot",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="5" fill="currentColor"/>"#,
};

fn parent_location(result: &crate::scanner::ScanResult, id: u32) -> String {
    let chain = result.ancestor_chain(id);
    let parts: Vec<&str> = chain
        .iter()
        .take(chain.len().saturating_sub(1))
        .map(|&nid| &*result.nodes[nid as usize].name)
        .collect();
    if parts.is_empty() {
        String::from("\\")
    } else {
        parts.join("\\")
    }
}