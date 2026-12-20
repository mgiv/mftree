//! Visual language for MFTree: deep marine surfaces, mint accent, warm category colours.

use std::sync::LazyLock;

use rune::{Color, Icon, TextStyle};

#[derive(Clone, Copy)]
pub struct Palette {
    pub bg_top: Color,
    pub bg_bottom: Color,
    pub panel: Color,
    pub panel_alt: Color,
    pub panel_hi: Color,
    pub inset: Color,
    pub border: Color,
    pub border_strong: Color,
    pub text: Color,
    pub text_soft: Color,
    pub muted: Color,
    pub faint: Color,
    pub accent: Color,
    pub accent_deep: Color,
    pub accent_ink: Color,
    pub blue: Color,
    pub violet: Color,
    pub amber: Color,
    pub rose: Color,
    pub green: Color,
    pub orange: Color,
    pub red: Color,
    pub cyan: Color,
    pub fuchsia: Color,
    pub lime: Color,
    pub indigo: Color,
    pub slate: Color,
}

pub static P: LazyLock<Palette> = LazyLock::new(|| Palette {
    bg_top: Color::srgb(0x0B111B),
    bg_bottom: Color::srgb(0x070A11),
    panel: Color::srgb(0x0F1622),
    panel_alt: Color::srgb(0x131C2A),
    panel_hi: Color::srgb(0x1A2638),
    inset: Color::srgb(0x0B111B),
    border: Color::srgb(0x1C293B),
    border_strong: Color::srgb(0x2B3E58),
    text: Color::srgb(0xEDF3FB),
    text_soft: Color::srgb(0xA9B7CB),
    muted: Color::srgb(0x76869D),
    faint: Color::srgb(0x4D5D73),
    accent: Color::srgb(0x5EEAD4),
    accent_deep: Color::srgb(0x2DD4BF),
    accent_ink: Color::srgb(0x052A27),
    blue: Color::srgb(0x60A5FA),
    violet: Color::srgb(0xA78BFA),
    amber: Color::srgb(0xFBBF24),
    rose: Color::srgb(0xFB7185),
    green: Color::srgb(0x4ADE80),
    orange: Color::srgb(0xFB923C),
    red: Color::srgb(0xF87171),
    cyan: Color::srgb(0x22D3EE),
    fuchsia: Color::srgb(0xE879F9),
    lime: Color::srgb(0xA3E635),
    indigo: Color::srgb(0x818CF8),
    slate: Color::srgb(0x94A3B8),
});

/// Number of fill slots in the treemap / category palette.
pub const TILE_PALETTE_LEN: usize = 12;

/// Treemap fill for a palette slot. File-category colours use the same order as
/// `FileCategory::palette_index`.
pub fn tile_color(slot: usize) -> Color {
    let slots = [
        P.accent_deep, // Folder
        P.rose,        // Video
        P.cyan,        // Image
        P.fuchsia,     // Audio
        P.amber,       // Archive
        P.green,       // Code
        P.blue,        // Document
        P.violet,      // Executable
        P.orange,      // Database
        P.lime,        // Font
        P.indigo,      // Disk image
        P.slate,       // Other
    ];
    slots[slot % slots.len()]
}

/// RGB values matching `tile_color`, used to score colour contrast between neighbours.
const TILE_RGB: [(f32, f32, f32); TILE_PALETTE_LEN] = [
    (45.0, 212.0, 191.0),  // accent_deep
    (251.0, 113.0, 133.0), // rose
    (34.0, 211.0, 238.0),  // cyan
    (232.0, 121.0, 249.0), // fuchsia
    (251.0, 191.0, 36.0),  // amber
    (74.0, 222.0, 128.0),  // green
    (96.0, 165.0, 250.0),  // blue
    (167.0, 139.0, 250.0), // violet
    (251.0, 146.0, 60.0),  // orange
    (163.0, 230.0, 53.0),  // lime
    (129.0, 140.0, 248.0), // indigo
    (148.0, 163.0, 184.0), // slate
];

/// Perceptual-ish RGB distance between two palette slots.
pub fn tile_contrast(a: usize, b: usize) -> f32 {
    let (ar, ag, ab) = TILE_RGB[a % TILE_PALETTE_LEN];
    let (br, bg, bb) = TILE_RGB[b % TILE_PALETTE_LEN];
    ((ar - br).powi(2) + (ag - bg).powi(2) + (ab - bb).powi(2)).sqrt()
}

/// Directory slots in their historical hash order.
const DIR_SLOTS: [usize; 9] = [0, 6, 7, 4, 1, 5, 2, 8, 10];

fn dir_hash(name: &str, salt: usize) -> usize {
    let mut h = salt as u64 ^ 0x9E37_79B9_7F4A_7C15;
    for b in name.as_bytes() {
        h = (h ^ *b as u64).wrapping_mul(0x100_0000_01B3);
    }
    h ^= h >> 29;
    h as usize
}

/// Preferred palette slot for a directory (hashed from its name and sibling index).
pub fn dir_slot(name: &str, salt: usize) -> usize {
    DIR_SLOTS[dir_hash(name, salt) % DIR_SLOTS.len()]
}

/// Stable colour for a directory (hashed from its name and sibling index).
pub fn dir_color(name: &str, salt: usize) -> Color {
    tile_color(dir_slot(name, salt))
}

/// Colour for a file category slot (matches `FileCategory::palette_index`).
pub fn category_color(index: usize) -> Color {
    tile_color(index)
}

pub fn tabular(size: f32, weight: f32) -> TextStyle {
    TextStyle::new(size, weight).features("'tnum' 1")
}

// --- Custom line icons (16-unit viewBox, currentColor strokes) -----------------------------------

pub static ICON_REFRESH: Icon = Icon {
    name: "mft-refresh",
    view: 16.0,
    body: r#"<path d="M13 8a5 5 0 1 1-1.5-3.55M13 2.8v2.9h-2.9" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static ICON_UP: Icon = Icon {
    name: "mft-up",
    view: 16.0,
    body: r#"<path d="M8 12.5V3.8M4.2 7.4 8 3.6l3.8 3.8" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static ICON_TREEMAP: Icon = Icon {
    name: "mft-treemap",
    view: 16.0,
    body: r#"<rect x="2" y="2.5" width="12" height="11" rx="1.6" fill="none" stroke="currentColor" stroke-width="1.4"/><path d="M7 2.5v11M7 7.2h7" fill="none" stroke="currentColor" stroke-width="1.4"/>"#,
};

pub static ICON_BROWSER: Icon = Icon {
    name: "mft-browser",
    view: 16.0,
    body: r#"<path d="M2.5 4.2h11M2.5 8h11M2.5 11.8h7.5" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>"#,
};

pub static ICON_TREE: Icon = Icon {
    name: "mft-tree",
    view: 16.0,
    body: r#"<path d="M3.2 3.2h3.2v2.6H3.2zM8.8 6.7h4v2.6h-4zM8.8 2h4v2.6h-4zM8.8 11.4h4v2.6h-4zM4.8 4.5v8.2h4M6.4 5.8h2.4" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static ICON_FILES: Icon = Icon {
    name: "mft-files",
    view: 16.0,
    body: r#"<path d="M4 2.2h5.2L12.8 6v7.8H4zM9.2 2.2V6h3.6" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/>"#,
};

pub static ICON_DRIVE: Icon = Icon {
    name: "mft-drive",
    view: 16.0,
    body: r#"<rect x="2" y="3.2" width="12" height="9.6" rx="2" fill="none" stroke="currentColor" stroke-width="1.4"/><path d="M2.4 9.4h11.2" stroke="currentColor" stroke-width="1.3"/><circle cx="11.2" cy="10.7" r=".8" fill="currentColor"/>"#,
};

pub static ICON_SHIELD: Icon = Icon {
    name: "mft-shield",
    view: 16.0,
    body: r#"<path d="M8 1.8 13 3.8v3.9c0 3-2 5.5-5 6.6-3-1.1-5-3.6-5-6.6V3.8z" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/><path d="m5.8 8 1.6 1.6 2.9-3" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static ICON_FOLDER: Icon = Icon {
    name: "mft-folder",
    view: 16.0,
    body: r#"<path d="M1.8 4.4c0-.8.6-1.4 1.4-1.4h3l1.5 1.6h5.1c.8 0 1.4.6 1.4 1.4v5.6c0 .8-.6 1.4-1.4 1.4H3.2c-.8 0-1.4-.6-1.4-1.4z" fill="currentColor"/>"#,
};

pub static ICON_FOLDER_OPEN: Icon = Icon {
    name: "mft-folder-open",
    view: 16.0,
    body: r#"<path d="M1.8 4.4c0-.8.6-1.4 1.4-1.4h3l1.5 1.6h5.1c.8 0 1.4.6 1.4 1.4v.8H2.9c-.5 0-.9.2-1.1.6zM2.9 7.8h11.6l-1.3 5.2c-.1.5-.6.8-1.1.8H3.2c-.5 0-.9-.3-1.1-.8L.9 8.4c-.1-.4.2-.6.6-.6z" fill="currentColor"/>"#,
};

pub static ICON_CHEVRON: Icon = Icon {
    name: "mft-chevron",
    view: 16.0,
    body: r#"<path d="m6 4 4 4-4 4" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static ICON_CHEVRON_DOWN: Icon = Icon {
    name: "mft-chevron-down",
    view: 16.0,
    body: r#"<path d="m4 6 4 4 4-4" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static ICON_SEARCH: Icon = Icon {
    name: "mft-search",
    view: 16.0,
    body: r#"<circle cx="7" cy="7" r="4.3" fill="none" stroke="currentColor" stroke-width="1.5"/><path d="m10.3 10.3 3.3 3.3" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>"#,
};

pub static ICON_CLOSE: Icon = Icon {
    name: "mft-close",
    view: 16.0,
    body: r#"<path d="m4.2 4.2 7.6 7.6M11.8 4.2l-7.6 7.6" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>"#,
};

pub static ICON_ARROW_LEFT: Icon = Icon {
    name: "mft-arrow-left",
    view: 16.0,
    body: r#"<path d="M12.5 8h-9M7.4 3.9 3.3 8l4.1 4.1" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static ICON_BOLT: Icon = Icon {
    name: "mft-bolt",
    view: 16.0,
    body: r#"<path d="M8.9 1.8 3.4 9h4l-.7 5.2L12.6 7h-4z" fill="currentColor"/>"#,
};