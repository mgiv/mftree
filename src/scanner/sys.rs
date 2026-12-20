//! Thin Windows platform helpers: drives, volume metadata, elevation and self-relaunch.

use serde::Serialize;

#[derive(Clone, Debug, Default, Serialize)]
pub struct DriveInfo {
    /// Display name, e.g. `C:`.
    pub name: String,
    /// Root path, e.g. `C:\`.
    pub root: String,
    pub label: String,
    pub file_system: String,
    pub serial: u32,
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub removable: bool,
}

impl DriveInfo {
    pub fn is_ntfs(&self) -> bool {
        self.file_system.eq_ignore_ascii_case("NTFS")
    }

    pub fn used_bytes(&self) -> u64 {
        self.total_bytes.saturating_sub(self.free_bytes)
    }
}

#[derive(Clone, Debug, Default)]
pub struct VolumeDetails {
    pub label: String,
    pub file_system: String,
    pub serial: u64,
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub bytes_per_cluster: u32,
}

/// Volume root (`C:\`) for a path on a mounted drive; `None` for UNC or relative paths.
pub fn volume_root_of(path: &str) -> Option<String> {
    let bytes = path.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        Some(format!("{}:\\", (bytes[0] as char).to_ascii_uppercase()))
    } else {
        None
    }
}

/// Path components below the volume root (empty for the root itself).
pub fn components_below_root(path: &str) -> Vec<String> {
    let bytes = path.as_bytes();
    let rest = if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        &path[2..]
    } else {
        path
    };
    rest.split(['\\', '/'])
        .filter(|s| !s.is_empty() && *s != ".")
        .map(|s| s.to_string())
        .collect()
}

#[cfg(windows)]
mod imp {
    use super::{DriveInfo, VolumeDetails};
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, GlobalFree, HANDLE};
    use windows_sys::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
    use windows_sys::Win32::Storage::FileSystem::{
        GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDriveStringsW, GetVolumeInformationW, SetFileAttributesW,
        FILE_ATTRIBUTE_NORMAL,
    };
    use windows_sys::Win32::System::Console::FreeConsole;
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
    use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    use windows_sys::Win32::UI::Shell::{
        ShellExecuteW, SHFileOperationW, SHFILEOPSTRUCTW, FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI,
        FOF_SILENT,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    fn wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    }

    fn from_wide(buf: &[u16]) -> String {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..len])
    }

    pub fn is_elevated() -> bool {
        unsafe {
            let mut token: HANDLE = null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return false;
            }
            let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
            let mut returned = 0u32;
            let ok = GetTokenInformation(
                token,
                TokenElevation,
                &mut elevation as *mut _ as *mut _,
                std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                &mut returned,
            );
            CloseHandle(token);
            ok != 0 && elevation.TokenIsElevated != 0
        }
    }

    pub fn disk_usage(root: &str) -> Option<(u64, u64)> {
        let w = wide(root);
        unsafe {
            let mut avail = 0u64;
            let mut total = 0u64;
            let mut free = 0u64;
            if GetDiskFreeSpaceExW(w.as_ptr(), &mut avail, &mut total, &mut free) == 0 {
                None
            } else {
                Some((total, free))
            }
        }
    }

    pub fn volume_details(root: &str) -> VolumeDetails {
        let w = wide(root);
        let mut label = [0u16; 261];
        let mut fs = [0u16; 64];
        let mut serial = 0u32;
        let mut max_component = 0u32;
        let mut flags = 0u32;
        let (total, free) = disk_usage(root).unwrap_or((0, 0));
        let ok = unsafe {
            GetVolumeInformationW(
                w.as_ptr(),
                label.as_mut_ptr(),
                label.len() as u32,
                &mut serial,
                &mut max_component,
                &mut flags,
                fs.as_mut_ptr(),
                fs.len() as u32,
            )
        };
        let file_system = if ok != 0 { from_wide(&fs) } else { String::new() };
        VolumeDetails {
            label: if ok != 0 { from_wide(&label) } else { String::new() },
            file_system,
            serial: serial as u64,
            total_bytes: total,
            free_bytes: free,
            bytes_per_cluster: 4096,
        }
    }

    pub fn list_drives() -> Vec<DriveInfo> {
        let mut drives = Vec::new();
        let needed = unsafe { GetLogicalDriveStringsW(0, null_mut()) };
        if needed == 0 {
            return drives;
        }
        let mut buf = vec![0u16; needed as usize + 2];
        let written = unsafe { GetLogicalDriveStringsW(buf.len() as u32, buf.as_mut_ptr()) };
        if written == 0 {
            return drives;
        }
        let buf = &buf[..written as usize];
        for part in buf.split(|&c| c == 0) {
            if part.is_empty() {
                continue;
            }
            let root = String::from_utf16_lossy(part);
            let w = wide(&root);
            let kind = unsafe { GetDriveTypeW(w.as_ptr()) };
            // 2 = removable, 3 = fixed. Skip network drives and empty optical bays.
            if kind != 2 && kind != 3 {
                continue;
            }
            let details = volume_details(&root);
            if details.total_bytes == 0 {
                continue;
            }
            let trimmed = root.trim_end_matches(['\\', '/']);
            drives.push(DriveInfo {
                name: trimmed.to_string(),
                root,
                label: details.label,
                file_system: details.file_system,
                serial: details.serial as u32,
                total_bytes: details.total_bytes,
                free_bytes: details.free_bytes,
                removable: kind == 2,
            });
        }
        drives.sort_by(|a, b| a.name.cmp(&b.name));
        drives
    }

    pub fn relaunch_elevated() -> bool {
        let Ok(exe) = std::env::current_exe() else { return false };
        let mut params = String::new();
        for arg in std::env::args().skip(1) {
            if arg == "--elevated" {
                continue;
            }
            if !params.is_empty() {
                params.push(' ');
            }
            if arg.contains(' ') || arg.contains('"') {
                params.push('"');
                params.push_str(&arg.replace('"', "\\\""));
                params.push('"');
            } else {
                params.push_str(&arg);
            }
        }
        if !params.is_empty() {
            params.push(' ');
        }
        params.push_str("--elevated");
        let verb = wide("runas");
        let exe_w = wide(&exe.to_string_lossy());
        let params_w = wide(&params);
        unsafe {
            let result = ShellExecuteW(
                null_mut(),
                verb.as_ptr(),
                exe_w.as_ptr(),
                params_w.as_ptr(),
                null(),
                SW_SHOWNORMAL,
            );
            result as usize > 32
        }
    }

    pub fn last_error() -> u32 {
        unsafe { GetLastError() }
    }

    /// Detach from the console we may have been launched with, closing its window when it
    /// belongs only to this process (Explorer double-click). Interactive GUI launches use this
    /// so the desktop app never leaves a console window behind.
    pub fn detach_console() {
        unsafe {
            FreeConsole();
        }
    }

    /// Put Unicode text on the Windows clipboard.
    pub fn copy_text(text: &str) -> Result<(), String> {
        // CF_UNICODETEXT; windows-sys exposes it under Win32::System::Ole, which would pull in
        // another feature for one constant.
        const CF_UNICODETEXT: u32 = 13;
        let units: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            let mut opened = false;
            for _ in 0..8 {
                if OpenClipboard(null_mut()) != 0 {
                    opened = true;
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
            if !opened {
                return Err(format!("The clipboard is busy (error {})", GetLastError()));
            }
            if EmptyClipboard() == 0 {
                let err = GetLastError();
                CloseClipboard();
                return Err(format!("Could not clear the clipboard (error {err})"));
            }
            let hmem = GlobalAlloc(GMEM_MOVEABLE, units.len() * 2);
            if hmem.is_null() {
                CloseClipboard();
                return Err("Could not allocate clipboard memory".into());
            }
            let dst = GlobalLock(hmem) as *mut u16;
            if dst.is_null() {
                GlobalFree(hmem);
                CloseClipboard();
                return Err("Could not lock clipboard memory".into());
            }
            std::ptr::copy_nonoverlapping(units.as_ptr(), dst, units.len());
            GlobalUnlock(hmem);
            if SetClipboardData(CF_UNICODETEXT, hmem).is_null() {
                let err = GetLastError();
                GlobalFree(hmem);
                CloseClipboard();
                return Err(format!("Could not set clipboard data (error {err})"));
            }
            CloseClipboard();
        }
        Ok(())
    }

    fn shell_execute(verb: &str, target: &str, params: Option<&str>) -> Result<(), String> {
        let verb_w = wide(verb);
        let target_w = wide(target);
        let params_w = params.map(wide);
        let result = unsafe {
            ShellExecuteW(
                null_mut(),
                verb_w.as_ptr(),
                target_w.as_ptr(),
                params_w.as_ref().map_or(null(), |p| p.as_ptr()),
                null(),
                SW_SHOWNORMAL,
            )
        };
        if result as usize > 32 {
            Ok(())
        } else {
            Err(format!("Shell could not open {target} (error {})", result as usize))
        }
    }

    /// Open a file with its default program, or a folder in Explorer.
    pub fn open_path(path: &str) -> Result<(), String> {
        shell_execute("open", path, None)
    }

    /// Open Explorer with the containing folder shown and the item selected.
    pub fn reveal_path(path: &str) -> Result<(), String> {
        let cleaned = path.replace('"', "");
        shell_execute("open", "explorer.exe", Some(&format!("/select,\"{cleaned}\"")))
    }

    /// Send a file or folder to the Recycle Bin.
    pub fn recycle_path(path: &str) -> Result<(), String> {
        // SHFileOperationW is limited to MAX_PATH; longer paths can still be deleted permanently.
        if path.encode_utf16().count() >= 259 {
            return Err("This path is too long for the Recycle Bin. Use Delete permanently instead.".into());
        }
        let mut from: Vec<u16> = path.encode_utf16().collect();
        from.push(0);
        from.push(0);
        let mut op: SHFILEOPSTRUCTW = unsafe { std::mem::zeroed() };
        op.wFunc = FO_DELETE;
        op.pFrom = from.as_ptr();
        op.fFlags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI) as u16;
        let rc = unsafe { SHFileOperationW(&mut op) };
        if rc != 0 {
            return Err(format!("The Recycle Bin refused {path} (error {rc})"));
        }
        if op.fAnyOperationsAborted != 0 {
            return Err("The delete was cancelled.".into());
        }
        Ok(())
    }

    /// Delete a file or folder tree immediately, without the Recycle Bin.
    pub fn delete_path_permanently(path: &str) -> Result<(), String> {
        let meta = match std::fs::symlink_metadata(path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(format!("{path}: {e}")),
        };
        if meta.is_dir() {
            return std::fs::remove_dir_all(path).map_err(|e| format!("{path}: {e}"));
        }
        if meta.file_type().is_symlink() {
            if std::fs::remove_file(path).is_ok() {
                return Ok(());
            }
            return std::fs::remove_dir(path).map_err(|e| format!("{path}: {e}"));
        }
        match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                // Clear the read-only attribute and retry once, like Explorer's permanent delete.
                let w = wide(path);
                unsafe {
                    SetFileAttributesW(w.as_ptr(), FILE_ATTRIBUTE_NORMAL);
                }
                std::fs::remove_file(path).map_err(|e| format!("{path}: {e}"))
            }
            Err(e) => Err(format!("{path}: {e}")),
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::{DriveInfo, VolumeDetails};

    pub fn is_elevated() -> bool {
        false
    }

    pub fn disk_usage(_root: &str) -> Option<(u64, u64)> {
        None
    }

    pub fn volume_details(_root: &str) -> VolumeDetails {
        VolumeDetails {
            bytes_per_cluster: 4096,
            ..VolumeDetails::default()
        }
    }

    pub fn list_drives() -> Vec<DriveInfo> {
        vec![DriveInfo {
            name: "/".into(),
            root: "/".into(),
            label: String::new(),
            file_system: String::new(),
            serial: 0,
            total_bytes: 0,
            free_bytes: 0,
            removable: false,
        }]
    }

    pub fn relaunch_elevated() -> bool {
        false
    }

    pub fn last_error() -> u32 {
        0
    }

    pub fn detach_console() {}

    pub fn copy_text(_text: &str) -> Result<(), String> {
        Err("The clipboard is only available on Windows".into())
    }

    pub fn open_path(_path: &str) -> Result<(), String> {
        Err("Opening files is only available on Windows".into())
    }

    pub fn reveal_path(_path: &str) -> Result<(), String> {
        Err("Explorer is only available on Windows".into())
    }

    pub fn recycle_path(_path: &str) -> Result<(), String> {
        Err("The Recycle Bin is only available on Windows".into())
    }

    pub fn delete_path_permanently(path: &str) -> Result<(), String> {
        let meta = std::fs::symlink_metadata(path).map_err(|e| format!("{path}: {e}"))?;
        if meta.is_dir() {
            std::fs::remove_dir_all(path).map_err(|e| format!("{path}: {e}"))
        } else {
            std::fs::remove_file(path).map_err(|e| format!("{path}: {e}"))
        }
    }
}

pub use imp::{
    copy_text, delete_path_permanently, detach_console, disk_usage, is_elevated, last_error, list_drives,
    open_path, recycle_path, relaunch_elevated, reveal_path, volume_details,
};

/// True when a command line asks for Rune's non-interactive tooling (snapshots, scripts, ...).
/// These runs keep the console attached so frame diagnostics stay visible.
pub fn is_tooling_invocation(args: &[String]) -> bool {
    const FLAGS: &[&str] = &[
        "--snap", "--tree", "--script", "--trace", "--list-scenes", "--list-windows", "--list-stories",
        "--playground", "--video", "--strip", "--json", "--bench", "--help", "-h", "--version", "-V",
        "--headless", "--frame-profile", "--keys", "--pointer",
    ];
    args.iter().any(|a| FLAGS.iter().any(|f| a == f || a.starts_with(&format!("{f}="))))
}

/// True when launch must not ask for elevation: tooling flags, the internal --elevated flag, an
/// explicit --no-elevate, or MFTREE_NO_ELEVATE. --no-elevate / --elevated still launch the GUI,
/// so console detaching uses is_tooling_invocation instead.
pub fn is_headless_invocation(args: &[String]) -> bool {
    is_tooling_invocation(args)
        || args.iter().any(|a| a == "--elevated" || a == "--no-elevate")
        || std::env::var_os("MFTREE_NO_ELEVATE").is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_roots_and_components() {
        assert_eq!(volume_root_of("c:\\Users\\me"), Some("C:\\".into()));
        assert_eq!(volume_root_of("\\\\server\\share"), None);
        assert_eq!(
            components_below_root("D:\\Games\\Steam\\"),
            vec!["Games".to_string(), "Steam".to_string()]
        );
        assert!(components_below_root("D:\\").is_empty());
    }

    #[test]
    fn headless_flags_do_not_trigger_elevation() {
        assert!(is_headless_invocation(&["--snap".into(), "a.png".into()]));
        assert!(is_headless_invocation(&["--script=x.json".into()]));
        assert!(is_headless_invocation(&["--no-elevate".into()]));
        assert!(is_headless_invocation(&["--elevated".into()]));
        assert!(!is_headless_invocation(&["--path".into(), "D:\\".into()]));
        // --no-elevate / --elevated are still interactive GUI launches (detach the console).
        assert!(is_tooling_invocation(&["--snap".into()]));
        assert!(!is_tooling_invocation(&["--no-elevate".into()]));
        assert!(!is_tooling_invocation(&["--elevated".into()]));
    }
}
#[cfg(all(test, windows))]
mod platform_action_tests {
    use super::{copy_text, delete_path_permanently, recycle_path};
    use std::time::{SystemTime, UNIX_EPOCH};
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};

    fn stamp() -> u128 {
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos()
    }

    unsafe fn read_clipboard_text() -> Option<String> {
        unsafe {
            if OpenClipboard(std::ptr::null_mut()) == 0 {
                return None;
            }
            let handle = GetClipboardData(13);
            if handle.is_null() {
                CloseClipboard();
                return None;
            }
            let ptr = GlobalLock(handle) as *const u16;
            if ptr.is_null() {
                CloseClipboard();
                return None;
            }
            let units = GlobalSize(handle) / 2;
            let mut len = 0usize;
            while len < units && *ptr.add(len) != 0 {
                len += 1;
            }
            let text = String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len));
            GlobalUnlock(handle);
            CloseClipboard();
            Some(text)
        }
    }

    #[test]
    fn clipboard_round_trips_unicode() {
        let previous = unsafe { read_clipboard_text() };
        let sample = "MFTree ✓ clipboard · тест";
        copy_text(sample).expect("copy_text should succeed");
        assert_eq!(unsafe { read_clipboard_text() }.as_deref(), Some(sample));
        if let Some(prev) = previous {
            let _ = copy_text(&prev);
        }
    }

    #[test]
    fn permanent_delete_removes_files_and_folders_including_read_only() {
        let base = std::env::temp_dir().join(format!("mftree-delete-test-{}-{}", std::process::id(), stamp()));
        let nested = base.join("nested");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(base.join("plain.txt"), b"plain").unwrap();
        let ro = nested.join("readonly.txt");
        std::fs::write(&ro, b"readonly").unwrap();
        let mut perms = std::fs::metadata(&ro).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&ro, perms).unwrap();
        delete_path_permanently(&base.to_string_lossy()).expect("folder delete");
        assert!(!base.exists(), "folder should be gone");

        let single = std::env::temp_dir().join(format!("mftree-delete-ro-{}-{}.txt", std::process::id(), stamp()));
        std::fs::write(&single, b"ro").unwrap();
        let mut perms = std::fs::metadata(&single).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&single, perms).unwrap();
        delete_path_permanently(&single.to_string_lossy()).expect("read-only file delete");
        assert!(!single.exists(), "read-only file should be gone");
    }

    #[test]
    fn recycle_path_moves_a_temp_file_to_the_recycle_bin() {
        let file = std::env::temp_dir().join(format!("mftree-recycle-test-{}-{}.tmp", std::process::id(), stamp()));
        std::fs::write(&file, b"x").unwrap();
        recycle_path(&file.to_string_lossy()).expect("recycle_path should succeed");
        assert!(!file.exists(), "recycled file should leave its folder");
    }
}
