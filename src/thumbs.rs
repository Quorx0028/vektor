use std::collections::{HashMap, HashSet, VecDeque};
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};

use crate::docs::DecodedThumb;
use crate::media;

pub const THUMB_MAX_DIM: u32 = 192;
const MAX_IMAGE_FILE_BYTES: u64 = 40 * 1024 * 1024;
const MAX_IMAGE_DIM: u32 = 16_384;
const MAX_IMAGE_ALLOC_BYTES: u64 = 64 * 1024 * 1024;
const MAX_CACHED_THUMBS: usize = 256;
const MAX_PENDING_QUEUE: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ThumbKey {
    path: PathBuf,
    modified_secs: i64,
    size_bytes: u64,
}

struct ThumbJob {
    key: ThumbKey,
    ext: String,
    generation: u64,
}

struct ReadyThumb {
    key: ThumbKey,
    generation: u64,
    thumb: Option<DecodedThumb>,
}

struct WorkerState {
    queue: VecDeque<ThumbJob>,
    ready: Vec<ReadyThumb>,
    ctx: Option<egui::Context>,
    generation: u64,
    cancel: Arc<AtomicBool>,
    stop: bool,
}

pub fn normalize_ext(ext: &str) -> String {
    ext.trim().trim_start_matches('.').to_ascii_lowercase()
}

pub fn is_photo_thumb_ext(ext: &str) -> bool {
    let e = normalize_ext(ext);
    #[cfg(target_os = "macos")]
    if matches!(e.as_str(), "heic" | "heif" | "tif" | "tiff" | "avif") {
        return true;
    }
    matches!(
        e.as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico"
    )
}

pub fn is_thumb_candidate_ext(ext: &str) -> bool {
    is_photo_thumb_ext(ext) || media::is_video_ext(&normalize_ext(ext))
}

pub struct ThumbCache {
    entries: HashMap<ThumbKey, Option<egui::TextureHandle>>,
    lru_order: VecDeque<ThumbKey>,
    in_flight: HashSet<ThumbKey>,
    shared: Arc<(Mutex<WorkerState>, Condvar)>,
    worker: Option<JoinHandle<()>>,
    generation: u64,
    tex_seq: u64,
}

impl Default for ThumbCache {
    fn default() -> Self {
        Self::new()
    }
}

impl ThumbCache {
    pub fn new() -> Self {
        let shared = Arc::new((
            Mutex::new(WorkerState {
                queue: VecDeque::new(),
                ready: Vec::new(),
                ctx: None,
                generation: 1,
                cancel: Arc::new(AtomicBool::new(false)),
                stop: false,
            }),
            Condvar::new(),
        ));
        let worker_shared = Arc::clone(&shared);
        let worker = thread::Builder::new()
            .name("vektor-thumbs".to_string())
            .spawn(move || worker_loop(worker_shared))
            .ok();

        Self {
            entries: HashMap::new(),
            lru_order: VecDeque::new(),
            in_flight: HashSet::new(),
            shared,
            worker,
            generation: 1,
            tex_seq: 0,
        }
    }

    pub fn has_pending(&self) -> bool {
        !self.in_flight.is_empty()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.lru_order.clear();
        self.in_flight.clear();
        self.generation = self.generation.wrapping_add(1).max(1);
        if let Ok(mut st) = self.shared.0.lock() {
            st.generation = self.generation;
            st.cancel.store(true, Ordering::Release);
            st.cancel = Arc::new(AtomicBool::new(false));
            st.queue.clear();
            st.ready.clear();
        }
    }

    pub fn get_or_request(
        &mut self,
        path: &Path,
        modified_secs: i64,
        size_bytes: u64,
        ext: &str,
    ) -> Option<&egui::TextureHandle> {
        let norm = normalize_ext(ext);
        if path.as_os_str().is_empty() || !is_thumb_candidate_ext(&norm) {
            return None;
        }
        let key = ThumbKey {
            path: path.to_path_buf(),
            modified_secs,
            size_bytes,
        };
        if self.entries.contains_key(&key) {
            self.touch_lru(&key);
            return self.entries.get(&key).and_then(|v| v.as_ref());
        }
        if self.in_flight.contains(&key) {
            return None;
        }
        self.worker.as_ref()?;
        if let Ok(mut st) = self.shared.0.lock() {
            if st.stop {
                return None;
            }
            if st.queue.len() >= MAX_PENDING_QUEUE
                && let Some(evicted) = st.queue.pop_front()
            {
                self.in_flight.remove(&evicted.key);
            }
            self.in_flight.insert(key.clone());
            st.queue.push_back(ThumbJob {
                key,
                ext: norm,
                generation: self.generation,
            });
            self.shared.1.notify_one();
        }
        None
    }

    pub fn poll(&mut self, ctx: &egui::Context) -> bool {
        let ready = {
            let Ok(mut st) = self.shared.0.lock() else {
                return false;
            };
            if st.ctx.is_none() {
                st.ctx = Some(ctx.clone());
            }
            if st.ready.is_empty() {
                return false;
            }
            std::mem::take(&mut st.ready)
        };

        let mut uploaded = false;
        for item in ready {
            if item.generation != self.generation {
                continue;
            }
            self.in_flight.remove(&item.key);
            let tex = item.thumb.and_then(|decoded| {
                let color_image = crate::preview::rgba_to_color_image(
                    decoded.width,
                    decoded.height,
                    &decoded.rgba,
                )?;
                self.tex_seq = self.tex_seq.wrapping_add(1);
                let handle = ctx.load_texture(
                    format!("thumb:{}:{}", self.generation, self.tex_seq),
                    color_image,
                    egui::TextureOptions::LINEAR,
                );
                uploaded = true;
                Some(handle)
            });
            self.insert_lru(item.key, tex);
        }
        uploaded
    }

    fn touch_lru(&mut self, key: &ThumbKey) {
        self.lru_order.retain(|k| k != key);
        self.lru_order.push_back(key.clone());
    }

    fn insert_lru(&mut self, key: ThumbKey, val: Option<egui::TextureHandle>) {
        if self.entries.contains_key(&key) {
            self.entries.insert(key.clone(), val);
            self.touch_lru(&key);
            return;
        }
        while self.entries.len() >= MAX_CACHED_THUMBS {
            if let Some(oldest) = self.lru_order.pop_front() {
                self.entries.remove(&oldest);
            } else {
                break;
            }
        }
        self.lru_order.push_back(key.clone());
        self.entries.insert(key, val);
    }
}

impl Drop for ThumbCache {
    fn drop(&mut self) {
        if let Ok(mut st) = self.shared.0.lock() {
            st.stop = true;
            st.cancel.store(true, Ordering::Release);
            st.queue.clear();
        }
        self.shared.1.notify_all();
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

fn worker_loop(shared: Arc<(Mutex<WorkerState>, Condvar)>) {
    #[cfg(target_os = "windows")]
    let _com_guard = platform::WorkerGuard::new();

    loop {
        let (job, cancel) = {
            let Ok(mut st) = shared.0.lock() else {
                return;
            };
            while !st.stop && st.queue.is_empty() {
                st = match shared.1.wait(st) {
                    Ok(guard) => guard,
                    Err(_) => return,
                };
            }
            if st.stop {
                return;
            }
            // Prefer most recently visible items (LIFO from queue tail) during fast scrolling.
            let Some(job) = st.queue.pop_back() else {
                continue;
            };
            if job.generation != st.generation {
                continue;
            }
            (job, Arc::clone(&st.cancel))
        };

        let thumb = if cancel.load(Ordering::Acquire) {
            None
        } else {
            // Catch panics from the thumbnail decoder so the worker survives and
            // still marks the job ready (with no thumb). An unwrapped panic would
            // kill the worker thread and leave `in_flight` non-empty forever — a
            // 60fps repaint loop with thumbnails never resolving.
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                decode_media_thumb_with_cancel(&job.key.path, &job.ext, &cancel)
            }))
            .unwrap_or(None)
        };
        let wakeup_ctx = if let Ok(mut st) = shared.0.lock()
            && !st.stop
        {
            st.ready.push(ReadyThumb {
                key: job.key,
                generation: job.generation,
                thumb,
            });
            st.ctx.clone()
        } else {
            None
        };
        if let Some(ctx) = wakeup_ctx {
            ctx.request_repaint();
        }
    }
}

pub fn decode_media_thumb(path: &Path, ext: &str) -> Option<DecodedThumb> {
    let cancel = AtomicBool::new(false);
    decode_media_thumb_with_cancel(path, ext, &cancel)
}

fn decode_media_thumb_with_cancel(
    path: &Path,
    ext: &str,
    cancel: &AtomicBool,
) -> Option<DecodedThumb> {
    if cancel.load(Ordering::Acquire) {
        return None;
    }
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 {
        return None;
    }
    let norm = normalize_ext(ext);
    if !is_thumb_candidate_ext(&norm) {
        return None;
    }

    if is_image_crate_ext(&norm) {
        if meta.len() <= MAX_IMAGE_FILE_BYTES
            && let Some(decoded) = decode_photo_with_image_crate(path)
        {
            return Some(decoded);
        }
        return None;
    }

    decode_platform_media_thumb(path, cancel)
}

fn is_image_crate_ext(norm: &str) -> bool {
    matches!(
        norm,
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico"
    )
}

fn decode_photo_with_image_crate(path: &Path) -> Option<DecodedThumb> {
    let file = std::fs::File::open(path).ok()?;
    let reader = BufReader::new(file);
    let mut img_reader = image::ImageReader::new(reader).with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIM);
    limits.max_image_height = Some(MAX_IMAGE_DIM);
    limits.max_alloc = Some(MAX_IMAGE_ALLOC_BYTES);
    img_reader.limits(limits);

    let img = img_reader.decode().ok()?;
    Some(downscale_dynamic_image(img, THUMB_MAX_DIM))
}

fn downscale_dynamic_image(img: image::DynamicImage, max_dim: u32) -> DecodedThumb {
    let scaled = if img.width() > max_dim || img.height() > max_dim {
        img.thumbnail(max_dim, max_dim)
    } else {
        img
    };
    let rgba = scaled.to_rgba8();
    let (width, height) = rgba.dimensions();
    DecodedThumb {
        width,
        height,
        rgba: rgba.into_raw(),
    }
}

fn downscale_decoded_thumb(thumb: DecodedThumb, max_dim: u32) -> Option<DecodedThumb> {
    if thumb.width == 0 || thumb.height == 0 {
        return None;
    }
    let expected_len = (thumb.width as usize)
        .checked_mul(thumb.height as usize)?
        .checked_mul(4)?;
    if thumb.rgba.len() != expected_len {
        return None;
    }
    if thumb.width <= max_dim && thumb.height <= max_dim {
        return Some(thumb);
    }
    let buf = image::RgbaImage::from_raw(thumb.width, thumb.height, thumb.rgba)?;
    Some(downscale_dynamic_image(
        image::DynamicImage::ImageRgba8(buf),
        max_dim,
    ))
}

fn decode_platform_media_thumb(path: &Path, cancel: &AtomicBool) -> Option<DecodedThumb> {
    #[cfg(target_os = "macos")]
    {
        let ql = crate::docs::render_macos_quicklook_thumb(path, THUMB_MAX_DIM, cancel)?;
        downscale_decoded_thumb(ql, THUMB_MAX_DIM)
    }
    #[cfg(target_os = "windows")]
    {
        let _ = cancel;
        platform::decode_windows_thumb(path, THUMB_MAX_DIM)
            .and_then(|t| downscale_decoded_thumb(t, THUMB_MAX_DIM))
    }
    #[cfg(target_os = "linux")]
    {
        decode_linux_video_thumb(path, THUMB_MAX_DIM, cancel)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = (path, cancel);
        None
    }
}

#[cfg(target_os = "linux")]
fn run_cmd_with_timeout(
    mut cmd: std::process::Command,
    timeout: std::time::Duration,
    cancel: &AtomicBool,
) -> bool {
    let Ok(mut child) = cmd.spawn() else {
        return false;
    };
    let start = std::time::Instant::now();
    loop {
        if cancel.load(Ordering::Acquire) || start.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            return false;
        }
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(15)),
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn decode_linux_video_thumb(
    path: &Path,
    max_dim: u32,
    cancel: &AtomicBool,
) -> Option<DecodedThumb> {
    use std::process::{Command, Stdio};
    use std::time::Duration;

    if cancel.load(Ordering::Acquire) {
        return None;
    }

    let tmp_dir = crate::settings::create_private_temp_subdir("vektor_vthumb").ok()?;
    let tmp = tmp_dir.join("thumb.png");

    struct TempCleanup(PathBuf);
    impl Drop for TempCleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = TempCleanup(tmp_dir);

    let size_arg = max_dim.to_string();
    let mut cmd_thumb = Command::new("ffmpegthumbnailer");
    cmd_thumb
        .arg("-i")
        .arg(path)
        .arg("-o")
        .arg(&tmp)
        .arg("-s")
        .arg(&size_arg)
        .arg("-q")
        .arg("8")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    if run_cmd_with_timeout(cmd_thumb, Duration::from_secs(4), cancel)
        && let Some(decoded) = decode_photo_with_image_crate(&tmp)
    {
        return Some(decoded);
    }
    if cancel.load(Ordering::Acquire) {
        return None;
    }

    let scale_filter = format!("scale='min({max_dim},iw)':-2");
    let mut cmd_ff = Command::new("ffmpeg");
    cmd_ff
        .args(["-nostdin", "-y", "-v", "error", "-ss", "00:00:01", "-i"])
        .arg(path)
        .args(["-vframes", "1", "-vf", &scale_filter])
        .arg(&tmp)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    if run_cmd_with_timeout(cmd_ff, Duration::from_secs(4), cancel) {
        decode_photo_with_image_crate(&tmp)
    } else {
        None
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use super::DecodedThumb;
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    pub struct WorkerGuard {
        com_ok: bool,
    }

    impl WorkerGuard {
        pub fn new() -> Self {
            const COINIT_APARTMENTTHREADED: u32 = 0x2;
            let hr = unsafe { CoInitializeEx(std::ptr::null_mut(), COINIT_APARTMENTTHREADED) };
            Self { com_ok: hr >= 0 }
        }
    }

    impl Drop for WorkerGuard {
        fn drop(&mut self) {
            if self.com_ok {
                unsafe { CoUninitialize() };
            }
        }
    }

    #[repr(C)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    #[repr(C)]
    struct Size {
        cx: i32,
        cy: i32,
    }

    #[repr(C)]
    struct Bitmap {
        bm_type: i32,
        bm_width: i32,
        bm_height: i32,
        bm_width_bytes: i32,
        bm_planes: u16,
        bm_bits_pixel: u16,
        bm_bits: *mut c_void,
    }

    #[repr(C)]
    struct BitmapInfoHeader {
        bi_size: u32,
        bi_width: i32,
        bi_height: i32,
        bi_planes: u16,
        bi_bit_count: u16,
        bi_compression: u32,
        bi_size_image: u32,
        bi_x_pels_per_meter: i32,
        bi_y_pels_per_meter: i32,
        bi_clr_used: u32,
        bi_clr_important: u32,
    }

    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoInitializeEx(pv_reserved: *mut c_void, dw_coinit: u32) -> i32;
        fn CoUninitialize();
    }

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn SHCreateItemFromParsingName(
            psz_path: *const u16,
            pbc: *mut c_void,
            riid: *const Guid,
            ppv: *mut *mut c_void,
        ) -> i32;
    }

    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn GetObjectW(h: *mut c_void, c: i32, pv: *mut c_void) -> i32;
        fn GetDIBits(
            hdc: *mut c_void,
            hbm: *mut c_void,
            start: u32,
            c_lines: u32,
            lpv_bits: *mut c_void,
            lpbmi: *mut BitmapInfoHeader,
            usage: u32,
        ) -> i32;
        fn DeleteObject(ho: *mut c_void) -> i32;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetDC(hwnd: *mut c_void) -> *mut c_void;
        fn ReleaseDC(hwnd: *mut c_void, hdc: *mut c_void) -> i32;
    }

    pub fn decode_windows_thumb(path: &Path, max_dim: u32) -> Option<DecodedThumb> {
        // IShellItemImageFactory IID: {bcc18b79-ba16-442f-80c4-8a59c30c463b}
        const IID_SHELL_ITEM_IMAGE_FACTORY: Guid = Guid {
            data1: 0xbcc1_8b79,
            data2: 0xba16,
            data3: 0x442f,
            data4: [0x80, 0xc4, 0x8a, 0x59, 0xc3, 0x0c, 0x46, 0x3b],
        };
        const SIIGBF_THUMBNAILONLY: u32 = 0x08;

        let clean = crate::fs_ops::strip_windows_verbatim(path);
        let shell_str = clean.to_string_lossy().replace('/', "\\");
        let wide: Vec<u16> = std::ffi::OsStr::new(&shell_str)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut factory: *mut c_void = std::ptr::null_mut();
        let hr = unsafe {
            SHCreateItemFromParsingName(
                wide.as_ptr(),
                std::ptr::null_mut(),
                &IID_SHELL_ITEM_IMAGE_FACTORY,
                &mut factory,
            )
        };
        if hr < 0 || factory.is_null() {
            return None;
        }

        unsafe {
            let vtbl = *(factory as *const *const *const c_void);
            let get_image: unsafe extern "system" fn(
                *mut c_void,
                Size,
                u32,
                *mut *mut c_void,
            ) -> i32 = std::mem::transmute(*vtbl.add(3));
            let release: unsafe extern "system" fn(*mut c_void) -> u32 =
                std::mem::transmute(*vtbl.add(2));

            let mut hbitmap: *mut c_void = std::ptr::null_mut();
            let hr_img = get_image(
                factory,
                Size {
                    cx: max_dim as i32,
                    cy: max_dim as i32,
                },
                SIIGBF_THUMBNAILONLY,
                &mut hbitmap,
            );
            release(factory);

            if hr_img < 0 || hbitmap.is_null() {
                None
            } else {
                let decoded = hbitmap_to_rgba(hbitmap);
                DeleteObject(hbitmap);
                decoded
            }
        }
    }

    unsafe fn hbitmap_to_rgba(hbitmap: *mut c_void) -> Option<DecodedThumb> {
        let mut bmp: Bitmap = unsafe { std::mem::zeroed() };
        let got = unsafe {
            GetObjectW(
                hbitmap,
                std::mem::size_of::<Bitmap>() as i32,
                (&mut bmp as *mut Bitmap).cast(),
            )
        };
        if got == 0 || bmp.bm_width <= 0 || bmp.bm_height <= 0 {
            return None;
        }
        let w = bmp.bm_width as u32;
        let h = bmp.bm_height as u32;
        let pixel_count = (w as usize).checked_mul(h as usize)?;
        let byte_count = pixel_count.checked_mul(4)?;
        let mut bgra = vec![0u8; byte_count];

        let mut bmi = BitmapInfoHeader {
            bi_size: std::mem::size_of::<BitmapInfoHeader>() as u32,
            bi_width: bmp.bm_width,
            bi_height: -bmp.bm_height,
            bi_planes: 1,
            bi_bit_count: 32,
            bi_compression: 0,
            bi_size_image: byte_count as u32,
            bi_x_pels_per_meter: 0,
            bi_y_pels_per_meter: 0,
            bi_clr_used: 0,
            bi_clr_important: 0,
        };

        let hdc = unsafe { GetDC(std::ptr::null_mut()) };
        if hdc.is_null() {
            return None;
        }
        let rows = unsafe {
            GetDIBits(
                hdc,
                hbitmap,
                0,
                h,
                bgra.as_mut_ptr().cast(),
                &mut bmi,
                0,
            )
        };
        unsafe { ReleaseDC(std::ptr::null_mut(), hdc) };
        if rows <= 0 {
            return None;
        }

        let any_alpha = bgra.chunks_exact(4).any(|px| px[3] != 0);
        for px in bgra.chunks_exact_mut(4) {
            px.swap(0, 2);
            if !any_alpha {
                px[3] = 255;
            }
        }
        Some(DecodedThumb {
            width: w,
            height: h,
            rgba: bgra,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_file(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "vektor_thumb_test_{}_{}_{}",
            std::process::id(),
            nanos,
            name
        ))
    }

    #[test]
    fn classifies_photo_and_video_extensions() {
        assert!(is_thumb_candidate_ext("png"));
        assert!(is_thumb_candidate_ext(".JPG"));
        assert!(is_thumb_candidate_ext("webp"));
        assert!(is_thumb_candidate_ext("mp4"));
        assert!(is_thumb_candidate_ext("MOV"));
        assert!(!is_thumb_candidate_ext("rs"));
        assert!(!is_thumb_candidate_ext("pdf"));
        assert!(!is_thumb_candidate_ext(""));
    }

    #[test]
    fn decodes_and_downscales_real_png_and_rejects_corrupt_files() {
        let png_path = unique_temp_file("sample.png");
        let img = image::RgbaImage::from_fn(240, 120, |x, y| {
            image::Rgba([(x % 255) as u8, (y % 255) as u8, 200, 255])
        });
        image::DynamicImage::ImageRgba8(img)
            .save(&png_path)
            .expect("write test png");

        let decoded = decode_media_thumb(&png_path, "png").expect("png thumb decoded");
        assert!(decoded.width <= THUMB_MAX_DIM);
        assert!(decoded.height <= THUMB_MAX_DIM);
        assert_eq!(decoded.width, 192);
        assert_eq!(decoded.height, 96);
        assert_eq!(decoded.rgba.len(), 192 * 96 * 4);

        let cancelled = AtomicBool::new(true);
        assert!(decode_media_thumb_with_cancel(&png_path, "png", &cancelled).is_none());

        let bad_path = unique_temp_file("corrupt.png");
        std::fs::write(&bad_path, b"not a valid png image").expect("write corrupt");
        assert!(decode_media_thumb(&bad_path, "png").is_none());

        let _ = std::fs::remove_file(&png_path);
        let _ = std::fs::remove_file(&bad_path);
    }

    #[test]
    fn thumb_key_changes_with_mtime_or_size_and_clear_resets_generation() {
        let k1 = ThumbKey {
            path: PathBuf::from("/tmp/a.png"),
            modified_secs: 100,
            size_bytes: 500,
        };
        let k2 = ThumbKey {
            path: PathBuf::from("/tmp/a.png"),
            modified_secs: 101,
            size_bytes: 500,
        };
        let k3 = ThumbKey {
            path: PathBuf::from("/tmp/a.png"),
            modified_secs: 100,
            size_bytes: 501,
        };
        assert_ne!(k1, k2);
        assert_ne!(k1, k3);

        let mut cache = ThumbCache::new();
        let initial_gen = cache.generation;
        cache.insert_lru(k1.clone(), None);
        assert!(cache.entries.contains_key(&k1));
        cache.clear();
        assert!(cache.entries.is_empty());
        assert!(cache.lru_order.is_empty());
        assert!(cache.in_flight.is_empty());
        assert!(cache.generation > initial_gen);
    }

    #[test]
    fn lru_eviction_caps_cache_at_limit() {
        let mut cache = ThumbCache::new();
        for i in 0..(MAX_CACHED_THUMBS + 10) {
            let key = ThumbKey {
                path: PathBuf::from(format!("/tmp/file_{i}.png")),
                modified_secs: 1,
                size_bytes: i as u64,
            };
            cache.insert_lru(key, None);
        }
        assert_eq!(cache.entries.len(), MAX_CACHED_THUMBS);
        assert_eq!(cache.lru_order.len(), MAX_CACHED_THUMBS);
        assert!(!cache.entries.contains_key(&ThumbKey {
            path: PathBuf::from("/tmp/file_0.png"),
            modified_secs: 1,
            size_bytes: 0,
        }));
    }

    #[test]
    fn ext_classification_covers_photo_video_and_non_media() {
        assert_eq!(normalize_ext("  .JPeG "), "jpeg");
        assert!(is_photo_thumb_ext("webp"));
        assert!(!is_photo_thumb_ext("mp4"));
        assert!(is_thumb_candidate_ext("MP4"));
        assert!(!is_thumb_candidate_ext("txt"));
    }

    #[test]
    fn downscale_decoded_thumb_preserves_small_and_shrinks_large() {
        let small = DecodedThumb {
            width: 64,
            height: 32,
            rgba: vec![255u8; 64 * 32 * 4],
        };
        let kept = downscale_decoded_thumb(small, 128).unwrap();
        assert_eq!((kept.width, kept.height), (64, 32));

        let big = DecodedThumb {
            width: 400,
            height: 200,
            rgba: vec![128u8; 400 * 200 * 4],
        };
        let shrunk = downscale_decoded_thumb(big, 100).unwrap();
        assert!(shrunk.width <= 100 && shrunk.height <= 100);
        assert_eq!(shrunk.rgba.len(), (shrunk.width * shrunk.height * 4) as usize);
    }

    #[test]
    fn thumb_cache_poll_ignores_mismatched_rgba_buffers_without_panicking() {
        let ctx = egui::Context::default();
        let mut cache = ThumbCache::new();
        let bad_key = ThumbKey {
            path: PathBuf::from("/tmp/bad_thumb.png"),
            modified_secs: 1,
            size_bytes: 1,
        };
        cache.shared.0.lock().unwrap().ready.push(ReadyThumb {
            key: bad_key.clone(),
            generation: cache.generation,
            thumb: Some(DecodedThumb {
                width: 4,
                height: 4,
                rgba: vec![0u8; 7],
            }),
        });
        assert!(!cache.poll(&ctx));
        assert!(matches!(cache.entries.get(&bad_key), Some(None)));
    }

    #[test]
    fn decode_media_thumb_rejects_oversized_rgba_dimension_mismatch() {
        let malformed = DecodedThumb {
            width: 10,
            height: 10,
            rgba: vec![1, 2, 3],
        };
        assert!(downscale_decoded_thumb(malformed, 100).is_none());
    }
}
