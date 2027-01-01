use crate::docs::{self, DecodedThumb};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};

const MAX_PAGE_RENDER_EDGE: u32 = 1280;
const MAX_CACHED_TEXTURES: usize = 16;
pub const MAX_PDF_BOOK_PAGES: usize = 2_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PdfViewMode {
    #[default]
    Book,
    Scroll,
    Text,
}

#[derive(Debug, Clone)]
pub struct PdfBookData {
    pub title: Option<String>,
    pub total_pages: usize,
    pub word_count: usize,
    pub page_aspects: Vec<f32>,
    pub text: String,
    pub truncated: bool,
    pub can_render_pages: bool,
    pub encrypted_locked: bool,
}

#[derive(Debug, Clone)]
pub struct PdfProbe {
    pub total_pages: usize,
    pub page_aspects: Vec<f32>,
    pub can_render_pages: bool,
    pub encrypted_locked: bool,
}

struct RenderedPage {
    generation: u64,
    page_idx: usize,
    thumb: Option<DecodedThumb>,
}

struct WorkerQueue {
    generation: u64,
    shutdown: bool,
    requests: VecDeque<usize>,
    queued: HashSet<usize>,
    completed: Vec<RenderedPage>,
}

struct WorkerHandle {
    shared: Arc<(Mutex<WorkerQueue>, Condvar)>,
}

impl WorkerHandle {
    fn shutdown(self) {
        if let Ok(mut guard) = self.shared.0.lock() {
            guard.shutdown = true;
            guard.requests.clear();
            guard.queued.clear();
            self.shared.1.notify_all();
        }
    }
}

pub struct PdfBookController {
    generation: u64,
    pub loaded_path: Option<PathBuf>,
    pub total_pages: usize,
    pub current_page: usize,
    pub view_mode: PdfViewMode,
    pub zoom: f32,
    pub page_jump_input: String,
    pub reset_page_scroll: bool,
    pub pending_scroll_to_page: Option<usize>,
    pub can_render_pages: bool,
    textures: HashMap<usize, egui::TextureHandle>,
    in_flight: HashSet<usize>,
    failed_pages: HashSet<usize>,
    worker: Option<WorkerHandle>,
}

impl Default for PdfBookController {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for PdfBookController {
    fn drop(&mut self) {
        self.stop();
    }
}

impl PdfBookController {
    pub fn new() -> Self {
        Self {
            generation: 0,
            loaded_path: None,
            total_pages: 0,
            current_page: 0,
            view_mode: PdfViewMode::Book,
            zoom: 1.0,
            page_jump_input: String::from("1"),
            reset_page_scroll: false,
            pending_scroll_to_page: None,
            can_render_pages: false,
            textures: HashMap::new(),
            in_flight: HashSet::new(),
            failed_pages: HashSet::new(),
            worker: None,
        }
    }

    pub fn stop(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        if let Some(worker) = self.worker.take() {
            worker.shutdown();
        }
        self.loaded_path = None;
        self.total_pages = 0;
        self.current_page = 0;
        self.page_jump_input = String::from("1");
        self.reset_page_scroll = false;
        self.pending_scroll_to_page = None;
        self.can_render_pages = false;
        self.textures.clear();
        self.in_flight.clear();
        self.failed_pages.clear();
    }

    pub fn open(&mut self, path: &Path, book: &PdfBookData) {
        self.stop();
        self.loaded_path = Some(path.to_path_buf());
        self.total_pages = book.total_pages.min(MAX_PDF_BOOK_PAGES);
        self.current_page = 0;
        self.page_jump_input = String::from("1");
        self.zoom = 1.0;
        self.reset_page_scroll = true;
        self.pending_scroll_to_page = None;
        self.can_render_pages = book.can_render_pages && !book.encrypted_locked;
        self.view_mode = if self.can_render_pages && book.total_pages > 0 {
            PdfViewMode::Book
        } else {
            PdfViewMode::Text
        };

        if !self.can_render_pages || book.total_pages == 0 {
            return;
        }

        let generation = self.generation;
        let shared = Arc::new((
            Mutex::new(WorkerQueue {
                generation,
                shutdown: false,
                requests: VecDeque::new(),
                queued: HashSet::new(),
                completed: Vec::new(),
            }),
            Condvar::new(),
        ));

        let shared_w = Arc::clone(&shared);
        let path_w = path.to_path_buf();
        std::thread::spawn(move || {
            run_page_worker(path_w, generation, shared_w);
        });

        self.worker = Some(WorkerHandle { shared });
        self.request_with_neighbors(0);
    }

    pub fn go_to_page(&mut self, page_idx: usize) {
        if self.total_pages == 0 {
            return;
        }
        let clamped = page_idx.min(self.total_pages - 1);
        self.current_page = clamped;
        self.page_jump_input = (clamped + 1).to_string();
        self.reset_page_scroll = true;
        self.pending_scroll_to_page = Some(clamped);
        self.request_with_neighbors(clamped);
    }

    pub fn step_page(&mut self, delta: isize) {
        if self.total_pages == 0 {
            return;
        }
        let target = (self.current_page as isize)
            .saturating_add(delta)
            .clamp(0, (self.total_pages - 1) as isize);
        self.go_to_page(target as usize);
    }

    /// Updates active page indicator from continuous scroll without triggering a scroll jump.
    pub fn sync_scroll_page(&mut self, page_idx: usize) {
        if self.total_pages == 0 {
            return;
        }
        let clamped = page_idx.min(self.total_pages - 1);
        if self.current_page != clamped {
            self.current_page = clamped;
            self.page_jump_input = (clamped + 1).to_string();
        }
    }

    pub fn commit_page_jump(&mut self) {
        if let Ok(one_based) = self.page_jump_input.trim().parse::<usize>()
            && one_based >= 1
        {
            self.go_to_page(one_based - 1);
        } else {
            self.page_jump_input = (self.current_page + 1).to_string();
        }
    }

    pub fn set_zoom(&mut self, next_zoom: f32) {
        if next_zoom.is_finite() {
            self.zoom = next_zoom.clamp(0.55, 2.5);
        }
    }

    pub fn request_with_neighbors(&mut self, center_page: usize) {
        if !self.can_render_pages || self.total_pages == 0 {
            return;
        }
        let clamped = center_page.min(self.total_pages - 1);
        self.enqueue_page(clamped, true);
        if clamped + 1 < self.total_pages {
            self.enqueue_page(clamped + 1, false);
        }
        if clamped > 0 {
            self.enqueue_page(clamped - 1, false);
        }
    }

    pub fn ensure_page_requested(&mut self, page_idx: usize) {
        if !self.can_render_pages || page_idx >= self.total_pages {
            return;
        }
        self.enqueue_page(page_idx, false);
    }

    fn enqueue_page(&mut self, page_idx: usize, prioritize: bool) {
        if self.textures.contains_key(&page_idx)
            || self.in_flight.contains(&page_idx)
            || self.failed_pages.contains(&page_idx)
        {
            return;
        }
        let Some(ref worker) = self.worker else {
            return;
        };
        if let Ok(mut guard) = worker.shared.0.lock() {
            if guard.shutdown || guard.generation != self.generation {
                return;
            }
            if guard.queued.insert(page_idx) {
                if prioritize {
                    guard.requests.push_front(page_idx);
                } else {
                    guard.requests.push_back(page_idx);
                }
                self.in_flight.insert(page_idx);
                worker.shared.1.notify_one();
            }
        }
    }

    pub fn get_texture(&self, page_idx: usize) -> Option<&egui::TextureHandle> {
        self.textures.get(&page_idx)
    }

    pub fn is_rendering_page(&self, page_idx: usize) -> bool {
        self.in_flight.contains(&page_idx)
    }

    pub fn is_page_failed(&self, page_idx: usize) -> bool {
        self.failed_pages.contains(&page_idx)
    }

    pub fn poll(&mut self, ctx: &egui::Context) -> bool {
        let Some(ref worker) = self.worker else {
            return false;
        };
        let drained = if let Ok(mut guard) = worker.shared.0.lock() {
            if guard.completed.is_empty() {
                Vec::new()
            } else {
                std::mem::take(&mut guard.completed)
            }
        } else {
            Vec::new()
        };

        for page in drained {
            if page.generation != self.generation {
                continue;
            }
            self.in_flight.remove(&page.page_idx);
            if let Some(thumb) = page.thumb
                && let Some(img) =
                    crate::preview::rgba_to_color_image(thumb.width, thumb.height, &thumb.rgba)
            {
                let handle = ctx.load_texture(
                    format!("pdf_{}_{}", self.generation, page.page_idx),
                    img,
                    egui::TextureOptions::LINEAR,
                );
                self.textures.insert(page.page_idx, handle);
            } else {
                self.failed_pages.insert(page.page_idx);
            }
        }

        while self.textures.len() > MAX_CACHED_TEXTURES {
            let cur = self.current_page;
            if let Some(&furthest) = self
                .textures
                .keys()
                .max_by_key(|&&idx| idx.abs_diff(cur))
            {
                self.textures.remove(&furthest);
            } else {
                break;
            }
        }

        !self.in_flight.is_empty()
    }
}

pub fn load_pdf_book(path: &Path, size_bytes: u64, cancel: &AtomicBool) -> Option<PdfBookData> {
    if cancel.load(Ordering::Relaxed) {
        return None;
    }

    let probe = platform::probe_pdf(path, cancel);
    if cancel.load(Ordering::Relaxed) {
        return None;
    }

    let summary = docs::inspect_pdf_summary(path, size_bytes, cancel).unwrap_or_default();
    if cancel.load(Ordering::Relaxed) {
        return None;
    }

    let total_pages = if probe.total_pages > 0 {
        probe.total_pages
    } else {
        summary.page_count
    };

    if total_pages == 0
        && summary.text.is_empty()
        && !probe.encrypted_locked
        && !probe.can_render_pages
    {
        return None;
    }

    let capped_pages = total_pages.min(MAX_PDF_BOOK_PAGES);
    let mut page_aspects = probe.page_aspects;
    if page_aspects.len() < capped_pages {
        page_aspects.resize(capped_pages, 0.707);
    } else if page_aspects.len() > capped_pages {
        page_aspects.truncate(capped_pages);
    }

    Some(PdfBookData {
        title: summary.title,
        total_pages,
        word_count: summary.word_count,
        page_aspects,
        text: summary.text,
        truncated: summary.truncated,
        can_render_pages: probe.can_render_pages && total_pages > 0,
        encrypted_locked: probe.encrypted_locked,
    })
}

fn run_page_worker(path: PathBuf, expected_gen: u64, shared: Arc<(Mutex<WorkerQueue>, Condvar)>) {
    // Catch a panic from opening the document too: an unwrapped panic here
    // would kill the worker before the loop, leaving every page request
    // unanswered (a 60fps "rendering" loop). On panic we degrade to a `None`
    // renderer, so pages are still reported — just without images.
    let renderer = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        platform::PageRenderer::open(&path)
    }))
    .unwrap_or(None);

    loop {
        let next_page = {
            let Ok(mut guard) = shared.0.lock() else {
                return;
            };
            loop {
                if guard.shutdown || guard.generation != expected_gen {
                    return;
                }
                if let Some(page_idx) = guard.requests.pop_front() {
                    guard.queued.remove(&page_idx);
                    break Some(page_idx);
                }
                guard = match shared.1.wait(guard) {
                    Ok(g) => g,
                    Err(_) => return,
                };
            }
        };

        let Some(page_idx) = next_page else {
            continue;
        };

        // Catch panics from the page renderer (CoreGraphics / pdftoppm on
        // corrupt inputs) so the worker survives and still reports the page
        // (with no image). An unwrapped panic would kill the worker thread and
        // leave every subsequent page request unanswered.
        let thumb = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            renderer
                .as_ref()
                .and_then(|r| r.render_page(page_idx, MAX_PAGE_RENDER_EDGE))
        }))
        .unwrap_or(None);
        if let Ok(mut guard) = shared.0.lock()
            && !guard.shutdown
            && guard.generation == expected_gen
        {
            guard.completed.push(RenderedPage {
                generation: expected_gen,
                page_idx,
                thumb,
            });
        }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::{MAX_PDF_BOOK_PAGES, PdfProbe};
    use crate::docs::DecodedThumb;
    use std::ffi::c_void;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    struct CGPoint {
        x: f64,
        y: f64,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    struct CGSize {
        width: f64,
        height: f64,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    struct CGRect {
        origin: CGPoint,
        size: CGSize,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    struct CGAffineTransform {
        a: f64,
        b: f64,
        c: f64,
        d: f64,
        tx: f64,
        ty: f64,
    }

    const K_CG_PDF_MEDIA_BOX: i32 = 0;
    const K_CG_PDF_CROP_BOX: i32 = 1;
    // kCGImageAlphaPremultipliedLast (1) | kCGImageByteOrder32Big (4 << 12)
    const K_CG_BITMAP_RGBA32_BIG_PREMUL: u32 = 1 | (4 << 12);
    const K_CG_INTERPOLATION_HIGH: i32 = 3;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFURLCreateFromFileSystemRepresentation(
            allocator: *const c_void,
            buffer: *const u8,
            buf_len: isize,
            is_directory: bool,
        ) -> *mut c_void;
        fn CFRelease(cf: *const c_void);
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGPDFDocumentCreateWithURL(url: *mut c_void) -> *mut c_void;
        fn CGPDFDocumentRelease(document: *mut c_void);
        fn CGPDFDocumentIsEncrypted(document: *mut c_void) -> bool;
        fn CGPDFDocumentIsUnlocked(document: *mut c_void) -> bool;
        fn CGPDFDocumentGetNumberOfPages(document: *mut c_void) -> usize;
        fn CGPDFDocumentGetPage(document: *mut c_void, page_number: usize) -> *mut c_void;
        fn CGPDFPageGetBoxRect(page: *mut c_void, box_type: i32) -> CGRect;
        fn CGPDFPageGetRotationAngle(page: *mut c_void) -> i32;
        fn CGPDFPageGetDrawingTransform(
            page: *mut c_void,
            box_type: i32,
            rect: CGRect,
            rotate: i32,
            preserve_aspect_ratio: bool,
        ) -> CGAffineTransform;
        fn CGColorSpaceCreateDeviceRGB() -> *mut c_void;
        fn CGColorSpaceRelease(space: *mut c_void);
        fn CGBitmapContextCreate(
            data: *mut c_void,
            width: usize,
            height: usize,
            bits_per_component: usize,
            bytes_per_row: usize,
            space: *mut c_void,
            bitmap_info: u32,
        ) -> *mut c_void;
        fn CGContextRelease(c: *mut c_void);
        fn CGContextSaveGState(c: *mut c_void);
        fn CGContextRestoreGState(c: *mut c_void);
        fn CGContextSetRGBFillColor(c: *mut c_void, r: f64, g: f64, b: f64, a: f64);
        fn CGContextFillRect(c: *mut c_void, rect: CGRect);
        fn CGContextScaleCTM(c: *mut c_void, sx: f64, sy: f64);
        fn CGContextClipToRect(c: *mut c_void, rect: CGRect);
        fn CGContextConcatCTM(c: *mut c_void, transform: CGAffineTransform);
        fn CGContextSetInterpolationQuality(c: *mut c_void, quality: i32);
        fn CGContextDrawPDFPage(c: *mut c_void, page: *mut c_void);
    }

    pub struct PageRenderer {
        doc: *mut c_void,
        total_pages: usize,
    }

    impl Drop for PageRenderer {
        fn drop(&mut self) {
            if !self.doc.is_null() {
                unsafe { CGPDFDocumentRelease(self.doc) };
            }
        }
    }

    fn open_cg_pdf(path: &Path) -> Option<*mut c_void> {
        let raw = path.as_os_str().as_bytes();
        if raw.is_empty() {
            return None;
        }
        unsafe {
            let url = CFURLCreateFromFileSystemRepresentation(
                std::ptr::null(),
                raw.as_ptr(),
                raw.len() as isize,
                false,
            );
            if url.is_null() {
                return None;
            }
            let doc = CGPDFDocumentCreateWithURL(url);
            CFRelease(url);
            if doc.is_null() { None } else { Some(doc) }
        }
    }

    fn effective_page_size(page: *mut c_void) -> Option<(i32, f64, f64)> {
        unsafe {
            let mut box_type = K_CG_PDF_CROP_BOX;
            let mut rect = CGPDFPageGetBoxRect(page, box_type);
            if !rect.size.width.is_finite()
                || !rect.size.height.is_finite()
                || rect.size.width <= 1.0
                || rect.size.height <= 1.0
            {
                box_type = K_CG_PDF_MEDIA_BOX;
                rect = CGPDFPageGetBoxRect(page, box_type);
            }
            if !rect.size.width.is_finite()
                || !rect.size.height.is_finite()
                || rect.size.width <= 1.0
                || rect.size.height <= 1.0
            {
                return None;
            }
            let rot = ((CGPDFPageGetRotationAngle(page) % 360) + 360) % 360;
            let (w, h) = if rot == 90 || rot == 270 {
                (rect.size.height, rect.size.width)
            } else {
                (rect.size.width, rect.size.height)
            };
            if !w.is_finite() || !h.is_finite() || w <= 1.0 || h <= 1.0 {
                None
            } else {
                Some((box_type, w, h))
            }
        }
    }

    pub fn probe_pdf(path: &Path, cancel: &AtomicBool) -> PdfProbe {
        let Some(doc) = open_cg_pdf(path) else {
            return PdfProbe {
                total_pages: 0,
                page_aspects: Vec::new(),
                can_render_pages: false,
                encrypted_locked: false,
            };
        };

        unsafe {
            let encrypted_locked =
                CGPDFDocumentIsEncrypted(doc) && !CGPDFDocumentIsUnlocked(doc);
            let total_pages = CGPDFDocumentGetNumberOfPages(doc);
            let capped = total_pages.min(MAX_PDF_BOOK_PAGES);
            let mut page_aspects = Vec::with_capacity(capped);
            if !encrypted_locked {
                for p in 1..=capped {
                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let page = CGPDFDocumentGetPage(doc, p);
                    let aspect = if !page.is_null() {
                        effective_page_size(page)
                            .map(|(_, w, h)| (w / h).clamp(0.25, 4.0) as f32)
                            .unwrap_or(0.707)
                    } else {
                        0.707
                    };
                    page_aspects.push(aspect);
                }
            }
            CGPDFDocumentRelease(doc);

            PdfProbe {
                total_pages,
                page_aspects,
                can_render_pages: !encrypted_locked && total_pages > 0,
                encrypted_locked,
            }
        }
    }

    impl PageRenderer {
        pub fn open(path: &Path) -> Option<Self> {
            let doc = open_cg_pdf(path)?;
            unsafe {
                if CGPDFDocumentIsEncrypted(doc) && !CGPDFDocumentIsUnlocked(doc) {
                    CGPDFDocumentRelease(doc);
                    return None;
                }
                let total_pages = CGPDFDocumentGetNumberOfPages(doc);
                if total_pages == 0 {
                    CGPDFDocumentRelease(doc);
                    return None;
                }
                Some(Self { doc, total_pages })
            }
        }

        pub fn render_page(&self, page_zero_based: usize, max_edge_px: u32) -> Option<DecodedThumb> {
            let page_num = page_zero_based + 1;
            if page_num == 0 || page_num > self.total_pages {
                return None;
            }
            unsafe {
                let page = CGPDFDocumentGetPage(self.doc, page_num);
                if page.is_null() {
                    return None;
                }
                let (box_type, eff_w, eff_h) = effective_page_size(page)?;
                let scale = ((max_edge_px as f64) / eff_w.max(eff_h)).clamp(0.05, 4.0);
                let pix_w = (eff_w * scale).round().clamp(16.0, 2400.0) as usize;
                let pix_h = (eff_h * scale).round().clamp(16.0, 2400.0) as usize;
                let bytes_per_row = pix_w * 4;
                let mut rgba = vec![0u8; bytes_per_row * pix_h];

                let color_space = CGColorSpaceCreateDeviceRGB();
                if color_space.is_null() {
                    return None;
                }
                let ctx = CGBitmapContextCreate(
                    rgba.as_mut_ptr() as *mut c_void,
                    pix_w,
                    pix_h,
                    8,
                    bytes_per_row,
                    color_space,
                    K_CG_BITMAP_RGBA32_BIG_PREMUL,
                );
                CGColorSpaceRelease(color_space);
                if ctx.is_null() {
                    return None;
                }

                CGContextSaveGState(ctx);
                CGContextSetRGBFillColor(ctx, 1.0, 1.0, 1.0, 1.0);
                CGContextFillRect(
                    ctx,
                    CGRect {
                        origin: CGPoint { x: 0.0, y: 0.0 },
                        size: CGSize {
                            width: pix_w as f64,
                            height: pix_h as f64,
                        },
                    },
                );
                CGContextScaleCTM(ctx, scale, scale);
                let logical_rect = CGRect {
                    origin: CGPoint { x: 0.0, y: 0.0 },
                    size: CGSize {
                        width: eff_w,
                        height: eff_h,
                    },
                };
                CGContextClipToRect(ctx, logical_rect);
                let transform = CGPDFPageGetDrawingTransform(page, box_type, logical_rect, 0, true);
                CGContextConcatCTM(ctx, transform);
                CGContextSetInterpolationQuality(ctx, K_CG_INTERPOLATION_HIGH);
                CGContextDrawPDFPage(ctx, page);
                CGContextRestoreGState(ctx);
                CGContextRelease(ctx);

                Some(DecodedThumb {
                    width: pix_w as u32,
                    height: pix_h as u32,
                    rgba,
                })
            }
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::PdfProbe;
    use crate::docs::DecodedThumb;
    use crate::fs_ops::ensure_absolute_for_exec;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    static LINUX_PDFTOPPM_OK: OnceLock<bool> = OnceLock::new();

    fn has_pdftoppm() -> bool {
        *LINUX_PDFTOPPM_OK.get_or_init(|| {
            Command::new("pdftoppm")
                .arg("-v")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false)
        })
    }

    pub fn probe_pdf(path: &Path, cancel: &AtomicBool) -> PdfProbe {
        if cancel.load(Ordering::Relaxed) {
            return PdfProbe {
                total_pages: 0,
                page_aspects: Vec::new(),
                can_render_pages: false,
                encrypted_locked: false,
            };
        }
        let abs_path = ensure_absolute_for_exec(path);
        let mut total_pages = 0usize;
        if let Ok(out) = Command::new("pdfinfo").arg("--").arg(&abs_path).output()
            && out.status.success()
        {
            let text = String::from_utf8_lossy(&out.stdout);
            for line in text.lines() {
                if let Some(rest) = line.strip_prefix("Pages:")
                    && let Ok(n) = rest.trim().parse::<usize>()
                {
                    total_pages = n;
                    break;
                }
            }
        }
        PdfProbe {
            total_pages,
            page_aspects: Vec::new(),
            can_render_pages: has_pdftoppm(),
            encrypted_locked: false,
        }
    }

    pub struct PageRenderer {
        path: PathBuf,
    }

    impl PageRenderer {
        pub fn open(path: &Path) -> Option<Self> {
            if !has_pdftoppm() {
                return None;
            }
            Some(Self {
                path: ensure_absolute_for_exec(path),
            })
        }

        pub fn render_page(&self, page_zero_based: usize, max_edge_px: u32) -> Option<DecodedThumb> {
            let page_num = page_zero_based + 1;
            let tmp_dir = crate::settings::create_private_temp_subdir("vektor_pdf").ok()?;
            let out_prefix = tmp_dir.join("page");
            let png_path = tmp_dir.join("page.png");
            let scale_arg = max_edge_px.clamp(240, 1920).to_string();

            let Ok(mut child) = Command::new("pdftoppm")
                .args([
                    "-png",
                    "-scale-to",
                    &scale_arg,
                    "-singlefile",
                    "-f",
                    &page_num.to_string(),
                    "-l",
                    &page_num.to_string(),
                ])
                .arg(&self.path)
                .arg(&out_prefix)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            else {
                let _ = fs::remove_dir_all(&tmp_dir);
                return None;
            };

            let deadline = Instant::now() + Duration::from_millis(3_000);
            let ok = loop {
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

            let img = if ok && png_path.exists() {
                let mut limits = image::Limits::default();
                limits.max_image_width = Some(8_192);
                limits.max_image_height = Some(8_192);
                limits.max_alloc = Some(64 * 1024 * 1024);
                image::ImageReader::open(&png_path)
                    .ok()
                    .and_then(|r| r.with_guessed_format().ok())
                    .and_then(|mut r| {
                        r.limits(limits);
                        r.decode().ok()
                    })
            } else {
                None
            };
            let _ = fs::remove_dir_all(&tmp_dir);

            let rgba_img = img?.to_rgba8();
            Some(DecodedThumb {
                width: rgba_img.width(),
                height: rgba_img.height(),
                rgba: rgba_img.into_raw(),
            })
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod platform {
    use super::PdfProbe;
    use crate::docs::DecodedThumb;
    use std::path::Path;
    use std::sync::atomic::AtomicBool;

    pub fn probe_pdf(_path: &Path, _cancel: &AtomicBool) -> PdfProbe {
        PdfProbe {
            total_pages: 0,
            page_aspects: Vec::new(),
            can_render_pages: false,
            encrypted_locked: false,
        }
    }

    pub struct PageRenderer;

    impl PageRenderer {
        pub fn open(_path: &Path) -> Option<Self> {
            None
        }

        pub fn render_page(&self, _page_zero_based: usize, _max_edge_px: u32) -> Option<DecodedThumb> {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "macos")]
    use std::fs;

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_coregraphics_renders_multipage_pdf() {
        let dir = std::env::temp_dir().join(format!("vektor_pdf_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let pdf_path = dir.join("book.pdf");

        // Build a minimal valid 2-page PDF with exact offsets in /xref.
        let mut out = Vec::new();
        out.extend_from_slice(b"%PDF-1.4\n");
        let o1 = out.len();
        out.extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");
        let o2 = out.len();
        out.extend_from_slice(b"2 0 obj\n<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>\nendobj\n");
        let o3 = out.len();
        out.extend_from_slice(
            b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 300] /Contents 5 0 R >>\nendobj\n",
        );
        let o4 = out.len();
        out.extend_from_slice(
            b"4 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 200] /Contents 6 0 R >>\nendobj\n",
        );
        let s1 = b"0 0 0 rg 20 20 160 260 re f\n";
        let o5 = out.len();
        out.extend_from_slice(
            format!("5 0 obj\n<< /Length {} >>\nstream\n", s1.len()).as_bytes(),
        );
        out.extend_from_slice(s1);
        out.extend_from_slice(b"endstream\nendobj\n");
        let s2 = b"0.2 0.4 0.8 rg 10 10 280 180 re f\n";
        let o6 = out.len();
        out.extend_from_slice(
            format!("6 0 obj\n<< /Length {} >>\nstream\n", s2.len()).as_bytes(),
        );
        out.extend_from_slice(s2);
        out.extend_from_slice(b"endstream\nendobj\n");

        let xref = out.len();
        out.extend_from_slice(b"xref\n0 7\n0000000000 65535 f \n");
        for off in [o1, o2, o3, o4, o5, o6] {
            out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!("trailer\n<< /Size 7 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
        );
        fs::write(&pdf_path, &out).unwrap();

        let cancel = AtomicBool::new(false);
        let book = load_pdf_book(&pdf_path, out.len() as u64, &cancel).unwrap();
        assert_eq!(book.total_pages, 2);
        assert!(book.can_render_pages);
        assert!(!book.encrypted_locked);
        assert!(book.page_aspects[0] < 0.75);
        assert!(book.page_aspects[1] > 1.3);

        let renderer = platform::PageRenderer::open(&pdf_path).unwrap();
        let p0 = renderer.render_page(0, 600).unwrap();
        let p1 = renderer.render_page(1, 600).unwrap();
        assert!(p0.height > p0.width);
        assert!(p1.width > p1.height);
        // Verify center pixel is dark ink rather than blank white.
        let mid_idx = ((p0.height / 2) * p0.width + (p0.width / 2)) as usize * 4;
        assert!(p0.rgba[mid_idx] < 50);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn failed_render_clears_in_flight_without_spin() {
        let mut ctrl = PdfBookController::new();
        let fake_path = std::env::temp_dir().join("vektor_missing_pdf_test.pdf");
        let book = PdfBookData {
            title: None,
            total_pages: 50_000,
            word_count: 0,
            page_aspects: vec![0.707; 10],
            text: String::new(),
            truncated: false,
            can_render_pages: true,
            encrypted_locked: false,
        };
        ctrl.open(&fake_path, &book);
        assert_eq!(ctrl.total_pages, MAX_PDF_BOOK_PAGES);

        // Wait briefly for worker to process missing file cleanly.
        let ctx = egui::Context::default();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while ctrl.poll(&ctx) && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(!ctrl.poll(&ctx));
        assert!(ctrl.is_page_failed(0));
        ctrl.stop();
    }

    #[test]
    fn set_zoom_ignores_nan_and_infinity_and_clamps_range() {
        let mut ctrl = PdfBookController::new();
        ctrl.set_zoom(1.5);
        assert_eq!(ctrl.zoom, 1.5);

        ctrl.set_zoom(f32::NAN);
        assert_eq!(ctrl.zoom, 1.5);
        ctrl.set_zoom(f32::INFINITY);
        assert_eq!(ctrl.zoom, 1.5);

        ctrl.set_zoom(10.0);
        assert_eq!(ctrl.zoom, 2.5);
        ctrl.set_zoom(0.1);
        assert_eq!(ctrl.zoom, 0.55);
    }

    #[test]
    fn step_page_saturates_extreme_deltas_within_bounds() {
        let mut ctrl = PdfBookController::new();
        ctrl.total_pages = 5;
        ctrl.current_page = 2;
        ctrl.step_page(isize::MAX);
        assert_eq!(ctrl.current_page, 4);
        ctrl.step_page(isize::MIN);
        assert_eq!(ctrl.current_page, 0);
    }

    #[test]
    fn commit_page_jump_resets_invalid_input_and_clamps_overflow() {
        let mut ctrl = PdfBookController::new();
        ctrl.total_pages = 10;
        ctrl.current_page = 3;
        ctrl.page_jump_input = String::from("0");
        ctrl.commit_page_jump();
        assert_eq!(ctrl.current_page, 3);
        assert_eq!(ctrl.page_jump_input, "4");

        ctrl.page_jump_input = String::from("999");
        ctrl.commit_page_jump();
        assert_eq!(ctrl.current_page, 9);
        assert_eq!(ctrl.page_jump_input, "10");
    }

    #[test]
    fn sync_scroll_page_updates_indicator_without_scroll_jump() {
        let mut ctrl = PdfBookController::new();
        ctrl.total_pages = 8;
        ctrl.reset_page_scroll = false;
        ctrl.pending_scroll_to_page = None;
        ctrl.sync_scroll_page(5);
        assert_eq!(ctrl.current_page, 5);
        assert_eq!(ctrl.page_jump_input, "6");
        assert!(!ctrl.reset_page_scroll);
        assert!(ctrl.pending_scroll_to_page.is_none());
    }

    #[test]
    fn load_pdf_book_returns_none_for_missing_file() {
        let cancel = AtomicBool::new(false);
        let p = Path::new("/tmp/vektor_nonexistent_book_999.pdf");
        assert!(load_pdf_book(p, 100, &cancel).is_none());
    }
}
