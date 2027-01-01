use crate::fs_ops::{self, classify_kind};
use crate::settings::SortField;
use flate2::read::{DeflateDecoder, GzDecoder};
use flate2::write::DeflateEncoder;
use flate2::{Compression, Crc};
use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use zip::write::SimpleFileOptions;
use zip::{AesMode, CompressionMethod, ZipArchive, ZipWriter};

const MAX_BROWSE_ENTRIES: usize = 60_000;
const MAX_EXTRACT_ENTRIES: usize = 500_000;
const MAX_SINGLE_PREVIEW_BYTES: u64 = 32 * 1024 * 1024;
const MAX_EXTRACT_ENTRY_BYTES: u64 = 256 * 1024 * 1024 * 1024;
const MAX_TOTAL_EXTRACT_BYTES: u64 = 2 * 1024 * 1024 * 1024 * 1024;
const STREAM_BUF_BYTES: usize = 128 * 1024;
/// How much of the first encrypted entry [`verify_zip_password`] decrypts:
/// reaching EOF verifies the entry HMAC; larger entries fall back to the
/// password-verifier check done at reader init.
const VERIFY_PROBE_CAP_BYTES: u64 = 4 * 1024 * 1024;
const DIRECT_COMPRESS_MEM_LIMIT: u64 = 16 * 1024 * 1024;
/// How often (in extracted bytes) the TAR streaming path re-checks free space
/// on the destination volume.
const TAR_SPACE_CHECK_INTERVAL: u64 = 64 * 1024 * 1024;
/// Stop TAR extraction once the destination volume drops to this little free
/// space, so a tar bomb or an over-large archive cannot fill the disk.
const TAR_MIN_FREE_FLOOR: u64 = 256 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveKind {
    Zip,
    Tar,
    TarGz,
}

#[derive(Debug, Clone)]
pub struct ArchiveVirtualItem {
    pub name: String,
    pub inner_path: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified_secs: i64,
    pub extension: String,
    pub kind_label: String,
}

pub fn detect_archive_kind(path: &Path) -> Option<ArchiveKind> {
    let fname = path.file_name()?.to_string_lossy().to_ascii_lowercase();
    if fname.ends_with(".tar.gz") || fname.ends_with(".tgz") {
        return Some(ArchiveKind::TarGz);
    }
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("zip") => Some(ArchiveKind::Zip),
        Some("tar") => Some(ArchiveKind::Tar),
        _ => None,
    }
}

pub fn is_browsable_archive(path: &Path) -> bool {
    detect_archive_kind(path).is_some()
}

/// Normalizes an archive entry path and rejects traversal (`..`, root `/`, drive/ADS `:`, NUL/control chars).
pub fn sanitize_rel_path(raw: &str) -> Option<String> {
    if raw.bytes().any(|b| b < 0x20) {
        return None;
    }
    let normalized = raw.replace('\\', "/");
    let mut parts: Vec<String> = Vec::new();
    for seg in normalized.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." || seg.contains(':') {
            return None;
        }
        #[cfg(target_os = "windows")]
        {
            if seg
                .chars()
                .any(|c| matches!(c, '<' | '>' | '"' | '|' | '?' | '*'))
                || seg.ends_with('.')
                || seg.ends_with(' ')
            {
                return None;
            }
            let stem = seg.split('.').next().unwrap_or(seg).to_ascii_uppercase();
            if matches!(
                stem.as_str(),
                "CON"
                    | "PRN"
                    | "AUX"
                    | "NUL"
                    | "COM1"
                    | "COM2"
                    | "COM3"
                    | "COM4"
                    | "COM5"
                    | "COM6"
                    | "COM7"
                    | "COM8"
                    | "COM9"
                    | "LPT1"
                    | "LPT2"
                    | "LPT3"
                    | "LPT4"
                    | "LPT5"
                    | "LPT6"
                    | "LPT7"
                    | "LPT8"
                    | "LPT9"
            ) {
                return None;
            }
        }
        parts.push(seg.to_string());
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

/// Creates parent directories step-by-step under `dest_root`, refusing to traverse or overwrite any symlink.
fn safe_prepare_dest(dest_root: &Path, clean_rel: &str, is_dir: bool) -> Result<PathBuf, String> {
    let segs: Vec<&str> = clean_rel.split('/').collect();
    if segs.is_empty() {
        return Err(String::from("Empty destination path"));
    }
    let mut cur = dest_root.to_path_buf();
    for (idx, seg) in segs.iter().enumerate() {
        if seg.is_empty() || *seg == "." || *seg == ".." {
            return Err(format!("Unsafe archive segment: {seg}"));
        }
        cur.push(seg);
        let is_last = idx + 1 == segs.len();
        if let Ok(meta) = fs::symlink_metadata(&cur) {
            if meta.file_type().is_symlink() {
                return Err(format!(
                    "Refusing to traverse symlink inside destination: {}",
                    cur.display()
                ));
            }
            if !is_last && !meta.is_dir() {
                return Err(format!(
                    "Archive parent path is not a directory: {}",
                    cur.display()
                ));
            }
            if is_last && !is_dir && meta.is_dir() {
                return Err(format!(
                    "Cannot overwrite directory with file: {}",
                    cur.display()
                ));
            }
        } else if is_dir || !is_last {
            fs::create_dir(&cur).map_err(|e| format!("Cannot create folder: {e}"))?;
        }
    }
    Ok(cur)
}

/// Returns a write target that will not clobber pre-existing user data.
///
/// Bulk extraction must never silently overwrite a file that is already in the
/// destination directory — a very common way to lose data. Directory entries
/// keep their prepared path; a file entry whose target already exists gets a
/// unique, non-colliding name in the same directory, matching the behaviour
/// paste and single-entry extraction already use.
fn avoid_clobber(dest: PathBuf, is_dir: bool) -> PathBuf {
    if is_dir {
        return dest;
    }
    if fs::symlink_metadata(&dest).is_ok()
        && let (Some(parent), Some(name)) = (dest.parent(), dest.file_name())
    {
        return fs_ops::unique_target_path(parent, &name.to_string_lossy());
    }
    dest
}

#[derive(Clone)]
struct RawArchiveRecord {
    clean_path: String,
    is_dir: bool,
    size: u64,
    modified_secs: i64,
}

#[derive(Clone)]
struct ZipCdEntry {
    clean_path: String,
    method: u16,
    encrypted: bool,
    crc32: u32,
    compressed_size: u64,
    uncompressed_size: u64,
    local_header_offset: u64,
    modified_secs: i64,
    is_dir: bool,
}

fn read_u16_le(b: &[u8]) -> u16 {
    u16::from_le_bytes([b[0], b[1]])
}

fn read_u32_le(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

fn read_u64_le(b: &[u8]) -> u64 {
    u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
}

fn dos_datetime_to_secs(dos_time: u16, dos_date: u16) -> i64 {
    let sec = i64::from((dos_time & 0x1F) * 2);
    let min = i64::from((dos_time >> 5) & 0x3F);
    let hour = i64::from((dos_time >> 11) & 0x1F);
    let day = i64::from((dos_date & 0x1F).max(1));
    let month = i64::from(((dos_date >> 5) & 0x0F).clamp(1, 12));
    let year = i64::from((dos_date >> 9) & 0x7F) + 1980;
    chrono::NaiveDate::from_ymd_opt(year as i32, month as u32, day as u32)
        .and_then(|d| d.and_hms_opt(hour as u32, min as u32, sec.min(59) as u32))
        .map(|dt| dt.and_utc().timestamp())
        .unwrap_or(0)
}

fn parse_zip_cd(
    file: &mut File,
    max_entries: usize,
    reject_on_limit: bool,
) -> Result<Vec<ZipCdEntry>, String> {
    let file_len = file
        .seek(SeekFrom::End(0))
        .map_err(|e| format!("Failed to seek ZIP: {e}"))?;
    if file_len < 22 {
        return Err(String::from("Invalid or empty ZIP archive"));
    }

    let tail_len = file_len.min(65_557) as usize;
    let tail_start = file_len - tail_len as u64;
    file.seek(SeekFrom::Start(tail_start))
        .map_err(|e| format!("Failed to seek ZIP EOCD: {e}"))?;
    let mut tail = vec![0u8; tail_len];
    file.read_exact(&mut tail)
        .map_err(|e| format!("Failed to read ZIP EOCD: {e}"))?;

    let mut eocd_rel: Option<usize> = None;
    for i in (0..=tail_len - 22).rev() {
        if tail[i..i + 4] == [0x50, 0x4b, 0x05, 0x06] {
            let comment_len = read_u16_le(&tail[i + 20..i + 22]) as usize;
            if i + 22 + comment_len == tail_len {
                eocd_rel = Some(i);
                break;
            }
        }
    }
    let eocd_idx = eocd_rel.ok_or_else(|| String::from("ZIP End of Central Directory not found"))?;
    let mut cd_size = read_u32_le(&tail[eocd_idx + 12..eocd_idx + 16]) as u64;
    let mut cd_offset = read_u32_le(&tail[eocd_idx + 16..eocd_idx + 20]) as u64;

    if (cd_offset == u64::from(u32::MAX) || cd_size == u64::from(u32::MAX)) && eocd_idx >= 20 {
        let loc = &tail[eocd_idx - 20..eocd_idx];
        if loc[0..4] == [0x50, 0x4b, 0x06, 0x07] {
            let z64_eocd_off = read_u64_le(&loc[8..16]);
            if z64_eocd_off.saturating_add(56) <= file_len {
                file.seek(SeekFrom::Start(z64_eocd_off))
                    .map_err(|e| format!("Failed to seek Zip64 EOCD: {e}"))?;
                let mut z64 = [0u8; 56];
                file.read_exact(&mut z64)
                    .map_err(|e| format!("Failed to read Zip64 EOCD: {e}"))?;
                if z64[0..4] == [0x50, 0x4b, 0x06, 0x06] {
                    cd_size = read_u64_le(&z64[40..48]);
                    cd_offset = read_u64_le(&z64[48..56]);
                }
            }
        }
    }

    if cd_offset >= file_len
        || cd_size > 128 * 1024 * 1024
        || cd_offset.checked_add(cd_size).is_none_or(|end| end > file_len)
    {
        return Err(String::from("Corrupted or oversized ZIP Central Directory"));
    }

    file.seek(SeekFrom::Start(cd_offset))
        .map_err(|e| format!("Failed to seek ZIP CD: {e}"))?;
    let mut cd = vec![0u8; cd_size as usize];
    file.read_exact(&mut cd)
        .map_err(|e| format!("Failed to read ZIP CD: {e}"))?;

    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos + 46 <= cd.len() {
        if out.len() >= max_entries {
            if reject_on_limit {
                return Err(format!("ZIP archive exceeds {max_entries} entry safety limit"));
            }
            break;
        }
        if cd[pos..pos + 4] != [0x50, 0x4b, 0x01, 0x02] {
            break;
        }
        let made_by_os = cd[pos + 5];
        let gp_flags = read_u16_le(&cd[pos + 8..pos + 10]);
        let encrypted = (gp_flags & 0x0001) != 0;
        let method = read_u16_le(&cd[pos + 10..pos + 12]);
        let dos_time = read_u16_le(&cd[pos + 12..pos + 14]);
        let dos_date = read_u16_le(&cd[pos + 14..pos + 16]);
        let crc32 = read_u32_le(&cd[pos + 16..pos + 20]);
        let mut comp_sz = u64::from(read_u32_le(&cd[pos + 20..pos + 24]));
        let mut uncomp_sz = u64::from(read_u32_le(&cd[pos + 24..pos + 28]));
        let name_len = read_u16_le(&cd[pos + 28..pos + 30]) as usize;
        let extra_len = read_u16_le(&cd[pos + 30..pos + 32]) as usize;
        let comment_len = read_u16_le(&cd[pos + 32..pos + 34]) as usize;
        let ext_attr = read_u32_le(&cd[pos + 38..pos + 42]);
        let mut local_off = u64::from(read_u32_le(&cd[pos + 42..pos + 46]));

        let rec_end = pos + 46 + name_len + extra_len + comment_len;
        if rec_end > cd.len() {
            break;
        }
        if matches!(made_by_os, 3 | 19) && ((ext_attr >> 16) & 0o170000) == 0o120000 {
            pos = rec_end;
            continue;
        }

        // Handle Zip64 extra field (0x0001) when 32-bit fields hold sentinel values.
        let extra = &cd[pos + 46 + name_len..pos + 46 + name_len + extra_len];
        let mut ep = 0usize;
        while ep + 4 <= extra.len() {
            let tag = read_u16_le(&extra[ep..ep + 2]);
            let fsz = read_u16_le(&extra[ep + 2..ep + 4]) as usize;
            let body_start = ep + 4;
            let body_end = body_start.saturating_add(fsz).min(extra.len());
            if tag == 0x0001 {
                let mut fp = body_start;
                if uncomp_sz == u64::from(u32::MAX) && fp + 8 <= body_end {
                    uncomp_sz = read_u64_le(&extra[fp..fp + 8]);
                    fp += 8;
                }
                if comp_sz == u64::from(u32::MAX) && fp + 8 <= body_end {
                    comp_sz = read_u64_le(&extra[fp..fp + 8]);
                    fp += 8;
                }
                if local_off == u64::from(u32::MAX) && fp + 8 <= body_end {
                    local_off = read_u64_le(&extra[fp..fp + 8]);
                }
                break;
            }
            ep = body_end;
        }

        let raw_name = String::from_utf8_lossy(&cd[pos + 46..pos + 46 + name_len]).into_owned();
        let is_dir = raw_name.ends_with('/') || raw_name.ends_with('\\');
        if let Some(clean_path) = sanitize_rel_path(&raw_name) {
            out.push(ZipCdEntry {
                clean_path,
                method,
                encrypted,
                crc32,
                compressed_size: comp_sz,
                uncompressed_size: uncomp_sz,
                local_header_offset: local_off,
                modified_secs: dos_datetime_to_secs(dos_time, dos_date),
                is_dir,
            });
        }
        pos = rec_end;
    }

    Ok(out)
}

fn parse_tar_size(field: &[u8]) -> u64 {
    if field.first().is_some_and(|&b| (b & 0x80) != 0) {
        // GNU/POSIX base-256 big-endian encoding for files > 8 GiB.
        if (field[0] & 0x40) != 0 {
            return 0;
        }
        let mut val = u64::from(field[0] & 0x7F);
        for &b in &field[1..] {
            if val > (u64::MAX >> 8) {
                return u64::MAX;
            }
            val = (val << 8) | u64::from(b);
        }
        return val;
    }
    parse_tar_octal(field)
}

fn parse_tar_octal(field: &[u8]) -> u64 {
    let trimmed: Vec<u8> = field
        .iter()
        .copied()
        .take_while(|&b| b != 0 && b != b' ')
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if trimmed.is_empty() {
        return 0;
    }
    let s = String::from_utf8_lossy(&trimmed);
    u64::from_str_radix(s.trim(), 8).unwrap_or(0)
}

fn tar_entry_name(hdr: &[u8; 512]) -> String {
    let name_raw = hdr[0..100]
        .split(|&b| b == 0)
        .next()
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .unwrap_or_default();
    let prefix_raw = hdr[345..500]
        .split(|&b| b == 0)
        .next()
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .unwrap_or_default();
    if prefix_raw.is_empty() {
        name_raw
    } else if name_raw.is_empty() {
        prefix_raw
    } else {
        format!("{prefix_raw}/{name_raw}")
    }
}

fn skip_exact<R: Read>(
    reader: &mut R,
    mut remaining: u64,
    cancelled: Option<&AtomicBool>,
) -> Result<(), String> {
    if remaining > MAX_TOTAL_EXTRACT_BYTES.saturating_mul(2) {
        return Err(String::from("Archive skip length exceeds safety limit"));
    }
    let mut scratch = [0u8; 8192];
    while remaining > 0 {
        if cancelled.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(String::from("Cancelled"));
        }
        let step = remaining.min(scratch.len() as u64) as usize;
        reader
            .read_exact(&mut scratch[..step])
            .map_err(|e| format!("Archive read error: {e}"))?;
        remaining -= step as u64;
    }
    Ok(())
}

fn for_each_tar_entry<R: Read, F>(
    reader: &mut R,
    cancelled: Option<&AtomicBool>,
    mut on_entry: F,
) -> Result<(), String>
where
    F: FnMut(&str, u8, u64, i64, &mut dyn Read) -> Result<bool, String>,
{
    let mut hdr = [0u8; 512];
    let mut pax_path: Option<String> = None;
    let mut pax_size: Option<u64> = None;
    let mut gnu_longname: Option<String> = None;

    loop {
        if cancelled.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(String::from("Cancelled"));
        }
        let mut read = 0usize;
        while read < 512 {
            let n = reader
                .read(&mut hdr[read..])
                .map_err(|e| format!("TAR read error: {e}"))?;
            if n == 0 {
                if read == 0 {
                    return Ok(());
                }
                return Err(String::from("Truncated TAR header"));
            }
            read += n;
        }
        if hdr.iter().all(|&b| b == 0) {
            return Ok(());
        }

        let hdr_size = parse_tar_size(&hdr[124..136]);
        let mtime = parse_tar_octal(&hdr[136..148]) as i64;
        let typeflag = hdr[156];

        match typeflag {
            b'L' => {
                // GNU longname metadata record
                let pad = (512 - (hdr_size % 512)) % 512;
                let cap = hdr_size.min(64 * 1024) as usize;
                let mut buf = vec![0u8; cap];
                reader
                    .read_exact(&mut buf)
                    .map_err(|e| format!("TAR longname error: {e}"))?;
                if hdr_size > cap as u64 {
                    skip_exact(reader, hdr_size - cap as u64, cancelled)?;
                }
                skip_exact(reader, pad, cancelled)?;
                let trimmed = buf
                    .split(|&b| b == 0)
                    .next()
                    .map(|s| String::from_utf8_lossy(s).into_owned())
                    .unwrap_or_default();
                gnu_longname = Some(trimmed);
            }
            b'x' => {
                // PAX extended header ("<len> path=<val>\n" / "<len> size=<val>\n")
                let pad = (512 - (hdr_size % 512)) % 512;
                let cap = hdr_size.min(64 * 1024) as usize;
                let mut buf = vec![0u8; cap];
                reader
                    .read_exact(&mut buf)
                    .map_err(|e| format!("TAR PAX error: {e}"))?;
                if hdr_size > cap as u64 {
                    skip_exact(reader, hdr_size - cap as u64, cancelled)?;
                }
                skip_exact(reader, pad, cancelled)?;
                for line in String::from_utf8_lossy(&buf).lines() {
                    if let Some((_, kv)) = line.split_once(' ') {
                        if let Some(val) = kv.strip_prefix("path=") {
                            pax_path = Some(val.to_string());
                        } else if let Some(val) = kv.strip_prefix("size=")
                            && let Ok(parsed_sz) = val.trim().parse::<u64>()
                        {
                            pax_size = Some(parsed_sz);
                        }
                    }
                }
            }
            b'g' => {
                let pad = (512 - (hdr_size % 512)) % 512;
                skip_exact(reader, hdr_size.saturating_add(pad), cancelled)?;
            }
            _ => {
                let size = pax_size.take().unwrap_or(hdr_size);
                let pad = (512 - (size % 512)) % 512;
                let raw_name = pax_path
                    .take()
                    .or_else(|| gnu_longname.take())
                    .unwrap_or_else(|| tar_entry_name(&hdr));
                let mut limited = reader.take(size);
                let keep_going = on_entry(&raw_name, typeflag, size, mtime, &mut limited)?;
                let leftover = limited.limit();
                if leftover > 0 {
                    skip_exact(reader, leftover, cancelled)?;
                }
                if pad > 0 {
                    skip_exact(reader, pad, cancelled)?;
                }
                if !keep_going {
                    return Ok(());
                }
            }
        }
    }
}

fn collect_records(archive_path: &Path) -> Result<(ArchiveKind, Vec<RawArchiveRecord>), String> {
    let kind = detect_archive_kind(archive_path)
        .ok_or_else(|| format!("Unsupported archive format: {}", archive_path.display()))?;
    match kind {
        ArchiveKind::Zip => {
            let mut file =
                File::open(archive_path).map_err(|e| format!("Cannot open archive: {e}"))?;
            let entries = parse_zip_cd(&mut file, MAX_BROWSE_ENTRIES, false)?;
            let records = entries
                .into_iter()
                .map(|e| RawArchiveRecord {
                    clean_path: e.clean_path,
                    is_dir: e.is_dir,
                    size: e.uncompressed_size,
                    modified_secs: e.modified_secs,
                })
                .collect();
            Ok((kind, records))
        }
        ArchiveKind::Tar | ArchiveKind::TarGz => {
            let file =
                File::open(archive_path).map_err(|e| format!("Cannot open archive: {e}"))?;
            let buf = BufReader::new(file);
            let mut records = Vec::new();
            let mut count = 0usize;
            // Rejected (unsafe-path) entries must also count toward the
            // stop condition: otherwise a hostile tar.gz full of traversal
            // names never trips MAX_BROWSE_ENTRIES and gets fully
            // decompressed through the skip loops with no way to cancel.
            let mut rejected = 0usize;
            // Every header counts toward the stop condition, including
            // special typeflags (symlinks, hardlinks, devices) that are
            // skipped without being recorded: a hostile tar.gz of millions
            // of such headers must not be fully decompressed without a cap.
            let mut seen = 0usize;
            if kind == ArchiveKind::TarGz {
                let mut gz = GzDecoder::new(buf);
                for_each_tar_entry(&mut gz, None, |raw_name, typeflag, size, mtime, _| {
                    seen += 1;
                    if count >= MAX_BROWSE_ENTRIES
                        || rejected >= MAX_BROWSE_ENTRIES
                        || seen >= MAX_BROWSE_ENTRIES * 2
                    {
                        return Ok(false);
                    }
                    if !matches!(typeflag, 0 | b'0' | b'5') {
                        return Ok(true);
                    }
                    let is_dir = typeflag == b'5' || raw_name.ends_with('/');
                    if let Some(clean_path) = sanitize_rel_path(raw_name) {
                        records.push(RawArchiveRecord {
                            clean_path,
                            is_dir,
                            size: if is_dir { 0 } else { size },
                            modified_secs: mtime,
                        });
                        count += 1;
                    } else {
                        rejected += 1;
                    }
                    Ok(true)
                })?;
            } else {
                let mut r = buf;
                for_each_tar_entry(&mut r, None, |raw_name, typeflag, size, mtime, _| {
                    seen += 1;
                    if count >= MAX_BROWSE_ENTRIES
                        || rejected >= MAX_BROWSE_ENTRIES
                        || seen >= MAX_BROWSE_ENTRIES * 2
                    {
                        return Ok(false);
                    }
                    if !matches!(typeflag, 0 | b'0' | b'5') {
                        return Ok(true);
                    }
                    let is_dir = typeflag == b'5' || raw_name.ends_with('/');
                    if let Some(clean_path) = sanitize_rel_path(raw_name) {
                        records.push(RawArchiveRecord {
                            clean_path,
                            is_dir,
                            size: if is_dir { 0 } else { size },
                            modified_secs: mtime,
                        });
                        count += 1;
                    } else {
                        rejected += 1;
                    }
                    Ok(true)
                })?;
            }
            Ok((kind, records))
        }
    }
}

/// Lists virtual immediate children inside `archive_path` at `inner_prefix` (e.g. `""` or `"src/ui"`).
pub fn list_archive_dir(
    archive_path: &Path,
    inner_prefix: &str,
    sort_by: SortField,
    sort_asc: bool,
    folders_first: bool,
) -> Result<Vec<ArchiveVirtualItem>, String> {
    let (_, records) = collect_records(archive_path)?;
    let norm_prefix = inner_prefix.trim_matches('/').replace('\\', "/");
    let prefix_slash = if norm_prefix.is_empty() {
        String::new()
    } else {
        format!("{norm_prefix}/")
    };

    let mut folders: BTreeMap<String, (u64, i64)> = BTreeMap::new();
    let mut files: BTreeMap<String, (u64, i64)> = BTreeMap::new();

    for rec in records {
        let rel = if prefix_slash.is_empty() {
            rec.clean_path.as_str()
        } else if let Some(rest) = rec.clean_path.strip_prefix(&prefix_slash) {
            rest
        } else {
            continue;
        };
        if rel.is_empty() {
            continue;
        }
        if let Some((head, tail)) = rel.split_once('/') {
            let entry = folders.entry(head.to_string()).or_insert((0, rec.modified_secs));
            if !rec.is_dir {
                entry.0 = entry.0.saturating_add(rec.size);
            }
            if rec.modified_secs > entry.1 {
                entry.1 = rec.modified_secs;
            }
            let _ = tail;
        } else if rec.is_dir {
            folders.entry(rel.to_string()).or_insert((0, rec.modified_secs));
        } else {
            files.insert(rel.to_string(), (rec.size, rec.modified_secs));
        }
    }

    let mut out = Vec::with_capacity(folders.len() + files.len());
    for (name, (size, modified_secs)) in folders {
        let inner_path = if prefix_slash.is_empty() {
            name.clone()
        } else {
            format!("{prefix_slash}{name}")
        };
        let (kind_label, extension) = classify_kind(&name, true);
        out.push(ArchiveVirtualItem {
            name,
            inner_path,
            is_dir: true,
            size,
            modified_secs,
            extension,
            kind_label,
        });
    }
    // O(1) duplicate check instead of a linear scan per file entry, which
    // was O(n²) on hostile archives with tens of thousands of entries and
    // froze the UI thread while browsing.
    let mut out_names: HashSet<String> = HashSet::with_capacity(out.len() + files.len());
    for existing in &out {
        out_names.insert(existing.name.clone());
    }
    for (name, (size, modified_secs)) in files {
        // Skip duplicate name if somehow recorded both as folder and file.
        if !out_names.insert(name.clone()) {
            continue;
        }
        let inner_path = if prefix_slash.is_empty() {
            name.clone()
        } else {
            format!("{prefix_slash}{name}")
        };
        let (kind_label, extension) = classify_kind(&name, false);
        out.push(ArchiveVirtualItem {
            name,
            inner_path,
            is_dir: false,
            size,
            modified_secs,
            extension,
            kind_label,
        });
    }

    sort_virtual_items(&mut out, sort_by, sort_asc, folders_first);
    Ok(out)
}

fn sort_virtual_items(
    items: &mut [ArchiveVirtualItem],
    sort_by: SortField,
    sort_asc: bool,
    folders_first: bool,
) {
    items.sort_by(|a, b| {
        if folders_first && a.is_dir != b.is_dir {
            return b.is_dir.cmp(&a.is_dir);
        }
        let cmp = match sort_by {
            SortField::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            SortField::Size => a.size.cmp(&b.size),
            SortField::Modified => a.modified_secs.cmp(&b.modified_secs),
            SortField::Kind => a
                .kind_label
                .to_lowercase()
                .cmp(&b.kind_label.to_lowercase())
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())),
        };
        if sort_asc { cmp } else { cmp.reverse() }
    });
}

/// Extracts a single file from an archive into memory (bounded to 32 MB) for quick open / preview.
pub fn extract_single_to_path(
    archive_path: &Path,
    inner_path: &str,
    dest_file: &Path,
) -> Result<(), String> {
    let target_clean = sanitize_rel_path(inner_path)
        .ok_or_else(|| String::from("Invalid archive entry path"))?;
    let kind = detect_archive_kind(archive_path)
        .ok_or_else(|| String::from("Unsupported archive format"))?;
    if let Some(parent) = dest_file.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Cannot create temp dir: {e}"))?;
    }
    if fs::symlink_metadata(dest_file).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(String::from("Refusing to write through destination symlink"));
    }

    match kind {
        ArchiveKind::Zip => {
            let mut file = File::open(archive_path).map_err(|e| format!("Open error: {e}"))?;
            let entries = parse_zip_cd(&mut file, MAX_EXTRACT_ENTRIES, true)?;
            let entry = entries
                .into_iter()
                .find(|e| !e.is_dir && e.clean_path == target_clean)
                .ok_or_else(|| format!("Entry not found: {target_clean}"))?;
            if entry.uncompressed_size > MAX_SINGLE_PREVIEW_BYTES {
                return Err(String::from("File inside archive exceeds 32 MB quick-open limit; extract the archive instead."));
            }
            copy_zip_entry_to_file(
                &mut file,
                &entry,
                dest_file,
                MAX_SINGLE_PREVIEW_BYTES,
                None,
                None,
            )
        }
        ArchiveKind::Tar | ArchiveKind::TarGz => {
            let file = File::open(archive_path).map_err(|e| format!("Open error: {e}"))?;
            let buf = BufReader::new(file);
            let mut found = false;
            let mut handle_tar_entry =
                |raw_name: &str, typeflag: u8, size: u64, limited: &mut dyn Read| -> Result<bool, String> {
                    if matches!(typeflag, 0 | b'0')
                        && let Some(clean) = sanitize_rel_path(raw_name)
                        && clean == target_clean
                    {
                        if size > MAX_SINGLE_PREVIEW_BYTES {
                            return Err(String::from("File inside archive exceeds 32 MB quick-open limit; extract the archive instead."));
                        }
                        let mut out = File::create(dest_file)
                            .map_err(|e| format!("Cannot create file: {e}"))?;
                        let mut capped = limited.take(MAX_SINGLE_PREVIEW_BYTES + 1);
                        let written = std::io::copy(&mut capped, &mut out)
                            .map_err(|e| format!("Extract error: {e}"))?;
                        if written > MAX_SINGLE_PREVIEW_BYTES {
                            drop(out);
                            let _ = fs::remove_file(dest_file);
                            return Err(String::from("TAR entry exceeded 32 MB quick-open limit"));
                        }
                        found = true;
                        return Ok(false);
                    }
                    Ok(true)
                };
            if kind == ArchiveKind::TarGz {
                let mut gz = GzDecoder::new(buf);
                for_each_tar_entry(&mut gz, None, |raw_name, typeflag, size, _mtime, limited| {
                    handle_tar_entry(raw_name, typeflag, size, limited)
                })?;
            } else {
                let mut r = buf;
                for_each_tar_entry(&mut r, None, |raw_name, typeflag, size, _mtime, limited| {
                    handle_tar_entry(raw_name, typeflag, size, limited)
                })?;
            }
            if found {
                Ok(())
            } else {
                Err(format!("Entry not found: {target_clean}"))
            }
        }
    }
}

fn copy_zip_entry_to_file(
    archive_file: &mut File,
    entry: &ZipCdEntry,
    dest_file: &Path,
    max_bytes: u64,
    bytes_done: Option<&AtomicU64>,
    cancelled: Option<&AtomicBool>,
) -> Result<(), String> {
    if entry.encrypted {
        return Err(format!("Encrypted ZIP entries are not supported: {}", entry.clean_path));
    }
    if entry.uncompressed_size > max_bytes {
        return Err(format!("{} exceeds maximum allowed extracted size", entry.clean_path));
    }
    archive_file
        .seek(SeekFrom::Start(entry.local_header_offset))
        .map_err(|e| format!("ZIP seek error: {e}"))?;
    let mut hdr = [0u8; 30];
    archive_file
        .read_exact(&mut hdr)
        .map_err(|e| format!("ZIP header read error: {e}"))?;
    if hdr[0..4] != [0x50, 0x4b, 0x03, 0x04] {
        return Err(String::from("Invalid ZIP local header"));
    }
    let name_len = read_u16_le(&hdr[26..28]) as i64;
    let extra_len = read_u16_le(&hdr[28..30]) as i64;
    archive_file
        .seek(SeekFrom::Current(name_len + extra_len))
        .map_err(|e| format!("ZIP skip error: {e}"))?;

    if fs::symlink_metadata(dest_file).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(format!("Refusing to overwrite symlink: {}", dest_file.display()));
    }
    let mut out = BufWriter::new(
        File::create(dest_file).map_err(|e| format!("Cannot create {}: {e}", dest_file.display()))?,
    );
    let mut limited = archive_file.take(entry.compressed_size);
    let mut crc = Crc::new();
    let mut buf = vec![0u8; STREAM_BUF_BYTES];
    let mut total_written = 0u64;

    let copy_res: Result<(), String> = match entry.method {
        0 => loop {
            if cancelled.is_some_and(|c| c.load(Ordering::Relaxed)) {
                break Err(String::from("Cancelled"));
            }
            let n = limited
                .read(&mut buf)
                .map_err(|e| format!("ZIP read error: {e}"))?;
            if n == 0 {
                break Ok(());
            }
            total_written = total_written.saturating_add(n as u64);
            if total_written > max_bytes || total_written > entry.uncompressed_size {
                break Err(format!("ZIP stream size limit exceeded in {}", entry.clean_path));
            }
            crc.update(&buf[..n]);
            out.write_all(&buf[..n])
                .map_err(|e| format!("Write error: {e}"))?;
            if let Some(bd) = bytes_done {
                bd.fetch_add(n as u64, Ordering::Relaxed);
            }
        },
        8 => {
            let mut dec = DeflateDecoder::new(limited);
            loop {
                if cancelled.is_some_and(|c| c.load(Ordering::Relaxed)) {
                    break Err(String::from("Cancelled"));
                }
                let n = dec
                    .read(&mut buf)
                    .map_err(|e| format!("Deflate error in {}: {e}", entry.clean_path))?;
                if n == 0 {
                    break Ok(());
                }
                total_written = total_written.saturating_add(n as u64);
                if total_written > max_bytes || total_written > entry.uncompressed_size {
                    break Err(format!("ZIP stream size limit exceeded in {}", entry.clean_path));
                }
                crc.update(&buf[..n]);
                out.write_all(&buf[..n])
                    .map_err(|e| format!("Write error: {e}"))?;
                if let Some(bd) = bytes_done {
                    bd.fetch_add(n as u64, Ordering::Relaxed);
                }
            }
        }
        other => Err(format!(
            "Unsupported ZIP compression method {other} for {}",
            entry.clean_path
        )),
    };

    if let Err(e) = copy_res {
        drop(out);
        let _ = fs::remove_file(dest_file);
        return Err(e);
    }
    out.flush().map_err(|e| format!("Flush error: {e}"))?;
    if total_written != entry.uncompressed_size {
        let _ = fs::remove_file(dest_file);
        return Err(format!("ZIP size mismatch extracting {}", entry.clean_path));
    }
    // A zero CRC in the central directory is only tolerated for empty
    // entries; for non-empty streams it would silently skip the integrity
    // check on corrupted or deliberately crafted data. (Spec-compliant
    // writers always record the CRC, including for streamed entries.)
    if (entry.crc32 != 0 || entry.uncompressed_size != 0) && crc.sum() != entry.crc32 {
        let _ = fs::remove_file(dest_file);
        return Err(format!("CRC mismatch extracting {}", entry.clean_path));
    }
    Ok(())
}

/// Extracts an entire `.zip`, `.tar`, or `.tar.gz`/`.tgz` archive safely into `dest_dir` with progress.
pub fn extract_archive_with_progress(
    archive_path: &Path,
    dest_dir: &Path,
    bytes_done: Option<&AtomicU64>,
    bytes_total: Option<&AtomicU64>,
    items_done: Option<&AtomicUsize>,
    items_total: Option<&AtomicUsize>,
    cancelled: Option<&AtomicBool>,
) -> Result<Vec<PathBuf>, String> {
    let mut top_created: Vec<PathBuf> = Vec::new();
    let mut top_seen: HashSet<PathBuf> = HashSet::new();
    if let Err(e) = extract_archive_inner(
        archive_path,
        dest_dir,
        bytes_done,
        bytes_total,
        items_done,
        items_total,
        cancelled,
        &mut top_created,
        &mut top_seen,
    ) {
        // Roll back everything this run created so a failed extraction (tar
        // bomb, ENOSPC, cancel, size limit) leaves no partial files behind.
        // Only top-level entries created by this run are touched — avoid_clobber
        // guarantees they did not exist before, so pre-existing data is safe.
        for top in &top_created {
            let _ = fs::remove_dir_all(top).or_else(|_| fs::remove_file(top));
        }
        return Err(e);
    }
    Ok(top_created)
}

#[allow(clippy::too_many_arguments)]
fn extract_archive_inner(
    archive_path: &Path,
    dest_dir: &Path,
    bytes_done: Option<&AtomicU64>,
    bytes_total: Option<&AtomicU64>,
    items_done: Option<&AtomicUsize>,
    items_total: Option<&AtomicUsize>,
    cancelled: Option<&AtomicBool>,
    top_created: &mut Vec<PathBuf>,
    top_seen: &mut HashSet<PathBuf>,
) -> Result<(), String> {
    let kind = detect_archive_kind(archive_path)
        .ok_or_else(|| format!("Unsupported archive: {}", archive_path.display()))?;
    fs::create_dir_all(dest_dir)
        .map_err(|e| format!("Cannot create destination directory: {e}"))?;

    match kind {
        ArchiveKind::Zip => {
            let mut file =
                File::open(archive_path).map_err(|e| format!("Cannot open archive: {e}"))?;
            let entries = parse_zip_cd(&mut file, MAX_EXTRACT_ENTRIES, true)?;
            let total_b: u64 = entries
                .iter()
                .filter(|e| !e.is_dir)
                .map(|e| e.uncompressed_size)
                .fold(0u64, u64::saturating_add);
            if total_b > MAX_TOTAL_EXTRACT_BYTES {
                return Err(String::from("Archive extracted payload exceeds 2 TB safety limit"));
            }
            crate::drives::check_dest_disk_space(dest_dir, total_b)?;
            if let Some(bt) = bytes_total {
                bt.store(total_b, Ordering::Relaxed);
            }
            if let Some(it) = items_total {
                it.store(entries.len(), Ordering::Relaxed);
            }

            for entry in &entries {
                if cancelled.is_some_and(|c| c.load(Ordering::Relaxed)) {
                    return Err(String::from("Cancelled"));
                }
                // Check top-level existence BEFORE safe_prepare_dest creates
                // it, so rollback only removes folders this run created —
                // never a pre-existing folder holding user data.
                let mut top_candidate: Option<PathBuf> = None;
                if let Some(first_seg) = entry.clean_path.split('/').next() {
                    let top = dest_dir.join(first_seg);
                    if top_seen.insert(top.clone()) && fs::symlink_metadata(&top).is_err() {
                        top_candidate = Some(top);
                    }
                }
                let dest_path = avoid_clobber(
                    safe_prepare_dest(dest_dir, &entry.clean_path, entry.is_dir)?,
                    entry.is_dir,
                );
                if let Some(top) = top_candidate {
                    top_created.push(top);
                }
                if !entry.is_dir {
                    copy_zip_entry_to_file(
                        &mut file,
                        entry,
                        &dest_path,
                        MAX_EXTRACT_ENTRY_BYTES,
                        bytes_done,
                        cancelled,
                    )?;
                }
                if let Some(id) = items_done {
                    id.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
        ArchiveKind::Tar | ArchiveKind::TarGz => {
            if let Some(bt) = bytes_total
                && kind == ArchiveKind::Tar
                && let Ok(meta) = fs::metadata(archive_path)
            {
                bt.store(meta.len(), Ordering::Relaxed);
            }
            let file = File::open(archive_path).map_err(|e| format!("Cannot open archive: {e}"))?;
            let buf = BufReader::new(file);

            let mut total_extracted_bytes = 0u64;
            let mut last_space_check = 0u64;
            let mut extract_entry_count = 0usize;
            let mut extract_entry = |raw_name: &str,
                                     typeflag: u8,
                                     size: u64,
                                     _mtime: i64,
                                     limited: &mut dyn Read|
             -> Result<bool, String> {
                if cancelled.is_some_and(|c| c.load(Ordering::Relaxed)) {
                    return Err(String::from("Cancelled"));
                }
                // Count every header (including skipped symlink/hardlink/FIFO
                // entries) against the entry limit so a crafted tar with millions
                // of tiny or special entries cannot exhaust inodes or run
                // unbounded — mirroring the ZIP branch's MAX_EXTRACT_ENTRIES.
                extract_entry_count += 1;
                if extract_entry_count > MAX_EXTRACT_ENTRIES {
                    return Err(format!(
                        "Archive exceeds the {MAX_EXTRACT_ENTRIES}-entry safety limit"
                    ));
                }
                // Strictly accept regular files ('0'/0) and directories ('5'); skip symlinks, hardlinks, FIFOs, devices.
                if !matches!(typeflag, 0 | b'0' | b'5') {
                    return Ok(true);
                }
                let Some(clean) = sanitize_rel_path(raw_name) else {
                    return Ok(true);
                };
                let is_dir = typeflag == b'5' || raw_name.ends_with('/');
                if !is_dir && size > MAX_EXTRACT_ENTRY_BYTES {
                    return Err(format!("{clean} exceeds maximum allowed extracted size"));
                }
                // Existence checked before safe_prepare_dest creates it —
                // rollback must never delete a pre-existing folder (see the
                // zip branch above).
                let mut top_candidate: Option<PathBuf> = None;
                if let Some(first_seg) = clean.split('/').next() {
                    let top = dest_dir.join(first_seg);
                    if top_seen.insert(top.clone()) && fs::symlink_metadata(&top).is_err() {
                        top_candidate = Some(top);
                    }
                }
                let dest_path = avoid_clobber(safe_prepare_dest(dest_dir, &clean, is_dir)?, is_dir);
                if let Some(top) = top_candidate {
                    top_created.push(top);
                }
                if !is_dir {
                    let mut out = BufWriter::new(
                        File::create(&dest_path)
                            .map_err(|e| format!("Cannot create {}: {e}", dest_path.display()))?,
                    );
                    let mut entry_written = 0u64;
                    let mut chunk = vec![0u8; STREAM_BUF_BYTES];
                    loop {
                        if cancelled.is_some_and(|c| c.load(Ordering::Relaxed)) {
                            drop(out);
                            let _ = fs::remove_file(&dest_path);
                            return Err(String::from("Cancelled"));
                        }
                        let n = limited
                            .read(&mut chunk)
                            .map_err(|e| format!("TAR read error: {e}"))?;
                        if n == 0 {
                            break;
                        }
                        entry_written = entry_written.saturating_add(n as u64);
                        total_extracted_bytes = total_extracted_bytes.saturating_add(n as u64);
                        if entry_written > MAX_EXTRACT_ENTRY_BYTES
                            || total_extracted_bytes > MAX_TOTAL_EXTRACT_BYTES
                        {
                            drop(out);
                            let _ = fs::remove_file(&dest_path);
                            return Err(format!("TAR entry size limit exceeded in {clean}"));
                        }
                        // TAR payloads are streamed, so the total size is unknown
                        // up front and a pre-flight disk check (like ZIP's) is not
                        // possible. Re-check periodically instead and stop while
                        // there is still headroom, rather than writing until ENOSPC.
                        if total_extracted_bytes.saturating_sub(last_space_check)
                            >= TAR_SPACE_CHECK_INTERVAL
                        {
                            if let Err(e) = crate::drives::check_dest_min_free_space(
                                dest_dir,
                                TAR_MIN_FREE_FLOOR,
                            ) {
                                drop(out);
                                let _ = fs::remove_file(&dest_path);
                                return Err(e);
                            }
                            last_space_check = total_extracted_bytes;
                        }
                        out.write_all(&chunk[..n])
                            .map_err(|e| format!("Write error: {e}"))?;
                        if let Some(bd) = bytes_done {
                            bd.fetch_add(n as u64, Ordering::Relaxed);
                        }
                    }
                    out.flush().map_err(|e| format!("Flush error: {e}"))?;
                }
                if let Some(id) = items_done {
                    id.fetch_add(1, Ordering::Relaxed);
                }
                Ok(true)
            };

            if kind == ArchiveKind::TarGz {
                let mut gz = GzDecoder::new(buf);
                for_each_tar_entry(&mut gz, cancelled, |raw, tf, sz, mt, r| {
                    extract_entry(raw, tf, sz, mt, r)
                })?;
            } else {
                let mut r = buf;
                for_each_tar_entry(&mut r, cancelled, |raw, tf, sz, mt, r| {
                    extract_entry(raw, tf, sz, mt, r)
                })?;
            }
        }
    }

    Ok(())
}

struct ZipWriteEntryMeta {
    archive_name: String,
    is_dir: bool,
    method: u16,
    flags: u16,
    crc32: u32,
    comp_size: u64,
    uncomp_size: u64,
    local_offset: u64,
    used_zip64_local: bool,
}

type SourceTreeList = Vec<(PathBuf, String, bool, u64)>;

fn unique_zip_root_name(base: &str, used_lower: &mut HashSet<String>) -> String {
    if used_lower.insert(base.to_ascii_lowercase()) {
        return base.to_string();
    }
    let p = Path::new(base);
    let stem = p
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(base);
    let ext = p
        .extension()
        .and_then(|e| e.to_str())
        .filter(|e| !e.is_empty());
    for idx in 1..10_000 {
        let candidate = match ext {
            Some(e) if !base.starts_with('.') => format!("{stem} ({idx}).{e}"),
            _ => format!("{base} ({idx})"),
        };
        if used_lower.insert(candidate.to_ascii_lowercase()) {
            return candidate;
        }
    }
    base.to_string()
}

fn collect_source_tree(
    sources: &[PathBuf],
    cancelled: Option<&AtomicBool>,
) -> Result<(SourceTreeList, u64), String> {
    let mut entries = Vec::new();
    let mut total_bytes = 0u64;
    let mut used_roots: HashSet<String> = HashSet::with_capacity(sources.len());
    let mut root_items: Vec<(PathBuf, String, usize)> = Vec::with_capacity(sources.len());

    for src in sources {
        let raw_base = src
            .file_name()
            .and_then(|n| {
                let s = n.to_string_lossy().into_owned();
                if s.is_empty() { None } else { Some(s) }
            })
            .unwrap_or_else(|| {
                src.components()
                    .next_back()
                    .map(|c| match c {
                        Component::Normal(s) => s.to_string_lossy().into_owned(),
                        _ => String::from("item"),
                    })
                    .unwrap_or_else(|| String::from("item"))
            });
        let base_name = unique_zip_root_name(&raw_base, &mut used_roots);
        root_items.push((src.clone(), base_name, 0));
    }

    let mut stack: Vec<(PathBuf, String, usize)> = root_items.into_iter().rev().collect();

    while let Some((abs_path, rel_name, depth)) = stack.pop() {
        if cancelled.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(String::from("Cancelled"));
        }
        if depth > 256 {
            continue;
        }
        let meta = fs::symlink_metadata(&abs_path)
            .map_err(|e| format!("Cannot inspect {}: {e}", abs_path.display()))?;
        if meta.file_type().is_symlink() {
            continue;
        }
        let fname = abs_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("");
        if fname.starts_with(".vektor_zip_tmp_") {
            continue;
        }
        if meta.is_dir() {
            let dir_rel = if rel_name.ends_with('/') {
                rel_name
            } else {
                format!("{rel_name}/")
            };
            entries.push((abs_path.clone(), dir_rel.clone(), true, 0));
            let rd = fs::read_dir(&abs_path)
                .map_err(|e| format!("Cannot read {}: {e}", abs_path.display()))?;
            let mut children: Vec<(PathBuf, String, usize)> = Vec::new();
            for item in rd.flatten() {
                let child = item.path();
                let child_name = item.file_name().to_string_lossy().into_owned();
                children.push((child, format!("{dir_rel}{child_name}"), depth + 1));
            }
            for child in children.into_iter().rev() {
                stack.push(child);
            }
        } else if meta.is_file() {
            let sz = meta.len();
            total_bytes = total_bytes.saturating_add(sz);
            entries.push((abs_path, rel_name, false, sz));
        }
    }

    Ok((entries, total_bytes))
}

/// Compresses `sources` into a `.zip` file at `dest_zip` safely with Zip64 (>4 GB / >65535 entries),
/// atomic temp staging & cancellation.
pub fn compress_to_zip_with_progress(
    sources: &[PathBuf],
    dest_zip: &Path,
    bytes_done: Option<&AtomicU64>,
    bytes_total: Option<&AtomicU64>,
    items_done: Option<&AtomicUsize>,
    items_total: Option<&AtomicUsize>,
    cancelled: Option<&AtomicBool>,
) -> Result<(), String> {
    let (tree, total_b) = collect_source_tree(sources, cancelled)?;
    if tree.is_empty() {
        return Err(String::from("No files selected to compress"));
    }
    if let Some(bt) = bytes_total {
        bt.store(total_b, Ordering::Relaxed);
    }
    if let Some(it) = items_total {
        it.store(tree.len(), Ordering::Relaxed);
    }

    let parent = dest_zip.parent().unwrap_or_else(|| Path::new("."));
    crate::drives::check_dest_disk_space(parent, total_b)?;
    if fs::symlink_metadata(dest_zip).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(format!("Refusing to overwrite symlink: {}", dest_zip.display()));
    }
    let tmp_name = format!(
        ".vektor_zip_tmp_{}_{}",
        std::process::id(),
        dest_zip
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| String::from("archive.zip")),
    );
    let tmp_path = parent.join(tmp_name);

    let result: Result<(), String> = (|| {
        let file = File::create(&tmp_path)
            .map_err(|e| format!("Cannot create archive {}: {e}", dest_zip.display()))?;
        let mut w = BufWriter::new(file);
        let mut offset: u64 = 0;
        let mut cd_entries: Vec<ZipWriteEntryMeta> = Vec::with_capacity(tree.len());
        let mut io_buf = vec![0u8; STREAM_BUF_BYTES];

        for (src_path, arch_name, is_dir, sz) in &tree {
            if cancelled.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return Err(String::from("Cancelled"));
            }
            let local_off = offset;
            let name_len = utf8_floor_len(arch_name, u16::MAX as usize) as u16;
            let name_slice = &arch_name.as_bytes()[..name_len as usize];

            if *is_dir {
                let flags: u16 = 0x0800;
                write_zip_local_header(&mut w, 20, flags, 0, 0, 0, 0, name_slice, &[])?;
                offset += 30 + u64::from(name_len);
                cd_entries.push(ZipWriteEntryMeta {
                    archive_name: arch_name.clone(),
                    is_dir: true,
                    method: 0,
                    flags,
                    crc32: 0,
                    comp_size: 0,
                    uncomp_size: 0,
                    local_offset: local_off,
                    used_zip64_local: false,
                });
            } else if *sz <= DIRECT_COMPRESS_MEM_LIMIT {
                let mut reader = File::open(src_path)
                    .map_err(|e| format!("Cannot read {}: {e}", src_path.display()))?;
                let mut crc = Crc::new();
                let mut raw_bytes = Vec::with_capacity(*sz as usize);
                loop {
                    if cancelled.is_some_and(|c| c.load(Ordering::Relaxed)) {
                        return Err(String::from("Cancelled"));
                    }
                    let n = reader
                        .read(&mut io_buf)
                        .map_err(|e| format!("Read error {}: {e}", src_path.display()))?;
                    if n == 0 {
                        break;
                    }
                    crc.update(&io_buf[..n]);
                    raw_bytes.extend_from_slice(&io_buf[..n]);
                    if let Some(bd) = bytes_done {
                        bd.fetch_add(n as u64, Ordering::Relaxed);
                    }
                }
                let crc_val = crc.sum();
                let uncomp_sz = raw_bytes.len() as u64;
                let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
                enc.write_all(&raw_bytes)
                    .map_err(|e| format!("Compress error: {e}"))?;
                let comp_bytes = enc.finish().map_err(|e| format!("Compress error: {e}"))?;

                let (method, payload) = if comp_bytes.len() < raw_bytes.len() {
                    (8u16, comp_bytes.as_slice())
                } else {
                    (0u16, raw_bytes.as_slice())
                };
                let comp_sz = payload.len() as u64;
                let flags: u16 = 0x0800;
                write_zip_local_header(
                    &mut w,
                    20,
                    flags,
                    method,
                    crc_val,
                    comp_sz as u32,
                    uncomp_sz as u32,
                    name_slice,
                    &[],
                )?;
                w.write_all(payload)
                    .map_err(|e| format!("Write error: {e}"))?;
                offset += 30 + u64::from(name_len) + comp_sz;
                cd_entries.push(ZipWriteEntryMeta {
                    archive_name: arch_name.clone(),
                    is_dir: false,
                    method,
                    flags,
                    crc32: crc_val,
                    comp_size: comp_sz,
                    uncomp_size: uncomp_sz,
                    local_offset: local_off,
                    used_zip64_local: false,
                });
            } else {
                // Large file > 16 MB: stream via Deflate + Data Descriptor (0x0808) so RAM stays ~128 KB.
                // Emit Zip64 Local Extra + 8-byte Data Descriptor when input nears or exceeds 4 GiB.
                let use_zip64_dd = *sz >= u64::from(u32::MAX) - 64 * 1024 * 1024;
                let flags: u16 = 0x0800 | 0x0008;
                let mut local_extra = [0u8; 20];
                let (ver_needed, comp_hdr, uncomp_hdr, extra_slice): (u16, u32, u32, &[u8]) =
                    if use_zip64_dd {
                        local_extra[0..2].copy_from_slice(&0x0001u16.to_le_bytes());
                        local_extra[2..4].copy_from_slice(&16u16.to_le_bytes());
                        (45, u32::MAX, u32::MAX, &local_extra)
                    } else {
                        (20, 0, 0, &[])
                    };
                write_zip_local_header(
                    &mut w,
                    ver_needed,
                    flags,
                    8,
                    0,
                    comp_hdr,
                    uncomp_hdr,
                    name_slice,
                    extra_slice,
                )?;
                offset += 30 + u64::from(name_len) + extra_slice.len() as u64;

                struct CountingWriter<'a, W: Write> {
                    inner: &'a mut W,
                    written: u64,
                }
                impl<W: Write> Write for CountingWriter<'_, W> {
                    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                        let n = self.inner.write(buf)?;
                        self.written += n as u64;
                        Ok(n)
                    }
                    fn flush(&mut self) -> std::io::Result<()> {
                        self.inner.flush()
                    }
                }

                let mut reader = File::open(src_path)
                    .map_err(|e| format!("Cannot read {}: {e}", src_path.display()))?;
                let mut crc = Crc::new();
                let mut uncomp_sz: u64 = 0;
                let comp_written: u64;
                {
                    let cw = CountingWriter {
                        inner: &mut w,
                        written: 0,
                    };
                    let mut enc = DeflateEncoder::new(cw, Compression::default());
                    loop {
                        if cancelled.is_some_and(|c| c.load(Ordering::Relaxed)) {
                            return Err(String::from("Cancelled"));
                        }
                        let n = reader
                            .read(&mut io_buf)
                            .map_err(|e| format!("Read error {}: {e}", src_path.display()))?;
                        if n == 0 {
                            break;
                        }
                        crc.update(&io_buf[..n]);
                        uncomp_sz += n as u64;
                        enc.write_all(&io_buf[..n])
                            .map_err(|e| format!("Compress error: {e}"))?;
                        if let Some(bd) = bytes_done {
                            bd.fetch_add(n as u64, Ordering::Relaxed);
                        }
                    }
                    let cw = enc.finish().map_err(|e| format!("Compress error: {e}"))?;
                    comp_written = cw.written;
                }
                if !use_zip64_dd
                    && (uncomp_sz >= u64::from(u32::MAX) || comp_written >= u64::from(u32::MAX))
                {
                    return Err(String::from("Stream unexpectedly exceeded 32-bit ZIP descriptor capacity"));
                }
                let crc_val = crc.sum();
                // Write Data Descriptor PK\x07\x08 (8-byte sizes when Zip64, 4-byte sizes otherwise)
                if use_zip64_dd {
                    w.write_all(&[0x50, 0x4b, 0x07, 0x08])
                        .and_then(|_| w.write_all(&crc_val.to_le_bytes()))
                        .and_then(|_| w.write_all(&comp_written.to_le_bytes()))
                        .and_then(|_| w.write_all(&uncomp_sz.to_le_bytes()))
                        .map_err(|e| format!("Write error: {e}"))?;
                    offset += comp_written + 24;
                } else {
                    let comp_u32 = comp_written as u32;
                    let uncomp_u32 = uncomp_sz as u32;
                    w.write_all(&[0x50, 0x4b, 0x07, 0x08])
                        .and_then(|_| w.write_all(&crc_val.to_le_bytes()))
                        .and_then(|_| w.write_all(&comp_u32.to_le_bytes()))
                        .and_then(|_| w.write_all(&uncomp_u32.to_le_bytes()))
                        .map_err(|e| format!("Write error: {e}"))?;
                    offset += comp_written + 16;
                }

                cd_entries.push(ZipWriteEntryMeta {
                    archive_name: arch_name.clone(),
                    is_dir: false,
                    method: 8,
                    flags,
                    crc32: crc_val,
                    comp_size: comp_written,
                    uncomp_size: uncomp_sz,
                    local_offset: local_off,
                    used_zip64_local: use_zip64_dd,
                });
            }

            if let Some(id) = items_done {
                id.fetch_add(1, Ordering::Relaxed);
            }
        }

        write_zip_cd_and_eocd(&mut w, &cd_entries, offset)?;
        w.flush().map_err(|e| format!("Flush error: {e}"))?;
        Ok(())
    })();

    if let Err(e) = result {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }
    fs::rename(&tmp_path, dest_zip).map_err(|e| {
        let _ = fs::remove_file(&tmp_path);
        format!("Failed to finalize archive {}: {e}", dest_zip.display())
    })?;
    Ok(())
}

fn utf8_floor_len(s: &str, max_bytes: usize) -> usize {
    let mut len = s.len().min(max_bytes);
    while len > 0 && !s.is_char_boundary(len) {
        len -= 1;
    }
    len
}

fn write_zip_cd_and_eocd<W: Write>(
    w: &mut W,
    cd_entries: &[ZipWriteEntryMeta],
    cd_offset: u64,
) -> Result<(), String> {
    let mut cd_size: u64 = 0;
    let mut used_zip64_entry = false;

    for ce in cd_entries {
        let nb = ce.archive_name.as_bytes();
        let nlen = utf8_floor_len(&ce.archive_name, u16::MAX as usize) as u16;
        let ext_attr: u32 = if ce.is_dir { 0x10 } else { 0x20 };

        let mut z64_body = [0u8; 24];
        let mut z64_len = 0usize;
        let uncomp_32 = if ce.uncomp_size >= u64::from(u32::MAX) {
            z64_body[z64_len..z64_len + 8].copy_from_slice(&ce.uncomp_size.to_le_bytes());
            z64_len += 8;
            u32::MAX
        } else {
            ce.uncomp_size as u32
        };
        let comp_32 = if ce.comp_size >= u64::from(u32::MAX) {
            z64_body[z64_len..z64_len + 8].copy_from_slice(&ce.comp_size.to_le_bytes());
            z64_len += 8;
            u32::MAX
        } else {
            ce.comp_size as u32
        };
        let off_32 = if ce.local_offset >= u64::from(u32::MAX) {
            z64_body[z64_len..z64_len + 8].copy_from_slice(&ce.local_offset.to_le_bytes());
            z64_len += 8;
            u32::MAX
        } else {
            ce.local_offset as u32
        };

        let extra_len: u16 = if z64_len > 0 { (4 + z64_len) as u16 } else { 0 };
        let ver_needed: u16 = if z64_len > 0 || ce.used_zip64_local {
            used_zip64_entry = true;
            45
        } else {
            20
        };

        w.write_all(&[0x50, 0x4b, 0x01, 0x02])
            .and_then(|_| w.write_all(&ver_needed.to_le_bytes()))
            .and_then(|_| w.write_all(&ver_needed.to_le_bytes()))
            .and_then(|_| w.write_all(&ce.flags.to_le_bytes()))
            .and_then(|_| w.write_all(&ce.method.to_le_bytes()))
            .and_then(|_| w.write_all(&0u16.to_le_bytes()))
            .and_then(|_| w.write_all(&0u16.to_le_bytes()))
            .and_then(|_| w.write_all(&ce.crc32.to_le_bytes()))
            .and_then(|_| w.write_all(&comp_32.to_le_bytes()))
            .and_then(|_| w.write_all(&uncomp_32.to_le_bytes()))
            .and_then(|_| w.write_all(&nlen.to_le_bytes()))
            .and_then(|_| w.write_all(&extra_len.to_le_bytes()))
            .and_then(|_| w.write_all(&0u16.to_le_bytes()))
            .and_then(|_| w.write_all(&0u16.to_le_bytes()))
            .and_then(|_| w.write_all(&0u16.to_le_bytes()))
            .and_then(|_| w.write_all(&ext_attr.to_le_bytes()))
            .and_then(|_| w.write_all(&off_32.to_le_bytes()))
            .and_then(|_| w.write_all(&nb[..nlen as usize]))
            .and_then(|_| {
                if z64_len > 0 {
                    w.write_all(&0x0001u16.to_le_bytes())?;
                    w.write_all(&(z64_len as u16).to_le_bytes())?;
                    w.write_all(&z64_body[..z64_len])
                } else {
                    Ok(())
                }
            })
            .map_err(|e| format!("CD write error: {e}"))?;
        cd_size = cd_size.saturating_add(46 + u64::from(nlen) + u64::from(extra_len));
    }

    let total_entries_u64 = cd_entries.len() as u64;
    let need_zip64_eocd = used_zip64_entry
        || total_entries_u64 >= u64::from(u16::MAX)
        || cd_size >= u64::from(u32::MAX)
        || cd_offset >= u64::from(u32::MAX);

    if need_zip64_eocd {
        let z64_eocd_offset = cd_offset.saturating_add(cd_size);
        // Zip64 End of Central Directory Record (PK\x06\x06)
        w.write_all(&[0x50, 0x4b, 0x06, 0x06])
            .and_then(|_| w.write_all(&44u64.to_le_bytes()))
            .and_then(|_| w.write_all(&45u16.to_le_bytes()))
            .and_then(|_| w.write_all(&45u16.to_le_bytes()))
            .and_then(|_| w.write_all(&0u32.to_le_bytes()))
            .and_then(|_| w.write_all(&0u32.to_le_bytes()))
            .and_then(|_| w.write_all(&total_entries_u64.to_le_bytes()))
            .and_then(|_| w.write_all(&total_entries_u64.to_le_bytes()))
            .and_then(|_| w.write_all(&cd_size.to_le_bytes()))
            .and_then(|_| w.write_all(&cd_offset.to_le_bytes()))
            // Zip64 End of Central Directory Locator (PK\x06\x07)
            .and_then(|_| w.write_all(&[0x50, 0x4b, 0x06, 0x07]))
            .and_then(|_| w.write_all(&0u32.to_le_bytes()))
            .and_then(|_| w.write_all(&z64_eocd_offset.to_le_bytes()))
            .and_then(|_| w.write_all(&1u32.to_le_bytes()))
            .map_err(|e| format!("Zip64 EOCD write error: {e}"))?;
    }

    let eocd_entries = cd_entries.len().min(u16::MAX as usize) as u16;
    let eocd_cd_size = cd_size.min(u64::from(u32::MAX)) as u32;
    let eocd_cd_offset = cd_offset.min(u64::from(u32::MAX)) as u32;
    w.write_all(&[0x50, 0x4b, 0x05, 0x06])
        .and_then(|_| w.write_all(&0u16.to_le_bytes()))
        .and_then(|_| w.write_all(&0u16.to_le_bytes()))
        .and_then(|_| w.write_all(&eocd_entries.to_le_bytes()))
        .and_then(|_| w.write_all(&eocd_entries.to_le_bytes()))
        .and_then(|_| w.write_all(&eocd_cd_size.to_le_bytes()))
        .and_then(|_| w.write_all(&eocd_cd_offset.to_le_bytes()))
        .and_then(|_| w.write_all(&0u16.to_le_bytes()))
        .map_err(|e| format!("EOCD write error: {e}"))
}

#[allow(clippy::too_many_arguments)]
fn write_zip_local_header<W: Write>(
    w: &mut W,
    ver_needed: u16,
    flags: u16,
    method: u16,
    crc32: u32,
    comp_sz: u32,
    uncomp_sz: u32,
    name_bytes: &[u8],
    extra_bytes: &[u8],
) -> Result<(), String> {
    let nlen = name_bytes.len() as u16;
    let elen = extra_bytes.len() as u16;
    w.write_all(&[0x50, 0x4b, 0x03, 0x04])
        .and_then(|_| w.write_all(&ver_needed.to_le_bytes()))
        .and_then(|_| w.write_all(&flags.to_le_bytes()))
        .and_then(|_| w.write_all(&method.to_le_bytes()))
        .and_then(|_| w.write_all(&0u16.to_le_bytes()))
        .and_then(|_| w.write_all(&0u16.to_le_bytes()))
        .and_then(|_| w.write_all(&crc32.to_le_bytes()))
        .and_then(|_| w.write_all(&comp_sz.to_le_bytes()))
        .and_then(|_| w.write_all(&uncomp_sz.to_le_bytes()))
        .and_then(|_| w.write_all(&nlen.to_le_bytes()))
        .and_then(|_| w.write_all(&elen.to_le_bytes()))
        .and_then(|_| w.write_all(name_bytes))
        .and_then(|_| w.write_all(extra_bytes))
        .map_err(|e| format!("Local header write error: {e}"))
}

pub fn default_zip_target(sources: &[PathBuf]) -> Option<PathBuf> {
    let first = sources.first()?;
    let parent = first.parent()?;
    let base = if sources.len() == 1 {
        first
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| String::from("archive"))
    } else {
        String::from("Archive")
    };
    let stem = if sources.len() == 1 && !first.is_dir() {
        Path::new(&base)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or(base)
    } else {
        base
    };
    let candidate = parent.join(format!("{stem}.zip"));
    if fs::symlink_metadata(&candidate).is_err() {
        Some(candidate)
    } else {
        Some(fs_ops::unique_target_path(parent, &format!("{stem}.zip")))
    }
}

pub fn default_extract_subdir(archive_path: &Path) -> PathBuf {
    let parent = archive_path.parent().unwrap_or_else(|| Path::new("."));
    let fname = archive_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| String::from("extracted"));
    let lower = fname.to_ascii_lowercase();
    let stem = if lower.ends_with(".tar.gz") {
        &fname[..fname.len() - 7]
    } else if let Some(dot) = fname.rfind('.')
        && dot > 0
    {
        &fname[..dot]
    } else {
        fname.as_str()
    };
    let cand = parent.join(stem);
    if fs::symlink_metadata(&cand).is_err() {
        cand
    } else {
        fs_ops::unique_target_path(parent, stem)
    }
}

/// Returns `true` when a ZIP archive contains at least one encrypted entry.
/// Reading entry metadata (name/size/`encrypted`) does not need the password,
/// so this works without one.
pub fn zip_is_encrypted(zip_path: &Path) -> Result<bool, String> {
    let file = File::open(zip_path).map_err(|e| format!("Cannot open archive: {e}"))?;
    let mut archive =
        ZipArchive::new(BufReader::new(file)).map_err(|e| format!("Cannot read archive: {e}"))?;
    for i in 0..archive.len() {
        // by_index_raw reads central-directory metadata (including the
        // encryption flag) without needing a password; by_index would error
        // with InvalidPassword on an encrypted entry.
        let Ok(entry) = archive.by_index_raw(i) else {
            continue;
        };
        if entry.encrypted() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Verifies `password` against `zip_path` by attempting to decrypt the first
/// encrypted file entry. The zip crate checks the AES password verifier bytes
/// when the reader initializes, so a wrong password is rejected right away;
/// the probe then reads toward EOF (capped at [`VERIFY_PROBE_CAP_BYTES`]) so
/// the entry HMAC is verified too for small entries. Archives without
/// encrypted entries are accepted as-is (there is nothing to decrypt).
pub fn verify_zip_password(zip_path: &Path, password: &str) -> Result<(), String> {
    let file = File::open(zip_path).map_err(|e| format!("Cannot open archive: {e}"))?;
    let mut archive =
        ZipArchive::new(BufReader::new(file)).map_err(|e| format!("Cannot read archive: {e}"))?;
    let mut encrypted_idx: Option<usize> = None;
    for i in 0..archive.len() {
        // Only file entries are probed: a directory entry carries no content
        // (reading it would hit EOF even with the correct password), so
        // probing one would wrongly lock the user out.
        if let Ok(entry) = archive.by_index_raw(i)
            && entry.encrypted()
            && !entry.is_dir()
        {
            encrypted_idx = Some(i);
            break;
        }
    }
    let Some(idx) = encrypted_idx else {
        return Ok(());
    };
    let mut entry = match archive.by_index_decrypt(idx, password.as_bytes()) {
        Ok(entry) => entry,
        Err(e) => {
            // A wrong password fails the verifier check at reader init;
            // surface it as a friendly message.
            if format!("{e}").to_lowercase().contains("password") {
                return Err(String::from("Wrong password"));
            }
            return Err(format!("Cannot open archive entry: {e}"));
        }
    };
    // Probe by reading toward EOF (capped) so the entry HMAC is verified for
    // small entries; a 0-byte encrypted entry legitimately returns Ok(0)
    // immediately. For entries larger than the cap only the verifier (checked
    // at init) stands between a wrong password and a false "verified".
    let mut probe = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = match entry.read(&mut probe) {
            Ok(n) => n,
            Err(e) => {
                if format!("{e}").to_lowercase().contains("password") {
                    return Err(String::from("Wrong password"));
                }
                return Err(format!("Cannot decrypt archive entry: {e}"));
            }
        };
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if total >= VERIFY_PROBE_CAP_BYTES {
            break;
        }
    }
    Ok(())
}

/// Extracts a single entry from an AES-encrypted ZIP to `dest_file`,
/// verifying `password`. Same limits and safety checks as
/// [`extract_single_to_path`]; the zip crate validates the password verifier
/// and the entry HMAC while reading, so a wrong password or tampered data
/// fails instead of writing garbage.
pub fn extract_single_to_path_encrypted(
    archive_path: &Path,
    inner_path: &str,
    dest_file: &Path,
    password: &str,
) -> Result<(), String> {
    let target_clean = sanitize_rel_path(inner_path)
        .ok_or_else(|| String::from("Invalid archive entry path"))?;
    if password.is_empty() {
        return Err(String::from("Password must not be empty"));
    }
    if fs::symlink_metadata(dest_file).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(String::from("Refusing to write through destination symlink"));
    }
    let file = File::open(archive_path).map_err(|e| format!("Open error: {e}"))?;
    let mut zip =
        ZipArchive::new(BufReader::new(file)).map_err(|e| format!("Cannot read archive: {e}"))?;
    let mut idx: Option<usize> = None;
    let mut entry_size: u64 = 0;
    for i in 0..zip.len() {
        let raw = zip
            .by_index_raw(i)
            .map_err(|e| format!("Cannot read archive entry: {e}"))?;
        if raw.is_dir() {
            continue;
        }
        let name = raw.name().replace('\\', "/");
        if sanitize_rel_path(&name).as_deref() == Some(target_clean.as_str()) {
            entry_size = raw.size();
            idx = Some(i);
            break;
        }
    }
    let Some(idx) = idx else {
        return Err(format!("Entry not found: {target_clean}"));
    };
    if entry_size > MAX_SINGLE_PREVIEW_BYTES {
        return Err(String::from(
            "File inside archive exceeds 32 MB quick-open limit; extract the archive instead.",
        ));
    }
    if let Some(parent) = dest_file.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Cannot create temp dir: {e}"))?;
    }
    // Re-check the symlink guard right before creating: the entry scan and
    // decrypt setup above take time, and File::create follows symlinks.
    if fs::symlink_metadata(dest_file).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(String::from("Refusing to write through destination symlink"));
    }
    let entry = zip
        .by_index_decrypt(idx, password.as_bytes())
        .map_err(|e| format!("Cannot open archive entry: {e}"))?;
    let mut out = BufWriter::new(
        File::create(dest_file)
            .map_err(|e| format!("Cannot create {}: {e}", dest_file.display()))?,
    );
    // Reading to EOF makes the zip crate verify the entry HMAC; a wrong
    // password or corrupted data fails here instead of writing garbage. The
    // destination file is removed on any failure so no partial/empty file is
    // left behind.
    let copy_res: Result<(), String> = (|| {
        let mut limited = entry.take(MAX_SINGLE_PREVIEW_BYTES + 1);
        let mut buf = vec![0u8; STREAM_BUF_BYTES];
        let mut total = 0u64;
        loop {
            let n = limited
                .read(&mut buf)
                .map_err(|e| format!("Decrypt error: {e}"))?;
            if n == 0 {
                break;
            }
            total = total.saturating_add(n as u64);
            if total > MAX_SINGLE_PREVIEW_BYTES {
                return Err(String::from(
                    "Decrypted entry exceeds the quick-open size limit",
                ));
            }
            out.write_all(&buf[..n])
                .map_err(|e| format!("Write error: {e}"))?;
        }
        out.flush().map_err(|e| format!("Write error: {e}"))?;
        Ok(())
    })();
    if let Err(e) = copy_res {
        let _ = fs::remove_file(dest_file);
        return Err(e);
    }
    Ok(())
}

/// Creates an AES-256 (WinZIP AE-2) encrypted ZIP protected by `password`.
///
/// Uses the `zip` crate for the crypto (the plain path stays hand-rolled), and
/// mirrors its safety checks: destination disk-space budget, symlink refusal,
/// atomic temp-file + rename, per-entry size limit and cancellation. Directory
/// entries are added unencrypted (`add_directory` forces that); file entries
/// carry the AES extra field, password verifier and HMAC authentication code.
#[allow(clippy::too_many_arguments)]
pub fn compress_to_zip_encrypted_with_progress(
    sources: &[PathBuf],
    dest_zip: &Path,
    password: &str,
    bytes_done: Option<&AtomicU64>,
    bytes_total: Option<&AtomicU64>,
    items_done: Option<&AtomicUsize>,
    items_total: Option<&AtomicUsize>,
    cancelled: Option<&AtomicBool>,
) -> Result<(), String> {
    if password.is_empty() {
        return Err(String::from("Password must not be empty"));
    }
    let (tree, total_b) = collect_source_tree(sources, cancelled)?;
    if tree.is_empty() {
        return Err(String::from("No files selected to compress"));
    }
    if let Some(bt) = bytes_total {
        bt.store(total_b, Ordering::Relaxed);
    }
    if let Some(it) = items_total {
        it.store(tree.len(), Ordering::Relaxed);
    }

    let parent = dest_zip.parent().unwrap_or_else(|| Path::new("."));
    crate::drives::check_dest_disk_space(parent, total_b)?;
    if fs::symlink_metadata(dest_zip).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(format!("Refusing to overwrite symlink: {}", dest_zip.display()));
    }
    let tmp_name = format!(
        ".vektor_zip_tmp_{}_{}",
        std::process::id(),
        dest_zip
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| String::from("archive.zip")),
    );
    let tmp_path = parent.join(tmp_name);

    let result: Result<(), String> = (|| {
        let file = File::create(&tmp_path)
            .map_err(|e| format!("Cannot create archive {}: {e}", dest_zip.display()))?;
        // Buffered like the plain path: the AES writer issues many small
        // writes, and an unbuffered inner writer turns each into a syscall.
        let mut writer = ZipWriter::new(BufWriter::new(file));
        for (src_path, arch_name, is_dir, _sz) in &tree {
            if cancelled.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return Err(String::from("Cancelled"));
            }
            if *is_dir {
                writer
                    .add_directory(arch_name.as_str(), SimpleFileOptions::default())
                    .map_err(|e| format!("Cannot add directory {arch_name}: {e}"))?;
            } else {
                let opts = SimpleFileOptions::default()
                    .compression_method(CompressionMethod::Deflated)
                    .with_aes_encryption(AesMode::Aes256, password);
                writer
                    .start_file(arch_name.as_str(), opts)
                    .map_err(|e| format!("Cannot add {arch_name}: {e}"))?;
                let mut src = File::open(src_path)
                    .map_err(|e| format!("Cannot read {}: {e}", src_path.display()))?;
                let mut buf = vec![0u8; STREAM_BUF_BYTES];
                let mut entry_written = 0u64;
                loop {
                    if cancelled.is_some_and(|c| c.load(Ordering::Relaxed)) {
                        return Err(String::from("Cancelled"));
                    }
                    let n = src
                        .read(&mut buf)
                        .map_err(|e| format!("Read error {}: {e}", src_path.display()))?;
                    if n == 0 {
                        break;
                    }
                    entry_written = entry_written.saturating_add(n as u64);
                    if entry_written > MAX_EXTRACT_ENTRY_BYTES {
                        return Err(format!("{arch_name} exceeds maximum allowed size"));
                    }
                    writer
                        .write_all(&buf[..n])
                        .map_err(|e| format!("Write error: {e}"))?;
                    if let Some(bd) = bytes_done {
                        bd.fetch_add(n as u64, Ordering::Relaxed);
                    }
                }
            }
            if let Some(id) = items_done {
                id.fetch_add(1, Ordering::Relaxed);
            }
        }
        let mut inner = writer
            .finish()
            .map_err(|e| format!("Cannot finalize archive: {e}"))?;
        inner
            .flush()
            .map_err(|e| format!("Cannot flush archive: {e}"))?;
        inner
            .into_inner()
            .map_err(|e| format!("Cannot flush archive: {e}"))?
            .sync_all()
            .map_err(|e| format!("Cannot flush archive: {e}"))?;
        Ok(())
    })();

    match result {
        Ok(()) => fs::rename(&tmp_path, dest_zip).map_err(|e| {
            let _ = fs::remove_file(&tmp_path);
            format!("Cannot finalize archive {}: {e}", dest_zip.display())
        }),
        Err(e) => {
            let _ = fs::remove_file(&tmp_path);
            Err(e)
        }
    }
}

/// Extracts an AES-256 encrypted ZIP with `password`, rolling back every file
/// it created if anything fails (bad password, cancel, size/disk limit, IO).
///
/// Applies the same hardening as the plain ZIP path: entry-count and size
/// limits, a destination disk-space budget, path sanitization (zip-slip), and
/// clobber avoidance. A wrong password surfaces as an authentication error from
/// the `zip` crate and triggers the rollback.
#[allow(clippy::too_many_arguments)]
pub fn extract_zip_encrypted_with_progress(
    zip_path: &Path,
    dest_dir: &Path,
    password: &str,
    bytes_done: Option<&AtomicU64>,
    bytes_total: Option<&AtomicU64>,
    items_done: Option<&AtomicUsize>,
    items_total: Option<&AtomicUsize>,
    cancelled: Option<&AtomicBool>,
) -> Result<Vec<PathBuf>, String> {
    let mut top_created: Vec<PathBuf> = Vec::new();
    let mut top_seen: HashSet<PathBuf> = HashSet::new();
    let res = extract_zip_encrypted_inner(
        zip_path,
        dest_dir,
        password,
        bytes_done,
        bytes_total,
        items_done,
        items_total,
        cancelled,
        &mut top_created,
        &mut top_seen,
    );
    match res {
        Ok(()) => Ok(top_created),
        Err(e) => {
            for top in &top_created {
                let _ = fs::remove_dir_all(top).or_else(|_| fs::remove_file(top));
            }
            Err(e)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn extract_zip_encrypted_inner(
    zip_path: &Path,
    dest_dir: &Path,
    password: &str,
    bytes_done: Option<&AtomicU64>,
    bytes_total: Option<&AtomicU64>,
    items_done: Option<&AtomicUsize>,
    items_total: Option<&AtomicUsize>,
    cancelled: Option<&AtomicBool>,
    top_created: &mut Vec<PathBuf>,
    top_seen: &mut HashSet<PathBuf>,
) -> Result<(), String> {
    if password.is_empty() {
        return Err(String::from("Password must not be empty"));
    }
    fs::create_dir_all(dest_dir)
        .map_err(|e| format!("Cannot create destination directory: {e}"))?;
    let file = File::open(zip_path).map_err(|e| format!("Cannot open archive: {e}"))?;
    let mut archive =
        ZipArchive::new(BufReader::new(file)).map_err(|e| format!("Cannot read archive: {e}"))?;
    if archive.len() > MAX_EXTRACT_ENTRIES {
        return Err(format!(
            "Archive exceeds the {MAX_EXTRACT_ENTRIES}-entry safety limit"
        ));
    }

    // Pass 1 — metadata only (no decryption) for the disk-space budget and the
    // size limits, so a bomb or an over-large archive is rejected before any
    // byte is written.
    let mut total_b = 0u64;
    for i in 0..archive.len() {
        // by_index_raw: metadata without a password (by_index would reject
        // encrypted entries with InvalidPassword before we get to decrypt).
        let entry = archive
            .by_index_raw(i)
            .map_err(|e| format!("Cannot read archive entry: {e}"))?;
        if !entry.is_dir() {
            let sz = entry.size();
            if sz > MAX_EXTRACT_ENTRY_BYTES {
                return Err(format!("{} exceeds maximum allowed size", entry.name()));
            }
            total_b = total_b.saturating_add(sz);
        }
    }
    if total_b > MAX_TOTAL_EXTRACT_BYTES {
        return Err(String::from("Archive extracted payload exceeds 2 TB safety limit"));
    }
    crate::drives::check_dest_disk_space(dest_dir, total_b)?;
    if let Some(bt) = bytes_total {
        bt.store(total_b, Ordering::Relaxed);
    }
    if let Some(it) = items_total {
        it.store(archive.len(), Ordering::Relaxed);
    }

    // Pass 2 — decrypt and write each entry.
    let mut total_extracted = 0u64;
    for i in 0..archive.len() {
        if cancelled.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(String::from("Cancelled"));
        }
        let mut entry = archive
            .by_index_decrypt(i, password.as_bytes())
            .map_err(|e| format!("Cannot read archive entry: {e}"))?;
        let raw_name = entry.name().to_string();
        let is_dir = entry.is_dir();
        // Unsafe / escaping paths are skipped, exactly like the plain path.
        // The item still counts toward progress so the bar can complete.
        let Some(clean) = sanitize_rel_path(&raw_name) else {
            if let Some(id) = items_done {
                id.fetch_add(1, Ordering::Relaxed);
            }
            continue;
        };
        // Existence checked before safe_prepare_dest creates it — rollback
        // must never delete a pre-existing folder (see the plain zip path).
        let mut top_candidate: Option<PathBuf> = None;
        if let Some(first_seg) = clean.split('/').next() {
            let top = dest_dir.join(first_seg);
            if top_seen.insert(top.clone()) && fs::symlink_metadata(&top).is_err() {
                top_candidate = Some(top);
            }
        }
        let dest_path = avoid_clobber(safe_prepare_dest(dest_dir, &clean, is_dir)?, is_dir);
        if let Some(top) = top_candidate {
            top_created.push(top);
        }
        if !is_dir {
            let mut out = BufWriter::new(
                File::create(&dest_path)
                    .map_err(|e| format!("Cannot create {}: {e}", dest_path.display()))?,
            );
            let mut entry_written = 0u64;
            let mut buf = vec![0u8; STREAM_BUF_BYTES];
            loop {
                if cancelled.is_some_and(|c| c.load(Ordering::Relaxed)) {
                    return Err(String::from("Cancelled"));
                }
                // A wrong password fails the AES HMAC check here (at end of
                // data), surfacing as an error that triggers the rollback.
                let n = entry
                    .read(&mut buf)
                    .map_err(|e| format!("Archive read/decrypt error: {e}"))?;
                if n == 0 {
                    break;
                }
                entry_written = entry_written.saturating_add(n as u64);
                total_extracted = total_extracted.saturating_add(n as u64);
                // Also refuse to write more than the central directory
                // claims, so a lying CD cannot defeat the disk-space precheck.
                if entry_written > MAX_EXTRACT_ENTRY_BYTES
                    || entry_written > entry.size()
                    || total_extracted > MAX_TOTAL_EXTRACT_BYTES
                {
                    return Err(format!("Archive entry size limit exceeded in {clean}"));
                }
                out.write_all(&buf[..n])
                    .map_err(|e| format!("Write error: {e}"))?;
                if let Some(bd) = bytes_done {
                    bd.fetch_add(n as u64, Ordering::Relaxed);
                }
            }
            out.flush().map_err(|e| format!("Flush error: {e}"))?;
        }
        if let Some(id) = items_done {
            id.fetch_add(1, Ordering::Relaxed);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::GzEncoder;

    #[test]
    fn sanitize_rel_path_blocks_zip_slip() {
        assert_eq!(sanitize_rel_path("../etc/passwd"), None);
        assert_eq!(sanitize_rel_path("a/../../b"), None);
        assert_eq!(sanitize_rel_path(r"C:\Windows\win.ini"), None);
        assert_eq!(sanitize_rel_path("bad\0name"), None);
        assert_eq!(
            sanitize_rel_path("./src\\ui/app.rs"),
            Some(String::from("src/ui/app.rs"))
        );
    }

    #[test]
    fn zip_compress_browse_and_extract_roundtrip() {
        let dir = std::env::temp_dir().join(format!("vektor_zip_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("proj/sub")).unwrap();
        fs::write(dir.join("proj/hello.txt"), b"hello vektor zip").unwrap();
        fs::write(dir.join("proj/sub/nested.rs"), b"fn main() {}\n").unwrap();

        let zip_path = dir.join("proj.zip");
        compress_to_zip_with_progress(
            &[dir.join("proj")],
            &zip_path,
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();

        let root_items = list_archive_dir(&zip_path, "", SortField::Name, true, true).unwrap();
        assert_eq!(root_items.len(), 1);
        assert!(root_items[0].is_dir);
        assert_eq!(root_items[0].name, "proj");

        let sub_items =
            list_archive_dir(&zip_path, "proj/sub", SortField::Name, true, true).unwrap();
        assert_eq!(sub_items.len(), 1);
        assert_eq!(sub_items[0].name, "nested.rs");

        let preview_tmp = dir.join("single.txt");
        extract_single_to_path(&zip_path, "proj/hello.txt", &preview_tmp).unwrap();
        assert_eq!(fs::read(&preview_tmp).unwrap(), b"hello vektor zip");

        let ext_dir = dir.join("out");
        extract_archive_with_progress(&zip_path, &ext_dir, None, None, None, None, None).unwrap();
        assert_eq!(
            fs::read(ext_dir.join("proj/sub/nested.rs")).unwrap(),
            b"fn main() {}\n"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tar_gz_browse_and_extract_roundtrip() {
        let dir = std::env::temp_dir().join(format!("vektor_targz_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let tgz_path = dir.join("bundle.tar.gz");

        let mut tar_data = Vec::new();
        let payload = b"tar content\n";
        let mut hdr = [0u8; 512];
        let name = b"docs/readme.md";
        hdr[..name.len()].copy_from_slice(name);
        hdr[100..108].copy_from_slice(b"0000644\0");
        let sz_oct = format!("{:011o}\0", payload.len());
        hdr[124..136].copy_from_slice(sz_oct.as_bytes());
        hdr[156] = b'0';
        hdr[148..156].copy_from_slice(b"        ");
        let sum: u32 = hdr.iter().map(|&b| u32::from(b)).sum();
        let cksum = format!("{sum:06o}\0 ");
        hdr[148..156].copy_from_slice(cksum.as_bytes());
        tar_data.extend_from_slice(&hdr);
        tar_data.extend_from_slice(payload);
        tar_data.resize(tar_data.len() + (512 - (payload.len() % 512)) % 512, 0);
        tar_data.extend_from_slice(&[0u8; 1024]);

        let mut gz = GzEncoder::new(File::create(&tgz_path).unwrap(), Compression::fast());
        gz.write_all(&tar_data).unwrap();
        gz.finish().unwrap();

        let root = list_archive_dir(&tgz_path, "", SortField::Name, true, true).unwrap();
        assert_eq!(root.len(), 1);
        assert!(root[0].is_dir);
        assert_eq!(root[0].name, "docs");

        let ext = dir.join("out");
        extract_archive_with_progress(&tgz_path, &ext, None, None, None, None, None).unwrap();
        assert_eq!(fs::read(ext.join("docs/readme.md")).unwrap(), payload);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sanitize_and_extraction_block_symlinks_and_zip_bombs() {
        assert!(sanitize_rel_path("C:evil.txt").is_none());
        assert!(sanitize_rel_path("dir/stream:evil").is_none());
        assert!(sanitize_rel_path("bad\x07ctrl").is_none());

        let dir = std::env::temp_dir().join(format!("vektor_zipsec_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("outside")).unwrap();
        fs::create_dir_all(dir.join("dest")).unwrap();

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.join("outside"), dir.join("dest/link")).unwrap();
            assert!(safe_prepare_dest(&dir.join("dest"), "link/pwn.txt", false).is_err());
        }

        // Craft a ZIP whose CD claims uncompressed_size=4, while deflate stream expands to 64KB.
        let bomb_zip = dir.join("bomb.zip");
        let payload = vec![b'A'; 64 * 1024];
        let mut enc = DeflateEncoder::new(Vec::new(), Compression::best());
        enc.write_all(&payload).unwrap();
        let comp = enc.finish().unwrap();
        let mut z = Vec::new();
        let name = b"big.txt";
        z.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04, 20, 0, 0, 0, 8, 0, 0, 0, 0, 0]);
        z.extend_from_slice(&0u32.to_le_bytes());
        z.extend_from_slice(&(comp.len() as u32).to_le_bytes());
        z.extend_from_slice(&4u32.to_le_bytes());
        z.extend_from_slice(&(name.len() as u16).to_le_bytes());
        z.extend_from_slice(&0u16.to_le_bytes());
        z.extend_from_slice(name);
        z.extend_from_slice(&comp);
        let cd_off = z.len() as u32;
        z.extend_from_slice(&[0x50, 0x4b, 0x01, 0x02, 20, 0, 20, 0, 0, 0, 8, 0, 0, 0, 0, 0]);
        z.extend_from_slice(&0u32.to_le_bytes());
        z.extend_from_slice(&(comp.len() as u32).to_le_bytes());
        z.extend_from_slice(&4u32.to_le_bytes());
        z.extend_from_slice(&(name.len() as u16).to_le_bytes());
        z.extend_from_slice(&0u16.to_le_bytes());
        z.extend_from_slice(&0u16.to_le_bytes());
        z.extend_from_slice(&0u16.to_le_bytes());
        z.extend_from_slice(&0u16.to_le_bytes());
        z.extend_from_slice(&0u32.to_le_bytes());
        z.extend_from_slice(&0u32.to_le_bytes());
        z.extend_from_slice(name);
        let cd_sz = (z.len() as u32) - cd_off;
        z.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06, 0, 0, 0, 0, 1, 0, 1, 0]);
        z.extend_from_slice(&cd_sz.to_le_bytes());
        z.extend_from_slice(&cd_off.to_le_bytes());
        z.extend_from_slice(&0u16.to_le_bytes());
        fs::write(&bomb_zip, z).unwrap();

        assert!(extract_single_to_path(&bomb_zip, "big.txt", &dir.join("dest/big.txt")).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    struct TempDirGuard(PathBuf);
    impl TempDirGuard {
        fn new(tag: &str) -> Self {
            static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
            let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let p = std::env::temp_dir().join(format!("vektor_arch_{tag}_{}_{n}", std::process::id()));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).unwrap();
            Self(p)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn aes_zip_roundtrip_and_wrong_password() {
        let dir = TempDirGuard::new("aes_zip");
        let base = dir.path();
        fs::create_dir_all(base.join("proj/sub")).unwrap();
        fs::write(base.join("proj/hello.txt"), b"hello encrypted vektor").unwrap();
        fs::write(base.join("proj/sub/nested.rs"), b"fn main() {}\n").unwrap();

        let zip_path = base.join("secret.zip");
        compress_to_zip_encrypted_with_progress(
            &[base.join("proj")],
            &zip_path,
            "s3cret-pass",
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();

        // The encrypted archive is recognised as such.
        assert!(zip_is_encrypted(&zip_path).unwrap());

        // The correct password restores folders and file contents.
        let out = base.join("out");
        let created = extract_zip_encrypted_with_progress(
            &zip_path,
            &out,
            "s3cret-pass",
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert!(!created.is_empty());
        assert_eq!(
            fs::read(out.join("proj/hello.txt")).unwrap(),
            b"hello encrypted vektor"
        );
        assert_eq!(
            fs::read(out.join("proj/sub/nested.rs")).unwrap(),
            b"fn main() {}\n"
        );

        // A wrong password must fail (password verifier / HMAC auth code) and
        // roll back so no partial tree is left behind.
        let out2 = base.join("out_wrong");
        let err = extract_zip_encrypted_with_progress(
            &zip_path,
            &out2,
            "WRONG-pass",
            None,
            None,
            None,
            None,
            None,
        );
        assert!(err.is_err(), "a wrong password must fail");
        assert!(
            !out2.join("proj").exists(),
            "a failed extraction must roll back partial files"
        );
    }

    #[test]
    fn plain_zip_is_not_flagged_encrypted() {
        let dir = TempDirGuard::new("aes_plain");
        let base = dir.path();
        fs::write(base.join("a.txt"), b"plain content").unwrap();
        let zip_path = base.join("plain.zip");
        compress_to_zip_with_progress(
            &[base.join("a.txt")],
            &zip_path,
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert!(!zip_is_encrypted(&zip_path).unwrap());
    }

    #[test]
    fn verify_zip_password_accepts_empty_first_entry() {
        let dir = TempDirGuard::new("aes_empty_first");
        let base = dir.path();
        // An empty file compresses to a 0-byte encrypted entry; if it lands
        // first in the central directory, verification must not mistake the
        // EOF for a wrong password.
        fs::write(base.join("empty.txt"), b"").unwrap();
        fs::write(base.join("real.txt"), b"content").unwrap();
        let zip_path = base.join("secret.zip");
        compress_to_zip_encrypted_with_progress(
            &[base.join("empty.txt"), base.join("real.txt")],
            &zip_path,
            "pw",
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert!(verify_zip_password(&zip_path, "pw").is_ok());
        assert!(verify_zip_password(&zip_path, "wrong").is_err());
    }

    #[test]
    fn verify_zip_password_accepts_correct_rejects_wrong() {
        let dir = TempDirGuard::new("aes_verify");
        let base = dir.path();
        fs::write(base.join("a.txt"), b"verify me").unwrap();
        let zip_path = base.join("secret.zip");
        compress_to_zip_encrypted_with_progress(
            &[base.join("a.txt")],
            &zip_path,
            "right-pass",
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert!(verify_zip_password(&zip_path, "right-pass").is_ok());
        let err = verify_zip_password(&zip_path, "wrong-pass").unwrap_err();
        assert!(
            err.to_lowercase().contains("password"),
            "wrong password should be reported as such, got: {err}"
        );
    }

    #[test]
    fn encrypted_single_entry_extract_roundtrip_and_guards() {
        let dir = TempDirGuard::new("aes_single");
        let base = dir.path();
        fs::create_dir_all(base.join("proj/sub")).unwrap();
        fs::write(base.join("proj/hello.txt"), b"single entry secret").unwrap();
        let zip_path = base.join("secret.zip");
        compress_to_zip_encrypted_with_progress(
            &[base.join("proj")],
            &zip_path,
            "s3cret-pass",
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();

        let out = base.join("out.txt");
        extract_single_to_path_encrypted(&zip_path, "proj/hello.txt", &out, "s3cret-pass")
            .unwrap();
        assert_eq!(fs::read(&out).unwrap(), b"single entry secret");

        // A wrong password must fail and leave no file behind.
        let out2 = base.join("out_wrong.txt");
        assert!(
            extract_single_to_path_encrypted(&zip_path, "proj/hello.txt", &out2, "WRONG").is_err()
        );
        assert!(!out2.exists(), "a failed decrypt must not leave a file behind");

        // The plain single-entry extractor also refuses encrypted entries.
        let out3 = base.join("out_plain.txt");
        assert!(extract_single_to_path(&zip_path, "proj/hello.txt", &out3).is_err());
        assert!(!out3.exists());
    }

    #[test]
    fn plain_extract_rejects_encrypted_zip() {
        let dir = TempDirGuard::new("aes_plain_extract");
        let base = dir.path();
        fs::write(base.join("a.txt"), b"secret content").unwrap();
        let zip_path = base.join("secret.zip");
        compress_to_zip_encrypted_with_progress(
            &[base.join("a.txt")],
            &zip_path,
            "s3cret-pass",
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let out = base.join("out");
        let err = extract_archive_with_progress(&zip_path, &out, None, None, None, None, None)
            .unwrap_err();
        assert!(
            err.to_lowercase().contains("encrypted"),
            "plain extraction must refuse encrypted entries, got: {err}"
        );
        assert!(!out.join("a.txt").exists());
    }

    #[test]
    fn rollback_spares_preexisting_destination_data() {
        let dir = TempDirGuard::new("rollback_preserve");
        let base = dir.path();

        // Two STORED entries: the first valid, the second with a bad CRC so
        // bulk extraction fails right after the first file is written.
        let name1: &[u8] = b"proj/ok.txt";
        let data1: &[u8] = b"first file";
        let mut crc1 = Crc::new();
        crc1.update(data1);
        let crc1 = crc1.sum();
        let name2: &[u8] = b"proj/bad.txt";
        let data2: &[u8] = b"second file";
        let bad_crc2: u32 = 0xDEAD_BEEF;

        let mut z: Vec<u8> = Vec::new();
        // Local header: sig + version + flags + method(0=stored) + time + date.
        let lh: [u8; 14] = [0x50, 0x4b, 0x03, 0x04, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        let off1 = 0u32;
        z.extend_from_slice(&lh);
        z.extend_from_slice(&crc1.to_le_bytes());
        z.extend_from_slice(&(data1.len() as u32).to_le_bytes());
        z.extend_from_slice(&(data1.len() as u32).to_le_bytes());
        z.extend_from_slice(&(name1.len() as u16).to_le_bytes());
        z.extend_from_slice(&0u16.to_le_bytes());
        z.extend_from_slice(name1);
        z.extend_from_slice(data1);
        let off2 = z.len() as u32;
        z.extend_from_slice(&lh);
        z.extend_from_slice(&bad_crc2.to_le_bytes());
        z.extend_from_slice(&(data2.len() as u32).to_le_bytes());
        z.extend_from_slice(&(data2.len() as u32).to_le_bytes());
        z.extend_from_slice(&(name2.len() as u16).to_le_bytes());
        z.extend_from_slice(&0u16.to_le_bytes());
        z.extend_from_slice(name2);
        z.extend_from_slice(data2);

        let cd_off = z.len() as u32;
        // CD header: sig + version-made + version-needed + flags + method +
        // time + date = 16 bytes before the CRC.
        let cdh: [u8; 16] = [0x50, 0x4b, 0x01, 0x02, 20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        for (name, crc, off, dlen) in [
            (name1, crc1, off1, data1.len() as u32),
            (name2, bad_crc2, off2, data2.len() as u32),
        ] {
            z.extend_from_slice(&cdh);
            z.extend_from_slice(&crc.to_le_bytes());
            z.extend_from_slice(&dlen.to_le_bytes());
            z.extend_from_slice(&dlen.to_le_bytes());
            z.extend_from_slice(&(name.len() as u16).to_le_bytes());
            z.extend_from_slice(&0u16.to_le_bytes());
            z.extend_from_slice(&0u16.to_le_bytes());
            z.extend_from_slice(&0u16.to_le_bytes());
            z.extend_from_slice(&0u16.to_le_bytes());
            z.extend_from_slice(&0u32.to_le_bytes());
            z.extend_from_slice(&off.to_le_bytes());
            z.extend_from_slice(name);
        }
        let cd_sz = (z.len() as u32) - cd_off;
        z.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06, 0, 0, 0, 0, 2, 0, 2, 0]);
        z.extend_from_slice(&cd_sz.to_le_bytes());
        z.extend_from_slice(&cd_off.to_le_bytes());
        z.extend_from_slice(&0u16.to_le_bytes());
        let zip_path = base.join("two.zip");
        fs::write(&zip_path, z).unwrap();

        // Case 1: the destination already holds proj/important.txt. The
        // failed extraction must not delete the pre-existing folder or its
        // contents.
        let out = base.join("out");
        fs::create_dir_all(out.join("proj")).unwrap();
        fs::write(out.join("proj/important.txt"), b"user data").unwrap();
        let err = extract_archive_with_progress(&zip_path, &out, None, None, None, None, None);
        assert!(err.is_err(), "bad CRC on the second entry must fail the run");
        assert!(
            out.join("proj/important.txt").exists(),
            "rollback must not delete pre-existing destination data"
        );

        // Case 2: a fresh destination — the failed run still rolls back the
        // top-level folder it created.
        let out2 = base.join("out2");
        let err2 = extract_archive_with_progress(&zip_path, &out2, None, None, None, None, None);
        assert!(err2.is_err());
        assert!(
            !out2.join("proj").exists(),
            "a fresh top-level folder created by the run must be rolled back"
        );
    }

    fn make_raw_tar_header(name: &str, typeflag: u8, size: u64) -> [u8; 512] {
        let mut hdr = [0u8; 512];
        let nb = name.as_bytes();
        let copy_len = nb.len().min(100);
        hdr[..copy_len].copy_from_slice(&nb[..copy_len]);
        let sz_str = format!("{size:011o}\0");
        hdr[124..136].copy_from_slice(sz_str.as_bytes());
        hdr[156] = typeflag;
        hdr
    }

    fn craft_deflate_zip(name: &[u8], payload: &[u8], claimed_uncomp: u32, claimed_crc: u32) -> Vec<u8> {
        let mut enc = DeflateEncoder::new(Vec::new(), Compression::best());
        enc.write_all(payload).unwrap();
        let comp = enc.finish().unwrap();
        let mut z = Vec::new();
        z.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04, 20, 0, 0, 0, 8, 0, 0, 0, 0, 0]);
        z.extend_from_slice(&claimed_crc.to_le_bytes());
        z.extend_from_slice(&(comp.len() as u32).to_le_bytes());
        z.extend_from_slice(&claimed_uncomp.to_le_bytes());
        z.extend_from_slice(&(name.len() as u16).to_le_bytes());
        z.extend_from_slice(&0u16.to_le_bytes());
        z.extend_from_slice(name);
        z.extend_from_slice(&comp);
        let cd_off = z.len() as u32;
        z.extend_from_slice(&[0x50, 0x4b, 0x01, 0x02, 20, 0, 20, 0, 0, 0, 8, 0, 0, 0, 0, 0]);
        z.extend_from_slice(&claimed_crc.to_le_bytes());
        z.extend_from_slice(&(comp.len() as u32).to_le_bytes());
        z.extend_from_slice(&claimed_uncomp.to_le_bytes());
        z.extend_from_slice(&(name.len() as u16).to_le_bytes());
        z.extend_from_slice(&0u16.to_le_bytes());
        z.extend_from_slice(&0u16.to_le_bytes());
        z.extend_from_slice(&0u16.to_le_bytes());
        z.extend_from_slice(&0u16.to_le_bytes());
        z.extend_from_slice(&0u32.to_le_bytes());
        z.extend_from_slice(&0u32.to_le_bytes());
        z.extend_from_slice(name);
        let cd_sz = (z.len() as u32) - cd_off;
        z.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06, 0, 0, 0, 0, 1, 0, 1, 0]);
        z.extend_from_slice(&cd_sz.to_le_bytes());
        z.extend_from_slice(&cd_off.to_le_bytes());
        z.extend_from_slice(&0u16.to_le_bytes());
        z
    }

    #[test]
    fn sanitize_rel_path_blocks_all_escape_variants() {
        assert_eq!(sanitize_rel_path("a/b/c.txt").as_deref(), Some("a/b/c.txt"));
        assert_eq!(sanitize_rel_path("./docs/./readme.md").as_deref(), Some("docs/readme.md"));
        assert!(sanitize_rel_path("").is_none());
        assert!(sanitize_rel_path(".").is_none());
        assert!(sanitize_rel_path("/").is_none());
        assert!(sanitize_rel_path("..").is_none());
        assert!(sanitize_rel_path("../secret").is_none());
        assert!(sanitize_rel_path("dir\\..\\..\\evil").is_none());
        assert!(sanitize_rel_path("D:\\Windows\\System32\\cmd.exe").is_none());
        assert!(sanitize_rel_path("file\0.txt").is_none());
        assert!(sanitize_rel_path("line\nbreak").is_none());
    }

    #[test]
    fn zip_extract_blocks_zero_size_spoof_bomb_and_crc_mismatch() {
        let dir = TempDirGuard::new("zero_spoof");
        let bomb = dir.path().join("spoof0.zip");
        // Claim uncompressed_size=0 and crc32=0 while actual deflate expands to 4KB
        let raw_bytes = craft_deflate_zip(b"payload.txt", &vec![b'Z'; 4096], 0, 0);
        fs::write(&bomb, raw_bytes).unwrap();
        let out_file = dir.path().join("out/payload.txt");
        let err = extract_single_to_path(&bomb, "payload.txt", &out_file);
        assert!(err.is_err());
        assert!(!out_file.exists());

        // Bad CRC on matching uncompressed size must delete extracted file
        let mut crc = Crc::new();
        crc.update(b"hello");
        let bad_crc = crc.sum() ^ 0xFFFF_FFFF;
        let corrupt = dir.path().join("badcrc.zip");
        fs::write(&corrupt, craft_deflate_zip(b"hello.txt", b"hello", 5, bad_crc)).unwrap();
        let out_bad = dir.path().join("out/hello.txt");
        assert!(extract_single_to_path(&corrupt, "hello.txt", &out_bad).is_err());
        assert!(!out_bad.exists());
    }

    #[test]
    fn tar_extract_skips_symlinks_hardlinks_fifos_and_pax_traversal() {
        let dir = TempDirGuard::new("tar_sec");
        let tar_path = dir.path().join("mixed.tar");
        let mut t = Vec::new();
        // Dangerous entries that MUST be ignored/rejected: symlink, hardlink, FIFO, PAX escape
        t.extend_from_slice(&make_raw_tar_header("sym_escape", b'2', 0));
        t.extend_from_slice(&make_raw_tar_header("hard_escape", b'1', 0));
        t.extend_from_slice(&make_raw_tar_header("fifo_pipe", b'6', 0));
        let pax_line = b"20 path=../../pwned\n";
        t.extend_from_slice(&make_raw_tar_header("paxhdr", b'x', pax_line.len() as u64));
        t.extend_from_slice(pax_line);
        t.extend_from_slice(&vec![0u8; 512 - pax_line.len()]);
        t.extend_from_slice(&make_raw_tar_header("dummy", b'0', 3));
        t.extend_from_slice(b"bad");
        t.extend_from_slice(&[0u8; 509]);
        // Safe regular file
        t.extend_from_slice(&make_raw_tar_header("safe/ok.txt", b'0', 2));
        t.extend_from_slice(b"OK");
        t.extend_from_slice(&[0u8; 510]);
        t.extend_from_slice(&[0u8; 1024]);
        fs::write(&tar_path, t).unwrap();

        let dest = dir.path().join("extract");
        extract_archive_with_progress(&tar_path, &dest, None, None, None, None, None).unwrap();
        assert_eq!(fs::read(dest.join("safe/ok.txt")).unwrap(), b"OK");
        assert!(!dest.join("sym_escape").exists());
        assert!(!dest.join("hard_escape").exists());
        assert!(!dest.join("fifo_pipe").exists());
        assert!(!dir.path().join("pwned").exists());
    }

    #[test]
    fn tar_extract_rejects_oversized_entry_bomb_header() {
        let dir = TempDirGuard::new("tar_bomb");
        let tar_path = dir.path().join("huge.tar");
        // Claim a 500 GiB file via PAX size= header (exceeds 256 GiB per-entry cap)
        let pax_line = b"20 size=536870912000\n";
        let mut t = Vec::new();
        t.extend_from_slice(&make_raw_tar_header("pax", b'x', pax_line.len() as u64));
        t.extend_from_slice(pax_line);
        t.extend_from_slice(&vec![0u8; 512 - pax_line.len()]);
        t.extend_from_slice(&make_raw_tar_header("huge.bin", b'0', 0));
        t.extend_from_slice(&[0u8; 1024]);
        fs::write(&tar_path, t).unwrap();
        let res = extract_archive_with_progress(
            &tar_path,
            &dir.path().join("dest"),
            None,
            None,
            None,
            None,
            None,
        );
        assert!(res.is_err());

        // Verify GNU base-256 size parser handles 20 GiB files cleanly
        let twenty_gb = 20u64 * 1024 * 1024 * 1024;
        let mut b256 = [0u8; 12];
        b256[0] = 0x80;
        b256[4..12].copy_from_slice(&twenty_gb.to_be_bytes());
        assert_eq!(parse_tar_size(&b256), twenty_gb);
    }

    #[test]
    fn extract_single_and_zip_reject_symlink_dest_and_corrupt_cd() {
        let dir = TempDirGuard::new("zip_err");
        let bad_zip = dir.path().join("notazip.zip");
        fs::write(&bad_zip, b"not a zip archive at all").unwrap();
        assert!(list_archive_dir(&bad_zip, "", SortField::Name, true, true).is_err());

        #[cfg(unix)]
        {
            let real_zip = dir.path().join("good.zip");
            fs::write(&real_zip, craft_deflate_zip(b"a.txt", b"hello", 5, 0)).unwrap();
            let target = dir.path().join("secret.txt");
            let link = dir.path().join("link.txt");
            std::os::unix::fs::symlink(&target, &link).unwrap();
            assert!(extract_single_to_path(&real_zip, "a.txt", &link).is_err());
            assert!(!target.exists());
        }
    }

    #[test]
    fn compress_skips_symlinks_and_handles_empty_or_cancelled() {
        let dir = TempDirGuard::new("comp_sec");
        let folder = dir.path().join("src");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("keep.txt"), b"keep").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.path(), folder.join("loop_link")).unwrap();
        }
        let zip_out = dir.path().join("out.zip");
        compress_to_zip_with_progress(
            std::slice::from_ref(&folder),
            &zip_out,
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let items = list_archive_dir(&zip_out, "src", SortField::Name, true, true).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].name, "keep.txt");

        let cancel = AtomicBool::new(true);
        let cancelled_zip = dir.path().join("cancel.zip");
        assert!(
            compress_to_zip_with_progress(
                &[folder],
                &cancelled_zip,
                None,
                None,
                None,
                None,
                Some(&cancel),
            )
            .is_err()
        );
        assert!(!cancelled_zip.exists());
    }

    #[test]
    fn archive_listing_handles_nested_dirs_and_sorting_modes() {
        let dir = TempDirGuard::new("list_sort");
        let src = dir.path().join("root");
        fs::create_dir_all(src.join("z_dir")).unwrap();
        fs::create_dir_all(src.join("a_dir")).unwrap();
        fs::write(src.join("b.txt"), b"12345").unwrap();
        fs::write(src.join("a.txt"), b"1").unwrap();
        let zip_path = dir.path().join("test.zip");
        compress_to_zip_with_progress(&[src], &zip_path, None, None, None, None, None).unwrap();

        let items = list_archive_dir(&zip_path, "root", SortField::Size, false, true).unwrap();
        assert_eq!(items[0].name, "a_dir");
        assert_eq!(items[1].name, "z_dir");
        assert_eq!(items[2].name, "b.txt");
        assert_eq!(items[3].name, "a.txt");
    }

    #[test]
    fn zip64_oversized_cumulative_payload_is_rejected_without_overflow() {
        let dir = TempDirGuard::new("zip64_cap");
        let zip_path = dir.path().join("zip64_bomb.zip");
        // Two CD entries each claiming 1.5 TiB via Zip64 extra field (total 3 TiB > 2 TiB cap)
        let mut z = Vec::new();
        let cd_off = 0u32;
        for idx in 0..2u8 {
            let name = if idx == 0 { b"a.bin" } else { b"b.bin" };
            let mut extra = Vec::new();
            extra.extend_from_slice(&0x0001u16.to_le_bytes());
            extra.extend_from_slice(&16u16.to_le_bytes());
            extra.extend_from_slice(&(1536u64 * 1024 * 1024 * 1024).to_le_bytes());
            extra.extend_from_slice(&0u64.to_le_bytes());
            z.extend_from_slice(&[0x50, 0x4b, 0x01, 0x02, 20, 0, 45, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            z.extend_from_slice(&0u32.to_le_bytes());
            z.extend_from_slice(&u32::MAX.to_le_bytes());
            z.extend_from_slice(&u32::MAX.to_le_bytes());
            z.extend_from_slice(&(name.len() as u16).to_le_bytes());
            z.extend_from_slice(&(extra.len() as u16).to_le_bytes());
            z.extend_from_slice(&0u16.to_le_bytes());
            z.extend_from_slice(&0u16.to_le_bytes());
            z.extend_from_slice(&0u16.to_le_bytes());
            z.extend_from_slice(&0u32.to_le_bytes());
            z.extend_from_slice(&0u32.to_le_bytes());
            z.extend_from_slice(name);
            z.extend_from_slice(&extra);
        }
        let cd_sz = z.len() as u32;
        z.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06, 0, 0, 0, 0, 2, 0, 2, 0]);
        z.extend_from_slice(&cd_sz.to_le_bytes());
        z.extend_from_slice(&cd_off.to_le_bytes());
        z.extend_from_slice(&0u16.to_le_bytes());
        fs::write(&zip_path, z).unwrap();

        let res = extract_archive_with_progress(
            &zip_path,
            &dir.path().join("dest"),
            None,
            None,
            None,
            None,
            None,
        );
        assert!(res.is_err());
    }

    #[test]
    fn zip64_eocd_and_20gb_entry_listing_work_cleanly() {
        let dir = TempDirGuard::new("zip64_20gb");
        let zip_path = dir.path().join("work150.zip");
        // Single CD entry claiming a 20 GiB file + Zip64 EOCD locator
        let name = b"dataset_20gb.bin";
        let twenty_gb = 20u64 * 1024 * 1024 * 1024;
        let mut extra = Vec::new();
        extra.extend_from_slice(&0x0001u16.to_le_bytes());
        extra.extend_from_slice(&16u16.to_le_bytes());
        extra.extend_from_slice(&twenty_gb.to_le_bytes());
        extra.extend_from_slice(&0u64.to_le_bytes());

        let mut z = Vec::new();
        let cd_off = 0u64;
        z.extend_from_slice(&[0x50, 0x4b, 0x01, 0x02, 20, 0, 45, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        z.extend_from_slice(&0u32.to_le_bytes());
        z.extend_from_slice(&u32::MAX.to_le_bytes());
        z.extend_from_slice(&u32::MAX.to_le_bytes());
        z.extend_from_slice(&(name.len() as u16).to_le_bytes());
        z.extend_from_slice(&(extra.len() as u16).to_le_bytes());
        z.extend_from_slice(&0u16.to_le_bytes());
        z.extend_from_slice(&0u16.to_le_bytes());
        z.extend_from_slice(&0u16.to_le_bytes());
        z.extend_from_slice(&0u32.to_le_bytes());
        z.extend_from_slice(&0u32.to_le_bytes());
        z.extend_from_slice(name);
        z.extend_from_slice(&extra);
        let cd_sz = z.len() as u64;

        // Zip64 EOCD (PK\x06\x06) at z.len()
        let z64_off = z.len() as u64;
        z.extend_from_slice(&[0x50, 0x4b, 0x06, 0x06]);
        z.extend_from_slice(&44u64.to_le_bytes());
        z.extend_from_slice(&[45, 0, 45, 0]);
        z.extend_from_slice(&0u32.to_le_bytes());
        z.extend_from_slice(&0u32.to_le_bytes());
        z.extend_from_slice(&1u64.to_le_bytes());
        z.extend_from_slice(&1u64.to_le_bytes());
        z.extend_from_slice(&cd_sz.to_le_bytes());
        z.extend_from_slice(&cd_off.to_le_bytes());

        // Zip64 EOCD Locator (PK\x06\x07)
        z.extend_from_slice(&[0x50, 0x4b, 0x06, 0x07]);
        z.extend_from_slice(&0u32.to_le_bytes());
        z.extend_from_slice(&z64_off.to_le_bytes());
        z.extend_from_slice(&1u32.to_le_bytes());

        // Standard EOCD with sentinel 0xFFFFFFFF cd_offset/cd_size
        z.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06, 0, 0, 0, 0, 1, 0, 1, 0]);
        z.extend_from_slice(&u32::MAX.to_le_bytes());
        z.extend_from_slice(&u32::MAX.to_le_bytes());
        z.extend_from_slice(&0u16.to_le_bytes());
        fs::write(&zip_path, z).unwrap();

        let listed = list_archive_dir(&zip_path, "", SortField::Name, true, true).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].size, twenty_gb);
    }

    #[test]
    fn sanitize_rel_path_rejects_mixed_separators_and_windows_drive_prefix() {
        assert!(sanitize_rel_path("a/b\\../c").is_none());
        assert!(sanitize_rel_path("\\\\server\\share\\file").is_none() || sanitize_rel_path("\\\\server\\share\\file").as_deref() == Some("server/share/file"));
        assert_eq!(sanitize_rel_path("folder\\file.txt").as_deref(), Some("folder/file.txt"));
    }

    #[test]
    fn extract_unsupported_extension_fails_cleanly() {
        let dir = TempDirGuard::new("bad_ext");
        let weird = dir.path().join("data.rar");
        fs::write(&weird, b"Rar!").unwrap();
        assert!(detect_archive_kind(&weird).is_none());
        assert!(list_archive_dir(&weird, "", SortField::Name, true, true).is_err());
        assert!(extract_single_to_path(&weird, "a.txt", &dir.path().join("a.txt")).is_err());
    }

    #[test]
    fn tar_cancellation_deletes_partial_file() {
        let dir = TempDirGuard::new("tar_cancel");
        let tar_path = dir.path().join("c.tar");
        let mut t = Vec::new();
        t.extend_from_slice(&make_raw_tar_header("file.bin", b'0', 512));
        t.extend_from_slice(&[0x42u8; 512]);
        t.extend_from_slice(&[0u8; 1024]);
        fs::write(&tar_path, t).unwrap();
        let cancel = AtomicBool::new(true);
        let dest = dir.path().join("out");
        assert!(
            extract_archive_with_progress(&tar_path, &dest, None, None, None, None, Some(&cancel))
                .is_err()
        );
        assert!(!dest.join("file.bin").exists());
    }

    #[test]
    fn tar_gz_extraction_rejects_corrupt_gzip_stream() {
        let dir = TempDirGuard::new("bad_gz");
        let bad = dir.path().join("corrupt.tar.gz");
        fs::write(&bad, b"not gzip data at all").unwrap();
        assert!(extract_archive_with_progress(&bad, &dir.path().join("out"), None, None, None, None, None).is_err());
    }

    #[test]
    fn zip64_writer_emits_valid_cd_and_eocd_for_150gb_offsets_and_20gb_files() {
        let twenty_gb = 20u64 * 1024 * 1024 * 1024;
        let hundred_fifty_gb = 150u64 * 1024 * 1024 * 1024;
        let entries = vec![ZipWriteEntryMeta {
            archive_name: String::from("work/dataset_20gb.bin"),
            is_dir: false,
            method: 8,
            flags: 0x0808,
            crc32: 0x1234_5678,
            comp_size: 8u64 * 1024 * 1024 * 1024,
            uncomp_size: twenty_gb,
            local_offset: hundred_fifty_gb - twenty_gb,
            used_zip64_local: true,
        }];
        let mut buf = Vec::new();
        write_zip_cd_and_eocd(&mut buf, &entries, hundred_fifty_gb).unwrap();

        // Check Zip64 EOCD (PK\x06\x06) + Locator (PK\x06\x07) + standard EOCD (PK\x05\x06)
        assert!(buf.windows(4).any(|w| w == [0x50, 0x4b, 0x06, 0x06]));
        assert!(buf.windows(4).any(|w| w == [0x50, 0x4b, 0x06, 0x07]));
        let eocd = &buf[buf.len() - 22..];
        assert_eq!(&eocd[0..4], &[0x50, 0x4b, 0x05, 0x06]);
        assert_eq!(read_u32_le(&eocd[16..20]), u32::MAX);
    }

    #[test]
    fn streaming_large_file_zip_roundtrips_cleanly() {
        let dir = TempDirGuard::new("stream_17mb");
        let src = dir.path().join("big_zero.bin");
        // > 16 MB DIRECT_COMPRESS_MEM_LIMIT triggers streaming Deflate + Data Descriptor path
        let sz = 17 * 1024 * 1024;
        fs::write(&src, vec![0x5Au8; sz]).unwrap();

        let zip_path = dir.path().join("stream.zip");
        compress_to_zip_with_progress(
            std::slice::from_ref(&src),
            &zip_path,
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();

        let ext = dir.path().join("out");
        extract_archive_with_progress(&zip_path, &ext, None, None, None, None, None).unwrap();
        let extracted = fs::read(ext.join("big_zero.bin")).unwrap();
        assert_eq!(extracted.len(), sz);
        assert!(extracted.iter().all(|&b| b == 0x5A));
    }

    #[test]
    fn tier3_tar_skip_exact_aborts_instantly_on_cancel_and_absurd_size() {
        let mut cursor = std::io::Cursor::new(vec![0u8; 4096]);
        let cancel = AtomicBool::new(true);
        assert!(skip_exact(&mut cursor, 4096, Some(&cancel)).is_err());
        // Absurd 100 TB skip request is rejected O(1) before reading
        assert!(skip_exact(&mut cursor, 100 * 1024 * 1024 * 1024 * 1024, None).is_err());
    }

    #[test]
    fn tier4_deep_300_level_tree_compresses_without_stack_overflow() {
        let dir = TempDirGuard::new("deep_300");
        let root = dir.path().join("r");
        let mut cur = root.clone();
        let mut leaf = None;
        for i in 0..300usize {
            let next = cur.join(format!("d{i}"));
            if fs::create_dir_all(&next).is_err() {
                break;
            }
            cur = next;
        }
        let leaf_file = cur.join("leaf.txt");
        if fs::write(&leaf_file, b"ok").is_ok() {
            leaf = Some(leaf_file);
        }
        let (entries, _) = collect_source_tree(std::slice::from_ref(&root), None).unwrap();
        assert!(entries.len() <= 260);

        if let Some(lf) = leaf {
            let _ = fs::remove_file(lf);
        }
        while cur >= root {
            let _ = fs::remove_dir(&cur);
            if cur == root {
                break;
            }
            let Some(p) = cur.parent() else {
                break;
            };
            cur = p.to_path_buf();
        }
    }

    #[test]
    fn compress_renames_duplicate_root_basenames_across_folders() {
        let dir = TempDirGuard::new("dup_roots_zip");
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        let f1 = a.join("report.txt");
        let f2 = b.join("report.txt");
        fs::write(&f1, b"first").unwrap();
        fs::write(&f2, b"second").unwrap();

        let zip_path = dir.path().join("Shelf.zip");
        compress_to_zip_with_progress(&[f1, f2], &zip_path, None, None, None, None, None).unwrap();

        let ext = dir.path().join("out");
        extract_archive_with_progress(&zip_path, &ext, None, None, None, None, None).unwrap();
        assert_eq!(fs::read(ext.join("report.txt")).unwrap(), b"first");
        assert_eq!(fs::read(ext.join("report (1).txt")).unwrap(), b"second");
    }

    #[test]
    fn parse_tar_size_base256_saturates_on_overflow_without_wrapping() {
        let mut exact_max = [0xFFu8; 12];
        exact_max[0] = 0x80;
        assert_eq!(parse_tar_size(&exact_max), u64::MAX);

        // Non-zero bytes in upper 3 bytes (>= 2^64) must saturate, not shift to 0
        let mut overflow = [0u8; 12];
        overflow[0] = 0x80;
        overflow[3] = 0x01;
        assert_eq!(parse_tar_size(&overflow), u64::MAX);
    }

    #[test]
    fn detect_archive_kind_and_default_extract_subdir() {
        assert_eq!(detect_archive_kind(Path::new("a.ZIP")), Some(ArchiveKind::Zip));
        assert_eq!(detect_archive_kind(Path::new("a.tar.gz")), Some(ArchiveKind::TarGz));
        assert_eq!(detect_archive_kind(Path::new("a.tgz")), Some(ArchiveKind::TarGz));
        assert_eq!(detect_archive_kind(Path::new("a.tar")), Some(ArchiveKind::Tar));
        assert_eq!(detect_archive_kind(Path::new("a.txt")), None);

        let sub = default_extract_subdir(Path::new("/tmp/release.tar.gz"));
        assert_eq!(sub, PathBuf::from("/tmp/release"));
    }

    #[test]
    fn utf8_floor_len_never_splits_multibyte_codepoints() {
        let s = "abПривет";
        assert_eq!(utf8_floor_len(s, 3), 2); // 'П' takes bytes [2..4]
        assert_eq!(utf8_floor_len(s, 4), 4);
        assert_eq!(utf8_floor_len(s, 100), s.len());
    }

    #[test]
    fn list_archive_dir_rejects_oversized_entry_limit_when_configured() {
        let dir = TempDirGuard::new("cd_limit");
        let f1 = dir.path().join("a.txt");
        let f2 = dir.path().join("b.txt");
        fs::write(&f1, b"1").unwrap();
        fs::write(&f2, b"2").unwrap();
        let zpath = dir.path().join("two.zip");
        compress_to_zip_with_progress(&[f1, f2], &zpath, None, None, None, None, None).unwrap();

        let mut f = File::open(&zpath).unwrap();
        assert!(parse_zip_cd(&mut f, 1, true).is_err());
        assert_eq!(parse_zip_cd(&mut f, 1, false).unwrap().len(), 1);
    }

    #[test]
    fn extract_rejects_encrypted_zip_entries_cleanly() {
        let dir = TempDirGuard::new("enc_zip");
        let mut raw = craft_deflate_zip(b"secret.txt", b"data", 4, 0);
        // Set bit 0 (encrypted) in both local header (offset 6) and CD entry flags
        raw[6] |= 0x01;
        let cd_pos = raw.windows(4).position(|w| w == [0x50, 0x4b, 0x01, 0x02]).unwrap();
        raw[cd_pos + 8] |= 0x01;

        let zpath = dir.path().join("enc.zip");
        fs::write(&zpath, &raw).unwrap();
        let out = dir.path().join("out");
        let res = extract_archive_with_progress(&zpath, &out, None, None, None, None, None);
        assert!(res.is_err());
        assert!(!out.join("secret.txt").exists());
    }

    #[test]
    fn parse_zip_cd_skips_unix_symlink_entries() {
        let dir = TempDirGuard::new("zip_sym");
        let mut raw = craft_deflate_zip(b"link.txt", b"/etc/passwd", 11, 0);
        let cd_pos = raw.windows(4).position(|w| w == [0x50, 0x4b, 0x01, 0x02]).unwrap();
        raw[cd_pos + 5] = 3; // made_by_os = Unix
        let mode_bytes = (0o120777u32 << 16).to_le_bytes();
        raw[cd_pos + 38..cd_pos + 42].copy_from_slice(&mode_bytes);

        let zpath = dir.path().join("sym.zip");
        fs::write(&zpath, &raw).unwrap();
        let mut f = File::open(&zpath).unwrap();
        let entries = parse_zip_cd(&mut f, 100, true).unwrap();
        assert!(entries.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn compress_to_zip_refuses_symlink_destination() {
        let dir = TempDirGuard::new("zip_dst_sym");
        let src = dir.path().join("src.txt");
        let real_target = dir.path().join("protected.bin");
        let sym_dest = dir.path().join("out.zip");
        fs::write(&src, b"payload").unwrap();
        fs::write(&real_target, b"untouched").unwrap();
        std::os::unix::fs::symlink(&real_target, &sym_dest).unwrap();

        let res = compress_to_zip_with_progress(&[src], &sym_dest, None, None, None, None, None);
        assert!(res.is_err());
        assert_eq!(fs::read(&real_target).unwrap(), b"untouched");
    }

    #[test]
    fn list_archive_dir_supports_tar_gz_root_and_subdir() {
        let dir = TempDirGuard::new("targz_list");
        let tgz = dir.path().join("pack.tar.gz");
        {
            let f = File::create(&tgz).unwrap();
            let mut gz = flate2::write::GzEncoder::new(f, Compression::default());
            let payload = b"hello tar";
            let mut hdr = make_raw_tar_header("sub/readme.txt", b'0', payload.len() as u64);
            let csum: u32 = hdr.iter().enumerate().map(|(i, &b)| if (148..156).contains(&i) { 32 } else { b as u32 }).sum();
            let csum_s = format!("{csum:06o}\0 ");
            hdr[148..156].copy_from_slice(csum_s.as_bytes());
            gz.write_all(&hdr).unwrap();
            let mut padded = [0u8; 512];
            padded[..payload.len()].copy_from_slice(payload);
            gz.write_all(&padded).unwrap();
            gz.write_all(&[0u8; 1024]).unwrap();
            gz.finish().unwrap();
        }
        let root_items = list_archive_dir(&tgz, "", SortField::Name, true, true).unwrap();
        assert_eq!(root_items.len(), 1);
        assert!(root_items[0].is_dir);
        assert_eq!(root_items[0].name, "sub");

        let sub_items = list_archive_dir(&tgz, "sub", SortField::Name, true, true).unwrap();
        assert_eq!(sub_items.len(), 1);
        assert_eq!(sub_items[0].name, "readme.txt");
    }
}
