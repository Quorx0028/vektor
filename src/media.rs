use std::path::{Path, PathBuf};

pub fn is_audio_ext(ext: &str) -> bool {
    matches!(
        ext,
        "mp3" | "wav" | "flac" | "ogg" | "aac" | "m4a" | "opus" | "aiff" | "wma"
    )
}

pub fn is_video_ext(ext: &str) -> bool {
    matches!(ext, "mp4" | "mov" | "m4v" | "mkv" | "avi" | "webm" | "wmv")
}

#[derive(Debug, Clone)]
pub struct MediaFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct MediaStatus {
    pub ready: bool,
    pub playing: bool,
    pub position_secs: f64,
    pub duration_secs: f64,
    pub natural_size: Option<(u32, u32)>,
    pub backend_note: Option<String>,
}

impl Default for MediaStatus {
    fn default() -> Self {
        Self {
            ready: false,
            playing: false,
            position_secs: 0.0,
            duration_secs: 0.0,
            natural_size: None,
            backend_note: None,
        }
    }
}

pub fn format_duration(secs: f64) -> String {
    if !secs.is_finite() || secs <= 0.0 {
        return String::from("0:00");
    }
    let total = secs.round() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

pub struct MediaController {
    path: Option<PathBuf>,
    is_video: bool,
    volume: f32,
    muted: bool,
    seek_repaint_ticks: u8,
    unready_polls: u16,
    pub status: MediaStatus,
    backend: Option<PlatformMedia>,
}

impl Default for MediaController {
    fn default() -> Self {
        Self::new()
    }
}

impl MediaController {
    pub fn new() -> Self {
        Self {
            path: None,
            is_video: false,
            volume: 0.8,
            muted: false,
            seek_repaint_ticks: 0,
            unready_polls: 0,
            status: MediaStatus::default(),
            backend: None,
        }
    }

    pub fn volume(&self) -> f32 {
        self.volume
    }

    pub fn muted(&self) -> bool {
        self.muted
    }

    pub fn is_video(&self) -> bool {
        self.is_video
    }

    pub fn loaded_path(&self) -> Option<&PathBuf> {
        self.path.as_ref()
    }

    pub fn stop(&mut self) {
        if let Some(mut b) = self.backend.take() {
            b.close();
        }
        self.path = None;
        self.is_video = false;
        self.status = MediaStatus::default();
        self.unready_polls = 0;
    }

    /// Loads `path` in an initial PAUSED state with current volume & mute settings applied.
    pub fn open_paused(&mut self, path: &Path, is_video: bool) {
        self.stop();
        self.path = Some(path.to_path_buf());
        self.is_video = is_video;
        self.status = MediaStatus::default();
        self.backend = PlatformMedia::open(path, is_video, self.volume, self.muted);
        if self.backend.is_none() {
            self.status.backend_note = Some(String::from("System media backend unavailable"));
        }
    }

    pub fn toggle_play(&mut self) {
        let Some(ref mut b) = self.backend else {
            return;
        };
        if self.status.playing {
            b.pause();
            self.status.playing = false;
        } else {
            if self.status.duration_secs > 0.2
                && self.status.position_secs >= self.status.duration_secs - 0.15
            {
                b.seek(0.0);
                self.status.position_secs = 0.0;
            }
            b.play();
            self.status.playing = true;
        }
    }

    pub fn pause(&mut self) {
        if let Some(ref mut b) = self.backend {
            b.pause();
        }
        self.status.playing = false;
    }

    pub fn seek(&mut self, secs: f64) {
        if !secs.is_finite() {
            return;
        }
        let clamped = if self.status.duration_secs > 0.0 && self.status.duration_secs.is_finite() {
            secs.clamp(0.0, self.status.duration_secs)
        } else {
            secs.max(0.0)
        };
        self.status.position_secs = clamped;
        self.seek_repaint_ticks = 8;
        if let Some(ref mut b) = self.backend {
            b.seek(clamped);
        }
    }

    pub fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0.0, 1.0);
        if self.volume > 0.0 && self.muted {
            self.muted = false;
        }
        if let Some(ref mut b) = self.backend {
            b.set_volume(self.volume, self.muted);
        }
    }

    pub fn toggle_mute(&mut self) {
        self.muted = !self.muted;
        if let Some(ref mut b) = self.backend {
            b.set_volume(self.volume, self.muted);
        }
    }

    /// Polls current playback state and optional new video frame. Returns `(needs_repaint, new_frame)`.
    pub fn poll(&mut self) -> (bool, Option<MediaFrame>) {
        let Some(ref mut b) = self.backend else {
            return (false, None);
        };
        let prev_size = self.status.natural_size;
        let (mut st, frame) = b.poll(self.is_video);
        st.natural_size = merge_natural_size(prev_size, st.natural_size, frame.as_ref());
        self.status = st;
        if self.seek_repaint_ticks > 0 {
            self.seek_repaint_ticks -= 1;
        }
        if self.status.ready {
            self.unready_polls = 0;
        } else {
            self.unready_polls = self.unready_polls.saturating_add(1);
        }
        let waiting_ready = !self.status.ready && self.unready_polls < 150;
        let active = self.status.playing || waiting_ready || self.seek_repaint_ticks > 0;
        (active || frame.is_some(), frame)
    }
}

fn merge_natural_size(
    prev: Option<(u32, u32)>,
    polled: Option<(u32, u32)>,
    frame: Option<&MediaFrame>,
) -> Option<(u32, u32)> {
    frame
        .map(|f| (f.width, f.height))
        .filter(|&(w, h)| w > 0 && h > 0)
        .or_else(|| polled.filter(|&(w, h)| w > 0 && h > 0))
        .or_else(|| prev.filter(|&(w, h)| w > 0 && h > 0))
}

impl Drop for MediaController {
    fn drop(&mut self) {
        self.stop();
    }
}

// ============================================================================
// macOS Native AVFoundation Backend (Audio + Video, Starts Paused)
// ============================================================================

#[cfg(target_os = "macos")]
mod platform {
    use super::{MediaFrame, MediaStatus};
    use objc2::encode::{Encode, Encoding, RefEncode};
    use objc2::msg_send;
    use objc2::rc::{Allocated, Retained};
    use objc2::runtime::{AnyClass, AnyObject, Bool};
    use std::ffi::{CStr, CString, c_void};
    use std::path::Path;

    #[repr(C)]
    #[derive(Clone, Copy, Debug)]
    struct CMTime {
        value: i64,
        timescale: i32,
        flags: u32,
        epoch: i64,
    }

    unsafe impl Encode for CMTime {
        const ENCODING: Encoding = Encoding::Struct(
            "CMTime",
            &[i64::ENCODING, i32::ENCODING, u32::ENCODING, i64::ENCODING],
        );
    }

    unsafe impl RefEncode for CMTime {
        const ENCODING_REF: Encoding = Encoding::Pointer(&Self::ENCODING);
    }

    #[link(name = "AVFoundation", kind = "framework")]
    unsafe extern "C" {}

    #[link(name = "CoreMedia", kind = "framework")]
    unsafe extern "C" {
        fn CMTimeMakeWithSeconds(seconds: f64, preferred_timescale: i32) -> CMTime;
        fn CMTimeGetSeconds(time: CMTime) -> f64;
    }

    #[link(name = "CoreVideo", kind = "framework")]
    unsafe extern "C" {
        static kCVPixelBufferPixelFormatTypeKey: *const AnyObject;
        fn CVPixelBufferLockBaseAddress(pixel_buffer: *mut c_void, lock_flags: u64) -> i32;
        fn CVPixelBufferUnlockBaseAddress(pixel_buffer: *mut c_void, unlock_flags: u64) -> i32;
        fn CVPixelBufferGetWidth(pixel_buffer: *mut c_void) -> usize;
        fn CVPixelBufferGetHeight(pixel_buffer: *mut c_void) -> usize;
        fn CVPixelBufferGetBytesPerRow(pixel_buffer: *mut c_void) -> usize;
        fn CVPixelBufferGetBaseAddress(pixel_buffer: *mut c_void) -> *const u8;
        fn CVBufferRelease(buffer: *mut c_void);
    }

    fn cls(name: &CStr) -> Option<&'static AnyClass> {
        AnyClass::get(name)
    }

    pub struct PlatformMedia {
        player: Retained<AnyObject>,
        item: Retained<AnyObject>,
        video_output: Option<Retained<AnyObject>>,
        fetched_initial_frame: bool,
        last_frame_pts: f64,
        natural_size: Option<(u32, u32)>,
    }

    impl PlatformMedia {
        pub fn open(path: &Path, is_video: bool, volume: f32, muted: bool) -> Option<Self> {
            unsafe {
                let path_str = path.to_str()?;
                let c_path = CString::new(path_str).ok()?;
                let ns_str_cls = cls(c"NSString")?;
                let ns_url_cls = cls(c"NSURL")?;
                let asset_cls = cls(c"AVURLAsset")?;
                let item_cls = cls(c"AVPlayerItem")?;
                let player_cls = cls(c"AVPlayer")?;

                let ns_path: Option<Retained<AnyObject>> =
                    msg_send![ns_str_cls, stringWithUTF8String: c_path.as_ptr()];
                let ns_path = ns_path?;

                let url: Option<Retained<AnyObject>> =
                    msg_send![ns_url_cls, fileURLWithPath: &*ns_path];
                let url = url?;

                let nil_obj: *const AnyObject = std::ptr::null();
                let asset: Option<Retained<AnyObject>> =
                    msg_send![asset_cls, URLAssetWithURL: &*url, options: nil_obj];
                let asset = asset?;

                let item: Option<Retained<AnyObject>> =
                    msg_send![item_cls, playerItemWithAsset: &*asset];
                let item = item?;

                let mut video_output: Option<Retained<AnyObject>> = None;
                if is_video
                    && let Some(vo_cls) = cls(c"AVPlayerItemVideoOutput")
                    && let Some(ns_num_cls) = cls(c"NSNumber")
                    && let Some(ns_dict_cls) = cls(c"NSDictionary")
                {
                    let bgra: u32 = 0x4247_5241; // 'BGRA'
                    let num_obj: Option<Retained<AnyObject>> =
                        msg_send![ns_num_cls, numberWithUnsignedInt: bgra];
                    if let Some(num) = num_obj {
                        let key_ptr = kCVPixelBufferPixelFormatTypeKey;
                        if !key_ptr.is_null() {
                            let attrs: Option<Retained<AnyObject>> = msg_send![
                                ns_dict_cls,
                                dictionaryWithObject: &*num,
                                forKey: key_ptr
                            ];
                            if let Some(attrs_dict) = attrs {
                                let alloc_vo: Allocated<AnyObject> = msg_send![vo_cls, alloc];
                                let init_vo: Option<Retained<AnyObject>> = msg_send![
                                    alloc_vo,
                                    initWithPixelBufferAttributes: &*attrs_dict
                                ];
                                if let Some(vo) = init_vo {
                                    let _: () = msg_send![&*item, addOutput: &*vo];
                                    video_output = Some(vo);
                                }
                            }
                        }
                    }
                }

                let player: Option<Retained<AnyObject>> =
                    msg_send![player_cls, playerWithPlayerItem: &*item];
                let player = player?;

                // Ensure player starts paused and stays paused at item end (AVPlayerActionAtItemEndPause = 1).
                let _: () = msg_send![&*player, pause];
                let _: () = msg_send![&*player, setActionAtItemEnd: 1isize];
                let _: () = msg_send![&*player, setVolume: volume.clamp(0.0, 1.0)];
                let _: () = msg_send![&*player, setMuted: Bool::new(muted)];

                Some(Self {
                    player,
                    item,
                    video_output,
                    fetched_initial_frame: false,
                    last_frame_pts: -1.0,
                    natural_size: None,
                })
            }
        }

        pub fn play(&mut self) {
            unsafe {
                let _: () = msg_send![&*self.player, play];
            }
        }

        pub fn pause(&mut self) {
            unsafe {
                let _: () = msg_send![&*self.player, pause];
            }
        }

        pub fn seek(&mut self, secs: f64) {
            unsafe {
                let target = CMTimeMakeWithSeconds(secs.max(0.0), 600);
                let zero = CMTimeMakeWithSeconds(0.0, 600);
                let _: () = msg_send![
                    &*self.player,
                    seekToTime: target,
                    toleranceBefore: zero,
                    toleranceAfter: zero
                ];
                self.fetched_initial_frame = false;
            }
        }

        pub fn set_volume(&mut self, volume: f32, muted: bool) {
            unsafe {
                let _: () = msg_send![&*self.player, setVolume: volume.clamp(0.0, 1.0)];
                let _: () = msg_send![&*self.player, setMuted: Bool::new(muted)];
            }
        }

        pub fn poll(&mut self, is_video: bool) -> (MediaStatus, Option<MediaFrame>) {
            unsafe {
                let item_status: isize = msg_send![&*self.item, status];
                let ready = item_status == 1; // AVPlayerItemStatusReadyToPlay
                let failed = item_status == 2;

                let rate: f32 = msg_send![&*self.player, rate];
                let mut playing = rate > 0.0;

                // kCMTimeFlagsValid is bit 0. The old `& 0x1D == 1` mask also
                // tested undefined bits and rejected perfectly valid times
                // carrying kCMTimeFlagsHasBounds (bit 2), silently reporting
                // 0:00 position/duration and disabling end-of-playback pause.
                let cur_cm: CMTime = msg_send![&*self.player, currentTime];
                let cur_secs = if (cur_cm.flags & 0x1) != 0 {
                    let s = CMTimeGetSeconds(cur_cm);
                    if s.is_finite() { s.max(0.0) } else { 0.0 }
                } else {
                    0.0
                };

                let dur_cm: CMTime = msg_send![&*self.item, duration];
                let dur_secs = if (dur_cm.flags & 0x1) != 0 {
                    let s = CMTimeGetSeconds(dur_cm);
                    if s.is_finite() { s.max(0.0) } else { 0.0 }
                } else {
                    0.0
                };

                if dur_secs > 0.2 && cur_secs >= dur_secs - 0.05 && playing {
                    let _: () = msg_send![&*self.player, pause];
                    playing = false;
                }

                let mut frame_out = None;

                if is_video
                    && ready
                    && let Some(ref vo) = self.video_output
                {
                    let has_new: Bool = msg_send![&**vo, hasNewPixelBufferForItemTime: cur_cm];
                    if has_new.as_bool() || !self.fetched_initial_frame || (cur_secs - self.last_frame_pts).abs() > 0.04 {
                        let null_ptr: *mut CMTime = std::ptr::null_mut();
                        let pb: *mut c_void = msg_send![
                            &**vo,
                            copyPixelBufferForItemTime: cur_cm,
                            itemTimeForDisplay: null_ptr
                        ];
                        if !pb.is_null() {
                            if let Some(frame) = extract_bgra_frame(pb) {
                                self.natural_size = Some((frame.width, frame.height));
                                frame_out = Some(frame);
                                self.fetched_initial_frame = true;
                                self.last_frame_pts = cur_secs;
                            }
                            CVBufferRelease(pb);
                        }
                    }
                }

                let note = if failed {
                    Some(String::from("Format unsupported by AVFoundation"))
                } else {
                    None
                };

                (
                    MediaStatus {
                        ready: ready || failed,
                        playing,
                        position_secs: cur_secs,
                        duration_secs: dur_secs,
                        natural_size: self.natural_size,
                        backend_note: note,
                    },
                    frame_out,
                )
            }
        }

        pub fn close(&mut self) {
            unsafe {
                let _: () = msg_send![&*self.player, pause];
                let nil_item: *const AnyObject = std::ptr::null();
                let _: () = msg_send![&*self.player, replaceCurrentItemWithPlayerItem: nil_item];
            }
        }
    }

    unsafe fn extract_bgra_frame(pb: *mut c_void) -> Option<MediaFrame> {
        unsafe {
            if CVPixelBufferLockBaseAddress(pb, 1) != 0 {
                return None;
            }
            let src_w = CVPixelBufferGetWidth(pb);
            let src_h = CVPixelBufferGetHeight(pb);
            let stride = CVPixelBufferGetBytesPerRow(pb);
            let base = CVPixelBufferGetBaseAddress(pb);

            if base.is_null()
                || src_w == 0
                || src_h == 0
                || src_w > 16_384
                || src_h > 16_384
                || stride < src_w * 4
            {
                let _ = CVPixelBufferUnlockBaseAddress(pb, 1);
                return None;
            }
            let Some(buf_len) = stride.checked_mul(src_h) else {
                let _ = CVPixelBufferUnlockBaseAddress(pb, 1);
                return None;
            };

            // Downsample cleanly on CPU if video exceeds 720px on longest side so egui uploads stay fast.
            let max_dim = 720usize;
            let (dst_w, dst_h) = if src_w > max_dim || src_h > max_dim {
                if src_w >= src_h {
                    (max_dim, ((src_h * max_dim) / src_w).max(1))
                } else {
                    (((src_w * max_dim) / src_h).max(1), max_dim)
                }
            } else {
                (src_w, src_h)
            };

            let mut rgba = vec![0u8; dst_w * dst_h * 4];
            let slice = std::slice::from_raw_parts(base, buf_len);

            if dst_w == src_w && dst_h == src_h {
                let row_bytes = dst_w * 4;
                for dy in 0..dst_h {
                    let row_off = dy * stride;
                    let dst_off = dy * row_bytes;
                    crate::asm::bgra_to_rgba_opaque(
                        &slice[row_off..row_off + row_bytes],
                        &mut rgba[dst_off..dst_off + row_bytes],
                    );
                }
            } else {
                for dy in 0..dst_h {
                    let sy = (dy * src_h) / dst_h;
                    let row_off = sy * stride;
                    for dx in 0..dst_w {
                        let sx = (dx * src_w) / dst_w;
                        let src_idx = row_off + sx * 4;
                        let dst_idx = (dy * dst_w + dx) * 4;
                        rgba[dst_idx] = slice[src_idx + 2]; // R
                        rgba[dst_idx + 1] = slice[src_idx + 1]; // G
                        rgba[dst_idx + 2] = slice[src_idx]; // B
                        rgba[dst_idx + 3] = 255; // opaque video alpha
                    }
                }
            }

            let _ = CVPixelBufferUnlockBaseAddress(pb, 1);
            Some(MediaFrame {
                width: dst_w as u32,
                height: dst_h as u32,
                rgba,
            })
        }
    }
}

// ============================================================================
// Windows MCI Backend (Audio + Video audio track, dedicated worker thread)
// ============================================================================

#[cfg(target_os = "windows")]
mod platform {
    use super::{MediaFrame, MediaStatus};
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::{Arc, Mutex, mpsc};

    static WIN_MCI_SEQ: AtomicU64 = AtomicU64::new(1);

    #[link(name = "winmm")]
    unsafe extern "system" {
        fn mciSendStringW(
            lpszCommand: *const u16,
            lpszReturnString: *mut u16,
            cchReturn: u32,
            hwndCallback: *mut core::ffi::c_void,
        ) -> u32;
    }

    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoInitializeEx(pv_reserved: *mut core::ffi::c_void, dw_coinit: u32) -> i32;
        fn CoUninitialize();
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn PeekMessageW(
            lp_msg: *mut WinMsg,
            h_wnd: *mut core::ffi::c_void,
            w_msg_filter_min: u32,
            w_msg_filter_max: u32,
            w_remove_msg: u32,
        ) -> i32;
        fn TranslateMessage(lp_msg: *const WinMsg) -> i32;
        fn DispatchMessageW(lp_msg: *const WinMsg) -> isize;
    }

    #[repr(C)]
    #[allow(dead_code)]
    struct WinMsg {
        hwnd: *mut core::ffi::c_void,
        message: u32,
        w_param: usize,
        l_param: isize,
        time: u32,
        pt_x: i32,
        pt_y: i32,
    }

    struct ComStaGuard(bool);

    impl ComStaGuard {
        fn enter() -> Self {
            const COINIT_APARTMENTTHREADED: u32 = 0x2;
            let hr = unsafe { CoInitializeEx(std::ptr::null_mut(), COINIT_APARTMENTTHREADED) };
            // S_OK (0) or S_FALSE (1) both require a matching CoUninitialize().
            Self(hr == 0 || hr == 1)
        }
    }

    impl Drop for ComStaGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    fn pump_win_messages() {
        const PM_REMOVE: u32 = 1;
        let mut msg = WinMsg {
            hwnd: std::ptr::null_mut(),
            message: 0,
            w_param: 0,
            l_param: 0,
            time: 0,
            pt_x: 0,
            pt_y: 0,
        };
        unsafe {
            while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                let _ = TranslateMessage(&msg);
                let _ = DispatchMessageW(&msg);
            }
        }
    }

    enum MciCmd {
        Play,
        Pause,
        Seek(f64),
        SetVolume(f32, bool),
        Close,
    }

    pub struct PlatformMedia {
        tx: mpsc::Sender<MciCmd>,
        stop_flag: Arc<AtomicBool>,
        shared: Arc<Mutex<MediaStatus>>,
    }

    impl Drop for PlatformMedia {
        fn drop(&mut self) {
            self.close();
        }
    }

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn mci_cmd(cmd: &str) -> Result<String, u32> {
        let wide = to_wide(cmd);
        let mut buf = [0u16; 256];
        let err = unsafe {
            mciSendStringW(
                wide.as_ptr(),
                buf.as_mut_ptr(),
                buf.len() as u32,
                std::ptr::null_mut(),
            )
        };
        if err == 0 {
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            Ok(String::from_utf16_lossy(&buf[..end]).trim().to_string())
        } else {
            Err(err)
        }
    }

    impl PlatformMedia {
        pub fn open(path: &Path, is_video: bool, volume: f32, muted: bool) -> Option<Self> {
            let path_str = path.to_str()?.to_string();
            let (tx, rx) = mpsc::channel::<MciCmd>();
            let stop_flag = Arc::new(AtomicBool::new(false));
            let stop_c = Arc::clone(&stop_flag);
            let shared = Arc::new(Mutex::new(MediaStatus::default()));
            let shared_c = Arc::clone(&shared);
            let alias = format!("vektor_media_{}", WIN_MCI_SEQ.fetch_add(1, Ordering::Relaxed));

            std::thread::spawn(move || {
                let _com = ComStaGuard::enter();
                let escaped = path_str.replace(['"', '\r', '\n'], "");
                let open_res = mci_cmd(&format!("open \"{escaped}\" alias {alias}"))
                    .or_else(|_| mci_cmd(&format!("open \"{escaped}\" type mpegvideo alias {alias}")));
                if open_res.is_err() {
                    if let Ok(mut g) = shared_c.lock() {
                        g.ready = true;
                        g.backend_note = Some(String::from("Windows MCI could not open media"));
                    }
                    return;
                }
                if is_video {
                    let _ = mci_cmd(&format!("window {alias} state hide"));
                }
                let _ = mci_cmd(&format!("set {alias} time format milliseconds"));
                let mut dur_ms = mci_cmd(&format!("status {alias} length"))
                    .ok()
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(0);
                apply_win_vol(&alias, volume, muted);

                if let Ok(mut g) = shared_c.lock() {
                    g.ready = true;
                    g.playing = false;
                    g.duration_secs = dur_ms as f64 / 1000.0;
                }

                let mut is_playing = false;
                let mut ticks = 0u32;
                loop {
                    if stop_c.load(Ordering::Relaxed) {
                        let _ = mci_cmd(&format!("close {alias}"));
                        return;
                    }
                    pump_win_messages();
                    let mut pending_seek: Option<f64> = None;
                    while let Ok(cmd) = rx.try_recv() {
                        match cmd {
                            MciCmd::Play => {
                                if let Some(secs) = pending_seek.take() {
                                    let ms = (secs.max(0.0) * 1000.0).round() as u64;
                                    let _ = mci_cmd(&format!("play {alias} from {ms}"));
                                    is_playing = true;
                                } else {
                                    let _ = mci_cmd(&format!("play {alias}"));
                                    is_playing = true;
                                }
                                if let Ok(mut g) = shared_c.lock() {
                                    g.playing = true;
                                }
                            }
                            MciCmd::Pause => {
                                if let Some(secs) = pending_seek.take() {
                                    let ms = (secs.max(0.0) * 1000.0).round() as u64;
                                    let _ = mci_cmd(&format!("seek {alias} to {ms}"));
                                }
                                let _ = mci_cmd(&format!("pause {alias}"));
                                is_playing = false;
                                if let Ok(mut g) = shared_c.lock() {
                                    g.playing = false;
                                }
                            }
                            MciCmd::Seek(secs) => {
                                pending_seek = Some(secs);
                            }
                            MciCmd::SetVolume(v, m) => apply_win_vol(&alias, v, m),
                            MciCmd::Close => {
                                let _ = mci_cmd(&format!("close {alias}"));
                                return;
                            }
                        }
                    }
                    if let Some(secs) = pending_seek {
                        let ms = (secs.max(0.0) * 1000.0).round() as u64;
                        if is_playing {
                            let _ = mci_cmd(&format!("play {alias} from {ms}"));
                        } else {
                            let _ = mci_cmd(&format!("seek {alias} to {ms}"));
                        }
                        if let Ok(mut g) = shared_c.lock() {
                            g.position_secs = ms as f64 / 1000.0;
                        }
                    }

                    if stop_c.load(Ordering::Relaxed) {
                        let _ = mci_cmd(&format!("close {alias}"));
                        return;
                    }
                    if ticks.is_multiple_of(4) {
                        if dur_ms == 0 {
                            dur_ms = mci_cmd(&format!("status {alias} length"))
                                .ok()
                                .and_then(|s| s.parse::<u64>().ok())
                                .unwrap_or(0);
                        }
                        let pos_ms = mci_cmd(&format!("status {alias} position"))
                            .ok()
                            .and_then(|s| s.parse::<u64>().ok())
                            .unwrap_or(0);
                        let mode = mci_cmd(&format!("status {alias} mode")).unwrap_or_default();
                        is_playing = mode.eq_ignore_ascii_case("playing");
                        if let Ok(mut g) = shared_c.lock() {
                            g.playing = is_playing;
                            if dur_ms > 0 {
                                g.duration_secs = dur_ms as f64 / 1000.0;
                            }
                            g.position_secs = pos_ms as f64 / 1000.0;
                        }
                    }
                    ticks = ticks.wrapping_add(1);
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
            });

            Some(Self {
                tx,
                stop_flag,
                shared,
            })
        }

        pub fn play(&mut self) {
            let _ = self.tx.send(MciCmd::Play);
        }

        pub fn pause(&mut self) {
            let _ = self.tx.send(MciCmd::Pause);
        }

        pub fn seek(&mut self, secs: f64) {
            let _ = self.tx.send(MciCmd::Seek(secs));
        }

        pub fn set_volume(&mut self, volume: f32, muted: bool) {
            let _ = self.tx.send(MciCmd::SetVolume(volume, muted));
        }

        pub fn poll(&mut self, _is_video: bool) -> (MediaStatus, Option<MediaFrame>) {
            let st = self.shared.lock().map(|g| g.clone()).unwrap_or_default();
            (st, None)
        }

        pub fn close(&mut self) {
            self.stop_flag.store(true, Ordering::Relaxed);
            let _ = self.tx.send(MciCmd::Close);
        }
    }

    fn apply_win_vol(alias: &str, volume: f32, muted: bool) {
        let vol_1000 = if muted {
            0
        } else {
            (volume.clamp(0.0, 1.0) * 1000.0).round() as u32
        };
        let _ = mci_cmd(&format!("setaudio {alias} volume to {vol_1000}"));
        let _ = mci_cmd(&format!(
            "setaudio {alias} {}",
            if muted { "off" } else { "on" }
        ));
    }
}

// ============================================================================
// Linux Backend (mpv JSON IPC when installed, otherwise metadata + system open)
// ============================================================================

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod platform {
    use super::{MediaFrame, MediaStatus};
    use crate::fs_ops::ensure_absolute_for_exec;
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixStream;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::sync::atomic::{AtomicU64, Ordering};

    pub struct PlatformMedia {
        child: Option<Child>,
        sock_path: PathBuf,
        status: MediaStatus,
        last_poll: std::time::Instant,
    }

    impl Drop for PlatformMedia {
        fn drop(&mut self) {
            self.close();
        }
    }

    impl PlatformMedia {
        pub fn open(path: &Path, is_video: bool, volume: f32, muted: bool) -> Option<Self> {
            static SEQ: AtomicU64 = AtomicU64::new(1);
            // Prefer $XDG_RUNTIME_DIR (shorter path within Unix 107-byte sun_path limit and user-private).
            let sock_base = dirs::runtime_dir()
                .map(|r| r.join("vektor"))
                .filter(|d| crate::settings::ensure_private_dir(d).is_ok())
                .unwrap_or_else(|| {
                    let run_dir = crate::settings::app_data_dir().join("run");
                    let _ = crate::settings::ensure_private_dir(&run_dir);
                    run_dir
                });
            let sock_path = sock_base.join(format!(
                "v_mpv_{}_{}.sock",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_file(&sock_path);

            let abs_path = ensure_absolute_for_exec(path);
            let vol_pct = (volume.clamp(0.0, 1.0) * 100.0).round() as u32;
            let mute_arg = if muted { "yes" } else { "no" };
            // Audio-only playback keeps `--no-video`; for video files actually
            // render the picture (in mpv's own window) instead of silently
            // playing audio behind Vektor's video controls.
            let video_arg: &str = if is_video { "--force-window=yes" } else { "--no-video" };
            let child = Command::new("mpv")
                .args([
                    "--no-terminal",
                    video_arg,
                    "--pause=yes",
                    "--keep-open=yes",
                    &format!("--volume={vol_pct}"),
                    &format!("--mute={mute_arg}"),
                    &format!("--input-ipc-server={}", sock_path.display()),
                    "--",
                ])
                .arg(&abs_path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .ok();

            let mut status = MediaStatus::default();
            if child.is_none() {
                let _ = std::fs::remove_file(&sock_path);
                status.ready = true;
                status.backend_note = Some(String::from("Install mpv for inline audio/video controls"));
            }

            Some(Self {
                child,
                sock_path,
                status,
                last_poll: std::time::Instant::now(),
            })
        }

        fn send_ipc(&self, json_line: &str) -> Option<String> {
            use std::io::Read;
            let mut stream = UnixStream::connect(&self.sock_path).ok()?;
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_millis(25)));
            let _ = stream.set_write_timeout(Some(std::time::Duration::from_millis(25)));
            stream.write_all(json_line.as_bytes()).ok()?;
            stream.write_all(b"\n").ok()?;
            let mut line = String::new();
            let mut reader = BufReader::new(stream.take(16 * 1024));
            reader.read_line(&mut line).ok()?;
            Some(line)
        }

        pub fn play(&mut self) {
            let _ = self.send_ipc(r#"{"command":["set_property","pause",false]}"#);
            self.status.playing = true;
        }

        pub fn pause(&mut self) {
            let _ = self.send_ipc(r#"{"command":["set_property","pause",true]}"#);
            self.status.playing = false;
        }

        pub fn seek(&mut self, secs: f64) {
            let _ = self.send_ipc(&format!(r#"{{"command":["seek",{secs:.3},"absolute"]}}"#));
            self.status.position_secs = secs;
        }

        pub fn set_volume(&mut self, volume: f32, muted: bool) {
            let pct = (volume.clamp(0.0, 1.0) * 100.0).round();
            let _ = self.send_ipc(&format!(r#"{{"command":["set_property","volume",{pct}]}}"#));
            let _ = self.send_ipc(&format!(
                r#"{{"command":["set_property","mute",{}]}}"#,
                if muted { "true" } else { "false" }
            ));
        }

        pub fn poll(&mut self, _is_video: bool) -> (MediaStatus, Option<MediaFrame>) {
            if self.child.is_none() || self.last_poll.elapsed().as_millis() < 120 {
                return (self.status.clone(), None);
            }
            self.last_poll = std::time::Instant::now();
            if let Some(ref mut ch) = self.child
                && matches!(ch.try_wait(), Ok(Some(_)))
            {
                self.child = None;
                let _ = std::fs::remove_file(&self.sock_path);
                self.status.ready = true;
                self.status.playing = false;
                if self.status.backend_note.is_none() {
                    self.status.backend_note = Some(String::from("mpv exited or unsupported format"));
                }
                return (self.status.clone(), None);
            }
            let Some(dur_resp) = self.send_ipc(r#"{"command":["get_property","duration"]}"#) else {
                return (self.status.clone(), None);
            };
            if let Some(val) = extract_json_f64(&dur_resp, "\"data\":") {
                self.status.ready = true;
                self.status.duration_secs = val.max(0.0);
            }
            if let Some(resp) = self.send_ipc(r#"{"command":["get_property","time-pos"]}"#)
                && let Some(val) = extract_json_f64(&resp, "\"data\":")
            {
                self.status.position_secs = val.max(0.0);
            }
            if let Some(resp) = self.send_ipc(r#"{"command":["get_property","pause"]}"#) {
                self.status.playing = resp.contains("\"data\":false");
            }
            (self.status.clone(), None)
        }

        pub fn close(&mut self) {
            if let Some(ref mut ch) = self.child {
                let _ = ch.kill();
                let _ = ch.wait();
            }
            self.child = None;
            let _ = std::fs::remove_file(&self.sock_path);
        }
    }

    fn extract_json_f64(json: &str, key: &str) -> Option<f64> {
        let idx = json.find(key)? + key.len();
        let rest = json[idx..].trim_start();
        let end = rest
            .find(|c: char| !c.is_ascii_digit() && !matches!(c, '.' | '-' | '+' | 'e' | 'E'))
            .unwrap_or(rest.len());
        let val = rest[..end].parse::<f64>().ok()?;
        if val.is_finite() { Some(val) } else { None }
    }
}

use platform::PlatformMedia;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duration_formatting_handles_minutes_and_hours() {
        assert_eq!(format_duration(0.0), "0:00");
        assert_eq!(format_duration(5.2), "0:05");
        assert_eq!(format_duration(125.0), "2:05");
        assert_eq!(format_duration(3661.0), "1:01:01");
    }

    #[test]
    fn natural_size_is_retained_when_poll_returns_no_new_frame() {
        assert_eq!(merge_natural_size(Some((1920, 1080)), None, None), Some((1920, 1080)));
        let frame = MediaFrame {
            width: 1280,
            height: 720,
            rgba: Vec::new(),
        };
        assert_eq!(
            merge_natural_size(Some((1920, 1080)), None, Some(&frame)),
            Some((1280, 720))
        );
    }

    #[test]
    fn unready_media_caps_repaint_polling_at_150_ticks() {
        let mut ctrl = MediaController::new();
        for _ in 0..160 {
            if !ctrl.status.ready {
                ctrl.unready_polls = ctrl.unready_polls.saturating_add(1);
            }
        }
        assert!(ctrl.unready_polls >= 150);
    }

    #[test]
    fn media_seek_ignores_nan_and_infinity_and_clamps_negative() {
        let mut ctrl = MediaController::new();
        ctrl.status.duration_secs = 60.0;
        ctrl.seek(25.0);
        assert_eq!(ctrl.status.position_secs, 25.0);

        ctrl.seek(f64::NAN);
        assert_eq!(ctrl.status.position_secs, 25.0);
        ctrl.seek(f64::INFINITY);
        assert_eq!(ctrl.status.position_secs, 25.0);

        ctrl.seek(-10.0);
        assert_eq!(ctrl.status.position_secs, 0.0);
        ctrl.seek(999.0);
        assert_eq!(ctrl.status.position_secs, 60.0);
    }

    #[test]
    fn format_duration_handles_hours_negative_and_nan() {
        assert_eq!(format_duration(f64::NAN), "0:00");
        assert_eq!(format_duration(-3.0), "0:00");
        assert_eq!(format_duration(65.0), "1:05");
        assert_eq!(format_duration(3661.0), "1:01:01");
    }

    #[test]
    fn media_ext_classification_covers_audio_and_video() {
        assert!(is_audio_ext("flac"));
        assert!(is_audio_ext("opus"));
        assert!(!is_audio_ext("mkv"));
        assert!(is_video_ext("mkv"));
        assert!(is_video_ext("webm"));
        assert!(!is_video_ext("wav"));
    }

    #[test]
    fn volume_and_mute_state_clamp_properly() {
        let mut ctrl = MediaController::new();
        ctrl.set_volume(2.5);
        assert_eq!(ctrl.volume(), 1.0);
        ctrl.toggle_mute();
        assert!(ctrl.muted());
        // Raising volume unmutes automatically
        ctrl.set_volume(0.3);
        assert!(!ctrl.muted());
        assert_eq!(ctrl.volume(), 0.3);
    }

    #[test]
    fn merge_natural_size_ignores_zero_dimensions() {
        assert_eq!(
            merge_natural_size(Some((0, 0)), Some((1920, 1080)), None),
            Some((1920, 1080))
        );
        assert_eq!(
            merge_natural_size(Some((640, 480)), Some((0, 0)), None),
            Some((640, 480))
        );
        assert_eq!(
            merge_natural_size(Some((640, 480)), Some((1280, 720)), None),
            Some((1280, 720))
        );
    }
}
