pub mod app;
pub mod cli;
pub mod format;
pub mod scanner;

pub use scanner::demo::demo_result;
pub use scanner::{
    DriveInfo, Engine, EngineChoice, Metric, Node, ScanMeta, ScanOptions, ScanProgress, ScanResult,
    TopFile, default_scan_path, list_drives, normalize_scan_path, scan_path,
};
