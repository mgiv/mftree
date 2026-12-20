# Feedback for an agent app-publishing framework

Context: I published **MFTree** (a Rust + Rune desktop app, single `mftree.exe`) as a per-user Windows 11 Start Menu app from an agent session. What follows is what was awkward, what a specialised tool should do, and where I think it is genuinely worth building.

## Short answer

**Yes, a specialised tool would be useful — but as a declarative, verifiable *publish* layer, not as a general-purpose installer framework.** Classic Windows installer builders (Inno Setup, NSIS, WiX) are built for human-driven, per-machine, signed releases. An agent needs the opposite default: per-user, no UAC, idempotent, reversible, non-interactive, with every step verified and reported as structured output. Almost none of the work I did was hard *conceptually*; it was fiddly OS knowledge spread across COM, the registry, icon formats, resource compilation, console subsystems, UAC, and shell caching. That is exactly the kind of thing an agent tool should encapsulate.

## What I actually had to do to publish to the Start Menu

For a single Rust exe with a custom icon, "publish it as an app" meant all of this:

1. **Create a real multi-resolution icon** (`.ico` with 16, 20, 24, 32, 40, 48, 64, 128, 256 px, 32-bit alpha). I drew a master icon and rasterised it with Pillow. The in-app mark only existed as Rune draw calls, so the icon had to be authored separately.
2. **Embed the icon + version info into the exe.** `build.rs` compiles `mftree.rc` with `rc.exe` from the Windows SDK. `rc.exe` was **not on PATH**; I had to look under `C:\Program Files (x86)\Windows Kits\10\bin\<version>\x64\rc.exe` and add a fallback when it is missing. Link argument: `cargo:rustc-link-arg-bin=mftree=<out>.res`.
3. **Set the runtime window/taskbar/Alt+Tab icon.** For Rune that is `rune::set_app_icon_resource(1)` (must match the `.rc` resource ID) called before the app runs. If the resource is absent, fall back to `set_app_icon(png_bytes)`, which only works when Rune was built with its `png` feature.
4. **Install to a per-user location:** `%LOCALAPPDATA%\Programs\MFTree\` with `mftree.exe`, `mftree.ico`, and `uninstall.ps1`. This avoids admin/UAC entirely. Stopping a running copy before copying is required because the exe is locked.
5. **Create the Start Menu shortcut:** `%APPDATA%\Microsoft\Windows\Start Menu\Programs\MFTree.lnk` via `WScript.Shell` COM with target, working directory, icon location, description and window style. Then call `SHChangeNotify` so the shell refreshes.
6. **Register an Apps & Features entry** under `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\MFTree` with DisplayName, DisplayVersion, Publisher, DisplayIcon, InstallLocation, UninstallString, QuietUninstallString, NoModify, NoRepair, EstimatedSize, InstallDate so it appears in **Settings > Apps > Installed apps** and can be uninstalled cleanly.
7. **Handle the console-subsystem split.** A GUI-subsystem exe (`windows_subsystem = "windows"`) does not reliably show CLI output when run directly from PowerShell or cmd. A console-subsystem exe shows CLI output but flashes a console when launched from a shortcut. I kept the console subsystem and call `FreeConsole()` for interactive GUI launches, while CLI and headless tooling runs keep the console. Sub-headless flags like `--no-elevate` and `--elevated` must still count as GUI launches, or the app leaks a console window (I hit exactly that bug).
8. **Self-elevation without ruining the fallback.** The app relaunches itself via `ShellExecuteW("runas")` with an internal `--elevated` flag so it can read the raw NTFS volume; if the user declines UAC it keeps running non-elevated with a directory-walk fallback. Shortcuts, CLI commands and headless/tooling invocations must never trigger the UAC loop.
9. **Verify everything.** There is no "did it work?" signal from Windows. I verified: version info through `FileVersionInfo`, icon through `Icon.ExtractAssociatedIcon`, the shortcut file and target, the uninstall registry values, the live window via desktop automation, and an actual install/uninstall cycle.

## Where an agent tool earns its keep

### 1. Icon pipeline and embedding (high value)
- Normalise one source image (SVG/PNG) into a correct multi-size `.ico` (BMP entries ≤128 px, PNG 256), plus any runtime PNG.
- Generate the platform resource (Windows `.rc`, macOS `.icns`, Linux hicolor PNG set) and wire the build integration for the detected stack: Rust (`build.rs` + rc.exe discovery / prebuilt `.res`), Tauri, Electron/Neutralino, Python (PyInstaller `--icon`), .NET.
- Verify the resource actually landed: extract the icon from the built binary and compare, read `FileVersionInfo`.
- This was the most error-prone part and is almost entirely mechanical.

### 2. Start Menu entry + Apps & Features entry + uninstaller (high value)
- One command that installs per-user, creates the Start Menu shortcut (with icon, description, working directory, optional AppUserModelID), creates the HKCU uninstall registration, and writes a working uninstaller.
- Must be idempotent (re-running updates the install in place), must handle "app is currently running" (stop/restart), and must produce a manifest file in the install directory so uninstall knows what it created.
- Verification: check shortcut resolves to the installed exe, icon resolves, registry values exist, Settings entry is discoverable, and a clean uninstall leaves nothing behind (including removing its own uninstaller via a delayed cleanup if needed).
- Structured uninstall result with leftover detection.

### 3. Declarative manifest + dry-run plan
An agent can fill in one manifest and get a plan before touching the system. Sketch:

```toml
[app]
id = "com.example.mftree"
name = "MFTree"
version = "0.1.0"
description = "Fast NTFS storage analyser"
publisher = "MFTree"
exe = "target/release/mftree.exe"
icon = "assets/icon-256.png"
version_info = { file_description = "...", product_name = "MFTree" }

[targets.windows]
scope = "user"                 # default; no UAC
start_menu = true              # %APPDATA%\...\Start Menu\Programs\MFTree.lnk
apps_and_features = true       # HKCU Uninstall key + generated uninstaller
desktop_shortcut = false
elevation = "self"             # none | self | manifest | shortcut
console = "hybrid"             # gui | console | hybrid (detach on GUI launch)
install_dir = "%LOCALAPPDATA%\\Programs\\MFTree"
```

Commands (all non-interactive, `--json` output): `plan`, `apply`, `verify`, `update`, `uninstall`, `status`. Dry-run by default for anything that writes to the system? At least make `--dry-run` first-class.

### 4. Verification harness (high value for agents)
Agents cannot "look" at the Start Menu the way a human does. A tool should bundle the checks:
- installed files present and hashes match;
- shortcut target/working dir/icon/args;
- icon extracted from exe/taskbar resource non-empty and matches source;
- version info fields;
- ARP values complete;
- launch smoke test: start process, wait for a window with expected title/class, detect extra console window, capture PID, terminate cleanly;
- uninstall test in a sandbox/temp scope, verify shortcut + registry + folder gone.

### 5. Console/GUI and elevation recipes
- Advice or adapters for the console-subsystem vs GUI-subsystem split, including "don't detach on tooling flags".
- Helpers for safe self-elevation (`runas` relaunch with sentinel arg, no loop on CLI/headless), and detecting whether a shortcut should use the "Run as administrator" flag.
- Clear elevation report in the manifest/verify output.

## What is *not* worth building or is actively blocked by the OS

- **Auto-pinning to Start / taskbar.** Windows intentionally blocks programmatic pinning; a tool should say "cannot pin; user must right-click → Pin to Start" rather than pretend or use hacks. Same for reordering tiles.
- **Forcing MSIX.** MSIX needs signing and a trusted certificate, complicates CLI/self-elevation, and is overkill for an agent installing a local tool. Classic per-user install + Start Menu shortcut is the right default; optionally export MSIX/NSIS later.
- **A full installer engine.** Don't reimplement WiX/NSIS. If an app genuinely needs machine-wide services/drivers, delegate to the real installer and wrap verification.
- **Owning certificates.** Code signing is a separate problem: unsigned local builds work, but downloaded builds hit SmartScreen. Offer a signing hook (signtool/Azure Trusted Signing) and clear documentation; don't pretend the tool can solve reputation.
- **AppUserModelID / notifications / file associations in v1.** Nice later: setting shortcut AUMID, registering protocol handlers and file associations, toast activator CLSIDs. Not needed for a first useful version.

## Friction specifics from this session (useful as test cases)

- `rc.exe` not on PATH; discovered only by globbing Windows Kits. If missing, build should still succeed with a runtime PNG icon fallback.
- Rune's `set_app_icon_resource(1)` wants bitmap entries ≤128 px for fast loading; the 256 px PNG entry is for Explorer. The shortcut icon and window icon should come from the same source.
- Calling `FreeConsole` only when the launch is *not* headless tooling: `--no-elevate` and `--elevated` are GUI launches. Misclassifying `--elevated` left an extra console window on the desktop.
- An elevated live window blocked rebuilding the release exe until terminated; installer/updater must handle running processes.
- Shortcut icon caches: `SHChangeNotify(0x08000000, 0, 0, 0)` helps; Start search can still take a few seconds to index a brand-new shortcut. Verification should not fail instantly on Start UI latency; check the file and shell namespace directly, then optionally wait for Start to show it.
- Uninstaller deleting its own directory: `Remove-Item` of the running script can fail; fall back to a detached `cmd /c "timeout /t 1 & rmdir /s /q ..."`.
- PowerShell 5.1 reads BOM-less UTF-8 scripts as ANSI; keep generated installer/uninstaller scripts ASCII or write UTF-8 with BOM. Avoid em dashes in generated scripts.
- An "installed" app is more than a shortcut: the user-level ARP key with `DisplayIcon`, `UninstallString`, `QuietUninstallString`, `EstimatedSize` and no-repair flags is what makes Windows treat it like a real app.

## Suggested MVP for the framework

1. `publish.toml` manifest + `publish plan/apply/verify/uninstall` CLI with JSON output.
2. Windows per-user publisher: icon pipeline, exe resource/version-info embedding for Rust (plus generic prebuilt embedded-icon path), Start Menu shortcut, ARP registration, generated uninstaller, clean reinstall/upgrade.
3. Verification harness with a launch smoke test (window appears, no stray console, process responds) and uninstall check.
4. Framework adapters/recipes: Rust/Rune, Tauri, Electron, Python; later macOS (`.app`, `.icns`, LaunchServices, notarization hook) and Linux (`.desktop`, hicolor icons, `update-desktop-database`, AppImage/deb).
5. Optional code-signing hook and a short "what the OS won't let a tool do" doc (pinning, SmartScreen reputation, UAC prompts).

That tool would have turned this publish step into one manifest plus `publish apply --verify` — and, more importantly, would give the next agent a trustworthy, repeatable answer instead of a pile of one-off shell snippets.
