//! Raw NTFS Master File Table reader.
//!
//! Opens the volume read-only, reads `$MFT`'s own runlist from record 0, then maps the MFT
//! byte stream across its volume runs. The stream is split into chunks that a small pool of
//! worker threads reads and parses concurrently (each worker opens its own volume handle, so
//! the NVMe queue actually sees parallel reads), and the resulting records are merged into the
//! storage tree. No directory is opened and no per-file metadata call is made.

use super::model::ScanProgress;
use std::fmt;

/// Errors from the NTFS path. `AccessDenied` and `NotNtfs` let the caller fall back cleanly.
#[derive(Debug, Clone)]
pub enum ScanError {
    AccessDenied,
    NotNtfs(String),
    Unsupported(String),
    Io(String),
}

impl fmt::Display for ScanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ScanError::AccessDenied => write!(f, "Administrator access is required to read the NTFS Master File Table"),
            ScanError::NotNtfs(msg) => write!(f, "{msg}"),
            ScanError::Unsupported(msg) => write!(f, "{msg}"),
            ScanError::Io(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for ScanError {}

pub type ProgressFn<'a> = &'a (dyn Fn(ScanProgress) + Send + Sync);

#[cfg(windows)]
mod imp {
    use super::{ProgressFn, ScanError};
    use crate::scanner::mft::{apply_fixup, parse_record, unnamed_data_runs};
    use crate::scanner::model::{Engine, RawEntry, ScanMeta, ScanProgress, ScanResult, build_tree};
    use crate::scanner::sys;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
    use std::sync::{Arc, mpsc};
    use std::time::Instant;
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_ACCESS_DENIED, GENERIC_READ, HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_BEGIN, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, ReadFile, SetFilePointerEx,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;
    use windows_sys::Win32::System::Ioctl::{
        FSCTL_GET_NTFS_VOLUME_DATA, NTFS_VOLUME_DATA_BUFFER,
    };

    struct OwnedHandle(HANDLE);

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    // SAFETY: each handle is used by a single worker thread at a time.
    unsafe impl Send for OwnedHandle {}

    fn wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    }

    fn open_device(device: &str) -> Result<OwnedHandle, ScanError> {
        let device_w = wide(device);
        let handle = unsafe {
            CreateFileW(
                device_w.as_ptr(),
                GENERIC_READ,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                null(),
                OPEN_EXISTING,
                0,
                null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            let err = sys::last_error();
            return Err(if err == ERROR_ACCESS_DENIED {
                ScanError::AccessDenied
            } else {
                ScanError::Io(format!("cannot open {device} (error {err})"))
            });
        }
        Ok(OwnedHandle(handle))
    }

    fn read_at(handle: HANDLE, offset: u64, out: &mut [u8]) -> Result<(), ScanError> {
        if out.is_empty() {
            return Ok(());
        }
        let mut done = 0usize;
        unsafe {
            if SetFilePointerEx(handle, offset as i64, null_mut(), FILE_BEGIN) == 0 {
                return Err(ScanError::Io(format!("seek to {offset} failed (error {})", sys::last_error())));
            }
            while done < out.len() {
                let want = (out.len() - done).min(u32::MAX as usize) as u32;
                let mut got = 0u32;
                if ReadFile(handle, out[done..].as_mut_ptr(), want, &mut got, null_mut()) == 0 {
                    return Err(ScanError::Io(format!(
                        "raw volume read failed at offset {} (error {})",
                        offset + done as u64,
                        sys::last_error()
                    )));
                }
                if got == 0 {
                    return Err(ScanError::Io(format!(
                        "short raw volume read at offset {}",
                        offset + done as u64
                    )));
                }
                done += got as usize;
            }
        }
        Ok(())
    }

    /// Maps MFT stream byte ranges onto volume byte offsets. Runs are
    /// `(stream_start, length, Some(volume_start) | None for sparse)`.
    struct RunMap {
        runs: Vec<(u64, u64, Option<u64>)>,
    }

    impl RunMap {
        fn read_range(&self, handle: HANDLE, start: u64, out: &mut [u8]) -> Result<(), ScanError> {
            let mut filled = 0usize;
            let mut pos = start;
            let mut idx = 0usize;
            while filled < out.len() {
                while idx < self.runs.len() && pos >= self.runs[idx].0 + self.runs[idx].1 {
                    idx += 1;
                }
                if idx >= self.runs.len() {
                    return Err(ScanError::Io("MFT run map ended before the requested range".into()));
                }
                let (run_start, run_len, volume_start) = self.runs[idx];
                if pos < run_start {
                    return Err(ScanError::Io("MFT run map has a gap".into()));
                }
                let take = ((run_start + run_len - pos).min((out.len() - filled) as u64)) as usize;
                match volume_start {
                    Some(base) => read_at(handle, base + (pos - run_start), &mut out[filled..filled + take])?,
                    None => out[filled..filled + take].fill(0),
                }
                filled += take;
                pos += take as u64;
            }
            Ok(())
        }
    }

    /// Fixes up and parses one chunk in place, appending live records to `out`.
    /// Returns `(corrupt_records, records_processed)`.
    fn parse_owned_chunk(
        buf: &mut [u8],
        record_size: usize,
        base_rec: u32,
        cluster_bytes: u64,
        out: &mut Vec<RawEntry>,
    ) -> (u64, u64) {
        let mut corrupt = 0u64;
        let mut records = 0u64;
        for (i, record) in buf.chunks_exact_mut(record_size).enumerate() {
            let rec_num = base_rec + i as u32;
            records += 1;
            // Records 0..16 are NTFS metadata ($MFT, $MFTMirr, $LogFile, $Bitmap, $Extend, ...).
            // They are not user-visible files, so they are left out of the tree.
            if rec_num < 16 {
                continue;
            }
            if apply_fixup(record).is_err() {
                corrupt += 1;
                continue;
            }
            match parse_record(record, rec_num) {
                Ok(Some(info)) => {
                    // Resident data sits inside the MFT record; report it cluster-rounded like
                    // the directory walker so allocated sizes are comparable across engines.
                    let allocated = if info.resident && info.allocated > 0 {
                        info.allocated
                            .checked_next_multiple_of(cluster_bytes)
                            .unwrap_or(info.allocated)
                    } else {
                        info.allocated
                    };
                    out.push(RawEntry {
                        rec: rec_num,
                        parent_rec: info.parent,
                        name: info.name,
                        logical: info.logical,
                        allocated,
                        is_dir: info.is_dir,
                    });
                }
                Ok(None) => {}
                Err(_) => corrupt += 1,
            }
        }
        (corrupt, records)
    }

    struct ChunkOut {
        entries: Vec<RawEntry>,
        corrupt: u64,
        records: u64,
        bytes: u64,
    }

    struct ChunkMsg {
        outcome: Result<ChunkOut, ScanError>,
    }

    pub fn scan(requested_path: &str, progress: ProgressFn<'_>) -> Result<ScanResult, ScanError> {
        let started = Instant::now();
        let volume_root = sys::volume_root_of(requested_path)
            .ok_or_else(|| ScanError::Unsupported(format!("{requested_path:?} is not on a mounted local drive")))?;
        let drive = volume_root.trim_end_matches(['\\', '/']);
        let device = format!("\\\\.\\{drive}");
        let profile = std::env::var_os("MFTREE_PROFILE").is_some();
        let handle = open_device(&device)?;
        let raw_handle = handle.0;

        let mut vol: NTFS_VOLUME_DATA_BUFFER = unsafe { std::mem::zeroed() };
        let mut returned = 0u32;
        let ok = unsafe {
            DeviceIoControl(
                raw_handle,
                FSCTL_GET_NTFS_VOLUME_DATA,
                null(),
                0,
                &mut vol as *mut _ as *mut _,
                std::mem::size_of::<NTFS_VOLUME_DATA_BUFFER>() as u32,
                &mut returned,
                null_mut(),
            )
        };
        if ok == 0 {
            let err = sys::last_error();
            return Err(ScanError::NotNtfs(format!(
                "{drive} did not answer an NTFS volume query (error {err})"
            )));
        }

        let bytes_per_cluster = vol.BytesPerCluster as u64;
        let record_size = vol.BytesPerFileRecordSegment as usize;
        if bytes_per_cluster == 0
            || !(512..=65_536).contains(&record_size)
            || !record_size.is_power_of_two()
        {
            return Err(ScanError::Unsupported(format!(
                "unsupported NTFS geometry: cluster {bytes_per_cluster}, record {record_size}"
            )));
        }
        let valid_len = vol.MftValidDataLength.max(0) as u64;
        if valid_len == 0 {
            return Err(ScanError::NotNtfs(format!("{drive} reported an empty $MFT")));
        }

        progress(ScanProgress {
            phase: "Reading the Master File Table",
            fraction: Some(0.0),
            detail: format!("{drive} · locating $MFT runlist"),
        });

        // Record 0 is $MFT itself; its unnamed $DATA runlist maps every record on the volume.
        let mft_start = vol.MftStartLcn.max(0) as u64 * bytes_per_cluster;
        let mut record0 = vec![0u8; record_size];
        read_at(raw_handle, mft_start, &mut record0)?;
        apply_fixup(&mut record0)
            .map_err(|e| ScanError::Io(format!("$MFT record 0 failed its fixup: {e}")))?;
        let data_runs = unnamed_data_runs(&record0)
            .map_err(|e| ScanError::Io(format!("cannot decode $MFT runlist: {e}")))?;
        if data_runs.is_empty() {
            return Err(ScanError::Io("$MFT runlist is empty".into()));
        }

        let mut runs: Vec<(u64, u64, Option<u64>)> = Vec::with_capacity(data_runs.len());
        let mut total_run_bytes = 0u64;
        let mut next_vcn = 0u64;
        for run in data_runs {
            // A gap in VCNs would be a corrupt runlist; stop there and keep what was mapped.
            if run.vcn != next_vcn {
                break;
            }
            let run_bytes = run.len_clusters.saturating_mul(bytes_per_cluster);
            let volume_start = match run.lcn {
                Some(lcn) => Some(
                    lcn.checked_mul(bytes_per_cluster)
                        .ok_or_else(|| ScanError::Io("MFT run offset overflow".into()))?,
                ),
                None => None,
            };
            runs.push((total_run_bytes, run_bytes, volume_start));
            total_run_bytes = total_run_bytes.saturating_add(run_bytes);
            next_vcn = next_vcn.saturating_add(run.len_clusters);
        }
        let runs_count = runs.len();
        let bytes_to_read = valid_len.min(total_run_bytes);
        let records_total = bytes_to_read / record_size as u64;
        if records_total == 0 || records_total > u32::MAX as u64 {
            return Err(ScanError::Io(format!(
                "implausible $MFT length: {} bytes ({records_total} records)",
                valid_len
            )));
        }
        let records_total = records_total as usize;

        // The initial handle has done its job (record 0); workers use their own handles so the
        // drive can serve several reads at once.
        drop(handle);
        let run_map = Arc::new(RunMap { runs });
        let device = Arc::new(device);

        // Raw volume reads saturate at a few concurrent streams; four workers with 32 MiB chunks
        // measured best on NVMe and keep the buffer footprint small (128 MiB).
        let default_workers = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(2, 4);
        let workers = std::env::var("MFTREE_WORKERS")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .filter(|&v| (1..=32).contains(&v))
            .unwrap_or(default_workers);
        let chunk_mb = std::env::var("MFTREE_CHUNK_MB")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .filter(|&v| (1..=128).contains(&v))
            .unwrap_or(32);
        let chunk_records = (chunk_mb * 1024 * 1024 / record_size).max(64);
        let chunk_count = records_total.div_ceil(chunk_records);
        let mut chunks: Vec<(u32, u32)> = Vec::with_capacity(chunk_count);
        let mut base = 0usize;
        while base < records_total {
            let count = chunk_records.min(records_total - base);
            chunks.push((base as u32, count as u32));
            base += count;
        }
        let chunks = Arc::new(chunks);
        let next_chunk = Arc::new(AtomicUsize::new(0));
        let failed = Arc::new(AtomicBool::new(false));
        let io_ns_total = Arc::new(AtomicU64::new(0));
        let parse_ns_total = Arc::new(AtomicU64::new(0));
        let (tx, rx) = mpsc::channel::<ChunkMsg>();

        let mut raw: Vec<RawEntry> = Vec::with_capacity(records_total / 2);
        let mut corrupt = 0u64;
        let mut processed = 0usize;
        let mut read_bytes = 0u64;
        let mut last_report = Instant::now();
        let mut last_pct = -1i32;
        let mut first_error: Option<ScanError> = None;
        let read_start = Instant::now();

        std::thread::scope(|scope| {
            let mut handles = Vec::with_capacity(workers);
            for _ in 0..workers {
                let device = Arc::clone(&device);
                let run_map = Arc::clone(&run_map);
                let chunks = Arc::clone(&chunks);
                let next_chunk = Arc::clone(&next_chunk);
                let failed = Arc::clone(&failed);
                let io_ns_total = Arc::clone(&io_ns_total);
                let parse_ns_total = Arc::clone(&parse_ns_total);
                let tx = tx.clone();
                let buffer_len = chunk_records * record_size;
                handles.push(scope.spawn(move || {
                    let handle = match open_device(&device) {
                        Ok(h) => h,
                        Err(err) => {
                            failed.store(true, Ordering::Relaxed);
                            let _ = tx.send(ChunkMsg { outcome: Err(err) });
                            return;
                        }
                    };
                    // One reusable buffer per worker; records are fixed up in place because this
                    // worker owns the buffer until parsing is done.
                    let mut buffer = vec![0u8; buffer_len];
                    loop {
                        if failed.load(Ordering::Relaxed) {
                            break;
                        }
                        let idx = next_chunk.fetch_add(1, Ordering::Relaxed);
                        let Some(&(base_rec, rec_count)) = chunks.get(idx) else { break };
                        let bytes = rec_count as usize * record_size;
                        let buf = &mut buffer[..bytes];
                        let t_io = Instant::now();
                        let io_res = run_map.read_range(
                            handle.0,
                            base_rec as u64 * record_size as u64,
                            buf,
                        );
                        let io_ns = t_io.elapsed().as_nanos() as u64;
                        io_ns_total.fetch_add(io_ns, Ordering::Relaxed);
                        let outcome = match io_res {
                            Ok(()) => {
                                let mut entries = Vec::new();
                                let t_parse = Instant::now();
                                let (chunk_corrupt, records) =
                                    parse_owned_chunk(buf, record_size, base_rec, bytes_per_cluster, &mut entries);
                                let parse_ns = t_parse.elapsed().as_nanos() as u64;
                                parse_ns_total.fetch_add(parse_ns, Ordering::Relaxed);
                                let _ = parse_ns;
                                Ok(ChunkOut { entries, corrupt: chunk_corrupt, records, bytes: bytes as u64 })
                            }
                            Err(err) => {
                                failed.store(true, Ordering::Relaxed);
                                Err(err)
                            }
                        };
                        if tx.send(ChunkMsg { outcome }).is_err() {
                            break;
                        }
                    }
                }));
            }
            drop(tx);

            while let Ok(msg) = rx.recv() {
                match msg.outcome {
                    Ok(out) => {
                        raw.extend(out.entries);
                        corrupt += out.corrupt;
                        processed += out.records as usize;
                        read_bytes += out.bytes;

                        let pct = if records_total == 0 {
                            1000
                        } else {
                            ((processed * 1000) / records_total) as i32
                        };
                        if pct - last_pct >= 5 || last_report.elapsed().as_millis() >= 60 {
                            last_pct = pct;
                            last_report = Instant::now();
                            progress(ScanProgress {
                                phase: "Reading the Master File Table",
                                fraction: Some((processed as f32 / records_total as f32).min(0.97)),
                                detail: format!(
                                    "{} of {} records · {}",
                                    crate::format::format_count(processed as u64),
                                    crate::format::format_count(records_total as u64),
                                    crate::format::human_bytes(read_bytes)
                                ),
                            });
                        }
                    }
                    Err(err) => {
                        if first_error.is_none() {
                            first_error = Some(err);
                        }
                        failed.store(true, Ordering::Relaxed);
                    }
                }
            }
            for handle in handles {
                let _ = handle.join();
            }
        });

        if let Some(err) = first_error {
            return Err(err);
        }

        let read_ms = read_start.elapsed().as_secs_f64() * 1000.0;
        progress(ScanProgress {
            phase: "Building the storage tree",
            fraction: Some(0.98),
            detail: format!("{} live records", crate::format::format_count(raw.len() as u64)),
        });

        let live_records = raw.len() as u64;
        let info = sys::volume_details(&volume_root);
        let total_bytes = (vol.TotalClusters.max(0) as u64).saturating_mul(bytes_per_cluster);
        let free_bytes = (vol.FreeClusters.max(0) as u64).saturating_mul(bytes_per_cluster);
        let label = info.label.clone();
        let volume_name = label.trim().to_string();
        let components = sys::components_below_root(requested_path);
        let meta = ScanMeta {
            engine: Engine::NtfsMft,
            volume_root: volume_root.clone(),
            volume_name: volume_name.clone(),
            volume_label: label,
            file_system: "NTFS".into(),
            serial: vol.VolumeSerialNumber as u64,
            total_bytes,
            free_bytes,
            bytes_per_cluster: bytes_per_cluster as u32,
            elapsed_ms: 0.0,
            scan_ms: read_ms,
            records_total: records_total as u64,
            records_live: live_records,
            records_corrupt: corrupt,
            mft_read_bytes: read_bytes,
            allocated_is_estimate: false,
            elevated: sys::is_elevated(),
            engine_note: None,
            requested_path: requested_path.to_string(),
            error_count: 0,
            errors: Vec::new(),
            orphan_files: 0,
        };
        let root_name = drive.to_string();
        let profile_spread = if profile {
            let mut quarters = [0u64; 4];
            let mut max_live = 0u32;
            for e in &raw {
                max_live = max_live.max(e.rec);
                let q = ((e.rec as usize * 4) / records_total.max(1)).min(3);
                quarters[q] += 1;
            }
            Some((max_live, quarters))
        } else {
            None
        };
        let started_build = Instant::now();
        let mut result = build_tree(raw, 5, root_name, meta.clone(), &components);
        if let Some((max_live, quarters)) = profile_spread {
            eprintln!(
                "mftree-profile: io={:.0}ms parse={:.0}ms read_total={:.0}ms build_tree={:.0}ms runs={} workers={} chunk_mb={} chunks={} max_live_rec={} quarters={:?}",
                io_ns_total.load(Ordering::Relaxed) as f64 / 1e6,
                parse_ns_total.load(Ordering::Relaxed) as f64 / 1e6,
                read_ms,
                started_build.elapsed().as_secs_f64() * 1000.0,
                runs_count,
                workers,
                chunk_mb,
                chunk_count,
                max_live,
                quarters,
            );
        }
        if !components.is_empty() && result.find_dir(&components).is_none() {
            let msg = format!(
                "{} was not present in the MFT snapshot; showing {volume_root}",
                requested_path
            );
            result.meta.error_count += 1;
            result.meta.errors.push(msg);
            result.scope = result.root;
        }
        // If requested path was the root or resolved, use it as the displayed path.
        result.meta.requested_path = requested_path.to_string();
        result.meta.elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        let _ = started_build;
        Ok(result)
    }
}

#[cfg(not(windows))]
mod imp {
    use super::{ProgressFn, ScanError};
    use crate::scanner::model::ScanResult;

    pub fn scan(_requested_path: &str, _progress: ProgressFn<'_>) -> Result<ScanResult, ScanError> {
        Err(ScanError::Unsupported(
            "NTFS MFT scanning is only available on Windows".into(),
        ))
    }
}

pub use imp::scan;
