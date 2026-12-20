//! Human-readable formatting and coarse file-type classification shared by the CLI and UI.

/// Binary-unit size label (1 KB = 1024 B), trimmed for dense table rows.
pub fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if value >= 100.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// Compact size for treemap cells: 2.4G, 318M, 840K.
pub fn human_bytes_short(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "K", "M", "G", "T"];
    if bytes < 1024 {
        return format!("{bytes}B");
    }
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if value >= 100.0 {
        format!("{value:.0}{}", UNITS[unit])
    } else if value >= 10.0 {
        format!("{value:.1}{}", UNITS[unit])
    } else {
        format!("{value:.2}{}", UNITS[unit])
    }
}

/// Thousands-separated integer count.
pub fn format_count(n: u64) -> String {
    let raw = n.to_string();
    let mut out = String::with_capacity(raw.len() + raw.len() / 3);
    for (i, ch) in raw.chars().enumerate() {
        if i > 0 && (raw.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Share of a whole as a percentage, keeping a meaningful value for tiny slices.
pub fn format_pct(part: u64, total: u64) -> String {
    if total == 0 {
        return "0%".into();
    }
    let pct = part as f64 * 100.0 / total as f64;
    if pct > 0.0 && pct < 0.1 {
        "<0.1%".into()
    } else if pct >= 99.95 {
        "100%".into()
    } else {
        format!("{pct:.1}%")
    }
}

/// Elapsed scan time, from sub-millisecond to minutes.
pub fn format_elapsed(ms: f64) -> String {
    if ms < 1000.0 {
        format!("{ms:.0} ms")
    } else if ms < 60_000.0 {
        format!("{:.2} s", ms / 1000.0)
    } else {
        let secs = (ms / 1000.0).floor() as u64;
        format!("{}m {:02}s", secs / 60, secs % 60)
    }
}

/// Coarse file families used for treemap colours and badges.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FileCategory {
    Folder,
    Video,
    Image,
    Audio,
    Archive,
    Code,
    Document,
    Executable,
    Database,
    Font,
    DiskImage,
    Other,
}

impl FileCategory {
    /// Every category, in palette-index order.
    pub const ALL: [FileCategory; 12] = [
        FileCategory::Folder,
        FileCategory::Video,
        FileCategory::Image,
        FileCategory::Audio,
        FileCategory::Archive,
        FileCategory::Code,
        FileCategory::Document,
        FileCategory::Executable,
        FileCategory::Database,
        FileCategory::Font,
        FileCategory::DiskImage,
        FileCategory::Other,
    ];

    /// Stable lowercase identifier used in JSON and --category filters.
    pub fn slug(self) -> &'static str {
        match self {
            FileCategory::Folder => "folder",
            FileCategory::Video => "video",
            FileCategory::Image => "image",
            FileCategory::Audio => "audio",
            FileCategory::Archive => "archive",
            FileCategory::Code => "code",
            FileCategory::Document => "document",
            FileCategory::Executable => "executable",
            FileCategory::Database => "database",
            FileCategory::Font => "font",
            FileCategory::DiskImage => "disk_image",
            FileCategory::Other => "other",
        }
    }

    /// Parse a category slug or a few common aliases; case-insensitive.
    pub fn from_slug(input: &str) -> Option<FileCategory> {
        let slug = input.trim().to_ascii_lowercase();
        Some(match slug.as_str() {
            "folder" | "dir" | "directory" | "folders" => FileCategory::Folder,
            "video" | "videos" => FileCategory::Video,
            "image" | "images" | "picture" | "pictures" => FileCategory::Image,
            "audio" | "sound" | "music" => FileCategory::Audio,
            "archive" | "archives" | "zip" => FileCategory::Archive,
            "code" | "source" => FileCategory::Code,
            "document" | "documents" | "doc" | "docs" => FileCategory::Document,
            "executable" | "executables" | "app" | "exe" | "binary" => FileCategory::Executable,
            "database" | "databases" | "db" => FileCategory::Database,
            "font" | "fonts" => FileCategory::Font,
            "disk_image" | "disk-image" | "diskimage" | "iso" => FileCategory::DiskImage,
            "other" | "misc" => FileCategory::Other,
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            FileCategory::Folder => "Folder",
            FileCategory::Video => "Video",
            FileCategory::Image => "Image",
            FileCategory::Audio => "Audio",
            FileCategory::Archive => "Archive",
            FileCategory::Code => "Code",
            FileCategory::Document => "Document",
            FileCategory::Executable => "App",
            FileCategory::Database => "Database",
            FileCategory::Font => "Font",
            FileCategory::DiskImage => "Disk image",
            FileCategory::Other => "File",
        }
    }

    /// Stable slot in the category palette (theme maps this to a colour).
    pub fn palette_index(self) -> usize {
        match self {
            FileCategory::Folder => 0,
            FileCategory::Video => 1,
            FileCategory::Image => 2,
            FileCategory::Audio => 3,
            FileCategory::Archive => 4,
            FileCategory::Code => 5,
            FileCategory::Document => 6,
            FileCategory::Executable => 7,
            FileCategory::Database => 8,
            FileCategory::Font => 9,
            FileCategory::DiskImage => 10,
            FileCategory::Other => 11,
        }
    }

    /// Single-letter mark used in compact file badges.
    pub fn mark(self) -> &'static str {
        match self {
            FileCategory::Folder => "DIR",
            FileCategory::Video => "VID",
            FileCategory::Image => "IMG",
            FileCategory::Audio => "AUD",
            FileCategory::Archive => "ZIP",
            FileCategory::Code => "SRC",
            FileCategory::Document => "DOC",
            FileCategory::Executable => "EXE",
            FileCategory::Database => "DB",
            FileCategory::Font => "TTF",
            FileCategory::DiskImage => "ISO",
            FileCategory::Other => "FILE",
        }
    }
}

/// Lowercase extension without the dot, if the name has one.
pub fn extension_of(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() && ext.len() <= 12 => ext,
        _ => "",
    }
}

pub fn classify_file(name: &str) -> FileCategory {
    let ext = extension_of(name);
    if ext.is_empty() {
        return FileCategory::Other;
    }
    let mut lower = [0u8; 12];
    let bytes = ext.as_bytes();
    if bytes.len() > lower.len() || !ext.is_ascii() {
        let l = ext.to_ascii_lowercase();
        return classify_ext(&l);
    }
    for (i, b) in bytes.iter().enumerate() {
        lower[i] = b.to_ascii_lowercase();
    }
    let s = std::str::from_utf8(&lower[..bytes.len()]).unwrap_or("");
    classify_ext(s)
}

fn classify_ext(ext: &str) -> FileCategory {
    match ext {
        // Video
        "mp4" | "mkv" | "avi" | "mov" | "wmv" | "webm" | "m4v" | "mpg" | "mpeg" | "flv" | "m2ts" | "vob" | "bik" | "bk2" | "usm" => {
            FileCategory::Video
        }
        // Image
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "tif" | "tiff" | "svg" | "ico" | "heic" | "raw" | "psd" | "ai" | "dds" | "tga" | "kra" => {
            FileCategory::Image
        }
        // Audio
        "mp3" | "wav" | "flac" | "aac" | "ogg" | "m4a" | "wma" | "opus" | "mid" | "midi" | "wem" | "bnk" | "fsb" | "xwb" | "aiff" | "dsf" => FileCategory::Audio,
        // Archives and packages
        "zip" | "rar" | "7z" | "tar" | "gz" | "bz2" | "xz" | "zst" | "cab" | "msi" | "msix" | "appx" | "apk" | "deb" | "rpm"
        | "archive" | "pak" | "bdt" | "dcx" | "bnd" | "assets" | "bundle" | "xpak" | "ucas" | "utoc" | "paz" | "arc" | "big" | "rpf"
        | "vpk" | "bsa" | "ba2" => {
            FileCategory::Archive
        }
        // Code and data
        "rs" | "c" | "h" | "cpp" | "hpp" | "cs" | "js" | "mjs" | "ts" | "tsx" | "jsx" | "py" | "rb" | "go" | "java" | "kt" | "swift"
        | "html" | "css" | "scss" | "json" | "toml" | "yaml" | "yml" | "xml" | "sql" | "sh" | "ps1" | "bat" | "cmd" | "md" | "lock" => {
            FileCategory::Code
        }
        // Documents
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "rtf" | "odt" | "ods" | "csv" | "epub" | "mobi" => {
            FileCategory::Document
        }
        // Executables and libraries
        "exe" | "dll" | "so" | "dylib" | "sys" | "com" | "scr" | "ocx" | "node" | "drv" | "cpl" | "mui" | "efi" | "tlb" | "olb" => FileCategory::Executable,
        // Databases
        "db" | "sqlite" | "sqlite3" | "mdb" | "accdb" | "edb" | "ldf" | "mdf" | "ndf" | "dbf" => FileCategory::Database,
        // Fonts
        "ttf" | "otf" | "woff" | "woff2" | "fon" | "fnt" => FileCategory::Font,
        // Disk images, installers, virtual disks
        "iso" | "img" | "vhd" | "vhdx" | "avhdx" | "vmdk" | "vdi" | "qcow2" | "wim" | "esd" | "dmg" | "ffu" | "sdi" => FileCategory::DiskImage,
        _ => FileCategory::Other,
    }
}

/// Case-insensitive substring test that stays allocation-free for ASCII names and queries.
pub fn contains_ignore_case(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    if haystack.is_ascii() && needle.is_ascii() {
        let h = haystack.as_bytes();
        let n = needle.as_bytes();
        if n.len() > h.len() {
            return false;
        }
        let first = n[0].to_ascii_lowercase();
        for start in 0..=h.len() - n.len() {
            if h[start].to_ascii_lowercase() != first {
                continue;
            }
            if h[start..start + n.len()]
                .iter()
                .zip(n)
                .all(|(a, b)| a.eq_ignore_ascii_case(b))
            {
                return true;
            }
        }
        return false;
    }
    haystack.to_lowercase().contains(&needle.to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn byte_labels_are_stable() {
        assert_eq!(human_bytes(0), "0 B");
        assert_eq!(human_bytes(1023), "1023 B");
        assert_eq!(human_bytes(1024), "1.0 KB");
        assert_eq!(human_bytes(5 * 1024 * 1024 * 1024), "5.0 GB");
        assert_eq!(human_bytes(647_456_878_592), "603 GB");
        assert_eq!(human_bytes_short(2_576_980_377), "2.40G");
        assert_eq!(human_bytes_short(512), "512B");
    }

    #[test]
    fn counts_and_percentages() {
        assert_eq!(format_count(0), "0");
        assert_eq!(format_count(999), "999");
        assert_eq!(format_count(1000), "1,000");
        assert_eq!(format_count(1234567), "1,234,567");
        assert_eq!(format_pct(1, 3), "33.3%");
        assert_eq!(format_pct(1, 100_000), "<0.1%");
        assert_eq!(format_pct(0, 0), "0%");
    }

    #[test]
    fn category_slugs_round_trip_and_aliases_parse() {
        for (i, cat) in FileCategory::ALL.iter().enumerate() {
            assert_eq!(FileCategory::from_slug(cat.slug()), Some(*cat));
            assert_eq!(cat.palette_index(), i, "ALL must stay in palette-index order");
        }
        assert_eq!(FileCategory::from_slug("DIR"), Some(FileCategory::Folder));
        assert_eq!(FileCategory::from_slug("docs"), Some(FileCategory::Document));
        assert_eq!(FileCategory::from_slug("disk-image"), Some(FileCategory::DiskImage));
        assert_eq!(FileCategory::from_slug("nope"), None);
    }

    #[test]
    fn extension_classification() {
        assert_eq!(classify_file("movie.MKV"), FileCategory::Video);
        assert_eq!(classify_file("photo.jpeg"), FileCategory::Image);
        assert_eq!(classify_file("archive.7z"), FileCategory::Archive);
        assert_eq!(classify_file("kernel.dll"), FileCategory::Executable);
        assert_eq!(classify_file("README"), FileCategory::Other);
        assert_eq!(classify_file(".gitignore"), FileCategory::Other);
        assert_eq!(classify_file("main.rs"), FileCategory::Code);
        assert_eq!(classify_file("basegame_1_engine.archive"), FileCategory::Archive);
        assert_eq!(classify_file("Data0.bdt"), FileCategory::Archive);
        assert_eq!(classify_file("voice.wem"), FileCategory::Audio);
    }

    #[test]
    fn case_insensitive_search() {
        assert!(contains_ignore_case("Program Files", "prog"));
        assert!(contains_ignore_case("Program Files", "FILES"));
        assert!(!contains_ignore_case("Program Files", "xyz"));
        assert!(contains_ignore_case("", ""));
    }
}
