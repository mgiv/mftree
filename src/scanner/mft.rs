//! Pure parser for NTFS FILE records, update-sequence fixups and $DATA runlists.
//!
//! Everything here is independent of Windows APIs so the on-disk format logic can be tested
//! against synthetic records. `ntfs.rs` supplies raw MFT bytes from the volume handle.

const MAGIC_FILE: &[u8; 4] = b"FILE";
const ATTR_FILE_NAME: u32 = 0x30;
const ATTR_DATA: u32 = 0x80;
const ATTR_END: u32 = 0xFFFF_FFFF;
const FLAG_IN_USE: u16 = 0x0001;
const FLAG_DIRECTORY: u16 = 0x0002;
const ATTR_FLAG_COMPRESSED: u16 = 0x0001;
const ATTR_FLAG_SPARSE: u16 = 0x8000;

/// A decoded mapping-pairs run from a non-resident attribute.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DataRun {
    pub vcn: u64,
    pub len_clusters: u64,
    /// `None` for a sparse run (offset field width zero).
    pub lcn: Option<u64>,
}

/// A live base FILE record with a name and its unnamed data stream.
#[derive(Clone, Debug)]
pub struct RecordInfo {
    pub parent: u32,
    pub name: Box<str>,
    pub logical: u64,
    pub allocated: u64,
    pub is_dir: bool,
    /// True when the unnamed $DATA lives inside the MFT record rather than in clusters.
    pub resident: bool,
}

#[inline]
fn u16_at(b: &[u8], off: usize) -> Option<u16> {
    b.get(off..off + 2).map(|s| u16::from_le_bytes([s[0], s[1]]))
}

#[inline]
fn u32_at(b: &[u8], off: usize) -> Option<u32> {
    b.get(off..off + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

#[inline]
fn u64_at(b: &[u8], off: usize) -> Option<u64> {
    b.get(off..off + 8)
        .map(|s| u64::from_le_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]]))
}

/// Verify and apply the multi-sector transfer (update sequence) fixup in place.
///
/// The record header stores the update sequence number and an array of replacement words. Each
/// protected block ends with the USN; a mismatch means the record is torn or corrupt.
pub fn apply_fixup(record: &mut [u8]) -> Result<(), &'static str> {
    let len = record.len();
    if len < 48 || &record[0..4] != MAGIC_FILE {
        return Err("not a FILE record");
    }
    let usa_off = u16_at(record, 4).ok_or("short header")? as usize;
    let usa_count = u16_at(record, 6).ok_or("short header")? as usize;
    if usa_count < 2 {
        return Err("empty update sequence");
    }
    let blocks = usa_count - 1;
    if usa_off
        .checked_add(usa_count * 2)
        .is_none_or(|end| end > len)
    {
        return Err("update sequence out of bounds");
    }
    if len % blocks != 0 {
        return Err("update sequence stride mismatch");
    }
    let stride = len / blocks;
    if stride < 256 {
        return Err("invalid update sequence stride");
    }
    let usn = [record[usa_off], record[usa_off + 1]];
    for block in 0..blocks {
        let tail = (block + 1) * stride - 2;
        if record[tail] != usn[0] || record[tail + 1] != usn[1] {
            return Err("update sequence mismatch");
        }
        let repl = usa_off + 2 * (block + 1);
        record[tail] = record[repl];
        record[tail + 1] = record[repl + 1];
    }
    Ok(())
}

/// Decode NTFS mapping pairs (data runs) from a non-resident attribute.
pub fn decode_data_runs(bytes: &[u8], lowest_vcn: u64) -> Result<Vec<DataRun>, &'static str> {
    let mut runs = Vec::new();
    let mut i = 0usize;
    let mut lcn: i64 = 0;
    let mut vcn = lowest_vcn;
    while i < bytes.len() {
        let header = bytes[i];
        if header == 0 {
            break;
        }
        i += 1;
        let len_size = (header & 0x0F) as usize;
        let off_size = (header >> 4) as usize;
        if len_size == 0 || len_size > 8 || off_size > 8 {
            return Err("bad data run header");
        }
        let need = len_size + off_size;
        if i + need > bytes.len() {
            return Err("truncated data run");
        }
        let run_len = le_uint(&bytes[i..i + len_size]);
        i += len_size;
        if run_len == 0 {
            return Err("zero-length data run");
        }
        let mut next_lcn = lcn;
        let lcn_opt = if off_size == 0 {
            None
        } else {
            let raw = le_uint(&bytes[i..i + off_size]);
            i += off_size;
            let delta = sign_extend(raw, off_size);
            next_lcn = lcn.checked_add(delta).ok_or("run offset overflow")?;
            if next_lcn < 0 {
                None
            } else {
                Some(next_lcn as u64)
            }
        };
        lcn = next_lcn;
        let next_vcn = vcn.checked_add(run_len).ok_or("run length overflow")?;
        runs.push(DataRun {
            vcn,
            len_clusters: run_len,
            lcn: lcn_opt,
        });
        vcn = next_vcn;
    }
    Ok(runs)
}

fn le_uint(bytes: &[u8]) -> u64 {
    let mut v = 0u64;
    for (i, &b) in bytes.iter().enumerate() {
        v |= (b as u64) << (8 * i);
    }
    v
}

fn sign_extend(raw: u64, width: usize) -> i64 {
    let bits = width * 8;
    if bits >= 64 {
        raw as i64
    } else {
        let sign = 1u64 << (bits - 1);
        if raw & sign != 0 {
            (raw | (!0u64 << bits)) as i64
        } else {
            raw as i64
        }
    }
}

/// Extract the mapping pairs of the unnamed non-resident $DATA attribute, used to read `$MFT`
/// itself from record 0.
pub fn unnamed_data_runs(record: &[u8]) -> Result<Vec<DataRun>, &'static str> {
    let (runs_off, runs_len, lowest_vcn) = find_unnamed_data_runlist(record)?;
    let bytes = record
        .get(runs_off..runs_off.saturating_add(runs_len))
        .ok_or("runlist out of bounds")?;
    decode_data_runs(bytes, lowest_vcn)
}

fn find_unnamed_data_runlist(record: &[u8]) -> Result<(usize, usize, u64), &'static str> {
    let used = u32_at(record, 24).ok_or("short record")? as usize;
    let used = used.min(record.len());
    let mut off = u16_at(record, 20).ok_or("short record")? as usize;
    let mut guard = 0usize;
    while off + 8 <= used && guard < 4096 {
        guard += 1;
        let ty = u32_at(record, off).ok_or("bad attribute")?;
        if ty == ATTR_END {
            break;
        }
        let len = u32_at(record, off + 4).ok_or("bad attribute")? as usize;
        if len < 16 || off.checked_add(len).is_none_or(|end| end > used) {
            return Err("attribute overflows record");
        }
        let attr = &record[off..off + len];
        if ty == ATTR_DATA && attr[8] != 0 && attr[9] == 0 {
            let lowest_vcn = u64_at(attr, 0x10).ok_or("short data attribute")?;
            let runs_off = u16_at(attr, 0x20).ok_or("short data attribute")? as usize;
            if lowest_vcn == 0 {
                if runs_off < 0x40 || runs_off >= len {
                    return Err("bad runlist offset");
                }
                return Ok((off + runs_off, len - runs_off, lowest_vcn));
            }
        }
        off += len;
    }
    Err("no unnamed $DATA runlist")
}

/// Parse one already-fixed base record. Returns `Ok(None)` for deleted or extension records and
/// for live records without a usable name.
pub fn parse_record(record: &[u8], _record_number: u32) -> Result<Option<RecordInfo>, &'static str> {
    if record.len() < 48 || &record[0..4] != MAGIC_FILE {
        return Err("not a FILE record");
    }
    let flags = u16_at(record, 22).ok_or("short record")?;
    if flags & FLAG_IN_USE == 0 {
        return Ok(None);
    }
    let base_ref = u64_at(record, 32).ok_or("short record")?;
    if base_ref & 0x0000_FFFF_FFFF_FFFF != 0 {
        return Ok(None);
    }
    let is_dir = flags & FLAG_DIRECTORY != 0;
    let used = (u32_at(record, 24).ok_or("short record")? as usize).min(record.len());
    let mut off = u16_at(record, 20).ok_or("short record")? as usize;
    if off < 42 || off >= used {
        return Ok(None);
    }

    let mut best_name: Option<(u8, Box<str>)> = None;
    let mut parent: Option<u32> = None;
    let mut logical: Option<u64> = None;
    let mut allocated: Option<u64> = None;
    let mut resident = false;
    let mut guard = 0usize;

    while off + 8 <= used && guard < 8192 {
        guard += 1;
        let ty = u32_at(record, off).ok_or("bad attribute")?;
        if ty == ATTR_END {
            break;
        }
        let len = u32_at(record, off + 4).ok_or("bad attribute")? as usize;
        if len < 16 || off.checked_add(len).is_none_or(|end| end > used) {
            return Err("attribute overflows record");
        }
        let attr = &record[off..off + len];
        let nonresident = attr[8] != 0;
        let name_len = attr[9];

        if ty == ATTR_FILE_NAME && !nonresident && name_len == 0 {
            if let Some(content) = resident_content(attr) {
                if let Some((candidate_parent, priority, name)) = parse_file_name(content) {
                    let better = match &best_name {
                        None => true,
                        Some((best_priority, best)) => {
                            priority > *best_priority || (priority == *best_priority && name < *best)
                        }
                    };
                    if better {
                        best_name = Some((priority, name));
                        parent = Some(candidate_parent);
                    }
                }
            }
        } else if ty == ATTR_DATA && name_len == 0 {
            // Unnamed $DATA is the file's default stream. Attribute-list continuations arrive as
            // extension records (already skipped), so the base attribute with VCN 0 holds totals.
            if nonresident {
                if logical.is_none() {
                    let low_vcn = u64_at(attr, 0x10).unwrap_or(1);
                    if low_vcn == 0 && len >= 0x40 {
                        let alloc_field = u64_at(attr, 0x28).unwrap_or(0);
                        let real = u64_at(attr, 0x30).unwrap_or(0);
                        let attr_flags = u16_at(attr, 12).unwrap_or(0);
                        // Compressed and sparse attributes carry the bytes really occupied on
                        // disk at 0x40 (TotalAllocated); AllocatedSize may count sparse holes.
                        let on_disk = if attr_flags & (ATTR_FLAG_COMPRESSED | ATTR_FLAG_SPARSE) != 0 && len >= 0x48 {
                            u64_at(attr, 0x40).unwrap_or(alloc_field).min(alloc_field)
                        } else {
                            alloc_field
                        };
                        logical = Some(real);
                        allocated = Some(on_disk);
                    }
                }
            } else if logical.is_none() {
                let value_len = u32_at(attr, 0x10).unwrap_or(0) as u64;
                logical = Some(value_len);
                // Resident data lives inside the MFT record; the volume reader rounds it to a
                // cluster so "allocated" matches what the directory walker reports.
                allocated = Some(value_len);
                resident = true;
            }
        }
        off = off.checked_add(len).ok_or("attribute loop overflow")?;
    }

    let Some((_, name)) = best_name else {
        return Ok(None);
    };
    if name.is_empty() || name.contains('\0') || name.contains('/') || name.contains('\\') {
        return Ok(None);
    }
    let Some(parent) = parent else {
        return Ok(None);
    };
    let (logical, allocated) = if is_dir {
        (0, 0)
    } else {
        (logical.unwrap_or(0), allocated.unwrap_or(0))
    };
    Ok(Some(RecordInfo {
        parent,
        name,
        logical,
        allocated,
        is_dir,
        resident,
    }))
}

fn resident_content(attr: &[u8]) -> Option<&[u8]> {
    if attr.len() < 24 || attr[8] != 0 {
        return None;
    }
    let value_len = u32_at(attr, 0x10)? as usize;
    let value_off = u16_at(attr, 0x14)? as usize;
    if value_off < 24 {
        return None;
    }
    let end = value_off.checked_add(value_len)?;
    attr.get(value_off..end)
}

fn parse_file_name(content: &[u8]) -> Option<(u32, u8, Box<str>)> {
    if content.len() < 66 {
        return None;
    }
    let parent_ref = u64_at(content, 0)?;
    let parent_rec = parent_ref & 0x0000_FFFF_FFFF_FFFF;
    if parent_rec > u32::MAX as u64 {
        return None;
    }
    let name_len = content[64] as usize;
    let namespace = content[65];
    if name_len == 0 || name_len > 255 {
        return None;
    }
    let byte_len = name_len.checked_mul(2)?;
    let raw = content.get(66..66 + byte_len)?;
    let mut name = String::with_capacity(name_len);
    let units = raw.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]]));
    for ch in char::decode_utf16(units) {
        match ch {
            Ok(c) => name.push(c),
            Err(_) => name.push('\u{FFFD}'),
        }
    }
    // Prefer a long Win32 name over a POSIX name over an 8.3 DOS alias:
    //   3 = Win32 & DOS (the name itself is long and 8.3-compatible)
    //   1 = Win32 (long name; a separate namespace-2 attribute holds the 8.3 alias)
    //   0 = POSIX
    //   2 = DOS 8.3 alias only (last resort)
    let priority = match namespace {
        3 => 4,
        1 => 3,
        0 => 2,
        2 => 1,
        _ => 2,
    };
    Some((parent_rec as u32, priority, name.into_boxed_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const RECORD_SIZE: usize = 1024;

    fn attr_resident(ty: u32, content: &[u8]) -> Vec<u8> {
        let len = (24 + content.len() + 7) & !7;
        let mut a = vec![0u8; len];
        a[0..4].copy_from_slice(&ty.to_le_bytes());
        a[4..8].copy_from_slice(&(len as u32).to_le_bytes());
        a[8] = 0;
        a[16..20].copy_from_slice(&(content.len() as u32).to_le_bytes());
        a[20..22].copy_from_slice(&24u16.to_le_bytes());
        a[24..24 + content.len()].copy_from_slice(content);
        a
    }

    fn attr_data_nonresident(real: u64, alloc: u64, flags: u16, comp_unit: u16, compressed: Option<u64>) -> Vec<u8> {
        let header = if compressed.is_some() { 0x48 } else { 0x40 };
        let len = header + 8; // short runlist
        let mut a = vec![0u8; len];
        a[0..4].copy_from_slice(&ATTR_DATA.to_le_bytes());
        a[4..8].copy_from_slice(&(len as u32).to_le_bytes());
        a[8] = 1;
        a[12..14].copy_from_slice(&flags.to_le_bytes());
        a[16..24].copy_from_slice(&0u64.to_le_bytes());
        a[24..32].copy_from_slice(&0u64.to_le_bytes());
        a[32..34].copy_from_slice(&(header as u16).to_le_bytes());
        a[34..36].copy_from_slice(&comp_unit.to_le_bytes());
        a[40..48].copy_from_slice(&alloc.to_le_bytes());
        a[48..56].copy_from_slice(&real.to_le_bytes());
        a[56..64].copy_from_slice(&real.to_le_bytes());
        if let Some(c) = compressed {
            a[64..72].copy_from_slice(&c.to_le_bytes());
            a[72] = 0x11;
            a[73] = 0x01;
            a[74] = 0x00;
        } else {
            a[64] = 0x11;
            a[65] = 0x01;
            a[66] = 0x00;
        }
        a
    }

    fn file_name_attr(parent: u64, namespace: u8, name: &str) -> Vec<u8> {
        let units: Vec<u16> = name.encode_utf16().collect();
        let mut c = vec![0u8; 66 + units.len() * 2];
        c[0..8].copy_from_slice(&parent.to_le_bytes());
        c[64] = units.len() as u8;
        c[65] = namespace;
        for (i, u) in units.iter().enumerate() {
            c[66 + i * 2..68 + i * 2].copy_from_slice(&u.to_le_bytes());
        }
        attr_resident(ATTR_FILE_NAME, &c)
    }

    fn record(flags: u16, attrs: &[Vec<u8>]) -> Vec<u8> {
        let mut r = vec![0u8; RECORD_SIZE];
        r[0..4].copy_from_slice(MAGIC_FILE);
        r[4..6].copy_from_slice(&48u16.to_le_bytes());
        r[6..8].copy_from_slice(&3u16.to_le_bytes());
        r[20..22].copy_from_slice(&56u16.to_le_bytes());
        r[22..24].copy_from_slice(&flags.to_le_bytes());
        let mut off = 56usize;
        for a in attrs {
            r[off..off + a.len()].copy_from_slice(a);
            off += a.len();
        }
        r[off..off + 4].copy_from_slice(&ATTR_END.to_le_bytes());
        let used = ((off + 4 + 7) & !7) as u32;
        r[24..28].copy_from_slice(&used.to_le_bytes());
        r[28..32].copy_from_slice(&(RECORD_SIZE as u32).to_le_bytes());
        // Install the update sequence at sector tails and put the originals in the array.
        let usn = [0x5Au8, 0xA5];
        r[48] = usn[0];
        r[49] = usn[1];
        for block in 0..2 {
            let tail = (block + 1) * 512 - 2;
            r[50 + block * 2] = r[tail];
            r[51 + block * 2] = r[tail + 1];
            r[tail] = usn[0];
            r[tail + 1] = usn[1];
        }
        r
    }

    #[test]
    fn fixup_restores_tails_and_rejects_tearing() {
        let mut r = record(FLAG_IN_USE, &[file_name_attr(5, 2, "hello.txt")]);
        assert_eq!(&r[510..512], &[0x5A, 0xA5]);
        apply_fixup(&mut r).unwrap();
        assert_eq!(&r[0..4], b"FILE");
        let mut torn = r.clone();
        torn[512 + 100..512 + 104].copy_from_slice(&[1, 2, 3, 4]);
        torn[510] = 0;
        assert!(apply_fixup(&mut torn).is_err());
    }

    #[test]
    fn resident_file_parses_name_and_size() {
        let attrs = [
            file_name_attr(42, 2, "LONGFI~1.TXT"),
            file_name_attr(42, 1, "Long File Name.txt"),
            attr_resident(ATTR_DATA, b"hello world"),
        ];
        let mut r = record(FLAG_IN_USE, &attrs);
        apply_fixup(&mut r).unwrap();
        let info = parse_record(&r, 7).unwrap().unwrap();
        assert_eq!(info.parent, 42);
        assert_eq!(&*info.name, "Long File Name.txt");
        assert_eq!(info.logical, 11);
        assert_eq!(info.allocated, 11);
        assert!(!info.is_dir);
    }

    #[test]
    fn dos_alias_is_ignored_even_when_it_comes_last() {
        // Real records list the Win32 name and its 8.3 alias in either order.
        let attrs = [
            file_name_attr(5, 2, "FINALN~1.TXT"),
            file_name_attr(5, 1, "Earlier Win32 Name.txt"),
            file_name_attr(5, 3, "Final Name.txt"),
        ];
        let mut r = record(FLAG_IN_USE, &attrs);
        apply_fixup(&mut r).unwrap();
        let info = parse_record(&r, 50).unwrap().unwrap();
        assert_eq!(&*info.name, "Final Name.txt");

        // A Win32 name (1) always beats the 8.3 alias (2), whatever order they appear in.
        let attrs = [file_name_attr(5, 1, "Program Files"), file_name_attr(5, 2, "PROGRA~1")];
        let mut r = record(FLAG_IN_USE | FLAG_DIRECTORY, &attrs);
        apply_fixup(&mut r).unwrap();
        let info = parse_record(&r, 51).unwrap().unwrap();
        assert_eq!(&*info.name, "Program Files");
        assert!(info.is_dir);
    }

    #[test]
    fn nonresident_and_compressed_sizes() {
        let mut plain = attr_data_nonresident(100_000, 106_496, 0, 0, None);
        plain.shrink_to_fit();
        let mut r = record(FLAG_IN_USE, &[file_name_attr(5, 2, "movie.mkv"), plain]);
        apply_fixup(&mut r).unwrap();
        let info = parse_record(&r, 8).unwrap().unwrap();
        assert_eq!((info.logical, info.allocated), (100_000, 106_496));

        let compressed = attr_data_nonresident(1_000_000, 1_048_576, ATTR_FLAG_COMPRESSED, 4, Some(262_144));
        let mut r = record(FLAG_IN_USE, &[file_name_attr(5, 2, "log.txt"), compressed]);
        apply_fixup(&mut r).unwrap();
        let info = parse_record(&r, 9).unwrap().unwrap();
        assert_eq!((info.logical, info.allocated), (1_000_000, 262_144));

        // A sparse file reports its logical size but only its real on-disk clusters are allocated.
        let sparse = attr_data_nonresident(1_000_000, 1_048_576, ATTR_FLAG_SPARSE, 0, Some(16_384));
        let mut r = record(FLAG_IN_USE, &[file_name_attr(5, 1, "sparse.bin"), sparse]);
        apply_fixup(&mut r).unwrap();
        let info = parse_record(&r, 12).unwrap().unwrap();
        assert_eq!((info.logical, info.allocated), (1_000_000, 16_384));
    }

    #[test]
    fn deleted_and_extension_records_are_skipped() {
        let attrs = [file_name_attr(5, 2, "ghost.bin"), attr_resident(ATTR_DATA, b"1234")];
        let mut deleted = record(0, &attrs);
        apply_fixup(&mut deleted).unwrap();
        assert!(parse_record(&deleted, 10).unwrap().is_none());

        let mut extension = record(FLAG_IN_USE, &attrs);
        extension[32..40].copy_from_slice(&77u64.to_le_bytes());
        apply_fixup(&mut extension).unwrap();
        assert!(parse_record(&extension, 11).unwrap().is_none());
    }

    #[test]
    fn data_runs_decode_positive_and_negative_deltas() {
        // len 3 @ LCN 100; len 2 @ +10 (110); sparse len 4; len 1 @ -5 (105).
        let bytes = [0x11, 3, 100, 0x11, 2, 10, 0x01, 4, 0x11, 1, 0xFB, 0x00];
        let runs = decode_data_runs(&bytes, 0).unwrap();
        assert_eq!(runs.len(), 4);
        assert_eq!(runs[0], DataRun { vcn: 0, len_clusters: 3, lcn: Some(100) });
        assert_eq!(runs[1], DataRun { vcn: 3, len_clusters: 2, lcn: Some(110) });
        assert_eq!(runs[2], DataRun { vcn: 5, len_clusters: 4, lcn: None });
        assert_eq!(runs[3], DataRun { vcn: 9, len_clusters: 1, lcn: Some(105) });
    }

    #[test]
    fn mft_own_runlist_is_extracted() {
        let mut a = vec![0u8; 0x48];
        a[0..4].copy_from_slice(&ATTR_DATA.to_le_bytes());
        a[4..8].copy_from_slice(&(0x48u32).to_le_bytes());
        a[8] = 1;
        a[32..34].copy_from_slice(&0x40u16.to_le_bytes());
        a[64] = 0x21; // length field 1 byte, LCN delta field 2 bytes
        a[65] = 8;    // eight clusters
        a[66] = 0x00; // run offset 0x0400 little-endian
        a[67] = 0x04;
        let mut r = record(FLAG_IN_USE, &[file_name_attr(5, 2, "$MFT"), a]);
        apply_fixup(&mut r).unwrap();
        let runs = unnamed_data_runs(&r).unwrap();
        assert_eq!(runs, vec![DataRun { vcn: 0, len_clusters: 8, lcn: Some(0x0400) }]);
    }
}