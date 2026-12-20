use mftree::scanner::sys;

fn main() {
    if let Some(code) = mftree::cli::maybe_run() {
        std::process::exit(code);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    // A normal desktop launch asks for elevation once so the NTFS MFT path can be used. Headless
    // tooling and explicit --no-elevate runs never trigger a UAC prompt. If the prompt is
    // dismissed, the app continues with the directory-walk fallback.
    if !sys::is_headless_invocation(&args) && !sys::is_elevated() && sys::relaunch_elevated() {
        return;
    }
    // The binary uses the console subsystem so CLI output works from PowerShell, cmd and pipes.
    // Interactive GUI launches (including --elevated / --no-elevate) release that console first,
    // so launching from a shortcut never leaves a console window behind the app. Tooling runs
    // keep it for the frame diagnostics.
    if !sys::is_tooling_invocation(&args) {
        sys::detach_console();
    }
    mftree::app::run();
}
