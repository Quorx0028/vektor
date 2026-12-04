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

const MAX_BROWSE_ENTRIES: usize = 60_000;
const MAX_SINGLE_PREVIEW_BYTES: u64 = 32 * 1024 * 1024;
const MAX_EXTRACT_ENTRY_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const STREAM_BUF_BYTES: usize = 128 * 1024;
const DIRECT_COMPRESS_MEM_LIMIT: u64 = 16 * 1024 * 1024;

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

fn parse_zip_cd(file: &mut File) -> Result<Vec<ZipCdEntry>, String> {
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
    let cd_size = read_u32_le(&tail[eocd_idx + 12..eocd_idx + 16]) as u64;
    let cd_offset = read_u32_le(&tail[eocd_idx + 16..eocd_idx + 20]) as u64;

    if cd_offset >= file_len || cd_size > 128 * 1024 * 1024 || cd_offset + cd_size > file_len {
        return Err(String::from("Corrupted or oversized ZIP Central Directory"));
    }

    file.seek(SeekFrom::Start(cd_offset))
        .map_err(|e| format!("Failed to seek ZIP CD: {e}"))?;
    let mut cd = vec![0u8; cd_size as usize];
    file.read_exact(&mut cd)
        .map_err(|e| format!("Failed to read ZIP CD: {e}"))?;

    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos + 46 <= cd.len() && out.len() < MAX_BROWSE_ENTRIES {
        if cd[pos..pos + 4] != [0x50, 0x4b, 0x01, 0x02] {
            break;
        }
        let method = read_u16_le(&cd[pos + 10..pos + 12]);
        let dos_time = read_u16_le(&cd[pos + 12..pos + 14]);
        let dos_date = read_u16_le(&cd[pos + 14..pos + 16]);
        let crc32 = read_u32_le(&cd[pos + 16..pos + 20]);
        let mut comp_sz = u64::from(read_u32_le(&cd[pos + 20..pos + 24]));
        let mut uncomp_sz = u64::from(read_u32_le(&cd[pos + 24..pos + 28]));
        let name_len = read_u16_le(&cd[pos + 28..pos + 30]) as usize;
        let extra_len = read_u16_le(&cd[pos + 30..pos + 32]) as usize;
        let comment_len = read_u16_le(&cd[pos + 32..pos + 34]) as usize;
        let mut local_off = u64::from(read_u32_le(&cd[pos + 42..pos + 46]));

        let rec_end = pos + 46 + name_len + extra_len + comment_len;
        if rec_end > cd.len() {
            break;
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

fn skip_exact<R: Read>(reader: &mut R, mut remaining: u64) -> Result<(), String> {
    let mut scratch = [0u8; 8192];
    while remaining > 0 {
        let step = remaining.min(scratch.len() as u64) as usize;
        reader
            .read_exact(&mut scratch[..step])
            .map_err(|e| format!("Archive read error: {e}"))?;
        remaining -= step as u64;
    }
    Ok(())
}

fn for_each_tar_entry<R: Read, F>(reader: &mut R, mut on_entry: F) -> Result<(), String>
where
    F: FnMut(&str, u8, u64, i64, &mut dyn Read) -> Result<bool, String>,
{
    let mut hdr = [0u8; 512];
    let mut pax_path: Option<String> = None;
    let mut gnu_longname: Option<String> = None;

    loop {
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

        let size = parse_tar_octal(&hdr[124..136]);
        let mtime = parse_tar_octal(&hdr[136..148]) as i64;
        let typeflag = hdr[156];
        let pad = (512 - (size % 512)) % 512;

        match typeflag {
            b'L' => {
                // GNU longname metadata record
                let cap = size.min(64 * 1024) as usize;
                let mut buf = vec![0u8; cap];
                reader
                    .read_exact(&mut buf)
                    .map_err(|e| format!("TAR longname error: {e}"))?;
                if size > cap as u64 {
                    skip_exact(reader, size - cap as u64)?;
                }
                skip_exact(reader, pad)?;
                let trimmed = buf
                    .split(|&b| b == 0)
                    .next()
                    .map(|s| String::from_utf8_lossy(s).into_owned())
                    .unwrap_or_default();
                gnu_longname = Some(trimmed);
            }
            b'x' => {
                // PAX extended header ("<len> path=<val>\n")
                let cap = size.min(64 * 1024) as usize;
                let mut buf = vec![0u8; cap];
                reader
                    .read_exact(&mut buf)
                    .map_err(|e| format!("TAR PAX error: {e}"))?;
                if size > cap as u64 {
                    skip_exact(reader, size - cap as u64)?;
                }
                skip_exact(reader, pad)?;
                for line in String::from_utf8_lossy(&buf).lines() {
                    if let Some((_, kv)) = line.split_once(' ')
                        && let Some(val) = kv.strip_prefix("path=")
                    {
                        pax_path = Some(val.to_string());
                    }
                }
            }
            b'g' => {
                skip_exact(reader, size.saturating_add(pad))?;
            }
            _ => {
                let raw_name = pax_path
                    .take()
                    .or_else(|| gnu_longname.take())
                    .unwrap_or_else(|| tar_entry_name(&hdr));
                let mut limited = reader.take(size);
                let keep_going = on_entry(&raw_name, typeflag, size, mtime, &mut limited)?;
                let leftover = limited.limit();
                if leftover > 0 {
                    skip_exact(reader, leftover)?;
                }
                if pad > 0 {
                    skip_exact(reader, pad)?;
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
            let entries = parse_zip_cd(&mut file)?;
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
            if kind == ArchiveKind::TarGz {
                let mut gz = GzDecoder::new(buf);
                for_each_tar_entry(&mut gz, |raw_name, typeflag, size, mtime, _| {
                    if count >= MAX_BROWSE_ENTRIES {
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
                    }
                    Ok(true)
                })?;
            } else {
                let mut r = buf;
                for_each_tar_entry(&mut r, |raw_name, typeflag, size, mtime, _| {
                    if count >= MAX_BROWSE_ENTRIES {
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
    for (name, (size, modified_secs)) in files {
        // Skip duplicate name if somehow recorded both as folder and file.
        if out.iter().any(|existing| existing.name == name) {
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
            let entries = parse_zip_cd(&mut file)?;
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
                for_each_tar_entry(&mut gz, |raw_name, typeflag, size, _mtime, limited| {
                    handle_tar_entry(raw_name, typeflag, size, limited)
                })?;
            } else {
                let mut r = buf;
                for_each_tar_entry(&mut r, |raw_name, typeflag, size, _mtime, limited| {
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
            if total_written > max_bytes
                || (entry.uncompressed_size > 0 && total_written > entry.uncompressed_size)
            {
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
                if total_written > max_bytes
                    || (entry.uncompressed_size > 0 && total_written > entry.uncompressed_size)
                {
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
    if entry.uncompressed_size > 0 && total_written != entry.uncompressed_size {
        let _ = fs::remove_file(dest_file);
        return Err(format!("ZIP size mismatch extracting {}", entry.clean_path));
    }
    if entry.crc32 != 0 && crc.sum() != entry.crc32 {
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
    let kind = detect_archive_kind(archive_path)
        .ok_or_else(|| format!("Unsupported archive: {}", archive_path.display()))?;
    fs::create_dir_all(dest_dir)
        .map_err(|e| format!("Cannot create destination directory: {e}"))?;

    let mut top_created: Vec<PathBuf> = Vec::new();
    let mut top_seen: HashSet<PathBuf> = HashSet::new();

    match kind {
        ArchiveKind::Zip => {
            let mut file =
                File::open(archive_path).map_err(|e| format!("Cannot open archive: {e}"))?;
            let entries = parse_zip_cd(&mut file)?;
            let total_b: u64 = entries.iter().filter(|e| !e.is_dir).map(|e| e.uncompressed_size).sum();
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
                let dest_path = safe_prepare_dest(dest_dir, &entry.clean_path, entry.is_dir)?;
                if let Some(first_seg) = entry.clean_path.split('/').next() {
                    let top = dest_dir.join(first_seg);
                    if top_seen.insert(top.clone()) {
                        top_created.push(top);
                    }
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

            let mut extract_entry = |raw_name: &str,
                                     typeflag: u8,
                                     _size: u64,
                                     _mtime: i64,
                                     limited: &mut dyn Read|
             -> Result<bool, String> {
                if cancelled.is_some_and(|c| c.load(Ordering::Relaxed)) {
                    return Err(String::from("Cancelled"));
                }
                // Strictly accept regular files ('0'/0) and directories ('5'); skip symlinks, hardlinks, FIFOs, devices.
                if !matches!(typeflag, 0 | b'0' | b'5') {
                    return Ok(true);
                }
                let Some(clean) = sanitize_rel_path(raw_name) else {
                    return Ok(true);
                };
                let is_dir = typeflag == b'5' || raw_name.ends_with('/');
                let dest_path = safe_prepare_dest(dest_dir, &clean, is_dir)?;
                if let Some(first_seg) = clean.split('/').next() {
                    let top = dest_dir.join(first_seg);
                    if top_seen.insert(top.clone()) {
                        top_created.push(top);
                    }
                }
                if !is_dir {
                    let mut out = BufWriter::new(
                        File::create(&dest_path)
                            .map_err(|e| format!("Cannot create {}: {e}", dest_path.display()))?,
                    );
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
                for_each_tar_entry(&mut gz, |raw, tf, sz, mt, r| {
                    extract_entry(raw, tf, sz, mt, r)
                })?;
            } else {
                let mut r = buf;
                for_each_tar_entry(&mut r, |raw, tf, sz, mt, r| {
                    extract_entry(raw, tf, sz, mt, r)
                })?;
            }
        }
    }

    Ok(top_created)
}

struct ZipWriteEntryMeta {
    archive_name: String,
    is_dir: bool,
    method: u16,
    flags: u16,
    crc32: u32,
    comp_size: u32,
    uncomp_size: u32,
    local_offset: u32,
}

type SourceTreeList = Vec<(PathBuf, String, bool, u64)>;

fn collect_source_tree(
    sources: &[PathBuf],
    cancelled: Option<&AtomicBool>,
) -> Result<(SourceTreeList, u64), String> {
    let mut entries = Vec::new();
    let mut total_bytes = 0u64;

    fn walk(
        abs_path: &Path,
        rel_name: String,
        entries: &mut SourceTreeList,
        total_bytes: &mut u64,
        cancelled: Option<&AtomicBool>,
        depth: usize,
    ) -> Result<(), String> {
        if cancelled.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(String::from("Cancelled"));
        }
        if depth > 256 {
            return Ok(());
        }
        let meta = fs::symlink_metadata(abs_path)
            .map_err(|e| format!("Cannot inspect {}: {e}", abs_path.display()))?;
        if meta.file_type().is_symlink() {
            return Ok(());
        }
        if meta.is_dir() {
            let dir_rel = if rel_name.ends_with('/') {
                rel_name
            } else {
                format!("{rel_name}/")
            };
            entries.push((abs_path.to_path_buf(), dir_rel.clone(), true, 0));
            let rd = fs::read_dir(abs_path)
                .map_err(|e| format!("Cannot read {}: {e}", abs_path.display()))?;
            for item in rd.flatten() {
                let child = item.path();
                let child_name = item.file_name().to_string_lossy().into_owned();
                walk(
                    &child,
                    format!("{dir_rel}{child_name}"),
                    entries,
                    total_bytes,
                    cancelled,
                    depth + 1,
                )?;
            }
        } else if meta.is_file() {
            let sz = meta.len();
            *total_bytes = total_bytes.saturating_add(sz);
            entries.push((abs_path.to_path_buf(), rel_name, false, sz));
        }
        Ok(())
    }

    for src in sources {
        let base_name = src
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
        walk(src, base_name, &mut entries, &mut total_bytes, cancelled, 0)?;
    }

    Ok((entries, total_bytes))
}

/// Compresses `sources` into a `.zip` file at `dest_zip` safely with atomic temp staging & cancellation.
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
    if total_b > u64::from(u32::MAX) {
        return Err(String::from("Total input exceeds 4 GB standard ZIP limit"));
    }
    if let Some(bt) = bytes_total {
        bt.store(total_b, Ordering::Relaxed);
    }
    if let Some(it) = items_total {
        it.store(tree.len(), Ordering::Relaxed);
    }

    let parent = dest_zip.parent().unwrap_or_else(|| Path::new("."));
    let tmp_name = format!(
        ".{}.tmp_{}",
        dest_zip
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| String::from("archive.zip")),
        std::process::id()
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
            if offset > u64::from(u32::MAX) - 1024 {
                return Err(String::from("ZIP archive exceeds 4 GB offset limit"));
            }
            let local_off = offset as u32;
            let name_bytes = arch_name.as_bytes();
            let name_len = name_bytes.len().min(u16::MAX as usize) as u16;
            let name_slice = &name_bytes[..name_len as usize];

            if *is_dir {
                let flags: u16 = 0x0800;
                write_zip_local_header(&mut w, flags, 0, 0, 0, 0, name_slice)?;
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
                let uncomp_sz = raw_bytes.len() as u32;
                let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
                enc.write_all(&raw_bytes)
                    .map_err(|e| format!("Compress error: {e}"))?;
                let comp_bytes = enc.finish().map_err(|e| format!("Compress error: {e}"))?;

                let (method, payload) = if comp_bytes.len() < raw_bytes.len() {
                    (8u16, comp_bytes.as_slice())
                } else {
                    (0u16, raw_bytes.as_slice())
                };
                let comp_sz = payload.len() as u32;
                let flags: u16 = 0x0800;
                write_zip_local_header(&mut w, flags, method, crc_val, comp_sz, uncomp_sz, name_slice)?;
                w.write_all(payload)
                    .map_err(|e| format!("Write error: {e}"))?;
                offset += 30 + u64::from(name_len) + u64::from(comp_sz);
                cd_entries.push(ZipWriteEntryMeta {
                    archive_name: arch_name.clone(),
                    is_dir: false,
                    method,
                    flags,
                    crc32: crc_val,
                    comp_size: comp_sz,
                    uncomp_size: uncomp_sz,
                    local_offset: local_off,
                });
            } else {
                // Large file > 16 MB: stream via Deflate + Data Descriptor (0x0808) so RAM stays ~128 KB.
                let flags: u16 = 0x0800 | 0x0008;
                write_zip_local_header(&mut w, flags, 8, 0, 0, 0, name_slice)?;
                offset += 30 + u64::from(name_len);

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
                if uncomp_sz > u64::from(u32::MAX) || comp_written > u64::from(u32::MAX) {
                    return Err(String::from("Single file exceeds 4 GB ZIP limit"));
                }
                let crc_val = crc.sum();
                let comp_u32 = comp_written as u32;
                let uncomp_u32 = uncomp_sz as u32;
                // Write Data Descriptor PK\x07\x08
                w.write_all(&[0x50, 0x4b, 0x07, 0x08])
                    .and_then(|_| w.write_all(&crc_val.to_le_bytes()))
                    .and_then(|_| w.write_all(&comp_u32.to_le_bytes()))
                    .and_then(|_| w.write_all(&uncomp_u32.to_le_bytes()))
                    .map_err(|e| format!("Write error: {e}"))?;
                offset += comp_written + 16;

                cd_entries.push(ZipWriteEntryMeta {
                    archive_name: arch_name.clone(),
                    is_dir: false,
                    method: 8,
                    flags,
                    crc32: crc_val,
                    comp_size: comp_u32,
                    uncomp_size: uncomp_u32,
                    local_offset: local_off,
                });
            }

            if let Some(id) = items_done {
                id.fetch_add(1, Ordering::Relaxed);
            }
        }

        let cd_offset = offset as u32;
        let mut cd_size: u32 = 0;
        for ce in &cd_entries {
            let nb = ce.archive_name.as_bytes();
            let nlen = nb.len().min(u16::MAX as usize) as u16;
            let ext_attr: u32 = if ce.is_dir { 0x10 } else { 0x20 };
            w.write_all(&[0x50, 0x4b, 0x01, 0x02])
                .and_then(|_| w.write_all(&20u16.to_le_bytes()))
                .and_then(|_| w.write_all(&20u16.to_le_bytes()))
                .and_then(|_| w.write_all(&ce.flags.to_le_bytes()))
                .and_then(|_| w.write_all(&ce.method.to_le_bytes()))
                .and_then(|_| w.write_all(&0u16.to_le_bytes()))
                .and_then(|_| w.write_all(&0u16.to_le_bytes()))
                .and_then(|_| w.write_all(&ce.crc32.to_le_bytes()))
                .and_then(|_| w.write_all(&ce.comp_size.to_le_bytes()))
                .and_then(|_| w.write_all(&ce.uncomp_size.to_le_bytes()))
                .and_then(|_| w.write_all(&nlen.to_le_bytes()))
                .and_then(|_| w.write_all(&0u16.to_le_bytes()))
                .and_then(|_| w.write_all(&0u16.to_le_bytes()))
                .and_then(|_| w.write_all(&0u16.to_le_bytes()))
                .and_then(|_| w.write_all(&0u16.to_le_bytes()))
                .and_then(|_| w.write_all(&ext_attr.to_le_bytes()))
                .and_then(|_| w.write_all(&ce.local_offset.to_le_bytes()))
                .and_then(|_| w.write_all(&nb[..nlen as usize]))
                .map_err(|e| format!("CD write error: {e}"))?;
            cd_size = cd_size.saturating_add(46 + u32::from(nlen));
        }

        let total_entries = cd_entries.len().min(u16::MAX as usize) as u16;
        w.write_all(&[0x50, 0x4b, 0x05, 0x06])
            .and_then(|_| w.write_all(&0u16.to_le_bytes()))
            .and_then(|_| w.write_all(&0u16.to_le_bytes()))
            .and_then(|_| w.write_all(&total_entries.to_le_bytes()))
            .and_then(|_| w.write_all(&total_entries.to_le_bytes()))
            .and_then(|_| w.write_all(&cd_size.to_le_bytes()))
            .and_then(|_| w.write_all(&cd_offset.to_le_bytes()))
            .and_then(|_| w.write_all(&0u16.to_le_bytes()))
            .map_err(|e| format!("EOCD write error: {e}"))?;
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

fn write_zip_local_header<W: Write>(
    w: &mut W,
    flags: u16,
    method: u16,
    crc32: u32,
    comp_sz: u32,
    uncomp_sz: u32,
    name_bytes: &[u8],
) -> Result<(), String> {
    let nlen = name_bytes.len() as u16;
    w.write_all(&[0x50, 0x4b, 0x03, 0x04])
        .and_then(|_| w.write_all(&20u16.to_le_bytes()))
        .and_then(|_| w.write_all(&flags.to_le_bytes()))
        .and_then(|_| w.write_all(&method.to_le_bytes()))
        .and_then(|_| w.write_all(&0u16.to_le_bytes()))
        .and_then(|_| w.write_all(&0u16.to_le_bytes()))
        .and_then(|_| w.write_all(&crc32.to_le_bytes()))
        .and_then(|_| w.write_all(&comp_sz.to_le_bytes()))
        .and_then(|_| w.write_all(&uncomp_sz.to_le_bytes()))
        .and_then(|_| w.write_all(&nlen.to_le_bytes()))
        .and_then(|_| w.write_all(&0u16.to_le_bytes()))
        .and_then(|_| w.write_all(name_bytes))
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
}
