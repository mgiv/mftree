# MFTree

MFTree is a fast Windows storage analyser in the spirit of WizTree and WinDirStat. It is written in Rust and uses [Rune](https://github.com/anomalyco/rune) for its desktop interface. On NTFS volumes it reads the Master File Table (`$MFT`) directly; when raw volume access is unavailable (not elevated, non-NTFS, or another OS) it falls back to a parallel directory walker.

Four linked views share one scan: **Treemap**, **Browser**, **Tree** and **Top files**. A global search works across the whole scan.

![MFTree treemap](docs/screenshots/demo.png)

| Browser | Tree | Top files |
| --- | --- | --- |
| ![Browser](docs/screenshots/browser-cyberpunk.png) | ![Tree](docs/screenshots/tree.png) | ![Top files](docs/screenshots/files.png) |

![Browser with full breadcrumb and .. parent row](docs/screenshots/deep.png)

![Delete confirmation dialog](docs/screenshots/delete.png)

## Features

- **Direct NTFS MFT scanner** — opens the volume read-only (`\\.\C:`), asks NTFS for its geometry and `$MFT` location, decodes `$MFT`'s own data runs, then splits the MFT stream into 32 MiB chunks. A pool of workers reads and parses chunks concurrently (each worker opens its own volume handle so the drive sees several reads at once); names are moved straight into the tree and children are stored in one flat CSR array.
  - Applies the update-sequence fixup to every 1 KiB record and tolerates torn/corrupt records.
  - Picks the long Win32 `$FILE_NAME` over an 8.3 DOS alias.
  - Reads the unnamed `$DATA` attribute for logical size and allocated bytes, including resident, non-resident, compressed and sparse files.
  - Leaves out NTFS metadata records 0–15 (`$MFT`, `$LogFile`, `$Bitmap`, `$Extend`, …).
  - Attaches orphan records to the root so deleted/stale parent references do not lose data, and reports corrupt-record and orphan counts.
- **Parallel directory-walker fallback** — Rayon work-stealing walk using `std::fs`; skips symlinks and reparse points (junction/cloud placeholders), rounds sizes to the volume cluster size, and records unreadable paths. The UI shows an amber notice whenever the fallback was used and why.
- **Treemap** — squarified nested treemap over the current folder. Cells are laid out in a fixed reference space with fractional coordinates, nested down four levels; small children collapse into a `+N more` tile. Single click on a folder tile or its header strip drills into that folder (its children fill the map); single click on a file selects it; double click a file reveals it in its parent folder in Browser. Container frames are not interactive themselves, so moving or clicking across the gaps between nested tiles never highlights or selects the outer folder — only a container's header strip opens or selects it (and right-click opens its context menu).
- **Browser** — ncdu/gdu-style directory table with full breadcrumb paths, share bars, per-row percent and allocated/logical size. A leading `..` row goes up one folder (every folder except the drive root). Single-click a folder to enter it; single-click a file to select it. Sort by **Largest**, **Name** or **Most items**. Search runs across every scanned node and ranks matches by size; the result list is virtualised.
- **Tree** — collapsible directory tree, flattened into virtual rows; Enter/Right expands a folder, Left collapses or goes up.
- **Top files** — the 1,500 largest files inside the scanned scope, ranked, with category and path; Enter reveals the file in Browser.
- **Top-row tabs** — Treemap, Browser, Tree and Top files live in the title header at the top of the window.
- **Context menus** — right-click any treemap tile (including nested tiles and `+N more`) or any row in Browser, Tree or Top files; the Menu key / Shift+F10 opens the same menu on a focused row. Actions: open in MFTree, open in Explorer / Show in Explorer, Copy path, Copy name, Move to Recycle Bin and Delete permanently. Root drives offer no delete. Deletes open a themed confirmation dialog and run on a worker thread, so large folder trees do not freeze the window. MFT scans refresh automatically afterwards and keep the current folder and search; directory-walk scans leave the snapshot in place and ask for F5. The Delete key opens the Recycle Bin confirmation for the selected row.
- **Allocated / Logical switch** — recomputes every view, ranking and search result for the chosen metric.
- **Live scan progress** — phase, fraction, detail, elapsed time and engine while scanning, with an Elevate shortcut when running unelevated.
- **Drive pills** — every mounted drive with free space and usage bar; click to scan that drive.
- **App icon and title** — custom mint/blue treemap mark embedded in the executable and used for the title bar, taskbar, Alt+Tab and Start Menu shortcut.
- **Keyboard** — `1`–`4` switch views, `↑`/`↓` or `j`/`k` move, `Home`/`End`, `Enter` open/expand, `Backspace`/`Left` go up, `F5` rescan, `Ctrl+F` or `/` focus search, `Esc` clear search/selection.

![Scanning](docs/screenshots/scanning.png)

## Build and run

Requirements: Windows 10/11, a Rust toolchain with Edition 2024 support, and a GPU supported by Rune. The first build compiles Rune from its pinned git revision and takes a few minutes.

```powershell
cd mftree
cargo build --release
.\target\release\mftree.exe
```

`.cargo/config.toml` selects `rust-lld` for faster MSVC links.

On a normal desktop launch the app asks for elevation once (UAC) so it can use the MFT path. If the prompt is cancelled it continues non-elevated and falls back to the walker; the header and scanning card then offer an **Elevate** button. Pass `--no-elevate` (or set `MFTREE_NO_ELEVATE=1`) to skip UAC entirely. `MFTREE_PATH` sets the initial scan target.

The executable uses the console subsystem so CLI output works in PowerShell, cmd and pipes. Interactive GUI launches call `FreeConsole` before opening the window, so double-clicking does not leave a console behind. `--elevated` is an internal flag added by the self-relaunch.

## Install

On Windows the app can be installed per-user with the [`app-publish`](https://github.com/mgiv/app-publish) framework (distributed in its own repository). Its MFTree manifest (`examples\mftree\publish.toml` in that repository) points back at this project:

```powershell
cd app-publish
app-publish plan    --manifest examples\mftree\publish.toml --json
app-publish verify  --source --smoke --manifest examples\mftree\publish.toml --json
app-publish install --manifest examples\mftree\publish.toml --json
app-publish update  --manifest examples\mftree\publish.toml --json
app-publish status  --manifest examples\mftree\publish.toml --json
app-publish verify  --manifest examples\mftree\publish.toml --json
app-publish rollback | uninstall --manifest examples\mftree\publish.toml --json
```

The install is per-user and needs no admin rights. It copies `mftree.exe` and `mftree.ico` into `%LOCALAPPDATA%\Programs\mgiv.MFTree\app` (with the framework's `.app-publish.json` ownership marker and state in `%LOCALAPPDATA%\app-publish\state\mgiv.MFTree.json`), creates the Start Menu shortcut `MFTree.lnk` (working directory, icon, description and AppUserModelID `mgiv.MFTree`), writes the standalone uninstaller to `%LOCALAPPDATA%\app-publish\uninstallers\mgiv.MFTree.ps1`, and registers **MFTree** under **Settings > Apps > Installed apps** (`HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\mgiv.MFTree`). Updates use a staged atomic swap and keep the previous version for `app-publish rollback`.

The manifest's smoke test launches with `--no-elevate` because a normal shortcut launch asks for UAC by design; the smoke test cannot answer a UAC prompt and checks the unelevated directory-walk fallback instead.

Without `app-publish`, `install.ps1` in this folder is a standalone per-user installer for the release build: it copies `mftree.exe` and `mftree.ico` to `%LOCALAPPDATA%\Programs\MFTree`, creates `MFTree.lnk` and registers **MFTree** under `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\MFTree`. It writes no ownership marker, so remove an old copy installed by it with its own uninstaller before switching to `app-publish`.

The app icon is generated by `assets/make_icon.py` (Pillow) as a multi-resolution `assets/mftree.ico` plus `assets/icon-256.png`. `build.rs` compiles `mftree.rc` with the Windows SDK `rc.exe` and links the icon and version info into `mftree.exe`, so Explorer shows the icon and file properties show "MFTree - fast NTFS storage analyser". At runtime the window, taskbar and Alt+Tab icon come from that embedded resource via Rune's `set_app_icon_resource(1)`; if the resource was not linked, the app falls back to Rune's `set_app_icon` with the PNG.

## Command-line interface

```powershell
mftree [gui options]                        # open the desktop app
mftree scan [path] [--json] [--walk | --mft] [--top N]
mftree drives [--json]
mftree help [scan | drives]
mftree version
```

- `scan` with no path scans the first NTFS drive. Relative paths, `%VARIABLES%` and bare drive letters (`D:`) are expanded, and `--` ends option parsing so a path may start with `-`. `--top N` (or `--top=N`, 1–500, default 25) sets how many rows the largest-children and largest-files lists show.
- Default engine is Auto: try the MFT on NTFS, fall back to the walker with `engine_note` set and a `Note:` line in the text report. `--mft` requires the MFT and exits 1 with a clear message when it is unavailable (for example without elevation, with a hint to use `--walk`); combining `--mft` and `--walk` is a usage error. `--walk` forces the directory walker.
- Text output prints the scope path, engine, size, contents and volume, then aligned `Largest children` (`SIZE`, `SHARE`, `ITEMS`, `NAME`) and `Largest files` (`SIZE`, `SHARE`, `PATH`) tables, each ending with `... and N more` when `--top` cut the list short.
- Progress goes to stderr only: live redraws when stderr is a terminal, one line per phase when redirected, nothing for scans that finish in under 150 ms, and nothing at all with `--json`.
- `--json` prints one compact JSON object on stdout: `ok`, `engine`, `volume`, `scope`, timings, record counters, `mft_read_bytes`, `engine_note`, `error_count`/`errors`, `orphan_files`, `top_dirs` (the largest direct children of the scope, files and folders, each with `is_dir` and `share_of_scope_pct`) and `top_files` (largest files with path and `share_of_scope_pct`). A failed scan prints `{"ok":false,"path":...,"error":...}` and exits 1.
- `drives` prints an aligned table (`DRIVE`, `FS`, `LABEL`, `FREE`, `TOTAL`, `USED`, `ROOT`) or a compact JSON array with one object per drive, including `removable` and `ntfs`.
- Exit codes: 0 success, 1 scan failed, 2 invalid usage. Unknown commands and options are usage errors instead of opening the desktop app; only no arguments, `gui`, or the documented GUI/tooling flags launch it.
- The CLI does not self-elevate. To use the MFT from a script, start from an elevated terminal or wrap the call with `gsudo`.

```powershell
# Elevated MFT scan of C: as JSON, sorted top lists
gsudo mftree scan C:\ --mft --json

# Force the walker on any folder (works unelevated)
mftree scan D:\Games --walk --top 10

# Largest children in the current folder, as compact JSON for a script
mftree scan . --walk --json --top=5
```

## Development snapshots

Debug builds enable Rune's headless tooling. Headless runs never trigger UAC.

```powershell
cargo run -- --scene demo --snap out.png --size 1440x900 --theme dark
```

Scenes: `demo` (Treemap), `browser`, `cyberpunk` (Treemap at Games\Cyberpunk 2077), `browser-cyberpunk`, `tree`, `files`, `search`, `scanning`, `deep` (deep breadcrumb with a `..` row), `delete` (Recycle Bin confirmation dialog). They render a deterministic synthetic volume from `src/scanner/demo.rs`, so no real files are touched. Release builds omit Rune's tooling feature and do not accept `--snap`/`--scene`.

```powershell
cargo test
```

The test suite runs the library unit tests plus process-level CLI tests in `tests/cli.rs` that invoke the built binary for help, version, walk scans (text and JSON), scan failures, usage errors and drives.

## Measured on this machine

Ryzen 5 5600 (6 cores / 12 threads), 16 GB RAM, Windows 11, release build.

| Target | Engine | Records (total / live / corrupt) | Data read | Read + parse | Total | Result |
| --- | --- | --- | --- | --- | --- | --- |
| `C:\` (647 GB NTFS) | NTFS MFT, elevated | 4,620,544 / 3,430,275 / 112 | 4.73 GB | 4.4 s | 5.7 s | 2,881,291 files, 548,983 folders, 453.6 GB allocated / 456.5 GB logical |
| `D:\` (343 GB NTFS) | NTFS MFT, elevated | 47,104 / 44,214 / 70 | 48.2 MB | 0.056 s | 0.072 s | 41,623 files, 2,590 folders, 206.6 GB allocated / 206.5 GB logical |

- **Scanning pipeline:** the MFT is split into 32 MiB chunks read and parsed by 4 worker threads (each with its own volume handle); `build_tree` took about 0.5–0.6 s for 3.43 million live records. Raw volume reads topped out around 1.1 GB/s regardless of worker count, chunk size, buffered vs unbuffered reads, or `FILE_FLAG_SEQUENTIAL_SCAN`, which puts a hardware floor of roughly 4.3 s on reading `C:\`'s 4.73 GB MFT. A plain file read from the same SSD measured about 1.8 GB/s. `D:\` (48 MB MFT) finishes in 0.072 s.
- **Scope cross-check:** scanning `src` through the elevated MFT reader produced the same totals as the directory walker: 303,104 bytes allocated, 265,467 bytes logical, 19 files, 2 folders, identical largest-child and top-file rankings. (The MFT reader requires elevation, so this was run from an elevated shell with `--mft`.)
- **Fallback:** run unelevated, Auto mode on `src` reports `engine = directory_walk` with `MFT scan unavailable (Administrator access is required to read the NTFS Master File Table); used the directory walker.`
- **Live GUI checks:** started unelevated on a scratch folder via `MFTREE_PATH`; verified the window icon, top-row tabs, single-click folder entry, the leading `..` row going back up, and the `--no-elevate` launch producing one window with no console left behind. The elevated live window was also checked on a real `C:\` MFT scan.
- **Publishing (app-publish):** the MFTree manifest was exercised with `plan`, `verify --source`, `verify --source --smoke`, `install`, `status`, `verify`, `verify --smoke` (25/25 checks), `update` (idempotent no-op and a payload update that kept the previous build), two `rollback`s, `uninstall` (`complete=true`, no leftovers) and reinstall. The installed exe was also run elevated to scan `D:\` with the MFT engine.
- **Context menus (live check):** right-clicked Browser rows (normal and search results), nested treemap tiles, Tree rows and the `..` parent row; Copy path/name, Open in MFTree and the delete dialog (Cancel, Escape, confirm) were exercised against a scratch folder. Recycle Bin delete removed the file and folder trees, permanent delete removed a read-only-capable file, the toast appeared and expired on its own, F5 refreshed the list, and F5 kept the current folder after a rescan.
- **Tests:** `cargo test` passes 34 unit tests and 5 process-level CLI tests. Unit tests cover MFT fixups, attribute/runlist parsing, name-namespace preference, compressed/sparse sizes, tree aggregation, walker, path normalisation, CLI argument parsing (including `--top=N`, `--`, conflicting engines and GUI flag detection), CLI JSON shape and shares, formatting, context-menu item sets, root full paths, Windows clipboard round-trip, permanent delete including read-only files, and Recycle Bin delete on a temp file. The CLI integration tests run the real binary for help/version, `--walk` scans in text and JSON, missing-path failures and `drives`.
- **CLI check:** `mftree scan D:\ --walk --top 3` walked the drive in 192 ms, printed the aligned children/files tables with `... and N more` footers, and kept progress on stderr only; `mftree scan src --mft` without elevation exited 1 with the elevation hint; unknown commands and flags exit 2 instead of opening the GUI.

## Project layout

```text
src/
  main.rs              entry point: CLI dispatch, UAC relaunch, console detach, GUI launch
  cli.rs               mftree scan / drives / help / version, argument parsing, JSON and text reports, progress
  format.rs            byte/count/time formatting, file categories, case-insensitive search
  lib.rs               library exports
  scanner/
    mft.rs             pure MFT record parser: fixup, $FILE_NAME, $DATA, data runs
    ntfs.rs            Windows raw-volume reader and multi-worker chunk pipeline
    walk.rs            Rayon directory-walk fallback
    model.rs           tree builder, aggregation, scope selection, top files
    sys.rs             drives, volume info, elevation, console detach, clipboard, Explorer, delete helpers
    mod.rs             engine choice, fallback logic, path normalisation
    demo.rs            synthetic demo volume for scenes and tests (including the `deep` path scene)
  app/
    mod.rs             UI state, scan worker, navigation, search, keys, scenes, startup
    actions.rs         context menus, open/copy/delete actions, confirmation dialog, toast
    chrome.rs          header, drive pills, toolbar, tabs, footer, scanning/failed cards
    treemap.rs         squarified treemap and cell rendering
    browser.rs         Browser and search results (virtual rows)
    tree.rs            collapsible tree (virtual rows)
    files.rs           Top files view (virtual rows)
    widgets.rs         shared controls and icons
    theme.rs           palette, category/directory colours, custom SVG icons
assets/                mftree.ico, icon-256.png and make_icon.py (icon generator)
build.rs               embeds the icon and version info with the Windows SDK rc.exe
mftree.rc              icon + VERSIONINFO resource script
install.ps1            standalone per-user installer (Start Menu shortcut, Apps entry, uninstaller)
docs/screenshots/      renders of each headless scene
docs/agent-app-publishing-feedback.md   notes for a reusable app-publishing tool
tests/cli.rs           process-level CLI tests (help, scans, errors, drives)
Cargo.toml             pinned Rune git revision, Rayon, serde, windows-sys
.cargo/config.toml     rust-lld on MSVC
```

## Permissions and limitations

- Reading `\\.\C:` needs an administrator token. The MFT reader opens the volume read-only (`GENERIC_READ`); delete and open actions go through the normal Windows file and shell APIs.
- Moving to the Recycle Bin uses `SHFileOperationW`, which is limited to MAX_PATH (260 characters); anything longer reports an error and must be deleted permanently. If the Recycle Bin is unavailable (for example on some removable or network volumes), the dialog shows the error and leaves the confirmation open.
- Files with alternate data streams are listed once by their unnamed stream.
- Files whose unnamed `$DATA` lives only in an attribute-list extension record (rare, heavily fragmented records) are counted from their base record only.
- Hard links are counted once per MFT record, using the preferred `$FILE_NAME`. The walker counts each path it visits. This can make totals differ slightly from tools that count every link.
- The MFT reader excludes NTFS metadata records 0–15, so the tree sum can be smaller than the drive's used space shown in the header (which comes from the volume bitmap via `GetDiskFreeSpaceExW`).
- Resident file data is cluster-rounded in "allocated" so MFT and walker numbers agree; compressed and sparse files report the bytes really occupied on disk.
- The directory walker skips reparse points and symlinks to avoid loops, and cannot read folders it lacks permission for (counted in `error_count`).
- Rune is pre-release and pinned to revision `2d290c880c392249b4452c8865fdda2c8ea63514`.

## License

MIT — see [LICENSE](LICENSE).
