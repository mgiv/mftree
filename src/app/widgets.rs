//! Small shared building blocks for the Rune views.

use rune::{Color, El, Icon, TextStyle, col, el, icon, row, text};

use super::State;
use super::theme::{ICON_CHEVRON, ICON_CHEVRON_DOWN, ICON_FOLDER, ICON_FOLDER_OPEN, P, category_color, dir_color};
use crate::format::{classify_file, human_bytes};

pub(crate) fn txt(label: impl Into<String>, size: f32, weight: f32, color: Color) -> El {
    text(label.into()).font(TextStyle::new(size, weight)).color(color)
}

pub(crate) fn num(label: impl Into<String>, size: f32, weight: f32, color: Color) -> El {
    text(label.into()).font(TextStyle::new(size, weight).features("'tnum' 1")).color(color)
}

pub(crate) fn glyph(icon_def: &'static Icon, size: f32, color: Color) -> El {
    icon(icon_def, size).color(color)
}

pub(crate) fn hairline_v(height: f32) -> El {
    el().w(1.0).h(height).fill(P.border)
}

pub(crate) fn hairline_h() -> El {
    el().w_full().h(1.0).fill(P.border)
}

/// Rounded pill label (engine badge, category tag, ...).
pub(crate) fn badge(label: impl Into<String>, fg: Color, bg: Color) -> El {
    el()
        .h(24.0)
        .px(9.0)
        .radius(12.0)
        .center_y()
        .fill(bg)
        .child(txt(label, 11.0, 600.0, fg))
}

/// Compact metric / logical segmented switch.
pub(crate) fn metric_switch(active_logical: bool) -> El {
    let mut seg = row().h(38.0).padding(3.0).gap(2.0).radius(10.0).fill(P.inset).border(1.0, P.border);
    for (label, is_logical) in [("Allocated", false), ("Logical", true)] {
        let active = active_logical == is_logical;
        let mut b = el()
            .h_full()
            .px(11.0)
            .radius(7.0)
            .center()
            .role("button")
            .focusable(true)
            .label(format!("Size mode: {label}"))
            .child(txt(label, 12.0, 600.0, if active { P.text } else { P.muted }));
        if active {
            b = b.fill(P.panel_hi).border(1.0, P.border_strong);
        } else {
            b = b.hover(P.panel_alt).press(P.panel_alt).on_press(move |s: &mut State| {
                let want_logical = is_logical;
                if (s.metric == crate::scanner::Metric::Logical) != want_logical {
                    s.swap_metric();
                }
            });
        }
        seg = seg.child(b);
    }
    seg
}

/// Primary or secondary button with optional leading glyph.
pub(crate) fn action_button(
    key: &str,
    label: &str,
    icon_def: Option<&'static Icon>,
    primary: bool,
    enabled: bool,
    on_press: impl Fn(&mut State, &mut rune::Tx) + 'static,
) -> El {
    let fg = if primary { P.accent_ink } else if enabled { P.text } else { P.faint };
    let bg = if primary { P.accent } else { P.panel_alt };
    let mut b = el()
        .key(key.to_string())
        .h(36.0)
        .px(13.0)
        .gap(7.0)
        .radius(9.0)
        .center_y()
        .role("button")
        .label(label.to_string())
        .focusable(enabled)
        .fill(bg)
        .border(1.0, if primary { P.accent } else { P.border })
        .child(txt(label, 12.5, 650.0, fg));
    if let Some(def) = icon_def {
        b = b.child(glyph(def, 14.0, fg));
    }
    if enabled {
        let hover = if primary { P.accent.mix(Color::WHITE, 0.16) } else { P.panel_hi };
        let press = if primary { P.accent_deep } else { P.panel_hi };
        b = b
            .hover(hover)
            .press(press)
            .on_press(move |s: &mut State, tx: &mut rune::Tx| on_press(s, tx));
    }
    b
}

/// Small square icon control (back, up, clear).
pub(crate) fn icon_button(
    key: &str,
    icon_def: &'static Icon,
    label: &str,
    enabled: bool,
    on_press: impl Fn(&mut State, &mut rune::Tx) + 'static,
) -> El {
    let fg = if enabled { P.text_soft } else { P.faint };
    let mut b = el()
        .key(key.to_string())
        .size(36.0, 36.0)
        .radius(9.0)
        .center()
        .role("button")
        .label(label.to_string())
        .focusable(enabled)
        .fill(P.panel_alt)
        .border(1.0, P.border)
        .child(glyph(icon_def, 16.0, fg));
    if enabled {
        b = b.hover(P.panel_hi).hover_border(P.border_strong).press(P.inset).on_press(move |s: &mut State, tx: &mut rune::Tx| on_press(s, tx));
    }
    b
}

/// Folder/file leading glyph used in browser, tree and detail rows.
pub(crate) fn node_icon(is_dir: bool, name: &str, open: bool, salt: usize) -> El {
    if is_dir {
        let c = dir_color(name, salt).mix(P.text, 0.18);
        let glyph_def = if open { &ICON_FOLDER_OPEN } else { &ICON_FOLDER };
        el().size(22.0, 22.0).center().child(glyph(glyph_def, 18.0, c))
    } else {
        let cat = classify_file(name);
        let c = category_color(cat.palette_index());
        glyph(&ICON_FILE_DOC, 17.0, c)
    }
}

pub(crate) fn node_icon_wrap(is_dir: bool, name: &str, open: bool, salt: usize) -> El {
    el().size(24.0, 24.0).center().child(node_icon(is_dir, name, open, salt))
}

pub(crate) static ICON_FILE_DOC: Icon = Icon {
    name: "mft-file-doc",
    view: 16.0,
    body: r#"<path d="M4 1.8h5.3L12.8 5.4v8.8H4zM9.3 1.8v3.6h3.5" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/>"#,
};

/// Fixed-width percentage + size columns for dense rows.
pub(crate) fn size_readout(bytes: u64, pct: Option<&str>, strong: bool) -> El {
    let mut r = row().items_center().justify_end().gap(8.0);
    if let Some(p) = pct {
        r = r.child(row().w(50.0).justify_end().child(num(p.to_string(), 12.0, 500.0, P.muted)));
    }
    r.child(row().w(84.0).justify_end().child(
        num(human_bytes(bytes), 13.0, if strong { 650.0 } else { 550.0 }, if strong { P.text } else { P.text_soft }),
    ))
}

/// Chevron shown before expandable tree rows.
pub(crate) fn tree_chevron(expanded: bool, visible: bool, color: Color) -> El {
    if !visible {
        return el().size(18.0, 18.0);
    }
    el()
        .size(18.0, 18.0)
        .center()
        .child(glyph(if expanded { &ICON_CHEVRON_DOWN } else { &ICON_CHEVRON }, 13.0, color))
}

/// Build a simple wrapping row of chips (used in status notices).
pub(crate) fn stat_pair(label: &str, value: String, color: Color) -> El {
    col().gap(2.0).child(txt(label, 10.5, 600.0, P.muted)).child(num(value, 15.0, 600.0, color))
}