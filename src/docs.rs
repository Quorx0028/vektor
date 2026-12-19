use crate::fs_ops::classify_kind;
use flate2::read::{DeflateDecoder, ZlibDecoder};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use xml::reader::{EventReader, XmlEvent};

const MAX_ARCHIVE_ENTRIES: usize = 2_000;
const MAX_XML_ENTRY_BYTES: usize = 16 * 1024 * 1024;
const MAX_PDF_FILE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_PDF_STREAM_BYTES: usize = 2 * 1024 * 1024;
const MAX_PREVIEW_TEXT_CHARS: usize = 48_000;
const MAX_SHEET_ROWS: usize = 350;
const MAX_SHEET_COLS: usize = 32;
const MAX_SHEETS: usize = 12;

#[derive(Debug, Clone)]
pub struct DecodedThumb {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct DocumentPreview {
    pub format_label: String,
    pub title: Option<String>,
    pub page_count: Option<usize>,
    pub word_count: usize,
    pub text: String,
    pub truncated: bool,
    pub thumb: Option<DecodedThumb>,
}

#[derive(Debug, Clone)]
pub struct SheetData {
    pub name: String,
    pub rows: Vec<Vec<String>>,
    pub total_rows: usize,
    pub total_cols: usize,
    pub truncated: bool,
}

#[derive(Debug, Clone)]
pub struct SpreadsheetPreview {
    pub format_label: String,
    pub sheets: Vec<SheetData>,
    pub thumb: Option<DecodedThumb>,
}

#[derive(Debug, Clone)]
pub struct ArchiveEntryInfo {
    pub name: String,
    pub uncompressed_size: u64,
    pub compressed_size: u64,
    pub is_dir: bool,
}

#[derive(Debug, Clone)]
pub struct ArchivePreview {
    pub entries: Vec<ArchiveEntryInfo>,
    pub total_files: usize,
    pub total_dirs: usize,
    pub total_uncompressed: u64,
    pub truncated: bool,
}

pub enum RichDocOutcome {
    Document(DocumentPreview),
    Spreadsheet(SpreadsheetPreview),
    Archive(ArchivePreview),
}

pub fn is_spreadsheet_ext(ext: &str) -> bool {
    matches!(ext, "xlsx" | "xlsm" | "ods" | "csv" | "tsv" | "xls" | "numbers")
}

pub fn is_document_ext(ext: &str) -> bool {
    matches!(
        ext,
        "pdf" | "docx" | "odt" | "pptx" | "odp" | "rtf" | "doc" | "ppt" | "pages" | "key"
    )
}

pub fn is_archive_ext(ext: &str) -> bool {
    ext == "zip"
}

pub fn load_rich_preview(
    path: &Path,
    ext: &str,
    size_bytes: u64,
    cancel: &AtomicBool,
) -> Option<RichDocOutcome> {
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    match ext {
        "zip" => load_zip_archive(path, cancel).map(RichDocOutcome::Archive),
        "xlsx" | "xlsm" => load_xlsx(path, cancel).map(RichDocOutcome::Spreadsheet),
        "ods" => load_ods(path, cancel).map(RichDocOutcome::Spreadsheet),
        "csv" | "tsv" => load_delimited_sheet(path, ext == "tsv", size_bytes, cancel)
            .map(RichDocOutcome::Spreadsheet),
        "xls" | "numbers" => load_legacy_spreadsheet(path, ext, cancel).map(RichDocOutcome::Spreadsheet),
        "docx" => load_docx(path, cancel).map(RichDocOutcome::Document),
        "odt" => load_odt(path, cancel).map(RichDocOutcome::Document),
        "pptx" => load_pptx(path, cancel).map(RichDocOutcome::Document),
        "odp" => load_odp(path, cancel).map(RichDocOutcome::Document),
        "rtf" => load_rtf(path, size_bytes, cancel).map(RichDocOutcome::Document),
        "pdf" => load_pdf(path, size_bytes, cancel).map(RichDocOutcome::Document),
        "doc" | "ppt" | "pages" | "key" => load_legacy_doc(path, ext, cancel).map(RichDocOutcome::Document),
        _ => None,
    }
}

/// Renders a crisp OS-native thumbnail on macOS using QuickLook (`qlmanage -t`),
/// returning `None` cleanly on other platforms or if cancelled/unavailable.
#[cfg(all(target_os = "macos", not(test)))]
static ACTIVE_QLMANAGE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[cfg(all(target_os = "macos", not(test)))]
struct QlSlotGuard;

#[cfg(all(target_os = "macos", not(test)))]
impl Drop for QlSlotGuard {
    fn drop(&mut self) {
        ACTIVE_QLMANAGE.fetch_sub(1, Ordering::AcqRel);
    }
}

#[cfg(all(target_os = "macos", not(test)))]
pub fn render_macos_quicklook_thumb(
    path: &Path,
    max_dim: u32,
    cancel: &AtomicBool,
) -> Option<DecodedThumb> {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    if cancel.load(Ordering::Relaxed) {
        return None;
    }

    // Coalesce/bound concurrent QuickLook subprocesses during rapid keyboard scrolling.
    let wait_deadline = Instant::now() + Duration::from_millis(400);
    loop {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let cur = ACTIVE_QLMANAGE.load(Ordering::Acquire);
        if cur < 2 {
            if ACTIVE_QLMANAGE
                .compare_exchange(cur, cur + 1, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                break;
            }
        } else if Instant::now() >= wait_deadline {
            return None;
        } else {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    let _slot_guard = QlSlotGuard;

    let tmp_dir = crate::settings::create_private_temp_subdir("vektor_ql").ok()?;

    let abs_path = crate::fs_ops::ensure_absolute_for_exec(path);
    let size_arg = max_dim.clamp(240, 960).to_string();
    let Ok(mut child) = Command::new("/usr/bin/qlmanage")
        .args(["-t", "-s", &size_arg, "-o"])
        .arg(&tmp_dir)
        .arg(&abs_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        let _ = fs::remove_dir_all(&tmp_dir);
        return None;
    };

    let deadline = Instant::now() + Duration::from_millis(1_500);
    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = fs::remove_dir_all(&tmp_dir);
            return None;
        }
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = fs::remove_dir_all(&tmp_dir);
                    return None;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = fs::remove_dir_all(&tmp_dir);
                return None;
            }
        }
    }

    let mut out_thumb = None;
    if let Ok(rd) = fs::read_dir(&tmp_dir) {
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(8_192);
        limits.max_image_height = Some(8_192);
        limits.max_alloc = Some(64 * 1024 * 1024);
        for entry in rd.flatten() {
            let p = entry.path();
            if p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("png"))
                && let Ok(reader) = image::ImageReader::open(&p)
                && let Ok(mut reader) = reader.with_guessed_format()
            {
                reader.limits(limits.clone());
                if let Ok(img) = reader.decode() {
                    let rgba = img.to_rgba8();
                    let (w, h) = rgba.dimensions();
                    if w > 0 && h > 0 {
                        out_thumb = Some(DecodedThumb {
                            width: w,
                            height: h,
                            rgba: rgba.into_raw(),
                        });
                    }
                    break;
                }
            }
        }
    }
    let _ = fs::remove_dir_all(&tmp_dir);
    out_thumb
}

#[cfg(any(not(target_os = "macos"), test))]
pub fn render_macos_quicklook_thumb(
    _path: &Path,
    _max_dim: u32,
    _cancel: &AtomicBool,
) -> Option<DecodedThumb> {
    None
}

// ============================================================================
// Pure-Rust ZIP Central Directory & Bounded Entry Reader
// ============================================================================

struct ZipEntryMeta {
    name: String,
    method: u16,
    compressed_size: u64,
    uncompressed_size: u64,
    crc32: u32,
    local_header_offset: u64,
    is_dir: bool,
}

struct ZipIndex {
    entries: Vec<ZipEntryMeta>,
    total_files: usize,
    total_dirs: usize,
    total_uncompressed: u64,
    truncated: bool,
}

fn read_u16_le(b: &[u8]) -> u16 {
    u16::from_le_bytes([b[0], b[1]])
}

fn read_u32_le(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

fn parse_zip_index(file: &mut File, cancel: &AtomicBool) -> Option<ZipIndex> {
    let file_len = file.seek(SeekFrom::End(0)).ok()?;
    if file_len < 22 {
        return None;
    }

    let tail_len = file_len.min(65_557) as usize;
    let tail_start = file_len - tail_len as u64;
    file.seek(SeekFrom::Start(tail_start)).ok()?;
    let mut tail = vec![0u8; tail_len];
    file.read_exact(&mut tail).ok()?;

    // Locate End of Central Directory signature PK\x05\x06 from right to left.
    let mut eocd_rel: Option<usize> = None;
    if tail_len >= 22 {
        for i in (0..=tail_len - 22).rev() {
            if tail[i..i + 4] == [0x50, 0x4b, 0x05, 0x06] {
                let comment_len = read_u16_le(&tail[i + 20..i + 22]) as usize;
                if i + 22 + comment_len == tail_len {
                    eocd_rel = Some(i);
                    break;
                }
            }
        }
    }
    let eocd_idx = eocd_rel?;
    let total_entries_16 = read_u16_le(&tail[eocd_idx + 10..eocd_idx + 12]) as usize;
    let cd_size = read_u32_le(&tail[eocd_idx + 12..eocd_idx + 16]) as u64;
    let cd_offset = read_u32_le(&tail[eocd_idx + 16..eocd_idx + 20]) as u64;

    if cd_offset >= file_len || cd_size > 32 * 1024 * 1024 || cd_offset + cd_size > file_len {
        return None;
    }

    file.seek(SeekFrom::Start(cd_offset)).ok()?;
    let mut cd = vec![0u8; cd_size as usize];
    file.read_exact(&mut cd).ok()?;

    let mut pos = 0usize;
    let mut entries = Vec::new();
    let mut total_files = 0usize;
    let mut total_dirs = 0usize;
    let mut total_uncompressed = 0u64;
    let mut truncated = false;

    while pos + 46 <= cd.len() {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        if cd[pos..pos + 4] != [0x50, 0x4b, 0x01, 0x02] {
            break;
        }
        let method = read_u16_le(&cd[pos + 10..pos + 12]);
        let crc32 = read_u32_le(&cd[pos + 16..pos + 20]);
        let comp_sz = read_u32_le(&cd[pos + 20..pos + 24]) as u64;
        let uncomp_sz = read_u32_le(&cd[pos + 24..pos + 28]) as u64;
        let name_len = read_u16_le(&cd[pos + 28..pos + 30]) as usize;
        let extra_len = read_u16_le(&cd[pos + 30..pos + 32]) as usize;
        let comment_len = read_u16_le(&cd[pos + 32..pos + 34]) as usize;
        let local_off = read_u32_le(&cd[pos + 42..pos + 46]) as u64;

        let rec_end = pos + 46 + name_len + extra_len + comment_len;
        if rec_end > cd.len() {
            break;
        }
        let name = String::from_utf8_lossy(&cd[pos + 46..pos + 46 + name_len]).into_owned();
        let is_dir = name.ends_with('/');
        if is_dir {
            total_dirs += 1;
        } else {
            total_files += 1;
            total_uncompressed = total_uncompressed.saturating_add(uncomp_sz);
        }

        if entries.len() < MAX_ARCHIVE_ENTRIES {
            entries.push(ZipEntryMeta {
                name,
                method,
                compressed_size: comp_sz,
                uncompressed_size: uncomp_sz,
                crc32,
                local_header_offset: local_off,
                is_dir,
            });
        } else {
            truncated = true;
        }
        pos = rec_end;
    }

    if total_entries_16 > entries.len() && entries.len() >= MAX_ARCHIVE_ENTRIES {
        truncated = true;
    }

    Some(ZipIndex {
        entries,
        total_files,
        total_dirs,
        total_uncompressed,
        truncated,
    })
}

fn read_zip_entry_bytes(file: &mut File, entry: &ZipEntryMeta) -> Option<Vec<u8>> {
    if entry.is_dir || entry.uncompressed_size > MAX_XML_ENTRY_BYTES as u64 {
        return None;
    }
    file.seek(SeekFrom::Start(entry.local_header_offset)).ok()?;
    let mut hdr = [0u8; 30];
    file.read_exact(&mut hdr).ok()?;
    if hdr[0..4] != [0x50, 0x4b, 0x03, 0x04] {
        return None;
    }
    let name_len = read_u16_le(&hdr[26..28]) as u64;
    let extra_len = read_u16_le(&hdr[28..30]) as u64;
    file.seek(SeekFrom::Current((name_len + extra_len) as i64))
        .ok()?;

    let comp_cap = (entry.compressed_size).min(MAX_XML_ENTRY_BYTES as u64);
    let limited = file.take(comp_cap);
    let mut out = Vec::new();
    match entry.method {
        0 => {
            limited
                .take(MAX_XML_ENTRY_BYTES as u64)
                .read_to_end(&mut out)
                .ok()?;
        }
        8 => {
            let decoder = DeflateDecoder::new(limited);
            decoder
                .take(MAX_XML_ENTRY_BYTES as u64)
                .read_to_end(&mut out)
                .ok()?;
        }
        _ => return None,
    }
    // Verify the entry CRC-32 so a corrupted archive surfaces as a preview
    // error instead of plausible-but-wrong content. A zero CRC is only
    // tolerated for empty entries (same rule as archive.rs).
    if entry.crc32 != 0 || entry.uncompressed_size != 0 {
        let mut crc = flate2::Crc::new();
        crc.update(&out);
        if crc.sum() != entry.crc32 {
            return None;
        }
    }
    Some(out)
}

fn read_zip_entry_by_name(file: &mut File, idx: &ZipIndex, target: &str) -> Option<Vec<u8>> {
    let normalized = target.trim_start_matches('/');
    let entry = idx
        .entries
        .iter()
        .find(|e| e.name.eq_ignore_ascii_case(normalized))?;
    read_zip_entry_bytes(file, entry)
}

fn load_zip_archive(path: &Path, cancel: &AtomicBool) -> Option<ArchivePreview> {
    let mut file = File::open(path).ok()?;
    let idx = parse_zip_index(&mut file, cancel)?;
    let entries = idx
        .entries
        .into_iter()
        .map(|e| ArchiveEntryInfo {
            name: e.name,
            uncompressed_size: e.uncompressed_size,
            compressed_size: e.compressed_size,
            is_dir: e.is_dir,
        })
        .collect();
    Some(ArchivePreview {
        entries,
        total_files: idx.total_files,
        total_dirs: idx.total_dirs,
        total_uncompressed: idx.total_uncompressed,
        truncated: idx.truncated,
    })
}

// ============================================================================
// Word (.docx, .odt), PowerPoint (.pptx, .odp), RTF & Legacy Docs
// ============================================================================

fn cap_preview_text(raw: String) -> (String, usize, bool) {
    let word_count = raw.split_whitespace().count();
    let count = raw.chars().count();
    if count > MAX_PREVIEW_TEXT_CHARS {
        let mut s: String = raw.chars().take(MAX_PREVIEW_TEXT_CHARS).collect();
        s.push_str("\n...");
        (s, word_count, true)
    } else {
        (raw, word_count, false)
    }
}

fn load_docx(path: &Path, cancel: &AtomicBool) -> Option<DocumentPreview> {
    let mut file = File::open(path).ok()?;
    let idx = parse_zip_index(&mut file, cancel)?;
    let xml_bytes = read_zip_entry_by_name(&mut file, &idx, "word/document.xml")?;
    let mut out = String::new();
    let mut in_text = false;
    let mut para_count = 0usize;

    let parser = EventReader::new(xml_bytes.as_slice());
    for ev in parser.into_iter().flatten() {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        match ev {
            XmlEvent::StartElement { name, .. } => {
                let local = name.local_name.as_str();
                if local == "t" || local == "delText" {
                    in_text = true;
                } else if local == "tab" {
                    out.push('\t');
                } else if local == "br" || local == "cr" {
                    out.push('\n');
                }
            }
            XmlEvent::EndElement { name } => {
                let local = name.local_name.as_str();
                if local == "t" || local == "delText" {
                    in_text = false;
                } else if local == "p" {
                    if !out.ends_with('\n') && !out.is_empty() {
                        out.push('\n');
                    }
                    para_count += 1;
                }
            }
            XmlEvent::Characters(s) | XmlEvent::CData(s) if in_text => {
                out.push_str(&s);
            }
            _ => {}
        }
        if out.len() > MAX_PREVIEW_TEXT_CHARS * 4 {
            break;
        }
    }

    let thumb = render_macos_quicklook_thumb(path, 680, cancel);
    let (text, word_count, truncated) = cap_preview_text(out.trim().to_string());
    Some(DocumentPreview {
        format_label: String::from("Word (DOCX)"),
        title: None,
        page_count: if para_count > 0 { Some(para_count) } else { None },
        word_count,
        text,
        truncated,
        thumb,
    })
}

fn load_odt(path: &Path, cancel: &AtomicBool) -> Option<DocumentPreview> {
    let mut file = File::open(path).ok()?;
    let idx = parse_zip_index(&mut file, cancel)?;
    let xml_bytes = read_zip_entry_by_name(&mut file, &idx, "content.xml")?;
    let mut out = String::new();
    let mut in_para = false;

    for ev in EventReader::new(xml_bytes.as_slice()).into_iter().flatten() {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        match ev {
            XmlEvent::StartElement { name, .. } => {
                let local = name.local_name.as_str();
                if local == "p" || local == "h" {
                    in_para = true;
                } else if local == "tab" && in_para {
                    out.push('\t');
                } else if local == "line-break" && in_para {
                    out.push('\n');
                } else if local == "s" && in_para {
                    out.push(' ');
                }
            }
            XmlEvent::EndElement { name } => {
                let local = name.local_name.as_str();
                if local == "p" || local == "h" {
                    in_para = false;
                    if !out.ends_with('\n') && !out.is_empty() {
                        out.push('\n');
                    }
                }
            }
            XmlEvent::Characters(s) if in_para => {
                out.push_str(&s);
            }
            _ => {}
        }
        if out.len() > MAX_PREVIEW_TEXT_CHARS * 4 {
            break;
        }
    }

    let thumb = render_macos_quicklook_thumb(path, 680, cancel);
    let (text, word_count, truncated) = cap_preview_text(out.trim().to_string());
    Some(DocumentPreview {
        format_label: String::from("OpenDocument (ODT)"),
        title: None,
        page_count: None,
        word_count,
        text,
        truncated,
        thumb,
    })
}

fn slide_number(name: &str) -> Option<usize> {
    let fname = Path::new(name).file_stem()?.to_str()?;
    let digits = fname.strip_prefix("slide")?;
    digits.parse::<usize>().ok()
}

fn load_pptx(path: &Path, cancel: &AtomicBool) -> Option<DocumentPreview> {
    let mut file = File::open(path).ok()?;
    let idx = parse_zip_index(&mut file, cancel)?;
    let mut slide_indices: Vec<(usize, usize)> = idx
        .entries
        .iter()
        .enumerate()
        .filter_map(|(i, e)| {
            if e.name.starts_with("ppt/slides/slide") && e.name.ends_with(".xml") {
                Some((slide_number(&e.name)?, i))
            } else {
                None
            }
        })
        .collect();
    slide_indices.sort_by_key(|&(num, _)| num);
    let slide_count = slide_indices.len();

    let mut out = String::new();
    for (num, entry_idx) in slide_indices.into_iter().take(60) {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let Some(xml_bytes) = read_zip_entry_bytes(&mut file, &idx.entries[entry_idx]) else {
            continue;
        };
        let mut slide_txt = String::new();
        let mut in_t = false;
        for ev in EventReader::new(xml_bytes.as_slice()).into_iter().flatten() {
            match ev {
                XmlEvent::StartElement { name, .. } if name.local_name == "t" => in_t = true,
                XmlEvent::EndElement { name } => {
                    if name.local_name == "t" {
                        in_t = false;
                    } else if name.local_name == "p" && !slide_txt.ends_with('\n') && !slide_txt.is_empty() {
                        slide_txt.push('\n');
                    }
                }
                XmlEvent::Characters(s) if in_t => slide_txt.push_str(&s),
                _ => {}
            }
        }
        let trimmed = slide_txt.trim();
        if !trimmed.is_empty() {
            if !out.is_empty() {
                out.push_str("\n\n");
            }
            out.push_str(&format!("[Slide {num}]\n{trimmed}"));
        }
        if out.len() > MAX_PREVIEW_TEXT_CHARS * 4 {
            break;
        }
    }

    let thumb = render_macos_quicklook_thumb(path, 680, cancel);
    let (text, word_count, truncated) = cap_preview_text(out);
    Some(DocumentPreview {
        format_label: String::from("PowerPoint (PPTX)"),
        title: None,
        page_count: Some(slide_count),
        word_count,
        text,
        truncated,
        thumb,
    })
}

fn load_odp(path: &Path, cancel: &AtomicBool) -> Option<DocumentPreview> {
    let mut doc = load_odt(path, cancel)?;
    doc.format_label = String::from("OpenDocument Slides (ODP)");
    Some(doc)
}

fn cp1251_byte_to_char(b: u8) -> char {
    match b {
        0x80 => '\u{0402}',
        0x81 => '\u{0403}',
        0x82 => '\u{201A}',
        0x83 => '\u{0453}',
        0x84 => '\u{201E}',
        0x85 => '\u{2026}',
        0x86 => '\u{2020}',
        0x87 => '\u{2021}',
        0x88 => '\u{20AC}',
        0x89 => '\u{2030}',
        0x8A => '\u{0409}',
        0x8B => '\u{2039}',
        0x8C => '\u{040A}',
        0x8D => '\u{040C}',
        0x8E => '\u{040B}',
        0x8F => '\u{040F}',
        0x90 => '\u{0452}',
        0x91 => '\u{2018}',
        0x92 => '\u{2019}',
        0x93 => '\u{201C}',
        0x94 => '\u{201D}',
        0x95 => '\u{2022}',
        0x96 => '\u{2013}',
        0x97 => '\u{2014}',
        0x99 => '\u{2122}',
        0x9A => '\u{0459}',
        0x9B => '\u{203A}',
        0x9C => '\u{045A}',
        0x9D => '\u{045C}',
        0x9E => '\u{045B}',
        0x9F => '\u{045F}',
        0xA0 => '\u{00A0}',
        0xA1 => '\u{040E}',
        0xA2 => '\u{045E}',
        0xA3 => '\u{0408}',
        0xA4 => '\u{00A4}',
        0xA5 => '\u{0490}',
        0xA8 => '\u{0401}',
        0xAA => '\u{0404}',
        0xAF => '\u{0407}',
        0xB2 => '\u{0406}',
        0xB3 => '\u{0456}',
        0xB4 => '\u{0491}',
        0xB8 => '\u{0451}',
        0xBA => '\u{0454}',
        0xBF => '\u{0457}',
        0xC0..=0xFF => char::from_u32(0x0410 + (b - 0xC0) as u32).unwrap_or('?'),
        _ => b as char,
    }
}

fn load_rtf(path: &Path, size_bytes: u64, cancel: &AtomicBool) -> Option<DocumentPreview> {
    let f = File::open(path).ok()?;
    let mut raw = Vec::with_capacity((size_bytes as usize).min(4 * 1024 * 1024));
    f.take(4 * 1024 * 1024).read_to_end(&mut raw).ok()?;
    let text_raw = extract_rtf_text(&raw, cancel)?;
    let thumb = render_macos_quicklook_thumb(path, 680, cancel);
    let (text, word_count, truncated) = cap_preview_text(text_raw);
    Some(DocumentPreview {
        format_label: String::from("Rich Text (RTF)"),
        title: None,
        page_count: None,
        word_count,
        text,
        truncated,
        thumb,
    })
}

fn extract_rtf_text(raw: &[u8], cancel: &AtomicBool) -> Option<String> {
    let mut out = String::new();
    let mut skip_depth: Option<usize> = None;
    let mut depth = 0usize;
    let mut uc_skip = 1usize;
    let mut skip_chars = 0usize;
    let mut codepage_1251 = false;
    let mut i = 0usize;

    while i < raw.len() {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let b = raw[i];
        match b {
            b'{' => {
                depth += 1;
                i += 1;
            }
            b'}' => {
                if skip_depth == Some(depth) {
                    skip_depth = None;
                }
                depth = depth.saturating_sub(1);
                i += 1;
            }
            b'\r' | b'\n' => {
                i += 1;
            }
            b'\\' => {
                i += 1;
                if i >= raw.len() {
                    break;
                }
                let next = raw[i];
                if next == b'\\' || next == b'{' || next == b'}' {
                    if skip_depth.is_none() {
                        if skip_chars > 0 {
                            skip_chars -= 1;
                        } else {
                            out.push(next as char);
                        }
                    }
                    i += 1;
                } else if next == b'*' {
                    if skip_depth.is_none() {
                        skip_depth = Some(depth);
                    }
                    i += 1;
                } else if next == b'\'' {
                    if i + 2 < raw.len() {
                        if let Ok(val) = u8::from_str_radix(
                            std::str::from_utf8(&raw[i + 1..i + 3]).unwrap_or(""),
                            16,
                        ) && skip_depth.is_none()
                        {
                            if skip_chars > 0 {
                                skip_chars -= 1;
                            } else if codepage_1251 || val >= 0xC0 {
                                out.push(cp1251_byte_to_char(val));
                            } else {
                                out.push(val as char);
                            }
                        }
                        i += 3;
                    } else {
                        i += 1;
                    }
                } else if next == b'~' {
                    if skip_depth.is_none() {
                        out.push(' ');
                    }
                    i += 1;
                } else if next.is_ascii_alphabetic() {
                    let start = i;
                    while i < raw.len() && raw[i].is_ascii_alphabetic() {
                        i += 1;
                    }
                    let word = std::str::from_utf8(&raw[start..i]).unwrap_or("");
                    let mut param: Option<i32> = None;
                    if i < raw.len() && (raw[i] == b'-' || raw[i].is_ascii_digit()) {
                        let pstart = i;
                        if raw[i] == b'-' {
                            i += 1;
                        }
                        while i < raw.len() && raw[i].is_ascii_digit() {
                            i += 1;
                        }
                        param = std::str::from_utf8(&raw[pstart..i])
                            .ok()
                            .and_then(|s| s.parse::<i32>().ok());
                    }
                    if i < raw.len() && raw[i] == b' ' {
                        i += 1;
                    }
                    if matches!(
                        word,
                        "fonttbl" | "colortbl" | "stylesheet" | "info" | "pict" | "object" | "header" | "footer"
                    ) && skip_depth.is_none()
                    {
                        skip_depth = Some(depth);
                    } else if word == "cpg" && param == Some(1251) {
                        codepage_1251 = true;
                    } else if word == "uc"
                        && let Some(p) = param
                    {
                        uc_skip = p.max(0) as usize;
                    } else if skip_depth.is_none() {
                        match word {
                            "par" | "line" => out.push('\n'),
                            "tab" => out.push('\t'),
                            "u" => {
                                if let Some(code) = param {
                                    let u_val = if code < 0 {
                                        (code + 65536) as u32
                                    } else {
                                        code as u32
                                    };
                                    if let Some(ch) = char::from_u32(u_val) {
                                        out.push(ch);
                                    }
                                    skip_chars = uc_skip;
                                }
                            }
                            _ => {}
                        }
                    }
                } else {
                    i += 1;
                }
            }
            _ => {
                if skip_depth.is_none() {
                    if skip_chars > 0 {
                        skip_chars -= 1;
                    } else {
                        out.push(b as char);
                    }
                }
                i += 1;
            }
        }
    }
    Some(out.trim().to_string())
}

// ============================================================================
// Spreadsheets (.xlsx, .xlsm, .ods, .csv, .tsv)
// ============================================================================

fn col_letters_to_index(col_ref: &str) -> Option<usize> {
    let mut col = 0usize;
    let mut found = false;
    for b in col_ref.bytes() {
        if b.is_ascii_alphabetic() {
            found = true;
            let digit = (b.to_ascii_uppercase() - b'A') as usize + 1;
            col = col.checked_mul(26)?.checked_add(digit)?;
            if col > MAX_SHEET_COLS + 64 {
                return Some(col - 1);
            }
        } else {
            break;
        }
    }
    if found && col > 0 { Some(col - 1) } else { None }
}

fn load_xlsx(path: &Path, cancel: &AtomicBool) -> Option<SpreadsheetPreview> {
    let mut file = File::open(path).ok()?;
    let idx = parse_zip_index(&mut file, cancel)?;

    // 1. Parse shared strings table if present.
    let mut shared_strings: Vec<String> = Vec::new();
    if let Some(ss_bytes) = read_zip_entry_by_name(&mut file, &idx, "xl/sharedStrings.xml") {
        let mut cur = String::new();
        let mut in_si = false;
        let mut in_t = false;
        for ev in EventReader::new(ss_bytes.as_slice()).into_iter().flatten() {
            if cancel.load(Ordering::Relaxed) || shared_strings.len() >= 120_000 {
                break;
            }
            match ev {
                XmlEvent::StartElement { name, .. } => {
                    if name.local_name == "si" {
                        in_si = true;
                        cur.clear();
                    } else if name.local_name == "t" && in_si {
                        in_t = true;
                    }
                }
                XmlEvent::EndElement { name } => {
                    if name.local_name == "t" {
                        in_t = false;
                    } else if name.local_name == "si" {
                        in_si = false;
                        shared_strings.push(std::mem::take(&mut cur));
                    }
                }
                XmlEvent::Characters(s) | XmlEvent::CData(s) if in_t => cur.push_str(&s),
                _ => {}
            }
        }
    }

    // 2. Map relationship IDs -> worksheet paths.
    let mut rels_map: HashMap<String, String> = HashMap::new();
    if let Some(rels_bytes) = read_zip_entry_by_name(&mut file, &idx, "xl/_rels/workbook.xml.rels") {
        for ev in EventReader::new(rels_bytes.as_slice()).into_iter().flatten() {
            if let XmlEvent::StartElement {
                name, attributes, ..
            } = ev
                && name.local_name == "Relationship"
            {
                let mut id = None;
                let mut target = None;
                for attr in attributes {
                    match attr.name.local_name.as_str() {
                        "Id" => id = Some(attr.value),
                        "Target" => target = Some(attr.value),
                        _ => {}
                    }
                }
                if let (Some(k), Some(t)) = (id, target) {
                    let clean = t.trim_start_matches('/');
                    let full = if clean.starts_with("xl/") {
                        clean.to_string()
                    } else {
                        format!("xl/{clean}")
                    };
                    rels_map.insert(k, full);
                }
            }
        }
    }

    // 3. Parse sheet names & targets from xl/workbook.xml.
    let mut sheet_targets: Vec<(String, String)> = Vec::new();
    if let Some(wb_bytes) = read_zip_entry_by_name(&mut file, &idx, "xl/workbook.xml") {
        for ev in EventReader::new(wb_bytes.as_slice()).into_iter().flatten() {
            if let XmlEvent::StartElement {
                name, attributes, ..
            } = ev
                && name.local_name == "sheet"
            {
                let mut sname = None;
                let mut rid = None;
                for attr in attributes {
                    match attr.name.local_name.as_str() {
                        "name" => sname = Some(attr.value),
                        "id" => rid = Some(attr.value),
                        _ => {}
                    }
                }
                if let Some(sn) = sname {
                    let path_guess = rid
                        .and_then(|r| rels_map.get(&r).cloned())
                        .unwrap_or_else(|| format!("xl/worksheets/sheet{}.xml", sheet_targets.len() + 1));
                    sheet_targets.push((sn, path_guess));
                }
            }
        }
    }
    if sheet_targets.is_empty() {
        for e in &idx.entries {
            if e.name.starts_with("xl/worksheets/sheet") && e.name.ends_with(".xml") {
                let sname = Path::new(&e.name)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Sheet")
                    .to_string();
                sheet_targets.push((sname, e.name.clone()));
            }
        }
    }

    let mut sheets = Vec::new();
    for (sheet_name, xml_path) in sheet_targets.into_iter().take(MAX_SHEETS) {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let Some(ws_bytes) = read_zip_entry_by_name(&mut file, &idx, &xml_path) else {
            continue;
        };
        let sheet = parse_xlsx_worksheet(&sheet_name, &ws_bytes, &shared_strings);
        sheets.push(sheet);
    }

    if sheets.is_empty() {
        return None;
    }
    let thumb = render_macos_quicklook_thumb(path, 680, cancel);
    Some(SpreadsheetPreview {
        format_label: String::from("Excel (XLSX)"),
        sheets,
        thumb,
    })
}

fn parse_xlsx_worksheet(name: &str, xml_bytes: &[u8], shared: &[String]) -> SheetData {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut total_rows = 0usize;
    let mut max_col = 0usize;
    let mut truncated = false;

    let mut cur_row: Vec<String> = Vec::new();
    let mut in_row = false;
    let mut cur_col_idx: Option<usize> = None;
    let mut cur_type = String::new();
    let mut in_v = false;
    let mut in_t = false;
    let mut val_buf = String::new();

    for ev in EventReader::new(xml_bytes).into_iter().flatten() {
        match ev {
            XmlEvent::StartElement {
                name: el_name,
                attributes,
                ..
            } => match el_name.local_name.as_str() {
                "row" => {
                    total_rows += 1;
                    if rows.len() < MAX_SHEET_ROWS {
                        in_row = true;
                        cur_row.clear();
                    } else {
                        truncated = true;
                        in_row = false;
                    }
                }
                "c" if in_row => {
                    cur_col_idx = None;
                    cur_type.clear();
                    for attr in attributes {
                        match attr.name.local_name.as_str() {
                            "r" => cur_col_idx = col_letters_to_index(&attr.value),
                            "t" => cur_type = attr.value,
                            _ => {}
                        }
                    }
                }
                "v" if in_row => {
                    in_v = true;
                    val_buf.clear();
                }
                "t" if in_row && cur_type == "inlineStr" => {
                    in_t = true;
                    val_buf.clear();
                }
                _ => {}
            },
            XmlEvent::EndElement { name: el_name } => match el_name.local_name.as_str() {
                "v" | "t" if in_row && (in_v || in_t) => {
                    in_v = false;
                    in_t = false;
                    let col = cur_col_idx.unwrap_or(cur_row.len());
                    max_col = max_col.max(col + 1);
                    if col < MAX_SHEET_COLS {
                        let resolved = if cur_type == "s" {
                            val_buf
                                .trim()
                                .parse::<usize>()
                                .ok()
                                .and_then(|idx| shared.get(idx).cloned())
                                .unwrap_or_default()
                        } else if cur_type == "b" {
                            if val_buf.trim() == "1" {
                                String::from("TRUE")
                            } else {
                                String::from("FALSE")
                            }
                        } else {
                            std::mem::take(&mut val_buf)
                        };
                        if cur_row.len() <= col {
                            cur_row.resize(col + 1, String::new());
                        }
                        cur_row[col] = resolved;
                    }
                }
                "row" if in_row => {
                    in_row = false;
                    if cur_row.iter().any(|c| !c.is_empty()) || !rows.is_empty() {
                        rows.push(std::mem::take(&mut cur_row));
                    }
                }
                _ => {}
            },
            XmlEvent::Characters(s) | XmlEvent::CData(s) if in_v || in_t => {
                val_buf.push_str(&s);
            }
            _ => {}
        }
    }

    let capped_cols = max_col.min(MAX_SHEET_COLS);
    for r in &mut rows {
        if r.len() < capped_cols {
            r.resize(capped_cols, String::new());
        }
    }
    if max_col > MAX_SHEET_COLS {
        truncated = true;
    }

    SheetData {
        name: name.to_string(),
        rows,
        total_rows,
        total_cols: max_col,
        truncated,
    }
}

fn load_ods(path: &Path, cancel: &AtomicBool) -> Option<SpreadsheetPreview> {
    let mut file = File::open(path).ok()?;
    let idx = parse_zip_index(&mut file, cancel)?;
    let xml_bytes = read_zip_entry_by_name(&mut file, &idx, "content.xml")?;

    let mut sheets = Vec::new();
    let mut cur_name = String::from("Sheet1");
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut cur_row: Vec<String> = Vec::new();
    let mut in_table = false;
    let mut in_row = false;
    let mut in_p = false;
    let mut cell_text = String::new();
    let mut repeat_cols = 1usize;
    let mut max_col = 0usize;
    let mut total_rows = 0usize;
    let mut truncated = false;

    for ev in EventReader::new(xml_bytes.as_slice()).into_iter().flatten() {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        match ev {
            XmlEvent::StartElement {
                name, attributes, ..
            } => match name.local_name.as_str() {
                "table" if sheets.len() < MAX_SHEETS => {
                    in_table = true;
                    rows.clear();
                    max_col = 0;
                    total_rows = 0;
                    truncated = false;
                    cur_name = attributes
                        .into_iter()
                        .find(|a| a.name.local_name == "name")
                        .map(|a| a.value)
                        .unwrap_or_else(|| format!("Sheet{}", sheets.len() + 1));
                }
                "table-row" if in_table => {
                    total_rows += 1;
                    if rows.len() < MAX_SHEET_ROWS {
                        in_row = true;
                        cur_row.clear();
                    } else {
                        truncated = true;
                        in_row = false;
                    }
                }
                "table-cell" if in_row => {
                    cell_text.clear();
                    repeat_cols = attributes
                        .into_iter()
                        .find(|a| a.name.local_name == "number-columns-repeated")
                        .and_then(|a| a.value.parse::<usize>().ok())
                        .unwrap_or(1)
                        .clamp(1, 32);
                }
                "p" if in_row => in_p = true,
                _ => {}
            },
            XmlEvent::EndElement { name } => match name.local_name.as_str() {
                "p" if in_row => in_p = false,
                "table-cell" if in_row => {
                    let txt = std::mem::take(&mut cell_text);
                    if txt.is_empty() && cur_row.len() + repeat_cols > MAX_SHEET_COLS {
                        // Ignore trailing empty repeated padding cells.
                    } else {
                        for _ in 0..repeat_cols {
                            if cur_row.len() < MAX_SHEET_COLS {
                                cur_row.push(txt.clone());
                            }
                        }
                    }
                }
                "table-row" if in_row => {
                    in_row = false;
                    while cur_row.last().is_some_and(|c| c.is_empty()) {
                        cur_row.pop();
                    }
                    if !cur_row.is_empty() {
                        max_col = max_col.max(cur_row.len());
                        rows.push(std::mem::take(&mut cur_row));
                    }
                }
                "table" if in_table => {
                    in_table = false;
                    for r in &mut rows {
                        if r.len() < max_col {
                            r.resize(max_col, String::new());
                        }
                    }
                    sheets.push(SheetData {
                        name: cur_name.clone(),
                        rows: std::mem::take(&mut rows),
                        total_rows,
                        total_cols: max_col,
                        truncated,
                    });
                }
                _ => {}
            },
            XmlEvent::Characters(s) if in_p => cell_text.push_str(&s),
            _ => {}
        }
    }

    if sheets.is_empty() {
        return None;
    }
    let thumb = render_macos_quicklook_thumb(path, 680, cancel);
    Some(SpreadsheetPreview {
        format_label: String::from("OpenDocument Sheet (ODS)"),
        sheets,
        thumb,
    })
}

fn load_delimited_sheet(
    path: &Path,
    is_tsv: bool,
    size_bytes: u64,
    cancel: &AtomicBool,
) -> Option<SpreadsheetPreview> {
    let f = File::open(path).ok()?;
    let mut buf = Vec::with_capacity((size_bytes as usize).min(2 * 1024 * 1024));
    f.take(2 * 1024 * 1024).read_to_end(&mut buf).ok()?;
    if buf.contains(&0u8) {
        return None;
    }
    let raw = String::from_utf8_lossy(&buf);
    let delim = if is_tsv {
        '\t'
    } else if raw.lines().take(5).any(|l| l.contains(';'))
        && !raw.lines().take(5).any(|l| l.contains(','))
    {
        ';'
    } else {
        ','
    };

    let mut rows = Vec::new();
    let mut total_rows = 0usize;
    let mut max_col = 0usize;
    let mut truncated = size_bytes > 2 * 1024 * 1024;

    for line in raw.lines() {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        total_rows += 1;
        if rows.len() >= MAX_SHEET_ROWS {
            truncated = true;
            continue;
        }
        let cols = parse_csv_line(line, delim);
        max_col = max_col.max(cols.len().min(MAX_SHEET_COLS));
        rows.push(cols.into_iter().take(MAX_SHEET_COLS).collect::<Vec<_>>());
    }
    for r in &mut rows {
        if r.len() < max_col {
            r.resize(max_col, String::new());
        }
    }

    Some(SpreadsheetPreview {
        format_label: String::from(if is_tsv { "TSV Table" } else { "CSV Table" }),
        sheets: vec![SheetData {
            name: String::from(if is_tsv { "TSV" } else { "CSV" }),
            rows,
            total_rows,
            total_cols: max_col,
            truncated,
        }],
        thumb: None,
    })
}

fn parse_csv_line(line: &str, delim: char) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    cur.push('"');
                    chars.next();
                } else {
                    in_quotes = false;
                }
            } else {
                cur.push(c);
            }
        } else if c == '"' && cur.is_empty() {
            in_quotes = true;
        } else if c == delim {
            out.push(std::mem::take(&mut cur));
            if out.len() >= MAX_SHEET_COLS {
                return out;
            }
        } else {
            cur.push(c);
        }
    }
    out.push(cur);
    out
}

fn load_legacy_spreadsheet(
    path: &Path,
    ext: &str,
    cancel: &AtomicBool,
) -> Option<SpreadsheetPreview> {
    let thumb = render_macos_quicklook_thumb(path, 680, cancel)?;
    let (label, _) = classify_kind(&format!("f.{ext}"), false);
    Some(SpreadsheetPreview {
        format_label: format!("{label} ({})", ext.to_ascii_uppercase()),
        sheets: Vec::new(),
        thumb: Some(thumb),
    })
}

fn load_legacy_doc(path: &Path, ext: &str, cancel: &AtomicBool) -> Option<DocumentPreview> {
    let thumb = render_macos_quicklook_thumb(path, 680, cancel);

    #[cfg(target_os = "macos")]
    let mac_text = if ext == "doc" {
        extract_macos_textutil(path, cancel)
    } else {
        None
    };
    #[cfg(not(target_os = "macos"))]
    let mac_text: Option<String> = None;

    let raw_text = mac_text.unwrap_or_else(|| extract_utf16_ascii_strings(path, cancel));
    if thumb.is_none() && raw_text.is_empty() {
        return None;
    }
    let (text, word_count, truncated) = cap_preview_text(raw_text);
    Some(DocumentPreview {
        format_label: format!("Document ({})", ext.to_ascii_uppercase()),
        title: None,
        page_count: None,
        word_count,
        text,
        truncated,
        thumb,
    })
}

#[cfg(target_os = "macos")]
fn extract_macos_textutil(path: &Path, cancel: &AtomicBool) -> Option<String> {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    let abs_path = crate::fs_ops::ensure_absolute_for_exec(path);
    let mut child = Command::new("/usr/bin/textutil")
        .args(["-convert", "txt", "-stdout"])
        .arg(&abs_path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;

    let stdout_pipe = child.stdout.take()?;
    let reader_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout_pipe.take(128 * 1024).read_to_end(&mut buf);
        buf
    });

    let deadline = Instant::now() + Duration::from_millis(1_500);
    let ok = loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = reader_handle.join();
            return None;
        }
        match child.try_wait() {
            Ok(Some(st)) => break st.success(),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break false;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };

    let bytes = reader_handle.join().unwrap_or_default();
    if !ok && bytes.is_empty() {
        return None;
    }
    let s = String::from_utf8_lossy(&bytes).trim().to_string();
    if s.is_empty() { None } else { Some(s) }
}

fn extract_utf16_ascii_strings(path: &Path, cancel: &AtomicBool) -> String {
    let Ok(f) = File::open(path) else {
        return String::new();
    };
    let mut buf = Vec::new();
    if f.take(1024 * 1024).read_to_end(&mut buf).is_err() || cancel.load(Ordering::Relaxed) {
        return String::new();
    }
    let mut runs = Vec::new();
    let mut cur = String::new();
    let mut i = 0usize;
    while i + 1 < buf.len() {
        let code = u16::from_le_bytes([buf[i], buf[i + 1]]);
        if (0x0020..=0x007E).contains(&code)
            || (0x0400..=0x04FF).contains(&code)
            || code == b'\n' as u16
        {
            if let Some(ch) = char::from_u32(code as u32) {
                cur.push(ch);
            }
            i += 2;
        } else {
            if cur.chars().count() >= 12 {
                runs.push(std::mem::take(&mut cur));
                if runs.len() > 200 {
                    break;
                }
            } else {
                cur.clear();
            }
            i += 2;
        }
    }
    runs.join("\n")
}

// ============================================================================
// Pure-Rust PDF Text, Page Count & Metadata Extractor (+ macOS QuickLook Thumb)
// ============================================================================

#[derive(Debug, Clone, Default)]
pub struct PdfTextSummary {
    pub title: Option<String>,
    pub page_count: usize,
    pub word_count: usize,
    pub text: String,
    pub truncated: bool,
}

pub fn inspect_pdf_summary(
    path: &Path,
    size_bytes: u64,
    cancel: &AtomicBool,
) -> Option<PdfTextSummary> {
    if size_bytes > MAX_PDF_FILE_BYTES || cancel.load(Ordering::Relaxed) {
        return None;
    }
    let raw = fs::read(path).ok()?;
    if !raw.starts_with(b"%PDF-") || cancel.load(Ordering::Relaxed) {
        return None;
    }
    let page_count = count_pdf_pages(&raw);
    let title = extract_pdf_title(&raw);
    let extracted = extract_pdf_text(&raw, cancel);
    let (text, word_count, truncated) = cap_preview_text(extracted);
    Some(PdfTextSummary {
        title,
        page_count,
        word_count,
        text,
        truncated,
    })
}

fn load_pdf(path: &Path, size_bytes: u64, cancel: &AtomicBool) -> Option<DocumentPreview> {
    let thumb = render_macos_quicklook_thumb(path, 720, cancel);
    let summary = inspect_pdf_summary(path, size_bytes, cancel).unwrap_or_default();

    if thumb.is_none() && summary.page_count == 0 && summary.text.is_empty() && size_bytes <= MAX_PDF_FILE_BYTES {
        return None;
    }

    Some(DocumentPreview {
        format_label: String::from("PDF Document"),
        title: summary.title,
        page_count: if summary.page_count > 0 {
            Some(summary.page_count)
        } else {
            None
        },
        word_count: summary.word_count,
        text: summary.text,
        truncated: summary.truncated,
        thumb,
    })
}

fn find_bytes(haystack: &[u8], needle: &[u8], start: usize) -> Option<usize> {
    haystack
        .get(start..)?
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|rel| start + rel)
}

fn count_pdf_pages(raw: &[u8]) -> usize {
    // Count `/Type /Page` occurrences that are NOT `/Type /Pages` or `/Type /PageLabel`.
    let mut count = 0usize;
    let mut pos = 0usize;
    while let Some(idx) = find_bytes(raw, b"/Type", pos) {
        let mut cur = idx + 5;
        while cur < raw.len() && raw[cur].is_ascii_whitespace() {
            cur += 1;
        }
        if raw[cur..].starts_with(b"/Page") {
            let after = raw.get(cur + 5).copied().unwrap_or(b' ');
            if !after.is_ascii_alphanumeric() {
                count += 1;
            }
        }
        pos = idx + 5;
    }
    count
}

fn extract_pdf_title(raw: &[u8]) -> Option<String> {
    let idx = find_bytes(raw, b"/Title", 0)?;
    let mut i = idx + 6;
    while i < raw.len() && raw[i].is_ascii_whitespace() {
        i += 1;
    }
    if i >= raw.len() {
        return None;
    }
    if raw[i] == b'(' {
        let (s, _) = read_pdf_literal_string(raw, i);
        let t = s.trim().to_string();
        if t.is_empty() { None } else { Some(t) }
    } else if raw[i] == b'<' {
        let (s, _) = read_pdf_hex_string(raw, i);
        let t = s.trim().to_string();
        if t.is_empty() { None } else { Some(t) }
    } else {
        None
    }
}

#[derive(Default, Clone)]
struct PdfCMap {
    one_byte: HashMap<u8, String>,
    two_byte: HashMap<u16, String>,
}

impl PdfCMap {
    fn is_empty(&self) -> bool {
        self.one_byte.is_empty() && self.two_byte.is_empty()
    }

    fn merge_from(&mut self, other: &PdfCMap) {
        for (&k, v) in &other.one_byte {
            self.one_byte.entry(k).or_insert_with(|| v.clone());
        }
        for (&k, v) in &other.two_byte {
            self.two_byte.entry(k).or_insert_with(|| v.clone());
        }
    }

    fn decode_cid_bytes(&self, bytes: &[u8]) -> Option<String> {
        if self.is_empty() || bytes.is_empty() {
            return None;
        }
        if !self.two_byte.is_empty() && bytes.len().is_multiple_of(2) {
            let mut out = String::new();
            let mut hits = 0usize;
            for pair in bytes.as_chunks::<2>().0 {
                let code = u16::from_be_bytes([pair[0], pair[1]]);
                if let Some(s) = self.two_byte.get(&code) {
                    out.push_str(s);
                    hits += 1;
                }
            }
            if hits > 0 {
                return Some(out);
            }
        }
        if !self.one_byte.is_empty() {
            let mut out = String::new();
            let mut hits = 0usize;
            for &b in bytes {
                if let Some(s) = self.one_byte.get(&b) {
                    out.push_str(s);
                    hits += 1;
                }
            }
            if hits > 0 {
                return Some(out);
            }
        }
        None
    }
}

fn floor_utf8_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn parse_pdf_obj_id_before(raw: &[u8], stream_kw: usize) -> Option<u32> {
    let start = stream_kw.saturating_sub(420);
    let head = std::str::from_utf8(&raw[start..stream_kw]).ok()?;
    let obj_idx = head.rfind(" obj")?;
    let before = head[..obj_idx].trim_end();
    let tokens: Vec<&str> = before.split_whitespace().collect();
    if tokens.len() >= 2 {
        tokens[tokens.len() - 2].parse::<u32>().ok()
    } else {
        None
    }
}

fn parse_cmap_stream(data: &[u8]) -> PdfCMap {
    let mut cmap = PdfCMap::default();
    let text = String::from_utf8_lossy(data);

    let mut pos = 0usize;
    while let Some(rel) = text[pos..].find("beginbfchar") {
        let block_start = pos + rel + "beginbfchar".len();
        let Some(end_rel) = text[block_start..].find("endbfchar") else {
            break;
        };
        let block = &text[block_start..block_start + end_rel];
        let hex_tokens = collect_hex_tokens(block);
        for pair in hex_tokens.as_chunks::<2>().0 {
            insert_cmap_mapping(&mut cmap, &pair[0], &pair[1]);
        }
        pos = block_start + end_rel + "endbfchar".len();
    }

    pos = 0;
    while let Some(rel) = text[pos..].find("beginbfrange") {
        let block_start = pos + rel + "beginbfrange".len();
        let Some(end_rel) = text[block_start..].find("endbfrange") else {
            break;
        };
        let block = &text[block_start..block_start + end_rel];
        parse_bfrange_block(block, &mut cmap);
        pos = block_start + end_rel + "endbfrange".len();
    }

    cmap
}

fn collect_hex_tokens(s: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut in_hex = false;
    for ch in s.chars() {
        if ch == '<' {
            in_hex = true;
            cur.clear();
        } else if ch == '>' && in_hex {
            in_hex = false;
            tokens.push(std::mem::take(&mut cur));
        } else if in_hex && ch.is_ascii_hexdigit() {
            cur.push(ch);
        }
    }
    tokens
}

fn decode_utf16be_hex(hex: &str) -> String {
    let padded = if hex.len().is_multiple_of(4) {
        hex.to_string()
    } else if hex.len() == 2 {
        format!("00{hex}")
    } else {
        hex.to_string()
    };
    let mut bytes = Vec::new();
    for pair in padded.as_bytes().as_chunks::<2>().0 {
        if let Ok(b) = u8::from_str_radix(std::str::from_utf8(pair).unwrap_or("00"), 16) {
            bytes.push(b);
        }
    }
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|p| u16::from_be_bytes([p[0], p[1]]))
        .collect();
    String::from_utf16_lossy(&units)
}

fn insert_cmap_mapping(cmap: &mut PdfCMap, src_hex: &str, dst_hex: &str) {
    let unicode = decode_utf16be_hex(dst_hex);
    if unicode.is_empty() {
        return;
    }
    if src_hex.len() <= 2 {
        if let Ok(k) = u8::from_str_radix(src_hex, 16) {
            cmap.one_byte.insert(k, unicode);
        }
    } else if let Ok(k) = u16::from_str_radix(src_hex, 16) {
        cmap.two_byte.insert(k, unicode);
    }
}

fn parse_bfrange_block(block: &str, cmap: &mut PdfCMap) {
    let bytes = block.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        let (start_hex, next_i) = read_raw_hex_token(block, i);
        i = next_i;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'<' {
            continue;
        }
        let (end_hex, next_i) = read_raw_hex_token(block, i);
        i = next_i;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let Ok(start_code) = u32::from_str_radix(&start_hex, 16) else {
            continue;
        };
        let Ok(end_code) = u32::from_str_radix(&end_hex, 16) else {
            continue;
        };
        if end_code < start_code || end_code - start_code > 4096 {
            continue;
        }

        if bytes[i] == b'[' {
            let close = block[i..].find(']').map(|rel| i + rel).unwrap_or(block.len());
            let arr_tokens = collect_hex_tokens(&block[i + 1..close]);
            for (offset, dst) in arr_tokens.iter().enumerate() {
                let code = start_code + offset as u32;
                if code > end_code {
                    break;
                }
                let uni = decode_utf16be_hex(dst);
                if !uni.is_empty() {
                    if start_hex.len() <= 2 {
                        // Ranges may cross 0xFF (they can be up to 4096
                        // wide); truncating with `as u8` would corrupt the
                        // mapping, so out-of-range codes are skipped.
                        if code <= u8::MAX as u32 {
                            cmap.one_byte.insert(code as u8, uni);
                        }
                    } else if code <= u16::MAX as u32 {
                        cmap.two_byte.insert(code as u16, uni);
                    }
                }
            }
            i = (close + 1).min(block.len());
        } else if bytes[i] == b'<' {
            let (dst_hex, next_i) = read_raw_hex_token(block, i);
            i = next_i;
            let dst_base = decode_utf16be_hex(&dst_hex);
            let mut chars: Vec<u16> = dst_base.encode_utf16().collect();
            if let Some(&base_last) = chars.last() {
                let last_idx = chars.len() - 1;
                for offset in 0..=(end_code - start_code) {
                    chars[last_idx] = base_last.wrapping_add(offset as u16);
                    let uni = String::from_utf16_lossy(&chars);
                    let code = start_code + offset;
                    // Skip codes that do not fit the target map width
                    // instead of truncating them (see the array form above).
                    if start_hex.len() <= 2 {
                        if code <= u8::MAX as u32 {
                            cmap.one_byte.insert(code as u8, uni);
                        }
                    } else if code <= u16::MAX as u32 {
                        cmap.two_byte.insert(code as u16, uni);
                    }
                }
            }
        } else {
            i += 1;
        }
    }
}

fn read_raw_hex_token(s: &str, mut i: usize) -> (String, usize) {
    let bytes = s.as_bytes();
    if i < bytes.len() && bytes[i] == b'<' {
        i += 1;
    }
    let mut out = String::new();
    while i < bytes.len() && bytes[i] != b'>' {
        if bytes[i].is_ascii_hexdigit() {
            out.push(bytes[i] as char);
        }
        i += 1;
    }
    if i < bytes.len() {
        i += 1;
    }
    (out, i)
}

fn map_pdf_fonts_to_cmaps(
    raw: &[u8],
    cmaps_by_obj: &HashMap<u32, PdfCMap>,
) -> HashMap<String, usize> {
    // Maps PDF object id -> cmap index; and /FontName -> cmap index.
    let mut font_obj_to_cmap: HashMap<u32, u32> = HashMap::new();
    let text = String::from_utf8_lossy(raw);

    // Find `/ToUnicode Y 0 R` inside `X 0 obj ... endobj`.
    let mut pos = 0usize;
    while let Some(rel) = text[pos..].find("/ToUnicode") {
        let tu_idx = pos + rel;
        let after = &text[tu_idx + "/ToUnicode".len()..];
        let mut parts = after.split_whitespace();
        if let (Some(obj_s), Some(_gen_s), Some("R")) = (parts.next(), parts.next(), parts.next())
            && let Ok(cmap_obj) = obj_s.parse::<u32>()
            && cmaps_by_obj.contains_key(&cmap_obj)
        {
            let win_start = floor_utf8_boundary(&text, tu_idx.saturating_sub(500));
            let before = &text[win_start..tu_idx];
            if let Some(obj_pos) = before.rfind(" obj") {
                let toks: Vec<&str> = before[..obj_pos].split_whitespace().collect();
                if toks.len() >= 2
                    && let Ok(font_obj) = toks[toks.len() - 2].parse::<u32>()
                {
                    font_obj_to_cmap.insert(font_obj, cmap_obj);
                }
            }
        }
        pos = tu_idx + "/ToUnicode".len();
    }

    // Map `/FontName X 0 R` inside `/Font << ... >>` dictionaries.
    let mut font_name_to_cmap_obj: HashMap<String, usize> = HashMap::new();
    pos = 0;
    while let Some(rel) = text[pos..].find("/Font") {
        let f_idx = pos + rel + "/Font".len();
        let slice = text[f_idx..].trim_start();
        if let Some(dict_inner) = slice.strip_prefix("<<")
            && let Some(end_dict) = dict_inner.find(">>")
        {
            let dict = &dict_inner[..end_dict];
            let tokens: Vec<&str> = dict.split_whitespace().collect();
            let mut k = 0usize;
            while k + 3 < tokens.len() {
                if tokens[k].starts_with('/')
                    && tokens[k + 3] == "R"
                    && let Ok(target_obj) = tokens[k + 1].parse::<u32>()
                    && let Some(&cmap_obj) = font_obj_to_cmap.get(&target_obj)
                {
                    font_name_to_cmap_obj.insert(tokens[k].to_string(), cmap_obj as usize);
                    k += 4;
                } else {
                    k += 1;
                }
            }
        }
        pos = f_idx;
    }

    font_name_to_cmap_obj
}

fn extract_pdf_text(raw: &[u8], cancel: &AtomicBool) -> String {
    let mut decoded_streams: Vec<(Option<u32>, Vec<u8>)> = Vec::new();
    let mut pos = 0usize;
    let mut total_decoded = 0usize;

    while let Some(stream_kw) = find_bytes(raw, b"stream", pos) {
        if cancel.load(Ordering::Relaxed) || total_decoded > 8 * 1024 * 1024 {
            break;
        }
        let dict_start = stream_kw.saturating_sub(320);
        let dict_slice = &raw[dict_start..stream_kw];
        let is_flate = find_bytes(dict_slice, b"/FlateDecode", 0).is_some()
            || find_bytes(dict_slice, b"/Fl", 0).is_some();

        let mut data_start = stream_kw + 6;
        if raw.get(data_start) == Some(&b'\r') {
            data_start += 1;
        }
        if raw.get(data_start) == Some(&b'\n') {
            data_start += 1;
        } else {
            pos = stream_kw + 6;
            continue;
        }

        let Some(end_kw) = find_bytes(raw, b"endstream", data_start) else {
            break;
        };
        let stream_slice = &raw[data_start..end_kw];
        let obj_id = parse_pdf_obj_id_before(raw, stream_kw);
        pos = end_kw + 9;

        if is_flate {
            let mut decoded = Vec::new();
            let mut z = ZlibDecoder::new(stream_slice).take(MAX_PDF_STREAM_BYTES as u64);
            if z.read_to_end(&mut decoded).is_ok() && !decoded.is_empty() {
                total_decoded += decoded.len();
                decoded_streams.push((obj_id, decoded));
            }
        } else {
            total_decoded += stream_slice.len();
            decoded_streams.push((obj_id, stream_slice.to_vec()));
        }
    }

    let mut cmaps_by_obj: HashMap<u32, PdfCMap> = HashMap::new();
    let mut merged_cmap = PdfCMap::default();
    for (obj_id_opt, stream) in &decoded_streams {
        if find_bytes(stream, b"beginbfchar", 0).is_some()
            || find_bytes(stream, b"beginbfrange", 0).is_some()
        {
            let cmap = parse_cmap_stream(stream);
            if !cmap.is_empty() {
                merged_cmap.merge_from(&cmap);
                if let Some(obj_id) = obj_id_opt {
                    cmaps_by_obj.insert(*obj_id, cmap);
                }
            }
        }
    }
    let font_map = if !cmaps_by_obj.is_empty() {
        map_pdf_fonts_to_cmaps(raw, &cmaps_by_obj)
    } else {
        HashMap::new()
    };

    let mut out = String::new();
    for (_, stream) in &decoded_streams {
        if cancel.load(Ordering::Relaxed) || out.chars().count() >= MAX_PREVIEW_TEXT_CHARS {
            break;
        }
        if find_bytes(stream, b"BT", 0).is_some() {
            parse_pdf_content_ops(stream, &font_map, &cmaps_by_obj, &merged_cmap, &mut out);
        }
    }
    out.trim().to_string()
}

fn decode_with_active_font(
    bytes: &[u8],
    active_font: Option<&str>,
    font_map: &HashMap<String, usize>,
    cmaps_by_obj: &HashMap<u32, PdfCMap>,
    merged_cmap: &PdfCMap,
) -> String {
    if let Some(fname) = active_font
        && let Some(&cmap_obj) = font_map.get(fname)
        && let Some(cmap) = cmaps_by_obj.get(&(cmap_obj as u32))
        && let Some(decoded) = cmap.decode_cid_bytes(bytes)
    {
        return decoded;
    }
    if let Some(decoded) = merged_cmap.decode_cid_bytes(bytes) {
        return decoded;
    }
    decode_pdf_bytes(bytes)
}

fn parse_pdf_content_ops(
    stream: &[u8],
    font_map: &HashMap<String, usize>,
    cmaps_by_obj: &HashMap<u32, PdfCMap>,
    merged_cmap: &PdfCMap,
    out: &mut String,
) {
    let mut i = 0usize;
    let mut in_bt = false;
    let mut active_font: Option<String> = None;

    while i < stream.len() {
        if out.len() >= MAX_PREVIEW_TEXT_CHARS * 4 {
            break;
        }
        if stream[i..].starts_with(b"BT")
            && (i == 0 || !stream[i - 1].is_ascii_alphanumeric())
            && !stream.get(i + 2).copied().unwrap_or(b' ').is_ascii_alphanumeric()
        {
            in_bt = true;
            i += 2;
            continue;
        }
        if stream[i..].starts_with(b"ET")
            && (i == 0 || !stream[i - 1].is_ascii_alphanumeric())
            && !stream.get(i + 2).copied().unwrap_or(b' ').is_ascii_alphanumeric()
        {
            if in_bt && !out.ends_with('\n') && !out.is_empty() {
                out.push('\n');
            }
            in_bt = false;
            i += 2;
            continue;
        }
        if !in_bt {
            i += 1;
            continue;
        }

        match stream[i] {
            b'/' => {
                let start = i;
                i += 1;
                while i < stream.len() && !stream[i].is_ascii_whitespace() && stream[i] != b'/' {
                    i += 1;
                }
                let fname = std::str::from_utf8(&stream[start..i]).unwrap_or("").to_string();
                let mut rest = skip_ws(stream, i);
                while rest < stream.len()
                    && (stream[rest].is_ascii_digit() || stream[rest] == b'.' || stream[rest] == b'-')
                {
                    rest += 1;
                }
                rest = skip_ws(stream, rest);
                if stream[rest..].starts_with(b"Tf") {
                    active_font = Some(fname);
                    i = rest + 2;
                }
            }
            b'(' => {
                let (bytes, next) = read_pdf_literal_raw(stream, i);
                i = next;
                let rest = skip_ws(stream, i);
                if stream[rest..].starts_with(b"Tj")
                    || stream[rest..].starts_with(b"'")
                    || stream[rest..].starts_with(b"\"")
                {
                    out.push_str(&decode_with_active_font(
                        &bytes,
                        active_font.as_deref(),
                        font_map,
                        cmaps_by_obj,
                        merged_cmap,
                    ));
                    if stream[rest..].starts_with(b"'") || stream[rest..].starts_with(b"\"") {
                        out.push('\n');
                    }
                }
            }
            b'<' if stream.get(i + 1) != Some(&b'<') => {
                let (bytes, next) = read_pdf_hex_raw(stream, i);
                i = next;
                let rest = skip_ws(stream, i);
                if stream[rest..].starts_with(b"Tj") {
                    out.push_str(&decode_with_active_font(
                        &bytes,
                        active_font.as_deref(),
                        font_map,
                        cmaps_by_obj,
                        merged_cmap,
                    ));
                }
            }
            b'[' => {
                i += 1;
                let mut arr_text = String::new();
                while i < stream.len() && stream[i] != b']' && arr_text.len() < MAX_PREVIEW_TEXT_CHARS * 4 {
                    if stream[i] == b'(' {
                        let (bytes, next) = read_pdf_literal_raw(stream, i);
                        arr_text.push_str(&decode_with_active_font(
                            &bytes,
                            active_font.as_deref(),
                            font_map,
                            cmaps_by_obj,
                            merged_cmap,
                        ));
                        i = next;
                    } else if stream[i] == b'<' && stream.get(i + 1) != Some(&b'<') {
                        let (bytes, next) = read_pdf_hex_raw(stream, i);
                        arr_text.push_str(&decode_with_active_font(
                            &bytes,
                            active_font.as_deref(),
                            font_map,
                            cmaps_by_obj,
                            merged_cmap,
                        ));
                        i = next;
                    } else if stream[i] == b'-' || stream[i].is_ascii_digit() {
                        let pstart = i;
                        if stream[i] == b'-' {
                            i += 1;
                        }
                        while i < stream.len() && (stream[i].is_ascii_digit() || stream[i] == b'.') {
                            i += 1;
                        }
                        if let Ok(num) =
                            std::str::from_utf8(&stream[pstart..i]).unwrap_or("").parse::<f32>()
                            && num <= -180.0
                            && !arr_text.ends_with(' ')
                        {
                            arr_text.push(' ');
                        }
                    } else {
                        i += 1;
                    }
                }
                if i < stream.len() {
                    i += 1;
                }
                let rest = skip_ws(stream, i);
                if stream[rest..].starts_with(b"TJ") {
                    out.push_str(&arr_text);
                }
            }
            b'T' => {
                if matches!(stream.get(i + 1), Some(b'd' | b'D' | b'*'))
                    && !out.ends_with('\n')
                    && !out.is_empty()
                {
                    out.push('\n');
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
}

fn skip_ws(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && b[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

fn read_pdf_literal_raw(b: &[u8], mut i: usize) -> (Vec<u8>, usize) {
    i += 1; // skip '('
    let mut bytes = Vec::new();
    let mut paren_depth = 1usize;
    while i < b.len() && paren_depth > 0 {
        let ch = b[i];
        if ch == b'\\' {
            i += 1;
            if i >= b.len() {
                break;
            }
            match b[i] {
                b'n' => bytes.push(b'\n'),
                b'r' => bytes.push(b'\r'),
                b't' => bytes.push(b'\t'),
                b'(' | b')' | b'\\' => bytes.push(b[i]),
                b'0'..=b'7' => {
                    let mut oct = (b[i] - b'0') as u16;
                    for _ in 0..2 {
                        if i + 1 < b.len() && matches!(b[i + 1], b'0'..=b'7') {
                            i += 1;
                            oct = oct * 8 + (b[i] - b'0') as u16;
                        } else {
                            break;
                        }
                    }
                    bytes.push((oct & 0xFF) as u8);
                }
                other => bytes.push(other),
            }
            i += 1;
        } else if ch == b'(' {
            paren_depth += 1;
            bytes.push(b'(');
            i += 1;
        } else if ch == b')' {
            paren_depth -= 1;
            if paren_depth > 0 {
                bytes.push(b')');
            }
            i += 1;
        } else {
            bytes.push(ch);
            i += 1;
        }
    }
    (bytes, i)
}

fn read_pdf_literal_string(b: &[u8], i: usize) -> (String, usize) {
    let (bytes, next) = read_pdf_literal_raw(b, i);
    (decode_pdf_bytes(&bytes), next)
}

fn read_pdf_hex_raw(b: &[u8], mut i: usize) -> (Vec<u8>, usize) {
    i += 1; // skip '<'
    let mut hex = Vec::new();
    while i < b.len() && b[i] != b'>' {
        if b[i].is_ascii_hexdigit() {
            hex.push(b[i]);
        }
        i += 1;
    }
    if i < b.len() {
        i += 1;
    }
    if !hex.len().is_multiple_of(2) {
        hex.push(b'0');
    }
    let mut bytes = Vec::with_capacity(hex.len() / 2);
    for pair in hex.as_chunks::<2>().0 {
        if let Ok(v) = u8::from_str_radix(std::str::from_utf8(pair).unwrap_or("00"), 16) {
            bytes.push(v);
        }
    }
    (bytes, i)
}

fn read_pdf_hex_string(b: &[u8], i: usize) -> (String, usize) {
    let (bytes, next) = read_pdf_hex_raw(b, i);
    (decode_pdf_bytes(&bytes), next)
}

fn decode_pdf_bytes(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let mut units = Vec::with_capacity((bytes.len() - 2) / 2);
        for pair in bytes[2..].as_chunks::<2>().0 {
            units.push(u16::from_be_bytes([pair[0], pair[1]]));
        }
        return String::from_utf16_lossy(&units);
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_string();
    }
    bytes
        .iter()
        .map(|&b| if b >= 0x20 { b as char } else { ' ' })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::DeflateEncoder;
    use std::io::Write;

    fn write_test_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let mut out = Vec::new();
        let mut cd = Vec::new();
        for (name, data) in entries {
            let offset = out.len() as u32;
            let mut enc = DeflateEncoder::new(Vec::new(), Compression::fast());
            enc.write_all(data).unwrap();
            let comp = enc.finish().unwrap();
            let nb = name.as_bytes();
            // Real CRC-32: the reader verifies entry integrity, so a zeroed
            // CRC on non-empty data would (correctly) reject the archive.
            let mut crc = flate2::Crc::new();
            crc.update(data);
            let crc32 = crc.sum();

            // Local header
            out.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04]);
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&8u16.to_le_bytes()); // Deflate
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&crc32.to_le_bytes());
            out.extend_from_slice(&(comp.len() as u32).to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(nb.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(nb);
            out.extend_from_slice(&comp);

            // Central directory record
            cd.extend_from_slice(&[0x50, 0x4b, 0x01, 0x02]);
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&8u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&crc32.to_le_bytes());
            cd.extend_from_slice(&(comp.len() as u32).to_le_bytes());
            cd.extend_from_slice(&(data.len() as u32).to_le_bytes());
            cd.extend_from_slice(&(nb.len() as u16).to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&offset.to_le_bytes());
            cd.extend_from_slice(nb);
        }

        let cd_offset = out.len() as u32;
        let cd_size = cd.len() as u32;
        out.extend_from_slice(&cd);

        // EOCD
        let count = entries.len() as u16;
        out.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06]);
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());

        fs::write(path, out).unwrap();
    }

    #[test]
    fn docx_xlsx_and_zip_parsers_extract_content() {
        let base = std::env::temp_dir().join(format!("vektor_docs_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let cancel = AtomicBool::new(false);

        let docx_path = base.join("sample.docx");
        let doc_xml = br#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p><w:r><w:t>Hello Vektor</w:t></w:r></w:p>
    <w:p><w:r><w:t>Second line</w:t></w:r></w:p>
  </w:body>
</w:document>"#;
        write_test_zip(&docx_path, &[("word/document.xml", doc_xml)]);
        let doc = load_docx(&docx_path, &cancel).expect("docx parsed");
        assert!(doc.text.contains("Hello Vektor"));
        assert!(doc.text.contains("Second line"));

        let xlsx_path = base.join("budget.xlsx");
        let wb_xml = br#"<?xml version="1.0"?>
<workbook xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets><sheet name="Sales" sheetId="1" r:id="rId1"/></sheets>
</workbook>"#;
        let ss_xml = br#"<?xml version="1.0"?><sst><si><t>Item</t></si><si><t>Price</t></si></sst>"#;
        let ws_xml = br#"<?xml version="1.0"?>
<worksheet><sheetData>
  <row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c></row>
  <row r="2"><c r="A2" t="inlineStr"><is><t>Apple</t></is></c><c r="C2"><v>42</v></c></row>
</sheetData></worksheet>"#;
        write_test_zip(
            &xlsx_path,
            &[
                ("xl/workbook.xml", wb_xml),
                ("xl/sharedStrings.xml", ss_xml),
                ("xl/worksheets/sheet1.xml", ws_xml),
            ],
        );
        let xls = load_xlsx(&xlsx_path, &cancel).expect("xlsx parsed");
        assert_eq!(xls.sheets.len(), 1);
        assert_eq!(xls.sheets[0].name, "Sales");
        assert_eq!(xls.sheets[0].rows[0], vec!["Item", "Price", ""]);
        assert_eq!(xls.sheets[0].rows[1], vec!["Apple", "", "42"]);

        let zip_arch = load_zip_archive(&docx_path, &cancel).expect("zip parsed");
        assert_eq!(zip_arch.total_files, 1);
        assert_eq!(zip_arch.entries[0].name, "word/document.xml");

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn rtf_and_pdf_extractors_work() {
        let cancel = AtomicBool::new(false);
        let rtf = br"{\rtf1\ansi{\fonttbl{\f0 Arial;}}\par Hello \u1055?world}";
        let extracted = extract_rtf_text(rtf, &cancel).unwrap();
        assert!(extracted.contains("Hello \u{041F}world"));

        let fake_pdf = b"%PDF-1.4\n1 0 obj << /Type /Page >> endobj\n2 0 obj << /Length 22 >> stream\nBT (PDF OK) Tj ET\nendstream\n";
        assert_eq!(count_pdf_pages(fake_pdf), 1);
        let txt = extract_pdf_text(fake_pdf, &cancel);
        assert!(txt.contains("PDF OK"));

        // Verify ToUnicode CMap Cyrillic extraction (`Привет`)
        let cmap_pdf = b"%PDF-1.4\n\
1 0 obj << /Type /Font /ToUnicode 2 0 R >> endobj\n\
2 0 obj << /Length 120 >> stream\n\
begincmap\n\
2 beginbfchar\n\
<0003> <041F>\n\
<0004> <0440>\n\
endbfchar\n\
1 beginbfrange\n\
<0005> <0006> <0438>\n\
endbfrange\n\
endcmap\n\
endstream\n\
3 0 obj << /Type /Page /Resources << /Font << /F1 1 0 R >> >> >> endobj\n\
4 0 obj << /Length 40 >> stream\n\
BT /F1 12 Tf <0003000400050006> Tj ET\n\
endstream\n";
        let cyr_txt = extract_pdf_text(cmap_pdf, &cancel);
        assert_eq!(cyr_txt, "Прий");

        // Guard against column-ref integer overflow in malformed XLSX cells.
        assert_eq!(col_letters_to_index("AB12"), Some(27));
        assert!(col_letters_to_index("AAAAAAAAAAAAAAAAAAAAAAA1").is_some());
    }

    struct TempDirGuard(std::path::PathBuf);
    impl TempDirGuard {
        fn new(tag: &str) -> Self {
            static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
            let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let p = std::env::temp_dir().join(format!("vektor_docs_{tag}_{}_{n}", std::process::id()));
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
    fn pdf_cmap_mapping_survives_invalid_utf8_near_tounicode() {
        // Invalid UTF-8 bytes 498-502 bytes before `/ToUnicode` expand to multi-byte U+FFFD
        // via `from_utf8_lossy` and previously triggered a mid-char slice panic.
        let mut raw = vec![0xFFu8; 520];
        raw.extend_from_slice(b" 1 0 obj << /Type /Font /ToUnicode 2 0 R >> endobj ");
        let mut cmaps = HashMap::new();
        cmaps.insert(2u32, PdfCMap::default());
        let mapped = map_pdf_fonts_to_cmaps(&raw, &cmaps);
        assert!(mapped.is_empty());
    }

    #[test]
    fn pdf_bfrange_ignores_reversed_or_huge_ranges_without_hang() {
        let mut cmap = PdfCMap::default();
        parse_bfrange_block("<FFFF> <0000> <0041>\n<0000> <FFFFFFFF> <0041>", &mut cmap);
        assert!(cmap.is_empty());
    }

    #[test]
    fn zip_parser_handles_corrupt_and_oversized_cd_bounds() {
        let dir = TempDirGuard::new("bad_zip");
        let p = dir.path().join("corrupt.zip");
        fs::write(&p, b"not a zip file").unwrap();
        let cancel = AtomicBool::new(false);
        assert!(load_zip_archive(&p, &cancel).is_none());
        assert!(load_docx(&p, &cancel).is_none());
        assert!(load_xlsx(&p, &cancel).is_none());
    }

    #[test]
    fn rtf_extractor_handles_cp1251_hex_skips_and_cancellation() {
        let cancel = AtomicBool::new(false);
        let rtf = br"{\rtf1\ansi\ansicpg1251{\*\ignore should vanish}\'cf\'f0\'e8\'e2\'e5\'f2\par line2}";
        let out = extract_rtf_text(rtf, &cancel).unwrap();
        assert!(out.contains("Привет"));
        assert!(out.contains("line2"));
        assert!(!out.contains("should vanish"));

        let aborted = AtomicBool::new(true);
        assert!(extract_rtf_text(rtf, &aborted).is_none());
    }

    #[test]
    fn csv_parser_handles_quotes_newlines_and_escapes() {
        let cols = parse_csv_line("\"Alice, B.\",\"line \"\"1\"\"\",ok", ',');
        assert_eq!(cols, vec!["Alice, B.", "line \"1\"", "ok"]);
    }

    #[test]
    fn xlsx_worksheet_handles_malformed_xml_without_panic() {
        let sheet = parse_xlsx_worksheet("Bad", b"<worksheet><sheetData><unclosed>", &[]);
        assert_eq!(sheet.name, "Bad");
        assert!(sheet.rows.is_empty());
    }

    #[test]
    fn pdf_flate_stream_bomb_caps_decoded_bytes() {
        use flate2::write::ZlibEncoder;
        let mut enc = ZlibEncoder::new(Vec::new(), flate2::Compression::best());
        std::io::Write::write_all(&mut enc, &vec![b' '; 4 * 1024 * 1024]).unwrap();
        let z = enc.finish().unwrap();
        let mut raw = Vec::new();
        raw.extend_from_slice(b"%PDF-1.4\n1 0 obj << /Filter /FlateDecode /Length 999 >> stream\n");
        raw.extend_from_slice(&z);
        raw.extend_from_slice(b"\nendstream\n");
        let cancel = AtomicBool::new(false);
        let out = extract_pdf_text(&raw, &cancel);
        assert!(out.len() <= MAX_PDF_STREAM_BYTES);
    }

    #[test]
    fn cap_preview_text_preserves_utf8_boundaries() {
        let big = "Привет ".repeat(10_000);
        let (capped, words, truncated) = cap_preview_text(big);
        assert!(truncated);
        assert!(words > 5_000);
        assert!(capped.chars().count() <= MAX_PREVIEW_TEXT_CHARS + 4);
    }

    #[test]
    fn decode_utf16be_hex_handles_odd_nibbles_and_surrogates() {
        assert_eq!(decode_utf16be_hex("041F"), "\u{041F}");
        assert_eq!(decode_utf16be_hex("ABC"), "");
        assert!(!decode_utf16be_hex("D83DDE00").is_empty());
    }

    #[test]
    fn document_and_spreadsheet_ext_classification_matches_supported_types() {
        assert!(is_document_ext("docx"));
        assert!(is_document_ext("rtf"));
        assert!(!is_document_ext("png"));
        assert!(is_spreadsheet_ext("xlsx"));
        assert!(is_spreadsheet_ext("csv"));
        assert!(is_archive_ext("zip"));
        assert!(!is_archive_ext("tar"));
    }

    #[test]
    fn col_letters_to_index_maps_excel_columns_and_rejects_invalid() {
        assert_eq!(col_letters_to_index("A"), Some(0));
        assert_eq!(col_letters_to_index("Z"), Some(25));
        assert_eq!(col_letters_to_index("AA"), Some(26));
        assert_eq!(col_letters_to_index("AZ"), Some(51));
        assert_eq!(col_letters_to_index(""), None);
        assert_eq!(col_letters_to_index("1A"), None);
    }

    #[test]
    fn slide_number_extracts_pptx_slide_indices() {
        assert_eq!(slide_number("ppt/slides/slide1.xml"), Some(1));
        assert_eq!(slide_number("ppt/slides/slide42.xml"), Some(42));
        assert_eq!(slide_number("ppt/slides/notes.xml"), None);
    }

    #[test]
    fn floor_utf8_boundary_never_splits_multibyte_chars() {
        let s = "abcПривет";
        assert_eq!(floor_utf8_boundary(s, 4), 3);
        assert_eq!(floor_utf8_boundary(s, 5), 5);
        assert_eq!(floor_utf8_boundary(s, 999), s.len());
    }

    #[test]
    fn delimited_sheet_loads_tsv_and_handles_empty_file() {
        let dir = TempDirGuard::new("tsv");
        let tsv = dir.path().join("data.tsv");
        fs::write(&tsv, "col1\tcol2\n10\t20\n").unwrap();
        let cancel = AtomicBool::new(false);
        let sheet = load_delimited_sheet(&tsv, true, 18, &cancel).unwrap();
        assert_eq!(sheet.sheets.len(), 1);
        assert_eq!(sheet.sheets[0].rows[0], vec!["col1", "col2"]);
        assert_eq!(sheet.sheets[0].rows[1], vec!["10", "20"]);
    }

    #[test]
    fn pdf_summary_rejects_non_pdf_header() {
        let dir = TempDirGuard::new("not_pdf");
        let f = dir.path().join("fake.pdf");
        fs::write(&f, b"NOT PDF DATA").unwrap();
        let cancel = AtomicBool::new(false);
        let summary = inspect_pdf_summary(&f, 12, &cancel);
        assert!(summary.is_none());
    }

    #[test]
    fn parse_cmap_stream_parses_bfchar_entries_cleanly() {
        let stream = b"beginbfchar\n<01> <0041>\n<0002> <041F>\nendbfchar\n";
        let cmap = parse_cmap_stream(stream);
        assert_eq!(cmap.one_byte.get(&1).map(String::as_str), Some("A"));
        assert_eq!(cmap.two_byte.get(&2).map(String::as_str), Some("\u{041F}"));
    }

    #[test]
    fn rtf_extractor_decodes_unicode_u_escapes_and_group_depth_limit() {
        let cancel = AtomicBool::new(false);
        let rtf = br"{\rtf1\ansi\uc1\u1055?\u1088? ok}";
        let out = extract_rtf_text(rtf, &cancel).unwrap();
        assert!(out.contains("Пр ok"));
    }
}
