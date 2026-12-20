//! WizTree-style storage tree: a squarified, recursively nested treemap.
//!
//! Layout runs in a fixed 1400×671 reference space and every cell is placed with fractional
//! absolute coordinates, so resizing the window stretches the map without re-running layout.
//! Directories reserve a header band and recurse into their children; tiny siblings collapse into
//! a "+N more" tile. At most a few hundred DOM cells are emitted, keeping commits cheap.

use rune::{Color, El, TextStyle, col, el, row, text};

use super::State;
use super::actions::{self, MenuTarget};
use super::theme::{ICON_FOLDER, P, category_color, dir_color};
use super::widgets::glyph;
use crate::format::{classify_file, format_count, human_bytes, human_bytes_short};
use crate::scanner::{Metric, ScanResult};

const REF_W: f32 = 1400.0;
const REF_H: f32 = 671.0;
const MAX_CELLS: usize = 380;
const MAX_DEPTH: usize = 4;
const TOP_MIN_AREA: f64 = 1_450.0;
const NESTED_MIN_AREA: f64 = 1_000.0;
const MORE_MIN_AREA: f64 = 420.0;
const HEADER_H: f32 = 25.0;
const RECURSE_MIN_W: f32 = 128.0;
const RECURSE_MIN_H: f32 = 82.0;
const RECURSE_MIN_AREA: f64 = 11_000.0;

#[derive(Clone, Copy, Debug)]
struct Rect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Rect {
    fn area(self) -> f64 {
        (self.w.max(0.0) * self.h.max(0.0)) as f64
    }

    fn inset(self, dx: f32, dy: f32) -> Rect {
        Rect {
            x: self.x + dx,
            y: self.y + dy,
            w: (self.w - dx * 2.0).max(0.0),
            h: (self.h - dy * 2.0).max(0.0),
        }
    }
}

#[derive(Clone, Debug)]
enum CellKind {
    Node { id: u32, container: bool },
    More { parent: u32, count: usize, bytes: u64 },
}

#[derive(Clone, Debug)]
struct Cell {
    kind: CellKind,
    rect: Rect,
    depth: usize,
    fill: Color,
    border: Color,
}

#[derive(Clone, Copy)]
struct Item {
    id: Option<u32>,
    value: u64,
    area: f64,
    /// How many original nodes this item represents (1 for a normal node, N for a more-tile).
    count: usize,
}

pub(crate) fn view(s: &State) -> El {
    let Some(result) = s.result.clone() else {
        return el().w_full().h_full();
    };
    let current = s.current;
    let node = &result.nodes[current as usize];
    if node.child_count == 0 {
        return empty_treemap(&node.name);
    }
    let children = treemap_children(s, &result, current);
    if children.is_empty() || children.iter().all(|&id| result.size(id, s.metric) == 0) {
        return empty_treemap(&node.name);
    }

    let root_rect = Rect {
        x: 6.0,
        y: 6.0,
        w: REF_W - 12.0,
        h: REF_H - 12.0,
    };
    let mut cells: Vec<Cell> = Vec::with_capacity(256);
    emit_level(s, &result, &children, root_rect, 0, 3.2, current, &mut cells);

    let mut map = el().key("treemap").w_full().h_full();
    for (i, cell) in cells.iter().enumerate() {
        map = map.child(render_cell(s, &result, cell, i));
    }
    map
}

/// Children of `id` ordered largest-first for the active metric (independent of Browser's sort).
fn treemap_children(s: &State, result: &ScanResult, id: u32) -> Vec<u32> {
    let mut ids = result.children_of(id).to_vec();
    let metric = s.metric;
    ids.sort_unstable_by(|&a, &b| {
        let (na, nb) = (&result.nodes[a as usize], &result.nodes[b as usize]);
        nb.size(metric)
            .cmp(&na.size(metric))
            .then_with(|| nb.allocated.cmp(&na.allocated))
            .then_with(|| super::cmp_names(&na.name, &nb.name))
    });
    ids
}

fn emit_level(
    s: &State,
    result: &ScanResult,
    children: &[u32],
    rect: Rect,
    depth: usize,
    gap: f32,
    parent_id: u32,
    cells: &mut Vec<Cell>,
) {
    if rect.w < 8.0 || rect.h < 8.0 || cells.len() >= MAX_CELLS {
        return;
    }
    let metric: Metric = s.metric;
    let total: u64 = children.iter().map(|&id| result.size(id, metric)).sum();
    if total == 0 {
        return;
    }
    let total_area = rect.area();
    let min_area = if depth == 0 { TOP_MIN_AREA } else { NESTED_MIN_AREA };

    let mut items: Vec<Item> = Vec::with_capacity(children.len().min(128));
    let mut tail_count = 0usize;
    let mut tail_value = 0u64;
    let mut hit_tail = false;
    for &id in children {
        let value = result.size(id, metric);
        let area = value as f64 / total as f64 * total_area;
        if !hit_tail && area >= min_area && cells.len() + items.len() + 2 < MAX_CELLS {
            items.push(Item {
                id: Some(id),
                value,
                area,
                count: 1,
            });
        } else {
            hit_tail = true;
            tail_count += 1;
            tail_value = tail_value.saturating_add(value);
        }
    }
    if tail_count > 0 {
        let tail_area = tail_value as f64 / total as f64 * total_area;
        if items.is_empty() || tail_area >= MORE_MIN_AREA {
            // Recompute areas so included items plus the tail tile fill the whole rectangle.
            let included_value: u64 = items.iter().map(|i| i.value).sum();
            let denom = included_value.saturating_add(tail_value).max(1);
            for it in &mut items {
                it.area = it.value as f64 / denom as f64 * total_area;
            }
            let last_area = if included_value == 0 {
                total_area
            } else {
                (total_area - items.iter().map(|i| i.area).sum::<f64>()).max(0.0)
            };
            items.push(Item {
                id: None,
                value: tail_value,
                area: last_area,
                count: tail_count,
            });
        }
    }
    if items.is_empty() {
        return;
    }
    // Normalize rounding drift so the row packer always fills the rectangle exactly.
    let sum: f64 = items.iter().map(|i| i.area).sum();
    if sum <= 0.0 {
        return;
    }
    let scale = total_area / sum;
    for it in &mut items {
        it.area *= scale;
    }

    let mut placed: Vec<(Item, Rect)> = Vec::with_capacity(items.len());
    squarify(&items, rect, &mut placed);

    for (item, raw_rect) in placed {
        let cell_rect = raw_rect.inset(gap * 0.5, gap * 0.5);
        if cell_rect.w < 2.0 || cell_rect.h < 2.0 {
            continue;
        }
        let Some(id) = item.id else {
            cells.push(Cell {
                kind: CellKind::More {
                    parent: parent_id,
                    count: item.count,
                    bytes: item.value,
                },
                rect: cell_rect,
                depth,
                fill: P.panel_hi.mix(P.inset, 0.20),
                border: P.border_strong.alpha(0.7),
            });
            continue;
        };
        let node = &result.nodes[id as usize];
        let base = node_color(result, id, depth);
        let is_dir = node.is_dir;
        let can_recurse = is_dir
            && depth < MAX_DEPTH
            && node.child_count > 0
            && cell_rect.w >= RECURSE_MIN_W
            && cell_rect.h >= RECURSE_MIN_H
            && cell_rect.area() >= RECURSE_MIN_AREA
            && cells.len() + 2 < MAX_CELLS;
        if can_recurse {
            let fill = base.mix(P.bg_top, if depth == 0 { 0.79 } else { 0.81 });
            cells.push(Cell {
                kind: CellKind::Node { id, container: true },
                rect: cell_rect,
                depth,
                fill,
                border: P.bg_top.alpha(0.85),
            });
            let kids = treemap_children(s, result, id);
            let header = if depth == 0 { HEADER_H } else { 22.0 };
            let pad_x = 3.0;
            let pad_bottom = 3.0;
            let inner = Rect {
                x: cell_rect.x + pad_x,
                y: cell_rect.y + header,
                w: (cell_rect.w - pad_x * 2.0).max(0.0),
                h: (cell_rect.h - header - pad_bottom).max(0.0),
            };
            // Descendants paint above the container cell, so emit them after pushing it.
            if inner.w >= 14.0 && inner.h >= 12.0 {
                emit_level(s, result, &kids, inner, depth + 1, 2.2, id, cells);
            }
        } else {
            let fill = if is_dir { base.mix(P.bg_top, 0.73) } else { base.mix(P.bg_top, 0.76) };
            cells.push(Cell {
                kind: CellKind::Node { id, container: false },
                rect: cell_rect,
                depth,
                fill,
                border: P.bg_top.alpha(0.75),
            });
        }
    }
}

fn node_color(result: &ScanResult, id: u32, depth: usize) -> Color {
    let node = &result.nodes[id as usize];
    if node.is_dir {
        let salt = (id as usize).wrapping_mul(2654435761) ^ (node.parent as usize) ^ (depth * 131);
        dir_color(&node.name, salt)
    } else {
        category_color(classify_file(&node.name).palette_index())
    }
}

/// Squarified treemap packing (Bruls, Huizing, van Wijk). `items` areas sum to `rect.area()`.
fn squarify(items: &[Item], mut rect: Rect, out: &mut Vec<(Item, Rect)>) {
    let mut start = 0usize;
    let mut guard = 0usize;
    while start < items.len() && rect.w > 0.01 && rect.h > 0.01 && guard < 4096 {
        guard += 1;
        let side = rect.w.min(rect.h) as f64;
        let mut end = start + 1;
        let mut best = worst_ratio(&items[start..end], side);
        while end < items.len() {
            let candidate = worst_ratio(&items[start..=end], side);
            if candidate > best * 1.0001 {
                break;
            }
            best = candidate;
            end += 1;
        }
        let row = &items[start..end];
        let row_area: f64 = row.iter().map(|i| i.area).sum();
        if row_area <= 0.0 {
            start = end;
            continue;
        }
        let horizontal_strip = rect.w >= rect.h;
        let thickness = (row_area / side) as f32;
        if horizontal_strip {
            // Vertical strip on the left, spanning the full height (the short side).
            let strip_w = thickness.min(rect.w);
            let scale = if row_area > 0.0 { rect.h as f64 / row_area } else { 0.0 };
            let mut y = rect.y;
            for (k, item) in row.iter().enumerate() {
                let mut h = (item.area * scale) as f32;
                if k + 1 == row.len() {
                    h = (rect.y + rect.h - y).max(0.0);
                }
                out.push((*item, Rect { x: rect.x, y, w: strip_w, h }));
                y += h;
            }
            rect.x += strip_w;
            rect.w = (rect.w - strip_w).max(0.0);
        } else {
            // Horizontal strip on the top, spanning the full width (the short side).
            let strip_h = thickness.min(rect.h);
            let scale = if row_area > 0.0 { rect.w as f64 / row_area } else { 0.0 };
            let mut x = rect.x;
            for (k, item) in row.iter().enumerate() {
                let mut w = (item.area * scale) as f32;
                if k + 1 == row.len() {
                    w = (rect.x + rect.w - x).max(0.0);
                }
                out.push((*item, Rect { x, y: rect.y, w, h: strip_h }));
                x += w;
            }
            rect.y += strip_h;
            rect.h = (rect.h - strip_h).max(0.0);
        }
        start = end;
    }
}

fn worst_ratio(row: &[Item], side: f64) -> f64 {
    let mut sum = 0.0f64;
    let mut max = f64::MIN;
    let mut min = f64::MAX;
    for it in row {
        sum += it.area;
        max = max.max(it.area);
        min = min.min(it.area);
    }
    if sum <= 0.0 || min <= 0.0 || side <= 0.0 {
        return f64::MAX;
    }
    let s2 = sum * sum;
    let w2 = side * side;
    (w2 * max / s2).max(s2 / (w2 * min))
}

fn render_cell(s: &State, result: &ScanResult, cell: &Cell, seq: usize) -> El {
    let r = cell.rect;
    let left = r.x / REF_W;
    let top = r.y / REF_H;
    let wf = r.w / REF_W;
    let hf = r.h / REF_H;
    let selected = match &cell.kind {
        CellKind::Node { id, .. } => s.selected == Some(*id),
        CellKind::More { .. } => false,
    };
    let mut frame = el()
        .absolute_frac(left, top)
        .w_frac(wf)
        .h_frac(hf)
        .fill(cell.fill)
        // Constant width: toggling 1px/2px on selection shifted every tile's contents on click.
        .border(1.0, if selected { Color::WHITE } else { cell.border })
        .radius(if cell.depth == 0 { 4.0 } else { 2.5 })
        .clip_rounded(if cell.depth == 0 { 4.0 } else { 2.5 });

    match &cell.kind {
        CellKind::Node { id, container } => {
            let id = *id;
            let node = &result.nodes[id as usize];
            let size = node.size(s.metric);
            let name = node.name.to_string();
            let label = format!(
                "{} {} {}",
                if node.is_dir { "Folder" } else { "File" },
                name,
                human_bytes(size)
            );
            if *container {
                // A container tile holds separate child tiles painted above it. Keep the frame
                // itself non-interactive so crossing the gaps between children never highlights
                // or selects the outer folder; only its header strip is a control. Single click
                // drills into the folder so its children fill the map.
                frame = frame.key(format!("tm-{id}"));
                let header_h = if cell.depth == 0 { HEADER_H } else { 22.0 };
                let font_size = if cell.depth == 0 { 12.0 } else { 11.0 };
                let band = row()
                    .key(format!("tm-head-{id}"))
                    .absolute(0.0, 0.0)
                    .w_full()
                    .h(header_h)
                    .px(if cell.depth == 0 { 7.0 } else { 5.0 })
                    .gap(5.0)
                    .items_center()
                    .fill(P.bg_top.alpha(0.24))
                    .role("button")
                    .focusable(true)
                    .label(label)
                    .hover(Color::WHITE.alpha(0.10))
                    .press(Color::WHITE.alpha(0.16))
                    .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                        if s.nav_backswing() {
                            return;
                        }
                        s.navigate(id, tx);
                    })
                    .on_secondary_press(move |s: &mut State, press: rune::PointerPress, tx: &mut rune::Tx| {
                        s.selected = Some(id);
                        actions::open_menu(s, MenuTarget::Node(id), press, tx);
                    })
                    .child(glyph(&ICON_FOLDER, if cell.depth == 0 { 12.0 } else { 10.5 }, Color::WHITE.alpha(0.82)))
                    .child(
                        text(name)
                            .font(TextStyle::new(font_size, 660.0))
                            .color(Color::WHITE.alpha(0.95))
                            .truncate()
                            .grow(1.0)
                            .shrink()
                            .min_w(0.0),
                    )
                    .child(
                        text(human_bytes_short(size))
                            .font(TextStyle::new(font_size - 1.0, 560.0).features("'tnum' 1"))
                            .color(Color::WHITE.alpha(0.72)),
                    );
                frame = frame.child(band);
            } else {
                let is_dir = node.is_dir;
                frame = frame
                    .key(format!("tm-{id}"))
                    .role("button")
                    .focusable(true)
                    .label(label)
                    .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                        // Swallow the trailing click of a double-click that opened a folder and
                        // landed on whatever tile now sits under the pointer.
                        if s.nav_backswing() {
                            return;
                        }
                        if is_dir {
                            // Folders open on a single click, like Browser rows.
                            s.navigate(id, tx);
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
                    frame = frame.hover(Color::WHITE.alpha(0.06)).hover_border(Color::WHITE.alpha(0.72));
                }
                frame = frame.child(leaf_content(&node.name, node.is_dir, size, r.w, r.h));
            }
        }
        CellKind::More { parent, count, bytes } => {
            let parent = *parent;
            let count = *count;
            let bytes = *bytes;
            frame = frame
                .key(format!("tm-more-{parent}-{}-{seq}", cell.depth))
                .role("button")
                .focusable(true)
                .label(format!("{count} more items, {}", human_bytes(bytes)))
                .hover(Color::WHITE.alpha(0.05))
                .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                    if s.nav_backswing() {
                        return;
                    }
                    if s.current != parent {
                        s.navigate(parent, tx);
                    }
                })
                .on_secondary_press(move |s: &mut State, press: rune::PointerPress, tx: &mut rune::Tx| {
                    actions::open_menu(s, MenuTarget::More(parent), press, tx);
                });
            if r.w >= 58.0 && r.h >= 28.0 {
                let size_text = if r.h >= 44.0 { human_bytes_short(bytes) } else { String::new() };
                frame = frame.child(
                    col()
                        .w_full()
                        .h_full()
                        .padding(6.0)
                        .gap(1.0)
                        .justify_center()
                        .child(
                            text(format!("+{} more", format_count(count as u64)))
                                .font(TextStyle::new(11.0, 600.0))
                                .color(P.text_soft)
                                .truncate()
                                .w_full(),
                        )
                        .child(
                            text(size_text)
                                .font(TextStyle::new(10.0, 550.0).features("'tnum' 1"))
                                .color(P.muted)
                                .truncate()
                                .w_full(),
                        ),
                );
            }
        }
    }
    frame
}

fn leaf_content(name: &str, is_dir: bool, size: u64, w: f32, h: f32) -> El {
    if w < 50.0 || h < 27.0 {
        return el().size(0.0, 0.0);
    }
    let show_size = h >= 44.0 && w >= 58.0;
    let pad = if w < 80.0 { 4.0 } else { 6.0 };
    let cat_icon = if is_dir { Some(&ICON_FOLDER) } else { None };
    let name_font = if w < 86.0 { 10.5 } else { 11.5 };
    let mut name_row = row().w_full().gap(4.0).items_center();
    if let Some(ic) = cat_icon {
        name_row = name_row.child(glyph(ic, 10.5, Color::WHITE.alpha(0.80)));
    }
    name_row = name_row.child(
        text(name.to_string())
            .font(TextStyle::new(name_font, 630.0))
            .color(Color::WHITE.alpha(0.95))
            .truncate()
            .grow(1.0)
            .shrink()
            .min_w(0.0),
    );
    let mut content = col()
        .w_full()
        .h_full()
        .padding(pad)
        .gap(1.0)
        .justify_start()
        .clip_rounded(2.0)
        .child(name_row);
    if show_size {
        content = content.child(
            text(human_bytes_short(size))
                .font(TextStyle::new(10.0, 560.0).features("'tnum' 1"))
                .color(Color::WHITE.alpha(0.72))
                .truncate()
                .w_full(),
        );
    }
    content
}

fn empty_treemap(folder: &str) -> El {
    col()
        .w_full()
        .h_full()
        .center()
        .gap(8.0)
        .child(el().size(46.0, 46.0).radius(13.0).fill(P.inset).center().child(glyph(&ICON_FOLDER, 22.0, P.muted)))
        .child(text(format!("{folder} has nothing to map")).font(TextStyle::new(15.0, 620.0)).color(P.text))
        .child(text("Empty folders and zero-byte files have no area.").font(TextStyle::new(12.0, 450.0)).color(P.muted))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(area: f64) -> Item {
        Item {
            id: Some(1),
            value: area as u64,
            area,
            count: 1,
        }
    }

    #[test]
    fn squarify_fills_rect_without_overlap() {
        let rect = Rect { x: 0.0, y: 0.0, w: 1000.0, h: 600.0 };
        let total = rect.area();
        let values = [500.0, 250.0, 130.0, 70.0, 30.0, 20.0];
        let sum: f64 = values.iter().sum();
        let items: Vec<Item> = values.iter().map(|v| item(v / sum * total)).collect();
        let mut out = Vec::new();
        squarify(&items, rect, &mut out);
        assert_eq!(out.len(), items.len());
        let placed_area: f64 = out.iter().map(|(_, r)| (r.w * r.h) as f64).sum();
        assert!((placed_area - total).abs() / total < 0.001, "area {placed_area} vs {total}");
        for (_, r) in &out {
            assert!(r.x >= -0.01 && r.y >= -0.01, "{r:?}");
            assert!(r.x + r.w <= 1000.01 && r.y + r.h <= 600.01, "{r:?}");
            assert!(r.w > 0.0 && r.h > 0.0, "{r:?}");
        }
        // Pairwise overlap check.
        for i in 0..out.len() {
            for j in i + 1..out.len() {
                let a = out[i].1;
                let b = out[j].1;
                let ox = (a.x + a.w).min(b.x + b.w) - a.x.max(b.x);
                let oy = (a.y + a.h).min(b.y + b.h) - a.y.max(b.y);
                let overlap = ox.max(0.0) * oy.max(0.0);
                assert!(overlap < 2.0, "overlap {overlap} between {:?} and {:?}", a, b);
            }
        }
    }
}