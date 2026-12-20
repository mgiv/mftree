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
- **Parallel directory-walker fallback** — Rayon work-stealing walk using `std::fs`; skips symlinks and reparse points (junction/cloud placeholders), rounds sizes to the volume cluster size, and records unreadable paths. The UI shows an amber notice whenever the fallback was used and why. In the desktop app each drive scan gets its own Rayon pool, so a big drive's walk cannot starve a background drive.
- **Treemap** — squarified nested treemap over the current folder. Cells are laid out in a fixed reference space with fractional coordinates, nested down four levels; small children collapse into a `+N more` tile by default, and a **Show all** toggle (or `a`) draws every non-empty item in the current folder instead (nested containers stay grouped; very large folders can be slow). Touching tiles and container/child pairs are graph-coloured from a 12-colour palette so neighbours never share a colour — the preferred category or directory colour is only replaced when it clashes with, or is too close to, a neighbour's colour. Single click on a folder tile or its header strip drills into that folder (its children fill the map); single click on a file selects it; double click a file reveals it in its parent folder in Browser. Container frames are not interactive themselves, so moving or clicking across the gaps between nested tiles never highlights or selects the outer folder — only a container's header strip opens or selects it (and right-click opens its context menu).
- **Browser** — ncdu/gdu-style directory table with full breadcrumb paths, share bars, per-row percent and allocated/logical size. A leading `..` row goes up one folder (every folder except the drive root). Single-click a folder to enter it; single-click a file to select it. Sort by **Largest**, **Name** or **Most items**. Search runs across every scanned node and ranks matches by size; the result list is virtualised.
- **Tree** — collapsible directory tree, flattened into virtual rows; Enter/Right expands a folder, Left collapses or goes up.
- **Top files** — the 1,500 largest files inside the scanned scope, ranked, with category and path; Enter reveals the file in Browser.
- **Top-row tabs** — Treemap, Browser, Tree and Top files live in the title header at the top of the window.
- **Context menus** — right-click any treemap tile (including nested tiles and `+N more`) or any row in Browser, Tree or Top files; the Menu key / Shift+F10 opens the same menu on a focused row. Actions: open in MFTree, open in Explorer / Show in Explorer, Copy path, Copy name, Move to Recycle Bin and Delete permanently. Root drives offer no delete. Deletes open a themed confirmation dialog and run on a worker thread, so large folder trees do not freeze the window. MFT scans refresh automatically afterwards and keep the current folder and search; directory-walk scans leave the snapshot in place and ask for F5. The Delete key opens the Recycle Bin confirmation for the selected row.
- **Agent-ready CLI** — every desktop view and action has a CLI equivalent: `scan`, `ls`, `top`, `search`, `tree`, `drives`, `delete` (Recycle Bin or permanent), `open` and `reveal`. Every command supports `--json` with one uniform envelope (`ok`, structured `error` with `code`/`message`/`hint`), bounded lists with totals and `truncated`, metric and filter options, and a built-in `mftree help agent` guide. Destructive commands never prompt: they require `--yes`, support `--dry-run`, and refuse drive roots.
- **Allocated / Logical switch** — recomputes every view, ranking and search result for the chosen metric.
- **Live scan progress** — phase, fraction, detail, elapsed time and engine while scanning, with an Elevate shortcut when running unelevated.
- **Drive pills & background indexing** — the startup drive is indexed first and every other mounted drive is queued and indexed in the background while the app runs. Pills show each drive's state (yellow indexing with percent, Queued, Index failed, or a green ready dot) alongside free space and usage. Clicking a ready drive switches to its cached in-memory result instantly without reindexing; clicking one that is still indexing joins its live progress; switching back restores that drive's folder and selection. Rescan/F5 explicitly refreshes the active drive and keeps the previous view on screen while it runs.
- **Cached low-resolution previews** — every completed whole-drive scan also saves a bounded preview (4,096 nodes, depth 5, up to 64 children per folder, top 300 files) to `%LOCALAPPDATA%\mgiv\MFTree\previews\<drive>.json` (override the directory with `MFTREE_CACHE_DIR`). On startup, or when switching to a drive that is still indexing, the cached preview paints immediately with an amber **PREVIEW** banner and live progress; it is replaced when the fresh index lands, ignored if the volume serial or cache version changes, and delete actions stay disabled until the full index is ready.
- **App icon and title** — custom mint/blue treemap mark embedded in the executable and used for the title bar, taskbar, Alt+Tab and Start Menu shortcut.
- **Keyboard** — `1`–`4` switch views, `↑`/`↓` or `j`/`k` move, `Home`/`End`, `Enter` open/expand, `Backspace`/`Left` go up, `a` toggle Show all in Treemap, `F5` rescan, `Ctrl+F` or `/` focus search, `Esc` clear search/selection.

![Scanning](docs/screenshots/scanning.png)

![Cached low-resolution preview shown while C: indexes](docs/screenshots/preview.png)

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

The desktop app and the CLI are the same executable. Every view and action in the desktop app has a CLI equivalent, designed so an agent can run the whole workflow non-interactively with JSON output:

```powershell
mftree [gui options]                         # open the desktop app
mftree scan  [path] [options]                # overview: totals, top children, top files, categories
mftree ls    [path] [options]                # direct children, ranked (Browser view)
mftree top   [path] [options]                # largest files with filters (Top files view)
mftree search <query> [path] [options]       # find by name or path (alias: find)
mftree tree  [path] [options]                # bounded folder hierarchy (Tree view)
mftree drives [--json]                       # mounted drives
mftree delete <path> [options]               # Recycle Bin or permanent delete (alias: rm)
mftree open  <path> | reveal <path>          # open in default app / show in Explorer
mftree help [command | agent]                # per-command help, or the agent guide
mftree version [--json]
```

### Agent workflow

`mftree help agent` prints a compact guide agents can load once. The contract:

- **Non-interactive**: no command reads stdin or waits for confirmation.
- **One JSON object with `--json`**: success is `{"ok": true, ...}`; every failure is `{"ok": false, "command": "...", "error": {"code": "...", "message": "...", "hint": "..."}}` on stdout (`hint` optional), including invalid usage when `--json` is present. Progress is suppressed with `--json` and otherwise goes to stderr only (live redraws on a terminal, one line per phase when redirected, nothing for scans that finish in under 150 ms).
- **Exit codes**: `0` success, `1` operation failed, `2` invalid usage (including `delete` without `--yes`).
- **Bounded lists**: `ls`, `top` and `search` default to 25 rows and report `total_*`, `returned` and `truncated`; `tree` defaults to depth 2 and 10 children per folder, and stops after 20,000 nodes (`budget_exhausted`). Nothing is silently cut.
- **Structured errors**: codes include `usage`, `path_not_found`, `not_a_directory`, `elevation_required`, `confirmation_required`, `unsafe_target`, `action_failed` and `delete_failed`.
- **Common scan flags** on `scan`, `ls`, `top`, `search` and `tree`: `--json`, `--walk` (force the parallel directory walker) and `--mft` (require the NTFS MFT; fails instead of falling back). Auto (the default) tries the MFT on NTFS volumes and falls back to the walker with `engine_note` explaining why. The MFT needs an elevated terminal: wrap the call with `gsudo` (for example `gsudo mftree ls C:\Users --json`) or pass `--walk`. The CLI never raises UAC itself.
- **Metric and filters**: `ls`, `top`, `search` and `tree` accept `--metric allocated|logical` (default `allocated`) for ranking, `size` and `share_of_scope_pct`. `top` and `search` accept repeatable `--category` (slugs: `folder, video, image, audio, archive, code, document, executable, database, font, disk_image, other`, plus a few aliases), repeatable `--ext` (comma-separated, dot optional) and `--min-size` / `--max-size` (`B`, `KB`, `MB`, `GB`, `TB`; binary units). `ls` and `search` accept `--dirs` / `--files`.
- **Value flags** accept both `--flag value` and `--flag=value`; `--` ends option parsing so paths or queries may start with `-`. Relative paths, `%VARIABLES%` and bare drive letters (`D:`) are expanded.

Typical drill-down:

```powershell
mftree scan D:\ --json --top 5
mftree ls "D:\Games" --json --limit 10
mftree top "D:\Games" --json --limit 10 --category video --min-size 500MB
mftree search node_modules D:\ --json --in name --limit 10
mftree tree "D:\Games" --json --depth 2 --limit 5
mftree delete "D:\Games\old-build" --dry-run --json
mftree delete "D:\Games\old-build" --recycle --yes --json
```

### Commands and output

- `scan [path]` — text header plus aligned `Largest children` (`SIZE SHARE ITEMS NAME`) and `Largest files` (`SIZE SHARE PATH`) tables with `... and N more` footers. JSON carries `engine`, `volume`, `scope`, timings, record counters, `mft_read_bytes`, `engine_note`, errors, `top_dirs` (largest direct children, files and folders), `top_files` (entries carry `category` and `share_of_scope_pct`) and `categories` (allocated, logical, files and share per file category). `--top N` / `--top=N` (1–500, default 25) bounds the lists.
- `ls [path]` — direct children of `path` (Browser view) with `--sort size|name|items`, `--metric`, `--limit N` (1–10000, default 25) or `--all`, and `--dirs` / `--files`. JSON: `scope`, `engine`, `engine_note`, `metric`, `sort`, `total_children`, `returned`, `truncated`, `entries[]` (`name`, `path`, `is_dir`, `category`, `allocated`, `logical`, `size`, `share_of_scope_pct`, `files`, `folders`).
- `top [path]` — files under `path` ranked by `--metric`, with the filters above and `--limit` (1–1500, default 25). JSON: `total_files` (all files in scope), `total_matches` (after filters), `returned`, `truncated`, `filters`, `files[]` (`name`, `path`, `category`, `allocated`, `logical`, `size`, `share_of_scope_pct`).
- `search <query> [path]` (alias `find`) — case-insensitive substring search ranked by size; `--in name` (default, matches the item name like the GUI search) or `--in path` (matches the full path, so a folder name also finds everything inside it); plus `--dirs` / `--files`, filters and `--limit` (1–1500, default 25). JSON: `query`, `in`, `total_matches`, `returned`, `truncated`, `filters`, `matches[]` (same fields as `ls` entries).
- `tree [path]` — nested hierarchy bounded by `--depth N` (0–32, default 2; 0 shows only the root), `--limit N` per folder (1–500, default 10) and `--metric`. Folders are ranked largest first; folders at the depth boundary report `depth_limited: true`. JSON: `depth`, `limit`, `budget_exhausted`, and `root` where folder nodes add `children_total`, `children_shown`, `truncated`, `depth_limited` and `children[]`; file nodes omit those fields.
- `drives` — aligned table (`DRIVE FS LABEL FREE TOTAL USED ROOT`) or JSON `{"ok": true, "drives": [...]}` with `name`, `root`, `label`, `file_system`, `serial`, `total_bytes`, `free_bytes`, `used_bytes`, `removable`, `ntfs`.
- `delete <path>` (alias `rm`) — recycles by default (`--recycle`) or deletes permanently (`--permanent`). It never prompts: without `--yes` it refuses with exit code 2 and `error.code = "confirmation_required"`; `--dry-run` reports `exists`, `target_type` (`file`, `directory` or `symlink`) and `would_delete` without touching anything; drive roots such as `C:\` and `\\server\share` are always refused with `unsafe_target`. A real delete returns `deleted: true`. Paths of 260+ characters cannot use the Recycle Bin — use `--permanent` for those.
- `open <path>` / `reveal <path>` — open in the default program (folders open in Explorer) or show the item selected in Explorer, like the context-menu actions. JSON: `ok`, `command`, `action`, `path`.
- `help [scan|ls|top|search|tree|drives|delete|open|reveal|agent]` and `version [--json]`.
- Only no arguments, `gui`, or the documented GUI/tooling flags (`--no-elevate`, `--snap`, `--scene`, …) launch the desktop app; unknown commands and options are usage errors instead of accidentally opening the GUI.

## Development snapshots

Debug builds enable Rune's headless tooling. Headless runs never trigger UAC.

```powershell
cargo run -- --scene demo --snap out.png --size 1440x900 --theme dark
```

Scenes: `demo` (Treemap), `browser`, `cyberpunk` (Treemap at Games\Cyberpunk 2077), `browser-cyberpunk`, `tree`, `files`, `search`, `scanning`, `preview` (cached preview banner while indexing), `show-all` (Treemap Show all active), `deep` (deep breadcrumb with a `..` row), `delete` (Recycle Bin confirmation dialog). They render a deterministic synthetic volume from `src/scanner/demo.rs`, so no real files are touched. Release builds omit Rune's tooling feature and do not accept `--snap`/`--scene`.

```powershell
cargo test
```

The test suite runs the library unit tests plus process-level CLI tests in `tests/cli.rs` that invoke the built binary for help/version, usage errors (including JSON usage errors), `--walk` scans (text and JSON), missing paths, `ls`, `top`, `search`, `tree`, `drives`, `delete` (dry-run, confirmation guard, recycle, permanent, drive-root refusal) and `open`/`reveal` path validation.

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
- **Drive caching, previews and Treemap (live check):** launched unelevated with cached previews for `C:` and `D:`; the window painted the cached `C:` preview with the PREVIEW banner immediately while the walk ran, the background `D:` drive finished while `C:` was still indexing (dedicated Rayon pool) and showed its label with a green dot, switching to `D:` showed its full in-memory result with both preview files untouched and no new scan, and switching back to `C:` after its background scan finished showed the full result. Refresh kept the previous full view under the "Showing the previous view" banner; Show all (toolbar button and `a`) expanded the current folder's small items; neighbours in the rendered treemap always had different colours.
- **Context menus (live check):** right-clicked Browser rows (normal and search results), nested treemap tiles, Tree rows and the `..` parent row; Copy path/name, Open in MFTree and the delete dialog (Cancel, Escape, confirm) were exercised against a scratch folder. Recycle Bin delete removed the file and folder trees, permanent delete removed a read-only-capable file, the toast appeared and expired on its own, F5 refreshed the list, and F5 kept the current folder after a rescan.
- **Tests:** `cargo test` passes 60 unit tests and 11 process-level CLI tests. Unit tests cover MFT fixups, attribute/runlist parsing, name-namespace preference, compressed/sparse sizes, tree aggregation, walker, preview downsampling and cache round-trip/validation, drive-switch cache reuse, background and preview scan completion, neighbour-aware treemap colouring, Show all item coverage, path normalisation, CLI argument parsing for every command (value flags, `--`, filters, size parsing, conflicts), CLI JSON shapes and shares, category slugs, formatting, context-menu item sets, root full paths, Windows clipboard round-trip, permanent delete including read-only files, and Recycle Bin delete on a temp file. The integration tests run the real binary for help/version, usage errors, scans, `ls`, `top`, `search`, `tree`, `drives`, `delete` safety and operations, and `open`/`reveal` path validation.
- **CLI check:** on a synthetic 6-file fixture every query was exercised in text and JSON (sorting, filtering, path search, depth limits, truncation, metric switch); on `D:\` (`--walk`) `ls` took 318 ms, `top --metric logical` 135 ms (41,566 files), path `search` 163 ms and `tree` 96 ms, all returning valid JSON; `delete --dry-run`/`--permanent --yes`/`--recycle --yes` and drive-root refusal were tested on temp files and `C:\` (never touched); unknown commands and flags exit 2 instead of opening the GUI.

## Project layout

```text
src/
  main.rs              entry point: CLI dispatch, UAC relaunch, console detach, GUI launch
  cli/
    mod.rs             CLI dispatch, help and agent guide, JSON envelope, progress, scan/drives/version
    query.rs           ls / top / search / tree: filters, size parsing, ranking, JSON and text reports
    actions.rs         delete / open / reveal with drive-root refusal and confirmation guard
  format.rs            byte/count/time formatting, file categories, case-insensitive search
  lib.rs               library exports
  scanner/
    mft.rs             pure MFT record parser: fixup, $FILE_NAME, $DATA, data runs
    ntfs.rs            Windows raw-volume reader and multi-worker chunk pipeline
    walk.rs            Rayon directory-walk fallback
    model.rs           tree builder, aggregation, scope selection, top files
    preview.rs         low-resolution preview builder and per-drive preview cache
    sys.rs             drives, volume info, elevation, console detach, clipboard, Explorer, delete helpers
    mod.rs             engine choice, fallback logic, path normalisation
    demo.rs            synthetic demo volume for scenes and tests (including the `deep` path scene)
  app/
    mod.rs             UI state, per-drive index cache and scan workers, preview switching, navigation, search, keys, scenes, startup
    actions.rs         context menus, open/copy/delete actions, confirmation dialog, toast
    chrome.rs          header, drive pills, toolbar, tabs, footer, scanning/failed cards
    treemap.rs         squarified treemap, Show all mode, neighbour-aware tile colouring, cell rendering
    browser.rs         Browser and search results (virtual rows)
    tree.rs            collapsible tree (virtual rows)
    files.rs           Top files view (virtual rows)
    widgets.rs         shared controls and icons
    theme.rs           palette, tile/category/directory colours and contrast metric, custom SVG icons
assets/                mftree.ico, icon-256.png and make_icon.py (icon generator)
build.rs               embeds the icon and version info with the Windows SDK rc.exe
mftree.rc              icon + VERSIONINFO resource script
install.ps1            standalone per-user installer (Start Menu shortcut, Apps entry, uninstaller)
docs/screenshots/      renders of each headless scene
docs/agent-app-publishing-feedback.md   notes for a reusable app-publishing tool
tests/cli.rs           process-level CLI tests (help, scans, queries, actions, errors)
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
