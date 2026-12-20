//! Deterministic synthetic volume used for headless snapshots, UI tests and first-run demos.
//! It mirrors the shape of a real Windows system drive (Windows, Users, Program Files, Games)
//! without touching the user's actual files.

use super::model::{Engine, RawEntry, ScanMeta, ScanResult, build_tree};

const KIB: u64 = 1024;
const MIB: u64 = 1024 * 1024;
const GIB: u64 = 1024 * 1024 * 1024;

struct Builder {
    entries: Vec<RawEntry>,
    next: u32,
}

impl Builder {
    fn new() -> Self {
        let mut b = Self {
            entries: Vec::with_capacity(32_000),
            next: 0,
        };
        b.entries.push(RawEntry {
            rec: 0,
            parent_rec: 0,
            name: "C:".into(),
            logical: 0,
            allocated: 0,
            is_dir: true,
        });
        b.next = 1;
        b
    }

    fn dir(&mut self, parent: u32, name: &str) -> u32 {
        let rec = self.next;
        self.next += 1;
        self.entries.push(RawEntry {
            rec,
            parent_rec: parent,
            name: name.into(),
            logical: 0,
            allocated: 0,
            is_dir: true,
        });
        rec
    }

    fn nested(&mut self, parent: u32, path: &[&str]) -> u32 {
        let mut cur = parent;
        for part in path {
            cur = self.dir(cur, part);
        }
        cur
    }

    fn file_sized(&mut self, parent: u32, name: &str, logical: u64) -> u32 {
        let rec = self.next;
        self.next += 1;
        let allocated = if logical == 0 {
            0
        } else {
            logical.div_ceil(4096) * 4096
        };
        self.entries.push(RawEntry {
            rec,
            parent_rec: parent,
            name: name.into(),
            logical,
            allocated,
            is_dir: false,
        });
        rec
    }

    fn files(&mut self, parent: u32, list: &[(&str, u64)]) {
        for (name, size) in list {
            self.file_sized(parent, name, *size);
        }
    }

    /// Add `count` deterministically sized files whose sizes follow a skewed distribution
    /// (many small, a few large), which produces a realistic treemap instead of uniform noise.
    fn scatter(
        &mut self,
        parent: u32,
        count: usize,
        prefix: &str,
        exts: &[&str],
        min: u64,
        max: u64,
        seed: u64,
    ) {
        let mut state = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        for i in 0..count {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let unit = ((state >> 33) as f64) / ((1u64 << 31) as f64);
            let skew = unit * unit * unit.sqrt();
            let size = min + ((max.saturating_sub(min)) as f64 * skew) as u64;
            let size = (size / 4096).max(1) * 4096;
            let ext = exts[(i + (state as usize & 0xFFFF)) % exts.len()];
            let name = format!("{prefix}_{:05}.{ext}", i + 1);
            self.file_sized(parent, &name, size);
        }
    }
}

fn build_windows(b: &mut Builder, root: u32) {
    let win = b.dir(root, "Windows");

    let winsxs = b.dir(win, "WinSxS");
    b.files(winsxs, &[
        ("update.mum", 18 * MIB),
        ("wsusscan.cab", 2_100 * MIB),
        ("microsoft-windows-shell-experience_31bf3856ad364e35_10.0.26200.1024_none.package.cab", 1_840 * MIB),
        ("amd64_microsoft-windows-mediaplayer_31bf3856ad364e35_10.0.26200.1_none.cab", 1_420 * MIB),
        ("amd64_microsoft-windows-gaming_31bf3856ad364e35_10.0.26100.1_none.cab", 1_120 * MIB),
        ("amd64_microsoft-windows-photos_31bf3856ad364e35_10.0.26200.1_none.cab", 960 * MIB),
        ("amd64_microsoft-windows-client-core_31bf3856ad364e35_10.0.26100.1_none.cab", 820 * MIB),
    ]);
    let pending = b.nested(winsxs, &["Temp", "PendingDeletes"]);
    b.scatter(pending, 90, "pending", &["cab", "mum", "dll"], 200 * KIB, 14 * MIB, 11);
    let backup = b.dir(winsxs, "Backup");
    b.scatter(backup, 140, "backup", &["dll", "manifest", "cab"], 80 * KIB, 8 * MIB, 12);
    b.scatter(winsxs, 5_600, "amd64_component", &["dll", "mum", "manifest", "cab", "exe"], 24 * KIB, 9 * MIB, 13);

    let sys32 = b.dir(win, "System32");
    b.files(sys32, &[
        ("ntoskrnl.exe", 13 * MIB),
        ("ntfs.sys", 3 * MIB),
        ("kernel32.dll", 2_100 * KIB),
        ("KERNELBASE.dll", 3_900 * KIB),
        ("shell32.dll", 8_900 * KIB),
        ("windows.storage.dll", 9_800 * KIB),
        ("d3d12.dll", 2_100 * KIB),
        ("amdvlk64.dll", 31 * MIB),
        ("nvwgf2umx.dll", 28 * MIB),
        ("OneCoreUAPCommonProxyStub.dll", 9_200 * KIB),
    ]);
    let driverstore = b.nested(sys32, &["DriverStore", "FileRepository"]);
    b.scatter(driverstore, 820, "driver", &["sys", "dll", "inf", "cat"], 16 * KIB, 6 * MIB, 21);
    b.scatter(sys32, 1_700, "sys32", &["dll", "exe", "sys", "cpl", "mui"], 8 * KIB, 7 * MIB, 22);
    let catroot = b.nested(win, &["System32", "CatRoot"]);
    b.scatter(catroot, 380, "catdb", &["cat", "db"], 12 * KIB, 700 * KIB, 23);

    let installer = b.dir(win, "Installer");
    b.scatter(installer, 58, "msi", &["msi", "msp", "mst"], 18 * MIB, 620 * MIB, 31);
    let download = b.nested(win, &["SoftwareDistribution", "Download"]);
    b.files(download, &[
        ("windows11.0-kb5043080-x64.msu", 3_180 * MIB),
        ("windows11.0-kb5048667-x64.msu", 1_480 * MIB),
        ("windows11.0-kb5051987-x64.msu", 2_240 * MIB),
    ]);
    b.scatter(download, 34, "update", &["cab", "psf", "msu"], 40 * MIB, 380 * MIB, 32);
    let servicing = b.nested(win, &["servicing", "LCU"]);
    b.scatter(servicing, 9, "lcu", &["cab", "mum"], 250 * MIB, 980 * MIB, 33);
    let assembly = b.dir(win, "assembly");
    b.scatter(assembly, 210, "native", &["dll", "manifest", "ni"], 60 * KIB, 18 * MIB, 34);
    let fonts = b.dir(win, "Fonts");
    b.scatter(fonts, 96, "font", &["ttf", "ttc", "otf"], 180 * KIB, 34 * MIB, 35);
    let logs = b.dir(win, "Logs");
    let cbs = b.dir(logs, "CBS");
    b.files(cbs, &[("CBS.log", 96 * MIB)]);
    let dism = b.dir(logs, "DISM");
    b.files(dism, &[("dism.log", 44 * MIB)]);
    let wu = b.dir(logs, "WindowsUpdate");
    b.files(wu, &[("WindowsUpdate.log", 31 * MIB)]);
    let temp = b.dir(win, "Temp");
    b.scatter(temp, 36, "tmp", &["tmp", "log", "cab", "dmp"], 40 * KIB, 44 * MIB, 36);
    let boot = b.dir(win, "Boot");
    b.files(boot, &[
        ("BCD", 96 * KIB), ("bootuwf.dll", 512 * KIB), ("bootmgr", 1_200 * KIB), ("memtest.exe", 3_400 * KIB),
    ]);
    let web = b.nested(win, &["Web", "Wallpaper"]);
    b.scatter(web, 18, "img", &["jpg", "png"], 2 * MIB, 22 * MIB, 37);
}

fn build_users(b: &mut Builder, root: u32) {
    let users = b.dir(root, "Users");
    let me = b.dir(users, "mgiv");
    let appdata = b.dir(me, "AppData");

    let local = b.dir(appdata, "Local");
    let wsl = b.nested(local, &["Docker", "wsl"]);
    b.files(wsl, &[
        ("ext4.vhdx", 9_800 * MIB),
        ("docker_data.vhdx", 6_400 * MIB),
        ("docker-desktop-data.vhdx", 2_100 * MIB),
    ]);
    let packages = b.dir(local, "Packages");
    b.scatter(packages, 480, "pkg", &["dat", "db", "bin", "log"], 12 * KIB, 5 * MIB, 41);
    let chrome_cache = b.nested(local, &["Google", "Chrome", "User Data", "Default", "Cache", "Cache_Data"]);
    b.scatter(chrome_cache, 620, "f_000", &["bin", "dat"], 8 * KIB, 3 * MIB, 42);
    let code_cache = b.nested(local, &["Google", "Chrome", "User Data", "Default", "Code Cache", "js"]);
    b.scatter(code_cache, 420, "index", &["bin", "js"], 4 * KIB, 1_200 * KIB, 43);
    let edge_cache = b.nested(local, &["Microsoft", "Edge", "User Data", "Default", "Cache"]);
    b.scatter(edge_cache, 520, "edge", &["bin", "dat", "ldb", "log"], 8 * KIB, 2 * MIB, 44);
    let winget = b.nested(local, &["Microsoft", "WindowsApps"]);
    b.scatter(winget, 80, "app", &["dll", "exe", "pri", "png"], 12 * KIB, 18 * MIB, 45);
    let teams = b.nested(local, &["Microsoft", "Teams"]);
    b.scatter(teams, 85, "teams", &["dll", "exe", "dat", "js"], 20 * KIB, 24 * MIB, 46);
    let loc_tmp = b.dir(local, "Temp");
    b.scatter(loc_tmp, 150, "tmp", &["tmp", "log", "bin", "dmp"], 16 * KIB, 70 * MIB, 47);
    let local_programs = b.dir(local, "Programs");
    let vscode = b.dir(local_programs, "Microsoft VS Code");
    b.scatter(vscode, 240, "code", &["dll", "exe", "js", "pak", "json"], 12 * KIB, 14 * MIB, 48);
    let rune_dir = b.dir(local_programs, "OpenCode Rune");
    b.scatter(rune_dir, 160, "rune", &["dll", "exe", "pak", "js", "bin"], 16 * KIB, 38 * MIB, 49);
    let nvidia = b.dir(local, "NVIDIA");
    b.scatter(nvidia, 45, "nv", &["dll", "exe", "cache", "log"], 80 * KIB, 46 * MIB, 50);
    let pip = b.dir(local, "pip");
    b.scatter(pip, 220, "wheel", &["whl", "http", "body"], 20 * KIB, 8 * MIB, 51);
    let npm = b.dir(local, "npm-cache");
    b.scatter(npm, 360, "npm", &["tgz", "json", "bin"], 8 * KIB, 2 * MIB, 52);
    b.scatter(local, 300, "local", &["dat", "log", "db", "tmp"], 8 * KIB, 4 * MIB, 53);

    let roaming = b.dir(appdata, "Roaming");
    let slack = b.dir(roaming, "Slack");
    b.scatter(slack, 240, "slack", &["js", "pak", "bin", "dll", "log"], 12 * KIB, 18 * MIB, 54);
    let discord = b.dir(roaming, "discord");
    b.scatter(discord, 280, "discord", &["js", "pak", "bin", "dll", "log"], 12 * KIB, 22 * MIB, 55);
    let spotify = b.dir(roaming, "Spotify");
    b.scatter(spotify, 100, "spotify", &["pak", "dll", "exe", "db"], 40 * KIB, 46 * MIB, 56);
    b.scatter(roaming, 260, "roam", &["json", "dat", "db", "log"], 4 * KIB, 2 * MIB, 57);
    let local_low = b.dir(appdata, "LocalLow");
    b.scatter(local_low, 40, "low", &["dat", "log", "json"], 4 * KIB, 8 * MIB, 58);

    let downloads = b.dir(me, "Downloads");
    b.files(downloads, &[
        ("ubuntu-24.04.3-desktop-amd64.iso", 5_620 * MIB),
        ("Windows11_24H2_x64.iso", 4_880 * MIB),
        ("SteamSetup.exe", 2 * MIB),
        ("archive.zip", 1_900 * MIB),
        ("Cyberpunk2077_installer.bin", 3_400 * MIB),
        ("chat-demo-v0.1.0.zip", 184 * MIB),
        ("llamafile-0.10.6.exe", 146 * MIB),
    ]);
    b.scatter(downloads, 72, "download", &["zip", "7z", "exe", "pdf", "mp4", "iso", "pkg", "tar.gz"], 2 * MIB, 420 * MIB, 61);

    let docs = b.dir(me, "Documents");
    let obsidian = b.dir(docs, "Obsidian");
    b.scatter(obsidian, 25, "vault", &["zip", "pdf", "png", "json"], 400 * KIB, 140 * MIB, 62);
    let col = b.dir(docs, "Opencode");
    b.scatter(col, 30, "col", &["zip", "bin", "dat", "log"], 40 * KIB, 60 * MIB, 63);
    let vms = b.dir(docs, "Virtual Machines");
    b.files(vms, &[
        ("Ubuntu 24.04.vhdx", 6_400 * MIB),
        ("Win11 Test.vhdx", 3_800 * MIB),
        ("snapshot-2026-11-28.vhd", 1_900 * MIB),
    ]);
    b.files(docs, &[
        ("Complete Works.pdf", 380 * MIB),
        ("backup-2026-10.tar", 1_400 * MIB),
        ("annual-report-2025.pdf", 46 * MIB),
    ]);
    b.scatter(docs, 64, "doc", &["pdf", "docx", "xlsx", "pptx", "md", "txt", "csv"], 20 * KIB, 28 * MIB, 64);

    let pictures = b.dir(me, "Pictures");
    let lightroom = b.dir(pictures, "Lightroom");
    b.files(lightroom, &[
        ("DSC_4821.dng", 92 * MIB), ("DSC_4822.dng", 88 * MIB), ("DSC_4823.dng", 90 * MIB),
        ("DSC_4824.dng", 94 * MIB), ("DSC_4825.dng", 86 * MIB), ("DSC_4826.dng", 91 * MIB),
    ]);
    b.scatter(pictures, 56, "IMG", &["jpg", "jpeg", "raw", "png", "heic"], 1_200 * KIB, 48 * MIB, 65);
    let screenshots = b.dir(pictures, "Screenshots");
    b.scatter(screenshots, 40, "screenshot", &["png"], 200 * KIB, 9 * MIB, 66);

    let videos = b.dir(me, "Videos");
    b.files(videos, &[
        ("Feis-Phaislig-10-Year-Concert.mp4", 1_260 * MIB),
        ("holiday-2025-4k.mkv", 4_800 * MIB),
        ("gamedev-timelapse.mp4", 1_900 * MIB),
        ("drone-coastline.mov", 2_600 * MIB),
    ]);
    b.scatter(videos, 18, "clip", &["mp4", "mkv", "mov"], 80 * MIB, 640 * MIB, 67);

    let desktop = b.dir(me, "Desktop");
    b.scatter(desktop, 20, "desk", &["zip", "exe", "lnk", "png", "svg", "txt"], 8 * KIB, 420 * MIB, 68);
    let music = b.dir(me, "Music");
    b.scatter(music, 90, "track", &["mp3", "flac", "wav", "m4a"], 2_400 * KIB, 38 * MIB, 69);
    let cargo = b.nested(me, &[".cargo", "registry", "cache"]);
    b.scatter(cargo, 180, "crate", &["crate"], 30 * KIB, 8 * MIB, 70);
    let ollama = b.nested(me, &[".ollama", "models", "blobs"]);
    b.files(ollama, &[
        ("sha256-8f9c1b2d7e4a6f01b3c5d7e9a1b2c3d4", 4_100 * MIB),
        ("sha256-2b7e151628aed2a6abf7158809cf4f3c", 2_600 * MIB),
        ("sha256-6a09e667f3bcc908b2fb1366ea957d3e", 1_250 * MIB),
        ("sha256-9f86d081884c7d659a2feaa0c55ad015", 460 * MIB),
    ]);
    let huggingface = b.nested(me, &[".cache", "huggingface", "hub"]);
    b.scatter(huggingface, 26, "model", &["safetensors", "bin", "json"], 40 * MIB, 460 * MIB, 71);

    let public = b.dir(users, "Public");
    b.scatter(public, 20, "pub", &["txt", "png", "pdf"], 20 * KIB, 12 * MIB, 72);
    let default_user = b.dir(users, "Default");
    b.scatter(default_user, 16, "default", &["dat", "json", "png"], 4 * KIB, 3 * MIB, 73);
}

fn build_program_files(b: &mut Builder, root: u32) {
    let pf = b.dir(root, "Program Files");
    let adobe = b.dir(pf, "Adobe");
    let ps = b.dir(adobe, "Adobe Photoshop 2026");
    b.files(ps, &[
        ("Photoshop.exe", 46 * MIB), ("CameraRaw.8bi", 112 * MIB),
        ("libmmd.dll", 68 * MIB), ("Icon.pak", 34 * MIB),
    ]);
    b.scatter(ps, 260, "ps", &["dll", "8bi", "exe", "dat", "pak", "png"], 40 * KIB, 82 * MIB, 81);
    let ae = b.nested(adobe, &["Adobe After Effects 2026", "Support Files"]);
    b.scatter(ae, 180, "ae", &["dll", "exe", "dat", "aex", "pak"], 40 * KIB, 96 * MIB, 82);
    let premiere = b.dir(adobe, "Adobe Premiere Pro 2026");
    b.scatter(premiere, 210, "pr", &["dll", "exe", "dat", "pak", "epr"], 40 * KIB, 88 * MIB, 83);
    let adobe_common = b.dir(adobe, "Adobe Creative Cloud");
    b.scatter(adobe_common, 120, "cc", &["dll", "exe", "pak", "json"], 40 * KIB, 66 * MIB, 84);

    let office = b.dir(pf, "Microsoft Office");
    let root16 = b.nested(office, &["root", "Office16"]);
    b.files(root16, &[
        ("WINWORD.EXE", 22 * MIB), ("EXCEL.EXE", 34 * MIB), ("POWERPNT.EXE", 29 * MIB),
        ("OUTLOOK.EXE", 38 * MIB), ("mso20win32client.dll", 72 * MIB),
    ]);
    b.scatter(root16, 170, "office", &["dll", "exe", "olb", "rll", "vba"], 20 * KIB, 42 * MIB, 85);
    let office_data = b.nested(office, &["root", "vfs", "Microsoft Shared", "OFFICE16"]);
    b.scatter(office_data, 60, "vfs", &["dll", "dat"], 30 * KIB, 36 * MIB, 86);

    let docker = b.nested(pf, &["Docker", "Docker", "resources"]);
    b.files(docker, &[
        ("Docker Desktop.exe", 38 * MIB), ("com.docker.backend.exe", 44 * MIB), ("vpnkit.exe", 21 * MIB),
    ]);
    b.scatter(docker, 150, "docker", &["dll", "exe", "js", "pak", "bin"], 40 * KIB, 72 * MIB, 87);

    let jetbrains = b.dir(pf, "JetBrains");
    let clion = b.dir(jetbrains, "CLion 2026.1");
    b.scatter(clion, 130, "clion", &["jar", "dll", "exe", "class", "so"], 20 * KIB, 90 * MIB, 88);
    let pycharm = b.dir(jetbrains, "PyCharm 2026.1");
    b.scatter(pycharm, 120, "pycharm", &["jar", "dll", "exe", "class", "so"], 20 * KIB, 84 * MIB, 89);
    let webstorm = b.dir(jetbrains, "WebStorm 2026.1");
    b.scatter(webstorm, 110, "webstorm", &["jar", "dll", "exe", "class", "so"], 20 * KIB, 72 * MIB, 90);

    let blender = b.nested(pf, &["Blender Foundation", "Blender 5.2"]);
    b.files(blender, &[("blender.exe", 112 * MIB), ("blender.crt", 24 * MIB)]);
    b.scatter(blender, 120, "blender", &["dll", "py", "dat", "exr", "png"], 20 * KIB, 62 * MIB, 91);

    let steam = b.nested(pf, &["Steam", "steamapps", "common"]);
    let steamworks = b.dir(steam, "Steamworks Shared");
    b.scatter(steamworks, 40, "redist", &["exe", "dll", "msi", "cab"], 400 * KIB, 180 * MIB, 92);
    b.scatter(steam, 50, "steamlib", &["dll", "exe", "bin", "dat"], 60 * KIB, 140 * MIB, 93);

    let git = b.dir(pf, "Git");
    b.scatter(git, 180, "git", &["exe", "dll", "pack", "idx", "mo"], 8 * KIB, 22 * MIB, 94);
    let node = b.dir(pf, "nodejs");
    b.scatter(node, 40, "node", &["exe", "dll", "js", "h"], 8 * KIB, 32 * MIB, 95);
    let python = b.dir(pf, "Python311");
    b.scatter(python, 260, "py", &["py", "pyd", "dll", "pyc", "lib"], 6 * KIB, 14 * MIB, 96);
    let dotnet = b.dir(pf, "dotnet");
    b.scatter(dotnet, 140, "dotnet", &["dll", "exe", "json", "xml", "so"], 12 * KIB, 24 * MIB, 97);
    let firefox = b.dir(pf, "Mozilla Firefox");
    b.scatter(firefox, 60, "ff", &["dll", "exe", "pak", "dat", "ja"], 20 * KIB, 42 * MIB, 98);
    let sevenzip = b.dir(pf, "7-Zip");
    b.scatter(sevenzip, 18, "7z", &["exe", "dll", "chm"], 40 * KIB, 8 * MIB, 99);
    let common = b.dir(pf, "Common Files");
    b.scatter(common, 160, "common", &["dll", "exe", "ocx", "tlb"], 12 * KIB, 26 * MIB, 100);
}

fn build_program_files_x86(b: &mut Builder, root: u32) {
    let pf = b.dir(root, "Program Files (x86)");
    let steam = b.dir(pf, "Steam");
    let common = b.nested(steam, &["steamapps", "common"]);
    let stardew = b.dir(common, "Stardew Valley");
    b.scatter(stardew, 30, "stardew", &["xnb", "dll", "exe", "png", "wav"], 20 * KIB, 24 * MIB, 101);
    let terraria = b.dir(common, "Terraria");
    b.scatter(terraria, 24, "terraria", &["xnb", "dll", "exe", "png", "wav"], 20 * KIB, 18 * MIB, 102);
    let tmod = b.dir(common, "tModLoader");
    b.scatter(tmod, 34, "tmod", &["tmod", "dll", "exe", "png", "wav"], 20 * KIB, 34 * MIB, 103);
    let workshop = b.nested(steam, &["steamapps", "workshop"]);
    b.scatter(workshop, 80, "workshop", &["bin", "pak", "png", "json"], 40 * KIB, 280 * MIB, 104);
    b.scatter(steam, 110, "steam", &["dll", "exe", "pak", "dat", "js"], 20 * KIB, 64 * MIB, 105);

    let edge = b.nested(pf, &["Microsoft", "Edge", "Application", "136.0.3240.64"]);
    b.files(edge, &[("msedge.dll", 224 * MIB), ("msedge.exe", 4 * MIB)]);
    b.scatter(edge, 55, "edge", &["dll", "pak", "bin", "dat", "js"], 30 * KIB, 32 * MIB, 106);
    let google = b.nested(pf, &["Google", "Chrome", "Application", "136.0.7103.93"]);
    b.files(google, &[("chrome.dll", 196 * MIB), ("chrome.exe", 3 * MIB)]);
    b.scatter(google, 44, "chrome", &["dll", "pak", "bin", "dat", "js"], 30 * KIB, 28 * MIB, 108);
    let common86 = b.dir(pf, "Common Files");
    b.scatter(common86, 120, "x86common", &["dll", "exe", "ocx", "tlb"], 8 * KIB, 18 * MIB, 109);
    let kits = b.nested(pf, &["Windows Kits", "10"]);
    b.scatter(kits, 140, "kits", &["dll", "exe", "lib", "h", "winmd"], 12 * KIB, 28 * MIB, 110);
}

fn build_program_data(b: &mut Builder, root: u32) {
    let pd = b.dir(root, "ProgramData");
    let docker = b.dir(pd, "Docker");
    b.scatter(docker, 40, "dockerdata", &["vhdx", "tar", "json", "log", "db"], 100 * KIB, 920 * MIB, 111);
    let pkg_cache = b.dir(pd, "Package Cache");
    b.scatter(pkg_cache, 70, "vcredist", &["exe", "msi", "msp", "cab"], 800 * KIB, 160 * MIB, 112);
    let nvidia = b.dir(pd, "NVIDIA Corporation");
    b.scatter(nvidia, 54, "nvidia", &["dll", "exe", "dat", "log", "bin"], 80 * KIB, 124 * MIB, 113);
    let defender = b.nested(pd, &["Microsoft", "Windows Defender"]);
    let platform = b.nested(defender, &["Platform", "4.18.26010.5-0"]);
    b.files(platform, &[("MsMpEng.exe", 84 * MIB), ("mpengine.dll", 212 * MIB)]);
    let defs = b.dir(defender, "Definition Updates");
    b.files(defs, &[("mpasbase.vdm", 146 * MIB), ("mpavbase.vdm", 112 * MIB)]);
    b.scatter(defender, 110, "defender", &["dll", "bin", "vdm", "sqlite", "log"], 20 * KIB, 24 * MIB, 114);
    let search = b.nested(pd, &["Microsoft", "Search", "Data", "Applications", "Windows"]);
    b.files(search, &[("Windows.edb", 1_640 * MIB), ("Apps.edb", 620 * MIB)]);
    let choco = b.dir(pd, "Chocolatey");
    b.scatter(choco, 80, "choco", &["nupkg", "exe", "ps1", "dll", "zip"], 8 * KIB, 62 * MIB, 115);
    let adobe = b.dir(pd, "Adobe");
    b.scatter(adobe, 70, "adobe", &["dat", "dll", "bin", "log", "json"], 16 * KIB, 68 * MIB, 116);
    let gsudo = b.nested(pd, &["chocolatey", "lib", "gsudo"]);
    b.scatter(gsudo, 10, "gsudo", &["exe", "dll", "ps1"], 20 * KIB, 2 * MIB, 117);
    let start_menu = b.nested(pd, &["Microsoft", "Windows", "Start Menu", "Programs"]);
    b.scatter(start_menu, 8, "menu", &["lnk"], 1 * KIB, 8 * KIB, 118);
    b.scatter(pd, 60, "pd", &["dat", "log", "json", "bin", "db"], 4 * KIB, 8 * MIB, 119);
}

fn build_games(b: &mut Builder, root: u32) {
    let games = b.dir(root, "Games");
    let cp = b.dir(games, "Cyberpunk 2077");
    let archive = b.nested(cp, &["archive", "pc", "content"]);
    b.files(archive, &[
        ("basegame_1_engine.archive", 9_240 * MIB),
        ("basegame_2_mainmenu.archive", 6_180 * MIB),
        ("basegame_4_gamedata.archive", 8_720 * MIB),
        ("basegame_3_nightcity.archive", 7_540 * MIB),
        ("basegame_5_nightcity2.archive", 5_360 * MIB),
        ("basegame_8_audio.archive", 4_240 * MIB),
        ("patch_2_0.archive", 2_940 * MIB),
    ]);
    let ep1 = b.nested(archive, &["ep1"]);
    b.files(ep1, &[
        ("ep1_1_main.archive", 5_820 * MIB),
        ("ep1_2_content.archive", 4_160 * MIB),
        ("ep1_3_audio.archive", 2_210 * MIB),
    ]);
    let audio_dir = b.dir(archive, "audio");
    b.scatter(audio_dir, 36, "audio", &["wem", "bnk", "ogg"], 2 * MIB, 220 * MIB, 121);
    let bin = b.nested(cp, &["bin", "x64"]);
    b.files(bin, &[
        ("Cyberpunk2077.exe", 168 * MIB),
        ("Cyberpunk2077.release.dll", 92 * MIB),
        ("amdvlk64.dll", 34 * MIB),
        ("vulkan_pipeline.bin", 124 * MIB),
    ]);
    let engine = b.dir(cp, "engine");
    b.scatter(engine, 48, "engine", &["dll", "bin", "ini", "pak", "json"], 12 * KIB, 42 * MIB, 122);
    let mods = b.dir(cp, "mods");
    b.scatter(mods, 12, "mod", &["archive", "bin", "json"], 1 * MIB, 160 * MIB, 123);

    let er = b.dir(games, "Elden Ring");
    let game = b.dir(er, "Game");
    b.files(game, &[
        ("Data0.bdt", 4_620 * MIB), ("Data1.bdt", 3_980 * MIB), ("Data2.bdt", 3_120 * MIB),
        ("Data3.bdt", 2_840 * MIB), ("regulation.bin", 24 * MIB),
    ]);
    b.scatter(game, 60, "data", &["bdt", "dcx", "bnd", "bin", "tpf"], 2 * MIB, 420 * MIB, 124);
    let er_sound = b.dir(er, "sound");
    b.scatter(er_sound, 18, "sound", &["bnk", "fsb", "ogg"], 10 * MIB, 140 * MIB, 125);
    let sekiro = b.dir(games, "Sekiro");
    b.scatter(sekiro, 44, "sekiro", &["bdt", "dcx", "bnd", "exe", "dll"], 2 * MIB, 380 * MIB, 126);
    let hollow = b.dir(games, "Hollow Knight");
    b.scatter(hollow, 28, "hk", &["assets", "dll", "exe", "ogg", "png"], 1 * MIB, 84 * MIB, 127);
    let celeste = b.dir(games, "Celeste");
    b.scatter(celeste, 16, "celeste", &["bin", "png", "ogg", "exe"], 400 * KIB, 42 * MIB, 128);
}

fn build_root_files(b: &mut Builder, root: u32) {
    b.files(root, &[
        ("pagefile.sys", 16 * GIB),
        ("hiberfil.sys", 12 * GIB + 700 * MIB),
        ("swapfile.sys", 1 * GIB),
        ("$MFT", 2 * GIB + 420 * MIB),
        ("$LogFile", 256 * MIB),
        ("$UsnJrnl", 128 * MIB),
        ("$Bitmap", 84 * MIB),
        ("$Secure", 38 * MIB),
        ("$Boot", 1 * MIB),
        ("$Volume", 1 * MIB),
        ("$AttrDef", 1 * MIB),
        ("$UpCase", 1 * MIB),
    ]);
    let extend = b.dir(root, "$Extend");
    b.files(extend, &[("$ObjId", 6 * MIB), ("$Quota", 2 * MIB), ("$Reparse", 1 * MIB), ("$UsnJrnl", 128 * MIB)]);
    let recovery = b.dir(root, "Recovery");
    b.scatter(recovery, 12, "recovery", &["log", "dat", "wim"], 200 * KIB, 180 * MIB, 131);
    let svi = b.dir(root, "System Volume Information");
    b.files(svi, &[("{3808876b-c176-4e48-b7ae-04046e6cc752}", 680 * MIB)]);
    b.scatter(svi, 8, "restore", &["dat", "log"], 100 * KIB, 64 * MIB, 132);
    let perf = b.dir(root, "PerfLogs");
    b.scatter(perf, 8, "perf", &["etl", "log"], 10 * KIB, 4 * MIB, 133);
    let config_msi = b.dir(root, "Config.Msi");
    b.scatter(config_msi, 10, "rbf", &["rbf", "rbs"], 20 * KIB, 8 * MIB, 134);
}

/// Build the synthetic C: scan. Deterministic, so headless snapshots and tests stay stable.
pub fn demo_result() -> ScanResult {
    let mut b = Builder::new();
    let root = 0u32;
    build_windows(&mut b, root);
    build_users(&mut b, root);
    build_program_files(&mut b, root);
    build_program_files_x86(&mut b, root);
    build_program_data(&mut b, root);
    build_games(&mut b, root);
    build_root_files(&mut b, root);

    let entries = b.entries.len() as u64;
    let meta = ScanMeta {
        engine: Engine::NtfsMft,
        volume_root: "C:\\".into(),
        volume_name: "OS".into(),
        volume_label: "Windows".into(),
        file_system: "NTFS".into(),
        serial: 0x4A1D_9C3E_7B52_10F8,
        total_bytes: 647_456_878_592,
        free_bytes: 52_606_648_320,
        bytes_per_cluster: 4096,
        elapsed_ms: 842.0,
        scan_ms: 611.0,
        records_total: 3_482_113,
        records_live: entries,
        records_corrupt: 3,
        mft_read_bytes: 3_565_683_712,
        allocated_is_estimate: false,
        elevated: true,
        engine_note: None,
        requested_path: "C:\\".into(),
        error_count: 0,
        errors: Vec::new(),
        orphan_files: 0,
    };
    build_tree(b.entries, 0, "C:".into(), meta, &[])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_volume_is_populated_and_consistent() {
        let r = demo_result();
        assert!(r.nodes.len() > 5_000, "demo should exercise virtualization: {}", r.nodes.len());
        assert!(r.nodes[0].files > 5_000);
        assert!(r.nodes[0].allocated > 300 * GIB, "demo volume allocated = {}", r.nodes[0].allocated);
        let top: Vec<&str> = r.children_of(0).iter().take(5).map(|&id| &*r.nodes[id as usize].name).collect();
        assert!(top.contains(&"Windows") && top.contains(&"Users") && top.contains(&"Games"), "{top:?}");
        let games = r.find_dir(&["Games".into()]).unwrap();
        let cp = r.find_dir(&["Games".into(), "Cyberpunk 2077".into()]).unwrap();
        assert!(r.nodes[cp as usize].allocated > 40 * GIB);
        assert_eq!(r.nodes[cp as usize].parent, games);
        assert!(r.top_files.len() >= 20);
    }
}