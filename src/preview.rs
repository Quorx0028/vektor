use crate::docs::{
    self, ArchivePreview, DecodedThumb, DocumentPreview, RichDocOutcome, SpreadsheetPreview,
};
use crate::fs_ops::{self, classify_kind, system_time_to_secs};
use crate::media::{self, MediaController};
use crate::pdf::{self, PdfBookController, PdfBookData};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

static ACTIVE_PREVIEW_LOADERS: AtomicUsize = AtomicUsize::new(0);

struct PreviewSlotGuard;
impl Drop for PreviewSlotGuard {
    fn drop(&mut self) {
        ACTIVE_PREVIEW_LOADERS.fetch_sub(1, Ordering::AcqRel);
    }
}

const MAX_TEXT_PREVIEW_BYTES: usize = 64 * 1024;
const MAX_HEX_PREVIEW_BYTES: usize = 16 * 1024;
const MAX_IMAGE_FILE_BYTES: u64 = 40 * 1024 * 1024;
const MAX_PREVIEW_DIM: u32 = 900;

#[derive(Debug, Clone)]
pub struct PreviewMeta {
    pub path: PathBuf,
    pub size_bytes: u64,
    pub modified_secs: i64,
    pub kind_label: String,
    pub extension: String,
}

#[derive(Debug, Clone)]
pub struct DirectoryEntry {
    pub name: String,
    pub is_dir: bool,
    pub size_bytes: u64,
    pub modified_secs: i64,
}

#[derive(Debug, Clone)]
pub enum PreviewData {
    Image {
        width: u32,
        height: u32,
        orig_width: u32,
        orig_height: u32,
        rgba: Vec<u8>,
    },
    Text {
        text: String,
        truncated: bool,
        total_bytes: u64,
        encoding: &'static str,
        line_count: usize,
    },
    Document(DocumentPreview),
    Pdf(PdfBookData),
    Spreadsheet(SpreadsheetPreview),
    Archive(ArchivePreview),
    Audio {
        kind_label: String,
    },
    Video {
        kind_label: String,
        poster: Option<DecodedThumb>,
    },
    Directory {
        direct_items: usize,
        size_bytes: u64,
        capped: bool,
        entries: Vec<DirectoryEntry>,
    },
    Binary {
        size_bytes: u64,
        kind_label: String,
        head_bytes: Vec<u8>,
    },
    Error(String),
}

#[derive(Debug, Clone)]
pub struct PreviewOutcome {
    pub meta: PreviewMeta,
    pub data: PreviewData,
}

pub struct PendingPreview {
    pub generation: u64,
    pub path: PathBuf,
    pub cancel: Arc<AtomicBool>,
    pub done: Arc<AtomicBool>,
    pub result: Arc<Mutex<Option<PreviewOutcome>>>,
}

pub struct PreviewManager {
    pub open: bool,
    generation: u64,
    pub target_path: Option<PathBuf>,
    pub loaded_path: Option<PathBuf>,
    pub meta: Option<PreviewMeta>,
    pub data: Option<PreviewData>,
    pub texture: Option<egui::TextureHandle>,
    pub media_texture: Option<egui::TextureHandle>,
    pub media: MediaController,
    pub pdf: PdfBookController,
    pub active_sheet: usize,
    pub md_raw_mode: bool,
    pub find_query: String,
    pub find_match_idx: usize,
    pub find_scroll_request: bool,
    pending: Option<PendingPreview>,
}

impl Default for PreviewManager {
    fn default() -> Self {
        Self::new()
    }
}

impl PreviewManager {
    pub fn new() -> Self {
        Self {
            open: false,
            generation: 0,
            target_path: None,
            loaded_path: None,
            meta: None,
            data: None,
            texture: None,
            media_texture: None,
            media: MediaController::new(),
            pdf: PdfBookController::new(),
            active_sheet: 0,
            md_raw_mode: false,
            find_query: String::new(),
            find_match_idx: 0,
            find_scroll_request: false,
            pending: None,
        }
    }

    pub fn clear_content(&mut self) {
        self.media.stop();
        self.pdf.stop();
        self.target_path = None;
        self.loaded_path = None;
        self.meta = None;
        self.data = None;
        self.texture = None;
        self.media_texture = None;
        self.active_sheet = 0;
        self.md_raw_mode = false;
        self.find_query.clear();
        self.find_match_idx = 0;
        self.find_scroll_request = false;
    }

    pub fn close(&mut self) {
        self.open = false;
        if let Some(ref p) = self.pending {
            p.cancel.store(true, Ordering::Relaxed);
        }
        self.pending = None;
        self.clear_content();
    }

    pub fn request_for(&mut self, path: PathBuf) {
        if self.target_path.as_ref() == Some(&path) && (self.pending.is_some() || self.loaded_path.as_ref() == Some(&path)) {
            return;
        }
        if let Some(ref p) = self.pending {
            p.cancel.store(true, Ordering::Relaxed);
        }
        self.media.stop();
        self.pdf.stop();
        self.media_texture = None;
        self.active_sheet = 0;
        self.find_match_idx = 0;
        self.find_scroll_request = false;

        self.generation += 1;
        let generation = self.generation;
        self.target_path = Some(path.clone());

        let cancel = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicBool::new(false));
        let result = Arc::new(Mutex::new(None));

        let path_c = path.clone();
        let cancel_c = Arc::clone(&cancel);
        let done_c = Arc::clone(&done);
        let res_c = Arc::clone(&result);

        std::thread::spawn(move || {
            loop {
                if cancel_c.load(Ordering::Relaxed) {
                    done_c.store(true, Ordering::Release);
                    return;
                }
                let cur = ACTIVE_PREVIEW_LOADERS.load(Ordering::Acquire);
                if cur < 4 {
                    if ACTIVE_PREVIEW_LOADERS
                        .compare_exchange(cur, cur + 1, Ordering::AcqRel, Ordering::Acquire)
                        .is_ok()
                    {
                        break;
                    }
                } else {
                    std::thread::sleep(std::time::Duration::from_millis(12));
                }
            }
            let _slot = PreviewSlotGuard;
            // Catch panics from the preview decoder (image/PDF/docs on exotic
            // inputs) so `done` is always set. An unwrapped panic would leave the
            // preview pending forever and drive a 60fps repaint loop; on panic we
            // leave the result empty and poll() still clears the pending entry, so
            // the panel degrades gracefully instead of hanging.
            let loaded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                load_preview(&path_c, &cancel_c)
            }));
            if !cancel_c.load(Ordering::Relaxed)
                && let Ok(mut guard) = res_c.lock()
                && let Ok(outcome) = loaded
            {
                *guard = Some(outcome);
            }
            done_c.store(true, Ordering::Release);
        });

        self.pending = Some(PendingPreview {
            generation,
            path,
            cancel,
            done,
            result,
        });
    }

    pub fn is_loading(&self) -> bool {
        self.pending.is_some()
    }

    /// Polls background preview decoding + live media playback frames.
    /// Returns `true` if continuous repaints are needed (loading or playing media).
    pub fn poll(&mut self, ctx: &egui::Context) -> bool {
        let mut needs_repaint = false;

        if let Some(ref p) = self.pending {
            if !p.done.load(Ordering::Acquire) {
                needs_repaint = true;
            } else if let Some(pending) = self.pending.take()
                && pending.generation == self.generation
                && !pending.cancel.load(Ordering::Relaxed)
                && let Ok(mut guard) = pending.result.lock()
                && let Some(outcome) = guard.take()
            {
                self.texture = None;
                self.media_texture = None;
                self.media.stop();
                self.pdf.stop();
                self.active_sheet = 0;

                match &outcome.data {
                    PreviewData::Image {
                        width,
                        height,
                        rgba,
                        ..
                    } => {
                        if let Some(color_img) = rgba_to_color_image(*width, *height, rgba) {
                            self.texture = Some(ctx.load_texture(
                                format!("preview_{}", pending.generation),
                                color_img,
                                egui::TextureOptions::LINEAR,
                            ));
                        }
                    }
                    PreviewData::Document(doc) => {
                        if let Some(ref thumb) = doc.thumb {
                            self.texture = upload_thumb(ctx, pending.generation, thumb);
                        }
                    }
                    PreviewData::Pdf(book) => {
                        self.pdf.open(&pending.path, book);
                    }
                    PreviewData::Spreadsheet(sheet) => {
                        if let Some(ref thumb) = sheet.thumb {
                            self.texture = upload_thumb(ctx, pending.generation, thumb);
                        }
                    }
                    PreviewData::Audio { .. } => {
                        self.media.open_paused(&pending.path, false);
                    }
                    PreviewData::Video { poster, .. } => {
                        if let Some(thumb) = poster {
                            self.texture = upload_thumb(ctx, pending.generation, thumb);
                        }
                        self.media.open_paused(&pending.path, true);
                    }
                    _ => {}
                }

                self.loaded_path = Some(pending.path);
                self.meta = Some(outcome.meta);
                self.data = Some(outcome.data);
            }
        }

        if self.open && self.media.loaded_path().is_some() {
            let (media_active, frame_opt) = self.media.poll();
            if let Some(frame) = frame_opt
                && let Some(img) = rgba_to_color_image(frame.width, frame.height, &frame.rgba)
            {
                if let Some(ref mut tex) = self.media_texture {
                    tex.set(img, egui::TextureOptions::LINEAR);
                } else {
                    self.media_texture =
                        Some(ctx.load_texture("media_frame", img, egui::TextureOptions::LINEAR));
                }
            }
            if media_active {
                needs_repaint = true;
            }
        }

        if self.open && self.pdf.poll(ctx) {
            needs_repaint = true;
        }

        needs_repaint
    }
}

pub(crate) fn rgba_to_color_image(
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Option<egui::ColorImage> {
    let w = usize::try_from(width).ok()?;
    let h = usize::try_from(height).ok()?;
    let expected = w.checked_mul(h)?.checked_mul(4)?;
    if w == 0 || h == 0 || rgba.len() != expected {
        return None;
    }
    Some(egui::ColorImage::from_rgba_unmultiplied([w, h], rgba))
}

fn upload_thumb(
    ctx: &egui::Context,
    gen_id: u64,
    thumb: &DecodedThumb,
) -> Option<egui::TextureHandle> {
    let color_img = rgba_to_color_image(thumb.width, thumb.height, &thumb.rgba)?;
    Some(ctx.load_texture(
        format!("preview_thumb_{gen_id}"),
        color_img,
        egui::TextureOptions::LINEAR,
    ))
}

pub fn load_preview(path: &Path, cancel: &AtomicBool) -> PreviewOutcome {
    let fallback_name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let (fallback_kind, fallback_ext) = classify_kind(&fallback_name, false);
    let mut meta = PreviewMeta {
        path: path.to_path_buf(),
        size_bytes: 0,
        modified_secs: 0,
        kind_label: fallback_kind,
        extension: fallback_ext,
    };

    if cancel.load(Ordering::Relaxed) {
        return PreviewOutcome {
            meta,
            data: PreviewData::Error(String::from("Cancelled")),
        };
    }

    let fs_meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) => {
            return PreviewOutcome {
                meta,
                data: PreviewData::Error(format!("Cannot read metadata: {e}")),
            };
        }
    };

    let real_meta = if fs_meta.file_type().is_symlink() {
        fs::metadata(path).unwrap_or(fs_meta)
    } else {
        fs_meta
    };

    let is_dir = real_meta.is_dir();
    let (kind_label, ext) = classify_kind(&fallback_name, is_dir);
    let size_bytes = if is_dir { 0 } else { real_meta.len() };
    meta.size_bytes = size_bytes;
    meta.modified_secs = system_time_to_secs(real_meta.modified().ok());
    meta.kind_label = kind_label.clone();
    meta.extension = ext.clone();

    if is_dir {
        let dir_data = preview_directory(path, cancel);
        if let PreviewData::Directory {
            size_bytes: scanned_bytes,
            ..
        } = dir_data
        {
            meta.size_bytes = scanned_bytes;
        }
        return PreviewOutcome {
            meta,
            data: dir_data,
        };
    }

    if !real_meta.is_file() {
        return PreviewOutcome {
            meta,
            data: PreviewData::Binary {
                size_bytes,
                kind_label: String::from("Special File"),
                head_bytes: Vec::new(),
            },
        };
    }

    if is_supported_image_ext(&ext) {
        if size_bytes > MAX_IMAGE_FILE_BYTES {
            return PreviewOutcome {
                meta,
                data: PreviewData::Binary {
                    size_bytes,
                    kind_label,
                    head_bytes: Vec::new(),
                },
            };
        }
        if let Some(img_data) = try_decode_image(path, cancel) {
            return PreviewOutcome {
                meta,
                data: img_data,
            };
        }
    }

    if media::is_audio_ext(&ext) {
        return PreviewOutcome {
            meta,
            data: PreviewData::Audio { kind_label },
        };
    }

    if media::is_video_ext(&ext) {
        let poster = docs::render_macos_quicklook_thumb(path, 720, cancel);
        return PreviewOutcome {
            meta,
            data: PreviewData::Video { kind_label, poster },
        };
    }

    if ext == "pdf"
        && let Some(book) = pdf::load_pdf_book(path, size_bytes, cancel)
    {
        return PreviewOutcome {
            meta,
            data: PreviewData::Pdf(book),
        };
    }

    if (docs::is_document_ext(&ext) || docs::is_spreadsheet_ext(&ext) || docs::is_archive_ext(&ext))
        && let Some(rich) = docs::load_rich_preview(path, &ext, size_bytes, cancel)
    {
        let data = match rich {
            RichDocOutcome::Document(doc) => PreviewData::Document(doc),
            RichDocOutcome::Spreadsheet(sheet) => PreviewData::Spreadsheet(sheet),
            RichDocOutcome::Archive(arch) => PreviewData::Archive(arch),
        };
        return PreviewOutcome { meta, data };
    }

    if is_likely_text_ext(&ext, &fallback_name) || size_bytes <= MAX_TEXT_PREVIEW_BYTES as u64 {
        match read_text_head(path, size_bytes, cancel) {
            Ok(Some(text_data)) => {
                return PreviewOutcome {
                    meta,
                    data: text_data,
                };
            }
            Ok(None) => {}
            Err(e) => {
                return PreviewOutcome {
                    meta,
                    data: PreviewData::Error(e),
                };
            }
        }
    }

    let _ = fs_ops::is_hidden_meta(&fallback_name, Some(&real_meta));
    let head_bytes = read_binary_head(path, size_bytes, cancel);
    PreviewOutcome {
        meta,
        data: PreviewData::Binary {
            size_bytes,
            kind_label,
            head_bytes,
        },
    }
}

fn preview_directory(path: &Path, cancel: &AtomicBool) -> PreviewData {
    let mut direct_items = 0usize;
    let mut stack = Vec::new();
    let mut entries: Vec<DirectoryEntry> = Vec::new();
    const MAX_LISTED: usize = 300;

    if let Ok(rd) = fs::read_dir(path) {
        for entry in rd.flatten() {
            direct_items += 1;
            let p = entry.path();
            stack.push(p);
            if entries.len() < MAX_LISTED {
                let name = entry.file_name().to_string_lossy().to_string();
                let m = entry.metadata();
                if let Ok(m) = m {
                    entries.push(DirectoryEntry {
                        name,
                        is_dir: m.is_dir(),
                        size_bytes: m.len(),
                        modified_secs: system_time_to_secs(m.modified().ok()),
                    });
                } else {
                    entries.push(DirectoryEntry {
                        name,
                        is_dir: false,
                        size_bytes: 0,
                        modified_secs: 0,
                    });
                }
            }
        }
    }

    let mut visited = 0usize;
    let mut size_bytes = 0u64;
    let mut capped = false;
    const MAX_SCAN: usize = 20_000;

    while let Some(p) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            return PreviewData::Error(String::from("Cancelled"));
        }
        visited += 1;
        if visited > MAX_SCAN {
            capped = true;
            break;
        }
        let Ok(m) = fs::symlink_metadata(&p) else {
            continue;
        };
        if !m.file_type().is_symlink() && m.is_dir() {
            if let Ok(rd) = fs::read_dir(&p) {
                for e in rd.flatten() {
                    stack.push(e.path());
                }
            }
        } else {
            size_bytes = size_bytes.saturating_add(m.len());
        }
    }

    PreviewData::Directory {
        direct_items,
        size_bytes,
        capped,
        entries,
    }
}

fn try_decode_image(path: &Path, cancel: &AtomicBool) -> Option<PreviewData> {
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    let mut reader = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let decoded = reader.decode().ok()?;
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    let orig_width = decoded.width();
    let orig_height = decoded.height();
    let resized = if orig_width > MAX_PREVIEW_DIM || orig_height > MAX_PREVIEW_DIM {
        decoded.resize(
            MAX_PREVIEW_DIM,
            MAX_PREVIEW_DIM,
            image::imageops::FilterType::Triangle,
        )
    } else {
        decoded
    };
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    let rgba_img = resized.to_rgba8();
    let (width, height) = rgba_img.dimensions();
    Some(PreviewData::Image {
        width,
        height,
        orig_width,
        orig_height,
        rgba: rgba_img.into_raw(),
    })
}

fn read_binary_head(path: &Path, total_bytes: u64, cancel: &AtomicBool) -> Vec<u8> {
    if total_bytes == 0 || cancel.load(Ordering::Relaxed) {
        return Vec::new();
    }
    let Ok(f) = crate::fs_ops::open_regular_file_no_block(path, true) else {
        return Vec::new();
    };
    let cap = (total_bytes as usize).min(MAX_HEX_PREVIEW_BYTES);
    let mut buf = Vec::with_capacity(cap);
    if f.take(MAX_HEX_PREVIEW_BYTES as u64).read_to_end(&mut buf).is_err() {
        return Vec::new();
    }
    if cancel.load(Ordering::Relaxed) {
        return Vec::new();
    }
    buf
}

fn read_text_head(
    path: &Path,
    total_bytes: u64,
    cancel: &AtomicBool,
) -> Result<Option<PreviewData>, String> {
    let f = crate::fs_ops::open_regular_file_no_block(path, true)
        .map_err(|e| format!("Cannot open {}: {e}", path.display()))?;
    let mut buf = Vec::with_capacity((total_bytes as usize).min(MAX_TEXT_PREVIEW_BYTES));
    let mut limited = f.take(MAX_TEXT_PREVIEW_BYTES as u64);
    limited
        .read_to_end(&mut buf)
        .map_err(|e| format!("Read error: {e}"))?;

    if cancel.load(Ordering::Relaxed) {
        return Err(String::from("Cancelled"));
    }

    // Reject binary blobs containing NUL bytes via SIMD assembly scan.
    if crate::asm::has_nul(&buf) {
        return Ok(None);
    }

    let truncated = total_bytes > MAX_TEXT_PREVIEW_BYTES as u64;
    let (has_bom, slice) = if buf.starts_with(&[0xEF, 0xBB, 0xBF]) {
        (true, &buf[3..])
    } else {
        (false, buf.as_slice())
    };
    let (encoding, text) = match std::str::from_utf8(slice) {
        Ok(s) => (
            if has_bom { "UTF-8 BOM" } else { "UTF-8" },
            s.to_string(),
        ),
        Err(err) => {
            // If truncated right in the middle of a trailing multi-byte UTF-8 sequence, don't flag as lossy.
            let valid_up_to = err.valid_up_to();
            if truncated && slice.len().saturating_sub(valid_up_to) < 4 {
                let s = std::str::from_utf8(&slice[..valid_up_to]).unwrap_or("");
                (
                    if has_bom { "UTF-8 BOM" } else { "UTF-8" },
                    s.to_string(),
                )
            } else {
                ("UTF-8 (lossy)", String::from_utf8_lossy(slice).into_owned())
            }
        }
    };
    let line_count = if text.is_empty() { 0 } else { text.lines().count() };
    Ok(Some(PreviewData::Text {
        text,
        truncated,
        total_bytes,
        encoding,
        line_count,
    }))
}

fn is_supported_image_ext(ext: &str) -> bool {
    matches!(ext, "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico")
}

fn is_likely_text_ext(ext: &str, name: &str) -> bool {
    if name.starts_with('.') && ext.is_empty() {
        return true;
    }
    let lower_name = name.to_ascii_lowercase();
    if matches!(
        lower_name.as_str(),
        "dockerfile" | "makefile" | "cargo.lock" | "cargo.toml"
    ) {
        return true;
    }
    matches!(
        ext,
        "txt" | "md" | "markdown" | "log" | "json" | "toml" | "yaml" | "yml" | "xml" | "csv"
            | "ini" | "conf" | "cfg" | "env" | "rs" | "c" | "cpp" | "h" | "hpp" | "s" | "asm"
            | "py" | "js" | "ts" | "tsx" | "jsx" | "go" | "java" | "kt" | "swift" | "sh" | "zsh"
            | "bash" | "html" | "css" | "scss" | "sql" | "lock" | "gitignore" | "reg"
            | "desktop" | "cs" | "svg" | "plist"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_preview_caps_at_64kb_and_rejects_binary_nul() {
        let base = std::env::temp_dir().join(format!("vektor_prev_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        let big_log = base.join("huge.log");
        fs::write(&big_log, vec![b'A'; 100 * 1024]).unwrap();
        let cancel = AtomicBool::new(false);
        match load_preview(&big_log, &cancel).data {
            PreviewData::Text {
                text,
                truncated,
                total_bytes,
                encoding,
                line_count,
            } => {
                assert!(truncated);
                assert_eq!(total_bytes, 100 * 1024);
                assert_eq!(text.len(), MAX_TEXT_PREVIEW_BYTES);
                assert_eq!(encoding, "UTF-8");
                assert_eq!(line_count, 1);
            }
            other => panic!("Expected Text preview, got {:?}", other),
        }

        let bin_file = base.join("data.bin");
        fs::write(&bin_file, b"\x7fELF\x00\x01\x02\x03").unwrap();
        let bin_outcome = load_preview(&bin_file, &cancel);
        assert_eq!(bin_outcome.meta.extension, "bin");
        assert_eq!(bin_outcome.meta.size_bytes, 8);
        match bin_outcome.data {
            PreviewData::Binary {
                size_bytes,
                head_bytes,
                ..
            } => {
                assert_eq!(size_bytes, 8);
                assert_eq!(head_bytes, b"\x7fELF\x00\x01\x02\x03");
            }
            other => panic!("Expected Binary preview, got {:?}", other),
        }

        let bom_txt = base.join("notes.txt");
        let mut raw = vec![0xEF, 0xBB, 0xBF];
        raw.extend_from_slice("first line\nsecond line\n".as_bytes());
        fs::write(&bom_txt, &raw).unwrap();
        let bom_outcome = load_preview(&bom_txt, &cancel);
        assert_eq!(bom_outcome.meta.kind_label, "Text");
        assert_eq!(bom_outcome.meta.extension, "txt");
        match bom_outcome.data {
            PreviewData::Text {
                text,
                truncated,
                encoding,
                line_count,
                ..
            } => {
                assert!(!truncated);
                assert_eq!(encoding, "UTF-8 BOM");
                assert_eq!(line_count, 2);
                assert_eq!(text, "first line\nsecond line\n");
            }
            other => panic!("Expected Text preview for BOM file, got {:?}", other),
        }

        let _ = fs::remove_dir_all(&base);
    }

    struct TempDirGuard(PathBuf);
    impl TempDirGuard {
        fn new(tag: &str) -> Self {
            static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
            let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let p = std::env::temp_dir().join(format!("vektor_prev_{tag}_{}_{n}", std::process::id()));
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
    fn preview_handles_missing_and_empty_files_safely() {
        let dir = TempDirGuard::new("missing_empty");
        let cancel = AtomicBool::new(false);
        assert!(matches!(
            load_preview(&dir.path().join("nope.txt"), &cancel).data,
            PreviewData::Error(_)
        ));
        let empty = dir.path().join("empty.bin");
        fs::write(&empty, []).unwrap();
        match load_preview(&empty, &cancel).data {
            PreviewData::Text { text, line_count, .. } => {
                assert!(text.is_empty());
                assert_eq!(line_count, 0);
            }
            other => panic!("Expected empty Text preview, got {other:?}"),
        }
    }

    #[test]
    fn preview_utf8_truncation_mid_multibyte_stays_valid_utf8() {
        let dir = TempDirGuard::new("utf8_trunc");
        let f = dir.path().join("ru.txt");
        let mut raw = vec![b'a'; MAX_TEXT_PREVIEW_BYTES - 1];
        // Straddle a 2-byte Cyrillic character across the 64KB boundary
        raw.extend_from_slice("Привет мир".as_bytes());
        fs::write(&f, &raw).unwrap();
        let cancel = AtomicBool::new(false);
        match load_preview(&f, &cancel).data {
            PreviewData::Text {
                text,
                truncated,
                encoding,
                ..
            } => {
                assert!(truncated);
                assert_eq!(encoding, "UTF-8");
                assert_eq!(text.len(), MAX_TEXT_PREVIEW_BYTES - 1);
            }
            other => panic!("Expected truncated Text preview, got {other:?}"),
        }
    }

    #[test]
    fn preview_recognizes_markdown_and_code_extensions() {
        assert!(is_likely_text_ext("markdown", "notes.markdown"));
        assert!(is_likely_text_ext("rs", "lib.rs"));
        assert!(is_likely_text_ext("", "Dockerfile"));
        assert!(!is_likely_text_ext("exe", "prog.exe"));
    }

    #[test]
    fn rgba_to_color_image_validates_dimensions_and_overflow() {
        assert!(rgba_to_color_image(0, 4, &[]).is_none());
        assert!(rgba_to_color_image(4, 0, &[]).is_none());
        assert!(rgba_to_color_image(u32::MAX, u32::MAX, &[]).is_none());
        assert!(rgba_to_color_image(2, 2, &[0u8; 15]).is_none());

        let img = rgba_to_color_image(2, 1, &[255, 0, 0, 255, 0, 255, 0, 255]).unwrap();
        assert_eq!([img.width(), img.height()], [2, 1]);
    }

    #[test]
    fn preview_utf8_bom_and_line_count_are_handled() {
        let dir = TempDirGuard::new("bom");
        let f = dir.path().join("bom.txt");
        let mut raw = vec![0xEF, 0xBB, 0xBF];
        raw.extend_from_slice(b"line1\nline2\n");
        fs::write(&f, &raw).unwrap();
        let cancel = AtomicBool::new(false);
        match load_preview(&f, &cancel).data {
            PreviewData::Text {
                text,
                truncated,
                encoding,
                line_count,
                ..
            } => {
                assert!(!truncated);
                assert_eq!(encoding, "UTF-8 BOM");
                assert_eq!(text, "line1\nline2\n");
                assert_eq!(line_count, 2);
            }
            other => panic!("Expected Text preview, got {other:?}"),
        }
    }

    #[test]
    fn preview_lossy_utf8_for_text_ext_and_binary_for_nul() {
        let dir = TempDirGuard::new("lossy_bin");
        let cancel = AtomicBool::new(false);

        let txt = dir.path().join("latin.log");
        fs::write(&txt, b"hello \xff\xfe world").unwrap();
        match load_preview(&txt, &cancel).data {
            PreviewData::Text { encoding, text, .. } => {
                assert_eq!(encoding, "UTF-8 (lossy)");
                assert!(text.contains('\u{FFFD}'));
            }
            other => panic!("Expected UTF-8 (lossy) preview, got {other:?}"),
        }

        let bin = dir.path().join("blob.bin");
        fs::write(&bin, b"ELF\x00\x01\x02\x03").unwrap();
        match load_preview(&bin, &cancel).data {
            PreviewData::Binary {
                size_bytes,
                head_bytes,
                ..
            } => {
                assert_eq!(size_bytes, 7);
                assert_eq!(head_bytes, b"ELF\x00\x01\x02\x03");
            }
            other => panic!("Expected Binary preview, got {other:?}"),
        }
    }

    #[test]
    fn preview_directory_and_missing_file_outcomes() {
        let dir = TempDirGuard::new("dir_missing");
        fs::write(dir.path().join("a.txt"), b"12345").unwrap();
        fs::create_dir_all(dir.path().join("sub")).unwrap();
        fs::write(dir.path().join("sub").join("b.txt"), b"678").unwrap();
        let cancel = AtomicBool::new(false);

        match load_preview(dir.path(), &cancel).data {
            PreviewData::Directory {
                direct_items,
                size_bytes,
                capped,
                entries,
            } => {
                assert_eq!(direct_items, 2);
                assert_eq!(size_bytes, 8);
                assert!(!capped);
                assert_eq!(entries.len(), 2);
                assert!(entries.iter().any(|e| e.name == "a.txt" && !e.is_dir));
                assert!(entries.iter().any(|e| e.name == "sub" && e.is_dir));
            }
            other => panic!("Expected Directory preview, got {other:?}"),
        }

        match load_preview(&dir.path().join("does_not_exist"), &cancel).data {
            PreviewData::Error(_) => {}
            other => panic!("Expected Error preview, got {other:?}"),
        }
    }

    #[test]
    fn preview_cancelled_stops_early_without_panic() {
        let dir = TempDirGuard::new("cancel");
        let f = dir.path().join("note.txt");
        fs::write(&f, b"hello").unwrap();
        let cancel = AtomicBool::new(true);
        let outcome = load_preview(&f, &cancel);
        assert_eq!(outcome.meta.path, f);
    }

    #[test]
    fn preview_manager_clear_resets_state() {
        let mut mgr = PreviewManager::new();
        mgr.open = true;
        mgr.target_path = Some(PathBuf::from("/tmp/x.txt"));
        mgr.loaded_path = Some(PathBuf::from("/tmp/x.txt"));
        mgr.close();
        assert!(!mgr.open);
        assert!(mgr.target_path.is_none());
        assert!(mgr.loaded_path.is_none());
        assert!(mgr.meta.is_none());
        assert!(mgr.data.is_none());
    }

    #[test]
    fn preview_empty_image_file_falls_back_gracefully() {
        let dir = TempDirGuard::new("bad_png");
        let f = dir.path().join("broken.png");
        fs::write(&f, b"not actually a png").unwrap();
        let cancel = AtomicBool::new(false);
        match load_preview(&f, &cancel).data {
            PreviewData::Binary { .. } | PreviewData::Text { .. } => {}
            other => panic!("Unexpected preview variant for invalid png: {other:?}"),
        }
    }

    #[cfg(unix)]
    #[test]
    fn preview_fifo_returns_non_blocking_error() {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;

        let dir = TempDirGuard::new("fifo");
        let fifo = dir.path().join("pipe.txt");
        let c_fifo = CString::new(fifo.as_os_str().as_bytes()).unwrap();
        let rc = unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) };
        assert_eq!(rc, 0);

        let cancel = AtomicBool::new(false);
        match load_preview(&fifo, &cancel).data {
            PreviewData::Error(_) | PreviewData::Binary { .. } => {}
            other => panic!("FIFO should not block or decode as file content: {other:?}"),
        }
    }
}
