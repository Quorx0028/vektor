use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Condvar, Mutex};

const MAX_CACHED_EXT_ICONS: usize = 512;
#[cfg_attr(target_os = "windows", allow(dead_code))]
const TARGET_ICON_PX: usize = 128;

#[derive(Debug, Clone)]
pub struct DecodedOsIcon {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

struct FetchedIcon {
    ext_key: String,
    icon: Option<DecodedOsIcon>,
}

struct WorkerState {
    shutdown: bool,
    requests: VecDeque<String>,
    completed: Vec<FetchedIcon>,
}

/// Asynchronous, bounded per-extension OS icon cache.
/// Fetches each unique file extension at most once on a background thread and stores a small
/// GPU texture (`~36x36` px), keeping memory bounded even across millions of files.
pub struct OsIconCache {
    textures: HashMap<String, Option<egui::TextureHandle>>,
    order: VecDeque<String>,
    requested: HashSet<String>,
    in_flight: usize,
    shared: Arc<(Mutex<WorkerState>, Condvar)>,
}

impl Default for OsIconCache {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for OsIconCache {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.shared.0.lock() {
            guard.shutdown = true;
            guard.requests.clear();
            self.shared.1.notify_all();
        }
    }
}

impl OsIconCache {
    pub fn new() -> Self {
        let shared = Arc::new((
            Mutex::new(WorkerState {
                shutdown: false,
                requests: VecDeque::new(),
                completed: Vec::new(),
            }),
            Condvar::new(),
        ));
        let shared_w = Arc::clone(&shared);
        std::thread::spawn(move || run_icon_worker(shared_w));

        Self {
            textures: HashMap::new(),
            order: VecDeque::new(),
            requested: HashSet::new(),
            in_flight: 0,
            shared,
        }
    }

    /// Returns cached OS texture handle for `ext` if already fetched and supported, or queues a
    /// one-time background fetch if not yet requested.
    pub fn get_or_request(&mut self, ext: &str) -> Option<&egui::TextureHandle> {
        let key = normalize_ext_key(ext);
        self.cached_or_request(key)
    }

    /// Returns the OS icon for a specific file/bundle *path* (e.g. a `.app`),
    /// fetched once in the background. Keyed by the full path so each
    /// application shows its own icon instead of a generic type icon. The
    /// worker treats keys starting with `/` as paths (see `run_icon_worker`).
    pub fn get_or_request_path(&mut self, path: &str) -> Option<&egui::TextureHandle> {
        self.cached_or_request(path.to_string())
    }

    fn cached_or_request(&mut self, key: String) -> Option<&egui::TextureHandle> {
        if let Some(entry) = self.textures.get(&key) {
            return entry.as_ref();
        }
        if !self.requested.contains(&key)
            && let Ok(mut guard) = self.shared.0.lock()
            && !guard.shutdown
            && guard.requests.len() < 128
            && self.requested.insert(key.clone())
        {
            guard.requests.push_back(key);
            self.in_flight += 1;
            self.shared.1.notify_one();
        }
        None
    }

    /// Drains newly fetched OS icons into GPU textures. Returns `true` when repaints are needed.
    pub fn poll(&mut self, ctx: &egui::Context) -> bool {
        let drained = if let Ok(mut guard) = self.shared.0.lock() {
            if guard.completed.is_empty() {
                Vec::new()
            } else {
                std::mem::take(&mut guard.completed)
            }
        } else {
            Vec::new()
        };

        let mut uploaded_any = false;
        for item in drained {
            self.in_flight = self.in_flight.saturating_sub(1);
            let handle = item.icon.and_then(|ico| {
                let img = crate::preview::rgba_to_color_image(ico.width, ico.height, &ico.rgba)?;
                uploaded_any = true;
                Some(ctx.load_texture(
                    format!("os_ext_icon_{}", item.ext_key),
                    img,
                    egui::TextureOptions::LINEAR.with_mipmap_mode(Some(egui::TextureFilter::Linear)),
                ))
            });

            if !self.textures.contains_key(&item.ext_key) {
                while self.order.len() >= MAX_CACHED_EXT_ICONS {
                    if let Some(evict) = self.order.pop_front() {
                        self.textures.remove(&evict);
                        self.requested.remove(&evict);
                    } else {
                        break;
                    }
                }
                self.order.push_back(item.ext_key.clone());
            }
            self.textures.insert(item.ext_key, handle);
        }

        uploaded_any || self.in_flight > 0
    }
}

fn normalize_ext_key(ext: &str) -> String {
    let clean = ext.trim().trim_start_matches('.').to_ascii_lowercase();
    if clean.is_empty() {
        String::from("_noext")
    } else if clean.len() > 24 {
        clean.chars().take(24).collect()
    } else {
        clean
    }
}

/// Fetches an icon for a specific path key. Only macOS has per-path bundle
/// icons (`.app`); other platforms return `None` (path keys are only ever
/// enqueued from macOS-gated UI code).
#[cfg(target_os = "macos")]
fn fetch_path_icon(key: &str) -> Option<DecodedOsIcon> {
    platform::fetch_icon_for_path(key)
}

#[cfg(not(target_os = "macos"))]
fn fetch_path_icon(_key: &str) -> Option<DecodedOsIcon> {
    None
}

fn run_icon_worker(shared: Arc<(Mutex<WorkerState>, Condvar)>) {
    let _platform_guard = platform::WorkerGuard::enter();

    loop {
        let ext_key = {
            let Ok(mut guard) = shared.0.lock() else {
                return;
            };
            loop {
                if guard.shutdown {
                    return;
                }
                if let Some(k) = guard.requests.pop_front() {
                    break k;
                }
                guard = match shared.1.wait(guard) {
                    Ok(g) => g,
                    Err(_) => return,
                };
            }
        };

        // Keys starting with '/' are file/bundle paths (e.g. a `.app`), fetched
        // per-path so each app shows its own icon; anything else is a file
        // extension. Catch panics from the fetcher so the worker survives and
        // `in_flight` still drains (via a `None` result) — an unwrapped panic
        // would kill the worker and leave `poll()` returning true forever (a
        // 60fps repaint loop with the icon never resolving).
        let icon = if ext_key.starts_with('/') {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                fetch_path_icon(&ext_key)
            }))
            .unwrap_or(None)
        } else {
            let raw_ext = if ext_key == "_noext" { "" } else { &ext_key };
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                platform::fetch_icon_for_extension(raw_ext)
            }))
            .unwrap_or(None)
        };

        if let Ok(mut guard) = shared.0.lock()
            && !guard.shutdown
        {
            guard.completed.push(FetchedIcon { ext_key, icon });
        }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::{DecodedOsIcon, TARGET_ICON_PX};
    use objc2::encode::{Encode, Encoding, RefEncode};
    use objc2::msg_send;
    use objc2::rc::{Retained, autoreleasepool};
    use objc2::runtime::{AnyClass, AnyObject};
    use std::ffi::{CStr, CString, c_void};

    #[repr(C)]
    struct CGImageOpaque {
        _private: [u8; 0],
    }

    unsafe impl RefEncode for CGImageOpaque {
        const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("CGImage", &[]));
    }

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

    unsafe impl Encode for CGPoint {
        const ENCODING: Encoding = Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
    }
    unsafe impl Encode for CGSize {
        const ENCODING: Encoding = Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]);
    }
    unsafe impl Encode for CGRect {
        const ENCODING: Encoding = Encoding::Struct("CGRect", &[CGPoint::ENCODING, CGSize::ENCODING]);
    }
    unsafe impl RefEncode for CGRect {
        const ENCODING_REF: Encoding = Encoding::Pointer(&Self::ENCODING);
    }

    // kCGImageAlphaPremultipliedLast (1) | kCGImageByteOrder32Big (4 << 12)
    const K_CG_BITMAP_RGBA32_BIG_PREMUL: u32 = 1 | (4 << 12);
    const K_CG_INTERPOLATION_HIGH: i32 = 3;

    #[link(name = "AppKit", kind = "framework")]
    unsafe extern "C" {}

    #[link(name = "UniformTypeIdentifiers", kind = "framework")]
    unsafe extern "C" {}

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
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
        fn CGContextSetInterpolationQuality(c: *mut c_void, quality: i32);
        fn CGContextDrawImage(c: *mut c_void, rect: CGRect, image: *mut CGImageOpaque);
    }

    pub struct WorkerGuard;
    impl WorkerGuard {
        pub fn enter() -> Self {
            Self
        }
    }

    fn cls(name: &CStr) -> Option<&'static AnyClass> {
        AnyClass::get(name)
    }

    pub fn fetch_icon_for_extension(ext: &str) -> Option<DecodedOsIcon> {
        autoreleasepool(|_| unsafe {
            let ws_cls = cls(c"NSWorkspace")?;
            let ns_str_cls = cls(c"NSString")?;
            let ws: Option<Retained<AnyObject>> = msg_send![ws_cls, sharedWorkspace];
            let ws = ws?;

            let mut ns_image: Option<Retained<AnyObject>> = None;
            if let Some(ut_cls) = cls(c"UTType") {
                let ut_obj: Option<Retained<AnyObject>> = if ext.is_empty() {
                    let data_id = c"public.data";
                    let s: Option<Retained<AnyObject>> =
                        msg_send![ns_str_cls, stringWithUTF8String: data_id.as_ptr()];
                    s.and_then(|ns_s| msg_send![ut_cls, typeWithIdentifier: &*ns_s])
                } else if let Ok(c_ext) = CString::new(ext) {
                    let s: Option<Retained<AnyObject>> =
                        msg_send![ns_str_cls, stringWithUTF8String: c_ext.as_ptr()];
                    s.and_then(|ns_s| msg_send![ut_cls, typeWithFilenameExtension: &*ns_s])
                } else {
                    None
                };

                if let Some(ut) = ut_obj {
                    ns_image = msg_send![&*ws, iconForContentType: &*ut];
                }
            }

            if ns_image.is_none()
                && let Ok(c_ext) = CString::new(ext)
            {
                let s: Option<Retained<AnyObject>> =
                    msg_send![ns_str_cls, stringWithUTF8String: c_ext.as_ptr()];
                if let Some(ns_s) = s {
                    ns_image = msg_send![&*ws, iconForFileType: &*ns_s];
                }
            }

            let img = ns_image?;
            nsimage_to_rgba(&img)
        })
    }

    /// Fetches the icon for a specific file/bundle path (e.g. a `.app`).
    /// Unlike `fetch_icon_for_extension` — which returns a generic icon for a
    /// file *type* — this returns the *actual* per-app icon via
    /// `NSWorkspace iconForFile:`, so each application shows its own artwork.
    pub fn fetch_icon_for_path(path: &str) -> Option<DecodedOsIcon> {
        autoreleasepool(|_| unsafe {
            let ws_cls = cls(c"NSWorkspace")?;
            let ns_str_cls = cls(c"NSString")?;
            let ws: Option<Retained<AnyObject>> = msg_send![ws_cls, sharedWorkspace];
            let ws = ws?;
            let c_path = CString::new(path).ok()?;
            let ns_path: Option<Retained<AnyObject>> =
                msg_send![ns_str_cls, stringWithUTF8String: c_path.as_ptr()];
            let ns_path = ns_path?;
            let ns_image: Option<Retained<AnyObject>> = msg_send![&*ws, iconForFile: &*ns_path];
            let img = ns_image?;
            nsimage_to_rgba(&img)
        })
    }

    /// Renders an `NSImage` into a `TARGET_ICON_PX` RGBA buffer for egui.
    fn nsimage_to_rgba(img: &AnyObject) -> Option<DecodedOsIcon> {
        // SAFETY: `img` is a valid retained NSImage and the CoreGraphics calls
        // below follow standard create/draw/release ownership; the bitmap
        // context is released on every path after creation.
        unsafe {
            let dim = TARGET_ICON_PX;
            let mut proposed = CGRect {
                origin: CGPoint { x: 0.0, y: 0.0 },
                size: CGSize {
                    width: dim as f64,
                    height: dim as f64,
                },
            };
            let nil_ctx: *const AnyObject = std::ptr::null();
            let nil_hints: *const AnyObject = std::ptr::null();
            let cg_img: *mut CGImageOpaque = msg_send![
                img,
                CGImageForProposedRect: &mut proposed,
                context: nil_ctx,
                hints: nil_hints
            ];
            if cg_img.is_null() {
                return None;
            }

            let mut rgba = vec![0u8; dim * dim * 4];
            let cs = CGColorSpaceCreateDeviceRGB();
            if cs.is_null() {
                return None;
            }
            let ctx = CGBitmapContextCreate(
                rgba.as_mut_ptr() as *mut c_void,
                dim,
                dim,
                8,
                dim * 4,
                cs,
                K_CG_BITMAP_RGBA32_BIG_PREMUL,
            );
            CGColorSpaceRelease(cs);
            if ctx.is_null() {
                return None;
            }

            CGContextSetInterpolationQuality(ctx, K_CG_INTERPOLATION_HIGH);
            CGContextDrawImage(
                ctx,
                CGRect {
                    origin: CGPoint { x: 0.0, y: 0.0 },
                    size: CGSize {
                        width: dim as f64,
                        height: dim as f64,
                    },
                },
                cg_img,
            );
            CGContextRelease(ctx);
            // NOTE: `cg_img` comes from `CGImageForProposedRect:context:hints:`,
            // which is `CF_RETURNS_NOT_RETAINED` — the caller must NOT release
            // it (the current autorelease pool owns it). The owned `cs`/`ctx`
            // above are released; `cg_img` deliberately is not.

            // Unpremultiply alpha cleanly for egui::ColorImage::from_rgba_unmultiplied.
            for px in rgba.as_chunks_mut::<4>().0 {
                let a = px[3];
                if a > 0 && a < 255 {
                    let af = a as u16;
                    px[0] = ((px[0] as u16 * 255 + af / 2) / af).min(255) as u8;
                    px[1] = ((px[1] as u16 * 255 + af / 2) / af).min(255) as u8;
                    px[2] = ((px[2] as u16 * 255 + af / 2) / af).min(255) as u8;
                }
            }

            Some(DecodedOsIcon {
                width: dim as u32,
                height: dim as u32,
                rgba,
            })
        }
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use super::DecodedOsIcon;
    use std::ffi::c_void;

    #[repr(C)]
    struct ShFileInfoW {
        h_icon: *mut c_void,
        i_icon: i32,
        dw_attributes: u32,
        sz_display_name: [u16; 260],
        sz_type_name: [u16; 80],
    }

    #[repr(C)]
    #[allow(dead_code)]
    struct IconInfo {
        f_icon: i32,
        x_hotspot: u32,
        y_hotspot: u32,
        hbm_mask: *mut c_void,
        hbm_color: *mut c_void,
    }

    #[repr(C)]
    #[allow(dead_code)]
    struct WinBitmap {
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
        fn SHGetFileInfoW(
            psz_path: *const u16,
            dw_file_attributes: u32,
            psfi: *mut ShFileInfoW,
            cb_file_info: u32,
            u_flags: u32,
        ) -> usize;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetIconInfo(h_icon: *mut c_void, piconinfo: *mut IconInfo) -> i32;
        fn DestroyIcon(h_icon: *mut c_void) -> i32;
        fn GetDC(h_wnd: *mut c_void) -> *mut c_void;
        fn ReleaseDC(h_wnd: *mut c_void, h_dc: *mut c_void) -> i32;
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
            lpbmi: *mut c_void,
            usage: u32,
        ) -> i32;
        fn DeleteObject(ho: *mut c_void) -> i32;
    }

    pub struct WorkerGuard(bool);
    impl WorkerGuard {
        pub fn enter() -> Self {
            const COINIT_APARTMENTTHREADED: u32 = 0x2;
            let hr = unsafe { CoInitializeEx(std::ptr::null_mut(), COINIT_APARTMENTTHREADED) };
            Self(hr == 0 || hr == 1)
        }
    }
    impl Drop for WorkerGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    pub fn fetch_icon_for_extension(ext: &str) -> Option<DecodedOsIcon> {
        const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
        const SHGFI_ICON: u32 = 0x0000_0100;
        const SHGFI_LARGEICON: u32 = 0x0000_0000;
        const SHGFI_USEFILEATTRIBUTES: u32 = 0x0000_0010;
        const DIB_RGB_COLORS: u32 = 0;

        let dummy = if ext.is_empty() {
            String::from("file")
        } else {
            format!("file.{ext}")
        };
        let wide: Vec<u16> = dummy.encode_utf16().chain(std::iter::once(0)).collect();

        let mut sfi = ShFileInfoW {
            h_icon: std::ptr::null_mut(),
            i_icon: 0,
            dw_attributes: 0,
            sz_display_name: [0u16; 260],
            sz_type_name: [0u16; 80],
        };

        let ok = unsafe {
            SHGetFileInfoW(
                wide.as_ptr(),
                FILE_ATTRIBUTE_NORMAL,
                &mut sfi,
                std::mem::size_of::<ShFileInfoW>() as u32,
                SHGFI_ICON | SHGFI_LARGEICON | SHGFI_USEFILEATTRIBUTES,
            )
        };
        if ok == 0 || sfi.h_icon.is_null() {
            return None;
        }

        let h_icon = sfi.h_icon;
        let out = unsafe { extract_hicon_rgba(h_icon, DIB_RGB_COLORS) };
        unsafe {
            let _ = DestroyIcon(h_icon);
        }
        out
    }

    unsafe fn extract_hicon_rgba(h_icon: *mut c_void, dib_rgb: u32) -> Option<DecodedOsIcon> {
        let mut info = IconInfo {
            f_icon: 0,
            x_hotspot: 0,
            y_hotspot: 0,
            hbm_mask: std::ptr::null_mut(),
            hbm_color: std::ptr::null_mut(),
        };
        if unsafe { GetIconInfo(h_icon, &mut info) } == 0 {
            return None;
        }

        let result = (|| {
            if info.hbm_color.is_null() {
                return None;
            }
            let mut bm = WinBitmap {
                bm_type: 0,
                bm_width: 0,
                bm_height: 0,
                bm_width_bytes: 0,
                bm_planes: 0,
                bm_bits_pixel: 0,
                bm_bits: std::ptr::null_mut(),
            };
            let got = unsafe {
                GetObjectW(
                    info.hbm_color,
                    std::mem::size_of::<WinBitmap>() as i32,
                    &mut bm as *mut _ as *mut c_void,
                )
            };
            if got == 0
                || bm.bm_width <= 0
                || bm.bm_height <= 0
                || bm.bm_width > 256
                || bm.bm_height > 256
            {
                return None;
            }

            let w = bm.bm_width as usize;
            let h = bm.bm_height as usize;
            let hdc = unsafe { GetDC(std::ptr::null_mut()) };
            if hdc.is_null() {
                return None;
            }

            let mut hdr = BitmapInfoHeader {
                bi_size: std::mem::size_of::<BitmapInfoHeader>() as u32,
                bi_width: bm.bm_width,
                bi_height: -bm.bm_height, // top-down DIB
                bi_planes: 1,
                bi_bit_count: 32,
                bi_compression: 0,
                bi_size_image: 0,
                bi_x_pels_per_meter: 0,
                bi_y_pels_per_meter: 0,
                bi_clr_used: 0,
                bi_clr_important: 0,
            };

            let mut bgra = vec![0u8; w * h * 4];
            let lines = unsafe {
                GetDIBits(
                    hdc,
                    info.hbm_color,
                    0,
                    h as u32,
                    bgra.as_mut_ptr() as *mut c_void,
                    &mut hdr as *mut _ as *mut c_void,
                    dib_rgb,
                )
            };

            let all_alpha_zero = bgra.as_chunks::<4>().0.iter().all(|px| px[3] == 0);
            let mut mask_bits = if all_alpha_zero && !info.hbm_mask.is_null() {
                let mut m = vec![0u8; w * h * 4];
                let _ = unsafe {
                    GetDIBits(
                        hdc,
                        info.hbm_mask,
                        0,
                        h as u32,
                        m.as_mut_ptr() as *mut c_void,
                        &mut hdr as *mut _ as *mut c_void,
                        dib_rgb,
                    )
                };
                Some(m)
            } else {
                None
            };

            unsafe {
                let _ = ReleaseDC(std::ptr::null_mut(), hdc);
            }
            if lines == 0 {
                return None;
            }

            for (idx, px) in bgra.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                px.swap(0, 2); // BGRA -> RGBA
                if let Some(ref mut mask) = mask_bits {
                    // Monochrome AND mask: 0 = opaque icon pixel, non-zero = transparent.
                    let m_idx = idx * 4;
                    px[3] = if mask.get(m_idx).copied().unwrap_or(255) == 0 {
                        255
                    } else {
                        0
                    };
                }
            }

            Some(DecodedOsIcon {
                width: w as u32,
                height: h as u32,
                rgba: bgra,
            })
        })();

        unsafe {
            if !info.hbm_color.is_null() {
                let _ = DeleteObject(info.hbm_color);
            }
            if !info.hbm_mask.is_null() {
                let _ = DeleteObject(info.hbm_mask);
            }
        }
        result
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::{DecodedOsIcon, TARGET_ICON_PX};
    use std::collections::HashMap;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::OnceLock;

    static LINUX_MIME_MAP: OnceLock<HashMap<String, String>> = OnceLock::new();
    static LINUX_ICON_INDEX: OnceLock<HashMap<String, PathBuf>> = OnceLock::new();

    pub struct WorkerGuard;
    impl WorkerGuard {
        pub fn enter() -> Self {
            Self
        }
    }

    fn mime_map() -> &'static HashMap<String, String> {
        LINUX_MIME_MAP.get_or_init(|| {
            let mut map = HashMap::new();
            if let Ok(globs) = fs::read_to_string("/usr/share/mime/globs2") {
                for line in globs.lines() {
                    if line.starts_with('#') {
                        continue;
                    }
                    let mut parts = line.split(':');
                    let (_weight, Some(mime), Some(pat)) =
                        (parts.next(), parts.next(), parts.next())
                    else {
                        continue;
                    };
                    if let Some(ext) = pat.strip_prefix("*.")
                        && !ext.contains(['*', '?', '.', '['])
                    {
                        map.entry(ext.to_ascii_lowercase())
                            .or_insert_with(|| mime.replace('/', "-"));
                    }
                }
            }
            if let Ok(mimes) = fs::read_to_string("/etc/mime.types") {
                for line in mimes.lines() {
                    let trimmed = line.trim();
                    if trimmed.is_empty() || trimmed.starts_with('#') {
                        continue;
                    }
                    let mut toks = trimmed.split_whitespace();
                    let Some(mime) = toks.next() else {
                        continue;
                    };
                    let icon_name = mime.replace('/', "-");
                    for ext in toks {
                        map.entry(ext.to_ascii_lowercase())
                            .or_insert_with(|| icon_name.clone());
                    }
                }
            }
            map
        })
    }

    fn icon_index() -> &'static HashMap<String, PathBuf> {
        LINUX_ICON_INDEX.get_or_init(|| {
            let mut index = HashMap::new();
            let mut roots = vec![
                PathBuf::from("/usr/share/icons"),
                PathBuf::from("/usr/local/share/icons"),
            ];
            if let Some(home) = dirs::data_local_dir() {
                roots.push(home.join("icons"));
            }
            let themes = ["Yaru", "Adwaita", "breeze", "Papirus", "Mint-Y", "hicolor"];
            let sizes = ["128x128", "64x64", "48x48", "32x32", "24x24"];

            for root in roots {
                for theme in themes {
                    for sz in sizes {
                        let dir = root.join(theme).join(sz).join("mimetypes");
                        if let Ok(rd) = fs::read_dir(&dir) {
                            for entry in rd.flatten() {
                                let p = entry.path();
                                if p.extension()
                                    .and_then(|e| e.to_str())
                                    .is_some_and(|e| e.eq_ignore_ascii_case("png"))
                                    && let Some(stem) = p.file_stem().and_then(|s| s.to_str())
                                {
                                    index.entry(stem.to_ascii_lowercase()).or_insert(p);
                                }
                            }
                        }
                    }
                }
            }
            index
        })
    }

    pub fn fetch_icon_for_extension(ext: &str) -> Option<DecodedOsIcon> {
        let icons = icon_index();
        if icons.is_empty() {
            return None;
        }
        let mut candidates: Vec<String> = Vec::new();
        if !ext.is_empty() {
            if let Some(mime_icon) = mime_map().get(ext) {
                candidates.push(mime_icon.clone());
                if let Some((major, _)) = mime_icon.split_once('-') {
                    candidates.push(format!("{major}-x-generic"));
                }
            }
        } else {
            candidates.push(String::from("text-x-generic"));
        }

        for cand in candidates {
            if let Some(path) = icons.get(&cand)
                && let Ok(reader) = image::ImageReader::open(path)
                && let Ok(mut reader) = reader.with_guessed_format()
            {
                let mut limits = image::Limits::default();
                limits.max_image_width = Some(512);
                limits.max_image_height = Some(512);
                limits.max_alloc = Some(4 * 1024 * 1024);
                reader.limits(limits);
                if let Ok(img) = reader.decode() {
                    let dim = TARGET_ICON_PX as u32;
                    let resized = if img.width() != dim || img.height() != dim {
                        img.resize_exact(dim, dim, image::imageops::FilterType::Lanczos3)
                    } else {
                        img
                    };
                    let rgba = resized.to_rgba8();
                    return Some(DecodedOsIcon {
                        width: rgba.width(),
                        height: rgba.height(),
                        rgba: rgba.into_raw(),
                    });
                }
            }
        }
        None
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
mod platform {
    use super::DecodedOsIcon;

    pub struct WorkerGuard;
    impl WorkerGuard {
        pub fn enter() -> Self {
            Self
        }
    }

    pub fn fetch_icon_for_extension(_ext: &str) -> Option<DecodedOsIcon> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ext_key_normalization_caps_and_isolates_noext() {
        assert_eq!(normalize_ext_key(""), "_noext");
        assert_eq!(normalize_ext_key("  .PDF "), "pdf");
        assert_eq!(normalize_ext_key("mp3"), "mp3");
        assert_eq!(normalize_ext_key(&"a".repeat(64)).len(), 24);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_fetches_native_extension_icon() {
        for ext in ["pdf", "", "zxq_unknown_991", "тест"] {
            let icon = platform::fetch_icon_for_extension(ext)
                .unwrap_or_else(|| panic!("icon missing for ext '{ext}'"));
            assert_eq!(icon.width, TARGET_ICON_PX as u32);
            assert_eq!(icon.height, TARGET_ICON_PX as u32);
            assert_eq!(icon.rgba.len(), TARGET_ICON_PX * TARGET_ICON_PX * 4);
            assert!(icon.rgba.as_chunks::<4>().0.iter().any(|px| px[3] > 20));
        }
    }

    #[test]
    fn ext_key_normalization_handles_dot_whitespace_and_unicode() {
        assert_eq!(normalize_ext_key(" . "), "_noext");
        assert_eq!(normalize_ext_key(".Tar.GZ"), "tar.gz");
        let long_ru = "Ж".repeat(40);
        let key = normalize_ext_key(&long_ru);
        assert_eq!(key.chars().count(), 24);
        assert!(key.chars().all(|c| c == 'Ж'));
    }

    #[test]
    fn os_icon_cache_lru_evicts_oldest_when_exceeding_limit() {
        let ctx = egui::Context::default();
        let mut cache = OsIconCache::new();
        {
            let mut st = cache.shared.0.lock().unwrap();
            for i in 0..(MAX_CACHED_EXT_ICONS + 5) {
                st.completed.push(FetchedIcon {
                    ext_key: format!("ext_{i}"),
                    icon: None,
                });
            }
        }
        assert!(!cache.poll(&ctx));
        assert_eq!(cache.order.len(), MAX_CACHED_EXT_ICONS);
        assert!(!cache.textures.contains_key("ext_0"));
        assert!(cache.textures.contains_key(&format!("ext_{}", MAX_CACHED_EXT_ICONS + 4)));
    }

    #[test]
    fn os_icon_cache_poll_rejects_invalid_rgba_dimensions() {
        let ctx = egui::Context::default();
        let mut cache = OsIconCache::new();
        cache.shared.0.lock().unwrap().completed.push(FetchedIcon {
            ext_key: String::from("bad"),
            icon: Some(DecodedOsIcon {
                width: 8,
                height: 8,
                rgba: vec![0u8; 10],
            }),
        });
        assert!(!cache.poll(&ctx));
        assert!(matches!(cache.textures.get("bad"), Some(None)));
    }

    #[test]
    fn os_icon_cache_poll_uploads_valid_icon_and_updates_in_flight() {
        let ctx = egui::Context::default();
        let mut cache = OsIconCache::new();
        cache.in_flight = 1;
        cache.requested.insert(String::from("ok"));
        cache.shared.0.lock().unwrap().completed.push(FetchedIcon {
            ext_key: String::from("ok"),
            icon: Some(DecodedOsIcon {
                width: 2,
                height: 2,
                rgba: vec![255u8; 16],
            }),
        });
        assert!(cache.poll(&ctx));
        assert_eq!(cache.in_flight, 0);
        assert!(matches!(cache.textures.get("ok"), Some(Some(_))));
    }
}
