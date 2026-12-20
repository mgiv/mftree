//! Storage scanners and shared scan types.

pub mod demo;
pub mod mft;
pub mod model;
#[cfg(windows)]
pub mod ntfs;
pub mod preview;
pub mod sys;
pub mod walk;

pub use model::{Engine, Metric, Node, ScanMeta, ScanProgress, ScanResult, TopFile};
pub use preview::{build_preview, cache_dir, load_preview, save_preview};
pub use sys::{DriveInfo, is_elevated, list_drives, relaunch_elevated};

/// Which scanner the caller wants.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EngineChoice {
    /// Use the NTFS MFT on NTFS volumes, otherwise (or without elevation) walk directories.
    Auto,
    /// Require the NTFS MFT; fail rather than falling back.
    Mft,
    /// Always walk directories.
    Walk,
}

#[derive(Clone, Copy, Debug)]
pub struct ScanOptions {
    pub engine: EngineChoice,
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self { engine: EngineChoice::Auto }
    }
}

/// First fixed NTFS drive, used as the initial GUI target.
pub fn default_scan_path() -> String {
    let drives = list_drives();
    if let Some(d) = drives.iter().find(|d| d.is_ntfs()) {
        return d.root.clone();
    }
    if let Some(d) = drives.first() {
        return d.root.clone();
    }
    #[cfg(windows)]
    {
        "C:\\".to_string()
    }
    #[cfg(not(windows))]
    {
        "/".to_string()
    }
}

/// Normalize a user-supplied path: trim, unquote, resolve relative paths and expand bare drives.
pub fn normalize_scan_path(input: &str) -> String {
    let mut p = input.trim().trim_matches('"').trim().to_string();
    if p.is_empty() {
        return default_scan_path();
    }
    // Expand environment variables such as %USERPROFILE% / %SystemDrive%.
    while let Some(start) = p.find('%') {
        let Some(rel_end) = p[start + 1..].find('%') else { break };
        let end = start + 1 + rel_end;
        let name = &p[start + 1..end];
        match std::env::var(name) {
            Ok(val) if !val.is_empty() => {
                p.replace_range(start..=end, &val);
            }
            _ => break,
        }
    }
    #[cfg(windows)]
    {
        if p.len() == 2 && p.ends_with(':') && p.as_bytes()[0].is_ascii_alphabetic() {
            p.push('\\');
        }
    }
    let path = std::path::Path::new(&p);
    if path.is_absolute() {
        p
    } else if let Ok(cwd) = std::env::current_dir() {
        cwd.join(path).to_string_lossy().into_owned()
    } else {
        p
    }
}

/// Run a scan. In `Auto` mode an unavailable MFT (no elevation, non-NTFS, unsupported volume)
/// silently falls back to the directory walker and records why in `meta.engine_note`.
pub fn scan_path(
    path: &str,
    options: &ScanOptions,
    progress: &(dyn Fn(ScanProgress) + Send + Sync),
) -> Result<ScanResult, String> {
    let path = normalize_scan_path(path);
    #[cfg(windows)]
    {
        let volume_root = sys::volume_root_of(&path);
        let is_ntfs = volume_root
            .as_deref()
            .map(|root| sys::volume_details(root).file_system.eq_ignore_ascii_case("NTFS"))
            .unwrap_or(false);
        let try_mft = match options.engine {
            EngineChoice::Walk => false,
            EngineChoice::Mft => true,
            EngineChoice::Auto => is_ntfs,
        };
        if try_mft {
            match ntfs::scan(&path, progress) {
                Ok(result) => return Ok(result),
                Err(err) if options.engine == EngineChoice::Mft => {
                    return Err(err.to_string());
                }
                Err(err) => {
                    let reason = err.to_string();
                    let mut result = walk::walk(&path, progress)?;
                    result.meta.engine_note = Some(format!(
                        "MFT scan unavailable ({reason}); used the directory walker."
                    ));
                    return Ok(result);
                }
            }
        }
    }
    let _ = options;
    walk::walk(&path, progress)
}

/// Collects progress messages on a worker thread and exposes the newest one to the UI.
#[derive(Default)]
pub struct ProgressRelay {
    pub latest: std::sync::Mutex<Option<ScanProgress>>,
}

impl ProgressRelay {
    pub fn set(&self, p: ScanProgress) {
        if let Ok(mut slot) = self.latest.lock() {
            *slot = Some(p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn relative_and_quoted_paths_normalize() {
        let p = normalize_scan_path("  \"C:\\\"  ");
        assert_eq!(p, "C:\\");
        #[cfg(windows)]
        assert_eq!(normalize_scan_path("d:"), "d:\\");
    }

    #[test]
    fn auto_scan_reaches_the_walker_and_reports_progress() {
        let base = std::env::temp_dir().join(format!("mftree-scan-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("nested")).unwrap();
        std::fs::write(base.join("nested/data.bin"), vec![0u8; 4096]).unwrap();
        let calls = AtomicUsize::new(0);
        let progress = |_p: ScanProgress| {
            calls.fetch_add(1, Ordering::Relaxed);
        };
        let result = scan_path(base.to_str().unwrap(), &ScanOptions { engine: EngineChoice::Walk }, &progress).unwrap();
        assert_eq!(result.nodes[0].files, 1);
        assert_eq!(result.nodes[0].logical, 4096);
        assert_eq!(result.meta.engine, Engine::DirectoryWalk);
        assert!(calls.load(Ordering::Relaxed) >= 2);
        let _ = std::fs::remove_dir_all(&base);
    }
}