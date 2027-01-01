use crate::fs_ops::ensure_absolute_for_exec;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct AppChoice {
    pub name: String,
    pub target: String,
}

/// Lists applications registered or commonly available to open `path`.
pub fn list_open_with_apps(path: &Path) -> Vec<AppChoice> {
    platform::list_open_with_apps(path)
}

/// Launches `path` with the chosen application path or command name.
pub fn open_with_app(path: &Path, app_target: &str) -> Result<(), String> {
    platform::open_with_app(path, app_target)
}

/// Opens an OS-native application chooser for `path` if the OS provides one.
/// Returns `Ok(true)` if handled by an OS dialog, `Ok(false)` to use Vektor's modal picker.
pub fn open_with_os_picker(frame: Option<&eframe::Frame>, path: &Path) -> Result<bool, String> {
    platform::open_with_os_picker(frame, path)
}

/// Initiates a native OS outgoing file drag operation so files can be dropped onto the Desktop,
/// Explorer/Finder, browsers, messengers, etc. Returns `true` if the OS handled the drag.
pub fn start_external_file_drag(frame: Option<&eframe::Frame>, paths: &[PathBuf]) -> bool {
    if paths.is_empty() {
        return false;
    }
    platform::start_external_file_drag(frame, paths)
}

pub fn supports_external_drag_out() -> bool {
    cfg!(any(target_os = "macos", target_os = "windows"))
}

/// Copies a list of filesystem paths to the OS clipboard (Finder/Explorer/Telegram compatible).
pub fn set_clipboard_files(paths: &[PathBuf]) -> bool {
    if paths.is_empty() {
        return false;
    }
    platform::set_clipboard_files(paths)
}

/// Reads copied filesystem paths from the OS clipboard when present.
pub fn get_clipboard_files() -> Vec<PathBuf> {
    platform::get_clipboard_files()
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn path_to_file_uri(path: &Path) -> String {
    let abs = ensure_absolute_for_exec(path);
    let raw = abs.to_string_lossy().replace('\\', "/");
    let mut out = if raw.starts_with('/') {
        String::from("file://")
    } else {
        String::from("file:///")
    };
    for &b in raw.as_bytes() {
        let keep = b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~' | b':');
        if keep {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_file_uri_list(raw: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        // Only accept strictly local file:// URIs ("file:///" or "file://localhost/...").
        let rest = if let Some(r) = trimmed.strip_prefix("file://localhost/") {
            r
        } else if let Some(r) = trimmed.strip_prefix("file:///") {
            r
        } else {
            continue;
        };
        // A bare "file:///" / "file://localhost/" carries no path; decoding it
        // would yield the filesystem root ("/"), which a paste would then try
        // to copy in full. Treat an empty path as "nothing to import".
        if rest.is_empty() {
            continue;
        }
        let bytes = rest.as_bytes();
        let mut decoded = Vec::with_capacity(bytes.len() + 1);
        #[cfg(not(windows))]
        decoded.push(b'/');
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%'
                && i + 2 < bytes.len()
                && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
                && let Ok(val) = u8::from_str_radix(hex, 16)
            {
                decoded.push(val);
                i += 3;
                continue;
            }
            decoded.push(bytes[i]);
            i += 1;
        }
        if decoded.contains(&0) {
            continue;
        }
        if let Ok(path_str) = String::from_utf8(decoded)
            && !path_str.is_empty()
        {
            out.push(PathBuf::from(path_str));
        }
    }
    out
}

/// Splits a command string into program + arguments respecting single/double quotes and `\` escapes.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn split_command_tokens(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    let mut has_token = false;

    for ch in raw.chars() {
        if escaped {
            cur.push(ch);
            escaped = false;
            has_token = true;
            continue;
        }
        if ch == '\\' && !in_single {
            escaped = true;
            continue;
        }
        if ch == '\'' && !in_double {
            in_single = !in_single;
            has_token = true;
            continue;
        }
        if ch == '"' && !in_single {
            in_double = !in_double;
            has_token = true;
            continue;
        }
        if ch.is_whitespace() && !in_single && !in_double {
            if has_token {
                out.push(std::mem::take(&mut cur));
                has_token = false;
            }
            continue;
        }
        cur.push(ch);
        has_token = true;
    }
    if has_token {
        out.push(cur);
    }
    out
}

/// Strips Windows `\\?\` / `\\?\UNC\` verbatim prefixes so external Explorer/app drop targets accept paths.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn strip_verbatim_prefix(path: &Path) -> String {
    let s = path.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        s.into_owned()
    }
}

/// Extracts the primary executable token from a `.desktop` `Exec=` line, ignoring field codes (`%u`, `%F`, ...).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_desktop_exec_bin(exec_val: &str) -> Option<String> {
    for tok in split_command_tokens(exec_val) {
        if tok.starts_with('%') || tok == "env" {
            continue;
        }
        if tok.contains('=') && !tok.starts_with('/') && !tok.contains(std::path::MAIN_SEPARATOR) {
            continue;
        }
        return Some(tok);
    }
    None
}

#[cfg(target_os = "macos")]
mod platform {
    use super::{AppChoice, ensure_absolute_for_exec};
    use objc2::encode::{Encode, Encoding, RefEncode};
    use objc2::msg_send;
    use objc2::ClassType;
    use objc2::rc::{Allocated, Retained, autoreleasepool};
    use objc2::runtime::{AnyClass, AnyObject, Bool, ClassBuilder, NSObject, Sel};
    use objc2::sel;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::collections::HashSet;
    use std::ffi::{CStr, CString, c_void};
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::ptr::null_mut;
    use std::sync::OnceLock;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGPoint {
        x: f64,
        y: f64,
    }
    unsafe impl Encode for CGPoint {
        const ENCODING: Encoding = Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
    }
    unsafe impl RefEncode for CGPoint {
        const ENCODING_REF: Encoding = Encoding::Pointer(&Self::ENCODING);
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGSize {
        width: f64,
        height: f64,
    }
    unsafe impl Encode for CGSize {
        const ENCODING: Encoding = Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]);
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGRect {
        origin: CGPoint,
        size: CGSize,
    }
    unsafe impl Encode for CGRect {
        const ENCODING: Encoding = Encoding::Struct("CGRect", &[CGPoint::ENCODING, CGSize::ENCODING]);
    }

    fn cls(name: &CStr) -> Option<&'static AnyClass> {
        AnyClass::get(name)
    }

    fn ns_string_to_rust(ns_str: &AnyObject) -> Option<String> {
        unsafe {
            let ptr: *const std::os::raw::c_char = msg_send![ns_str, UTF8String];
            if ptr.is_null() {
                None
            } else {
                Some(CStr::from_ptr(ptr).to_string_lossy().into_owned())
            }
        }
    }

    pub fn list_open_with_apps(path: &Path) -> Vec<AppChoice> {
        let abs = ensure_absolute_for_exec(path);
        let Some(path_str) = abs.to_str() else {
            return Vec::new();
        };
        let Ok(c_path) = CString::new(path_str) else {
            return Vec::new();
        };
        autoreleasepool(|_| unsafe {
            let Some(ns_str_cls) = cls(c"NSString") else {
                return Vec::new();
            };
            let Some(ns_url_cls) = cls(c"NSURL") else {
                return Vec::new();
            };
            let Some(ws_cls) = cls(c"NSWorkspace") else {
                return Vec::new();
            };
            let Some(ns_path): Option<Retained<AnyObject>> =
                msg_send![ns_str_cls, stringWithUTF8String: c_path.as_ptr()]
            else {
                return Vec::new();
            };
            let Some(file_url): Option<Retained<AnyObject>> =
                msg_send![ns_url_cls, fileURLWithPath: &*ns_path]
            else {
                return Vec::new();
            };
            let Some(ws): Option<Retained<AnyObject>> = msg_send![ws_cls, sharedWorkspace] else {
                return Vec::new();
            };

            let app_urls: Option<Retained<AnyObject>> =
                msg_send![&*ws, URLsForApplicationsToOpenURL: &*file_url];
            let Some(urls) = app_urls else {
                return Vec::new();
            };
            let count: usize = msg_send![&*urls, count];
            let mut out = Vec::new();
            let mut seen = HashSet::new();
            for idx in 0..count.min(18) {
                let obj: *mut AnyObject = msg_send![&*urls, objectAtIndex: idx];
                if obj.is_null() {
                    continue;
                }
                let p_obj: Option<Retained<AnyObject>> = msg_send![obj, path];
                if let Some(p_ns) = p_obj
                    && let Some(app_path) = ns_string_to_rust(&p_ns)
                    && seen.insert(app_path.clone())
                {
                    let label = Path::new(&app_path)
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or(&app_path)
                        .to_string();
                    out.push(AppChoice {
                        name: label,
                        target: app_path,
                    });
                }
            }
            out
        })
    }

    pub fn open_with_app(path: &Path, app_target: &str) -> Result<(), String> {
        let abs = ensure_absolute_for_exec(path);
        Command::new("open")
            .arg("-a")
            .arg(app_target)
            .arg("--")
            .arg(&abs)
            .spawn()
            .map_err(|e| format!("Failed to launch {app_target}: {e}"))?;
        Ok(())
    }

    pub fn open_with_os_picker(_frame: Option<&eframe::Frame>, path: &Path) -> Result<bool, String> {
        let chosen: Option<String> = autoreleasepool(|_| unsafe {
            let panel_cls = cls(c"NSOpenPanel")?;
            let ns_str_cls = cls(c"NSString")?;
            let ns_url_cls = cls(c"NSURL")?;

            let panel: Option<Retained<AnyObject>> = msg_send![panel_cls, openPanel];
            let panel = panel?;
            let _: () = msg_send![&*panel, setCanChooseFiles: Bool::YES];
            let _: () = msg_send![&*panel, setCanChooseDirectories: Bool::NO];
            let _: () = msg_send![&*panel, setAllowsMultipleSelection: Bool::NO];
            let _: () = msg_send![&*panel, setTreatsFilePackagesAsDirectories: Bool::NO];

            let apps_c = c"/Applications";
            let apps_s: Option<Retained<AnyObject>> =
                msg_send![ns_str_cls, stringWithUTF8String: apps_c.as_ptr()];
            if let Some(apps_s) = apps_s {
                let apps_url: Option<Retained<AnyObject>> =
                    msg_send![ns_url_cls, fileURLWithPath: &*apps_s];
                if let Some(apps_url) = apps_url {
                    let _: () = msg_send![&*panel, setDirectoryURL: &*apps_url];
                }
            }

            let resp: isize = msg_send![&*panel, runModal];
            if resp != 1 {
                return None;
            }
            let url: Option<Retained<AnyObject>> = msg_send![&*panel, URL];
            let url = url?;
            let p_ns: Option<Retained<AnyObject>> = msg_send![&*url, path];
            p_ns.as_deref().and_then(ns_string_to_rust)
        });

        if let Some(app_path) = chosen {
            open_with_app(path, &app_path)?;
        }
        Ok(true)
    }

    extern "C-unwind" fn drag_source_mask(
        _this: *mut AnyObject,
        _cmd: Sel,
        _session: *mut AnyObject,
        _ctx: usize,
    ) -> usize {
        // NSDragOperationCopy (1) | NSDragOperationMove (16)
        1 | 16
    }

    fn drag_source_class() -> &'static AnyClass {
        static CLS: OnceLock<&'static AnyClass> = OnceLock::new();
        CLS.get_or_init(|| {
            if let Some(existing) = AnyClass::get(c"VektorDragSource") {
                return existing;
            }
            let mut builder =
                ClassBuilder::new(c"VektorDragSource", NSObject::class()).expect("VektorDragSource");
            let mask_fn: extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject, usize) -> usize =
                drag_source_mask;
            unsafe {
                builder.add_method(
                    sel!(draggingSession:sourceOperationMaskForDraggingContext:),
                    mask_fn,
                );
            }
            builder.register()
        })
    }

    fn drag_source_instance() -> *mut AnyObject {
        // AppKit's `beginDraggingSessionWithItems:event:source:` holds `source` unowned/weak across
        // asynchronous drag-session callbacks after this function returns, so keep a single
        // stateless immortal instance alive for the process lifetime instead of freeing per drag.
        static SRC_PTR: OnceLock<usize> = OnceLock::new();
        let raw = *SRC_PTR.get_or_init(|| {
            let src_cls = drag_source_class();
            let obj: Option<Retained<AnyObject>> = unsafe { msg_send![src_cls, new] };
            obj.map(|r| Retained::into_raw(r) as usize).unwrap_or(0)
        });
        raw as *mut AnyObject
    }

    unsafe fn drag_mouse_event(
        app: &AnyObject,
        ns_view: *mut AnyObject,
    ) -> Option<Retained<AnyObject>> {
        let cur: Option<Retained<AnyObject>> = unsafe { msg_send![app, currentEvent] };
        if let Some(ref ev) = cur {
            let ev_type: usize = unsafe { msg_send![&**ev, type] };
            // 1 = NSLeftMouseDown, 6 = NSLeftMouseDragged
            if ev_type == 1 || ev_type == 6 {
                return cur;
            }
        }
        let ev_cls = cls(c"NSEvent")?;
        let win: *mut AnyObject = unsafe { msg_send![ns_view, window] };
        if win.is_null() {
            return None;
        }
        let win_num: isize = unsafe { msg_send![win, windowNumber] };
        let win_pt: CGPoint = unsafe { msg_send![win, mouseLocationOutsideOfEventStream] };
        let null_ctx: *mut AnyObject = null_mut();
        unsafe {
            msg_send![
                ev_cls,
                mouseEventWithType: 6usize,
                location: win_pt,
                modifierFlags: 0usize,
                timestamp: 0.0f64,
                windowNumber: win_num,
                context: null_ctx,
                eventNumber: 0isize,
                clickCount: 1isize,
                pressure: 1.0f32
            ]
        }
    }

    pub fn start_external_file_drag(frame: Option<&eframe::Frame>, paths: &[PathBuf]) -> bool {
        let Some(frame) = frame else {
            return false;
        };
        let Ok(wh) = frame.window_handle() else {
            return false;
        };
        let RawWindowHandle::AppKit(handle) = wh.as_raw() else {
            return false;
        };
        let ns_view = handle.ns_view.as_ptr() as *mut AnyObject;
        if ns_view.is_null() {
            return false;
        }

        autoreleasepool(|_| unsafe {
            let Some(app_cls) = cls(c"NSApplication") else {
                return false;
            };
            let Some(ns_str_cls) = cls(c"NSString") else {
                return false;
            };
            let Some(ns_url_cls) = cls(c"NSURL") else {
                return false;
            };
            let Some(arr_cls) = cls(c"NSMutableArray") else {
                return false;
            };
            let Some(drag_item_cls) = cls(c"NSDraggingItem") else {
                return false;
            };
            let Some(ws_cls) = cls(c"NSWorkspace") else {
                return false;
            };

            let app: Option<Retained<AnyObject>> = msg_send![app_cls, sharedApplication];
            let Some(app) = app else {
                return false;
            };
            let Some(event) = drag_mouse_event(&app, ns_view) else {
                return false;
            };

            let items: Option<Retained<AnyObject>> = msg_send![arr_cls, array];
            let Some(items) = items else {
                return false;
            };
            let ws: Option<Retained<AnyObject>> = msg_send![ws_cls, sharedWorkspace];

            let pt_in_win: CGPoint = msg_send![&*event, locationInWindow];
            let nil_view: *const AnyObject = std::ptr::null();
            let base_pt: CGPoint = msg_send![ns_view, convertPoint: pt_in_win, fromView: nil_view];

            for (idx, p) in paths.iter().enumerate() {
                let abs = ensure_absolute_for_exec(p);
                let Some(s) = abs.to_str() else {
                    continue;
                };
                let Ok(c_s) = CString::new(s) else {
                    continue;
                };
                let Some(ns_p): Option<Retained<AnyObject>> =
                    msg_send![ns_str_cls, stringWithUTF8String: c_s.as_ptr()]
                else {
                    continue;
                };
                let Some(url): Option<Retained<AnyObject>> =
                    msg_send![ns_url_cls, fileURLWithPath: &*ns_p]
                else {
                    continue;
                };
                let alloc_item: Allocated<AnyObject> = msg_send![drag_item_cls, alloc];
                let item: Option<Retained<AnyObject>> =
                    msg_send![alloc_item, initWithPasteboardWriter: &*url];
                let Some(item) = item else {
                    continue;
                };

                let offset = (idx.min(5) as f64) * 3.0;
                let drag_rect = CGRect {
                    origin: CGPoint {
                        x: base_pt.x - 16.0 + offset,
                        y: base_pt.y - 16.0 - offset,
                    },
                    size: CGSize {
                        width: 32.0,
                        height: 32.0,
                    },
                };
                let icon: Option<Retained<AnyObject>> = if let Some(ref w) = ws {
                    msg_send![&**w, iconForFile: &*ns_p]
                } else {
                    None
                };
                let icon_ptr: *const c_void = icon
                    .as_ref()
                    .map(|i| Retained::as_ptr(i) as *const c_void)
                    .unwrap_or(null_mut());
                let _: () = msg_send![&*item, setDraggingFrame: drag_rect, contents: icon_ptr];
                let _: () = msg_send![&*items, addObject: &*item];
            }

            let count: usize = msg_send![&*items, count];
            if count == 0 {
                return false;
            }

            let src_ptr = drag_source_instance();
            if src_ptr.is_null() {
                return false;
            }
            let session: *mut AnyObject = msg_send![
                ns_view,
                beginDraggingSessionWithItems: &*items,
                event: &*event,
                source: src_ptr
            ];
            !session.is_null()
        })
    }

    pub fn set_clipboard_files(paths: &[PathBuf]) -> bool {
        autoreleasepool(|_| unsafe {
            let Some(pb_cls) = cls(c"NSPasteboard") else {
                return false;
            };
            let Some(ns_str_cls) = cls(c"NSString") else {
                return false;
            };
            let Some(ns_url_cls) = cls(c"NSURL") else {
                return false;
            };
            let Some(arr_cls) = cls(c"NSMutableArray") else {
                return false;
            };

            let pb: Option<Retained<AnyObject>> = msg_send![pb_cls, generalPasteboard];
            let Some(pb) = pb else {
                return false;
            };
            let urls: Option<Retained<AnyObject>> = msg_send![arr_cls, array];
            let Some(urls) = urls else {
                return false;
            };

            for p in paths {
                let abs = ensure_absolute_for_exec(p);
                let Some(s) = abs.to_str() else {
                    continue;
                };
                let Ok(c_s) = CString::new(s) else {
                    continue;
                };
                let Some(ns_p): Option<Retained<AnyObject>> =
                    msg_send![ns_str_cls, stringWithUTF8String: c_s.as_ptr()]
                else {
                    continue;
                };
                let Some(url): Option<Retained<AnyObject>> =
                    msg_send![ns_url_cls, fileURLWithPath: &*ns_p]
                else {
                    continue;
                };
                let _: () = msg_send![&*urls, addObject: &*url];
            }

            let count: usize = msg_send![&*urls, count];
            if count == 0 {
                return false;
            }
            let _: isize = msg_send![&*pb, clearContents];
            let ok: Bool = msg_send![&*pb, writeObjects: &*urls];
            ok.as_bool()
        })
    }

    pub fn get_clipboard_files() -> Vec<PathBuf> {
        autoreleasepool(|_| unsafe {
            let Some(pb_cls) = cls(c"NSPasteboard") else {
                return Vec::new();
            };
            let Some(ns_url_cls) = cls(c"NSURL") else {
                return Vec::new();
            };
            let Some(arr_cls) = cls(c"NSArray") else {
                return Vec::new();
            };

            let pb: Option<Retained<AnyObject>> = msg_send![pb_cls, generalPasteboard];
            let Some(pb) = pb else {
                return Vec::new();
            };
            let classes: Option<Retained<AnyObject>> =
                msg_send![arr_cls, arrayWithObject: ns_url_cls];
            let Some(classes) = classes else {
                return Vec::new();
            };
            let nil_opts: *const AnyObject = std::ptr::null();
            let objs: Option<Retained<AnyObject>> =
                msg_send![&*pb, readObjectsForClasses: &*classes, options: nil_opts];
            let Some(objs) = objs else {
                return Vec::new();
            };
            let count: usize = msg_send![&*objs, count];
            let mut out = Vec::with_capacity(count);
            for idx in 0..count {
                let url: *mut AnyObject = msg_send![&*objs, objectAtIndex: idx];
                if url.is_null() {
                    continue;
                }
                let is_file: Bool = msg_send![url, isFileURL];
                if !is_file.as_bool() {
                    continue;
                }
                let p_ns: Option<Retained<AnyObject>> = msg_send![url, path];
                if let Some(p_ns) = p_ns
                    && let Some(rust_p) = ns_string_to_rust(&p_ns)
                    && !rust_p.is_empty()
                {
                    out.push(PathBuf::from(rust_p));
                }
            }
            out
        })
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use super::{AppChoice, ensure_absolute_for_exec, split_command_tokens, strip_verbatim_prefix};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::ffi::c_void;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicU32, Ordering};

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn list_open_with_apps(_path: &Path) -> Vec<AppChoice> {
        vec![
            AppChoice {
                name: String::from("Notepad"),
                target: String::from("notepad.exe"),
            },
            AppChoice {
                name: String::from("VS Code"),
                target: String::from("code"),
            },
        ]
    }

    pub fn open_with_app(path: &Path, app_target: &str) -> Result<(), String> {
        let abs = ensure_absolute_for_exec(path);
        let trimmed = app_target.trim();
        if trimmed.is_empty() || trimmed.contains('\0') {
            return Err(String::from("Invalid application command"));
        }
        // An explicit path (containing a separator) that exists is used directly.
        if trimmed.contains(['\\', '/']) && Path::new(trimmed).is_file() {
            Command::new(trimmed)
                .arg(&abs)
                .spawn()
                .map_err(|e| format!("Failed to open with {app_target}: {e}"))?;
            return Ok(());
        }
        let tokens = split_command_tokens(trimmed);
        let Some((prog, args)) = tokens.split_first() else {
            return Err(String::from("Empty application command"));
        };
        // Bare names are resolved to an absolute path that never consults the
        // current directory, so a planted binary in the CWD cannot be run
        // instead of the real System32/PATH program. An unresolvable name is
        // an error rather than a fall back to the CWD.
        let prog_path = crate::fs_ops::resolve_windows_program(prog)
            .map_err(|e| format!("Failed to open with {app_target}: {e}"))?;
        Command::new(&prog_path)
            .args(args)
            .arg(&abs)
            .spawn()
            .map_err(|e| format!("Failed to open with {app_target}: {e}"))?;
        Ok(())
    }

    pub fn open_with_os_picker(frame: Option<&eframe::Frame>, path: &Path) -> Result<bool, String> {
        #[repr(C)]
        struct OpenAsInfo {
            pcsz_file: *const u16,
            pcsz_class: *const u16,
            oaif_in_flags: i32,
        }

        #[link(name = "shell32")]
        unsafe extern "system" {
            fn SHOpenWithDialog(hwnd_parent: *mut c_void, info: *const OpenAsInfo) -> i32;
        }

        let hwnd = frame
            .and_then(|f| f.window_handle().ok())
            .and_then(|h| match h.as_raw() {
                RawWindowHandle::Win32(w) => Some(w.hwnd.get() as *mut c_void),
                _ => None,
            })
            .unwrap_or(null_mut());

        let abs = ensure_absolute_for_exec(path);
        let wide_file = to_wide(&abs.to_string_lossy());
        const OAIF_ALLOW_REGISTRATION: i32 = 0x0000_0001;
        const OAIF_EXEC: i32 = 0x0000_0004;
        let info = OpenAsInfo {
            pcsz_file: wide_file.as_ptr(),
            pcsz_class: null(),
            oaif_in_flags: OAIF_ALLOW_REGISTRATION | OAIF_EXEC,
        };
        let hr = unsafe { SHOpenWithDialog(hwnd, &raw const info) };
        const HR_CANCELLED: i32 = 0x8007_04C7u32 as i32;
        if hr < 0 && hr != HR_CANCELLED {
            return Err(format!("SHOpenWithDialog failed (0x{:08x})", hr as u32));
        }
        Ok(true)
    }

    // ---- Windows OLE DoDragDrop (CF_HDROP) ----

    const S_OK: i32 = 0;
    const S_FALSE: i32 = 1;
    const E_NOTIMPL: i32 = 0x8000_4001u32 as i32;
    const E_NOINTERFACE: i32 = 0x8000_4002u32 as i32;
    const E_INVALIDARG: i32 = 0x8007_0057u32 as i32;
    const E_OUTOFMEMORY: i32 = 0x8007_000Eu32 as i32;
    const DV_E_FORMATETC: i32 = 0x8004_0064u32 as i32;
    const DRAGDROP_S_DROP: i32 = 0x0004_0100;
    const DRAGDROP_S_CANCEL: i32 = 0x0004_0101;
    const DRAGDROP_S_USEDEFAULTCURSORS: i32 = 0x0004_0102;
    const DROPEFFECT_COPY: u32 = 1;
    const DROPEFFECT_MOVE: u32 = 2;
    const CF_HDROP: u16 = 15;
    const DVASPECT_CONTENT: u32 = 1;
    const TYMED_HGLOBAL: u32 = 1;
    const GHND: u32 = 0x0042;
    const MK_LBUTTON: u32 = 0x0001;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    impl PartialEq for Guid {
        fn eq(&self, other: &Self) -> bool {
            self.data1 == other.data1
                && self.data2 == other.data2
                && self.data3 == other.data3
                && self.data4 == other.data4
        }
    }

    const IID_IUNKNOWN: Guid = Guid {
        data1: 0x0000_0000,
        data2: 0x0000,
        data3: 0x0000,
        data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };
    const IID_IDAT_OBJECT: Guid = Guid {
        data1: 0x0000_010E,
        data2: 0x0000,
        data3: 0x0000,
        data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };
    const IID_IDROP_SOURCE: Guid = Guid {
        data1: 0x0000_0121,
        data2: 0x0000,
        data3: 0x0000,
        data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };
    const IID_IENUM_FORMATETC: Guid = Guid {
        data1: 0x0000_0103,
        data2: 0x0000,
        data3: 0x0000,
        data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct FormatEtc {
        cf_format: u16,
        ptd: *mut c_void,
        dw_aspect: u32,
        lindex: i32,
        tymed: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct StgMedium {
        tymed: u32,
        h_global: *mut c_void,
        p_unk_for_release: *mut c_void,
    }

    #[repr(C)]
    struct DropFiles {
        p_files: u32,
        pt_x: i32,
        pt_y: i32,
        f_nc: i32,
        f_wide: i32,
    }

    #[link(name = "ole32")]
    unsafe extern "system" {
        fn OleInitialize(reserved: *mut c_void) -> i32;
        fn OleUninitialize();
        fn DoDragDrop(
            p_data_obj: *mut c_void,
            p_drop_source: *mut c_void,
            dw_ok_effects: u32,
            pdw_effect: *mut u32,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GlobalAlloc(flags: u32, bytes: usize) -> *mut c_void;
        fn GlobalLock(hmem: *mut c_void) -> *mut c_void;
        fn GlobalUnlock(hmem: *mut c_void) -> i32;
        fn GlobalFree(hmem: *mut c_void) -> *mut c_void;
    }

    #[repr(C)]
    struct IUnknownVtbl {
        query_interface: unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> i32,
        add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
    }

    #[repr(C)]
    struct IDropSourceVtbl {
        base: IUnknownVtbl,
        query_continue_drag: unsafe extern "system" fn(*mut c_void, i32, u32) -> i32,
        give_feedback: unsafe extern "system" fn(*mut c_void, u32) -> i32,
    }

    #[repr(C)]
    struct IDataObjectVtbl {
        base: IUnknownVtbl,
        get_data: unsafe extern "system" fn(*mut c_void, *const FormatEtc, *mut StgMedium) -> i32,
        get_data_here: unsafe extern "system" fn(*mut c_void, *const FormatEtc, *mut StgMedium) -> i32,
        query_get_data: unsafe extern "system" fn(*mut c_void, *const FormatEtc) -> i32,
        get_canonical_format_etc:
            unsafe extern "system" fn(*mut c_void, *const FormatEtc, *mut FormatEtc) -> i32,
        set_data:
            unsafe extern "system" fn(*mut c_void, *const FormatEtc, *const StgMedium, i32) -> i32,
        enum_format_etc: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32,
        d_advise: unsafe extern "system" fn(
            *mut c_void,
            *const FormatEtc,
            u32,
            *mut c_void,
            *mut u32,
        ) -> i32,
        d_unadvise: unsafe extern "system" fn(*mut c_void, u32) -> i32,
        enum_d_advise: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32,
    }

    #[repr(C)]
    struct IEnumFormatEtcVtbl {
        base: IUnknownVtbl,
        next: unsafe extern "system" fn(*mut c_void, u32, *mut FormatEtc, *mut u32) -> i32,
        skip: unsafe extern "system" fn(*mut c_void, u32) -> i32,
        reset: unsafe extern "system" fn(*mut c_void) -> i32,
        clone: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32,
    }

    #[repr(C)]
    struct DropSourceObj {
        vtbl: &'static IDropSourceVtbl,
        ref_count: AtomicU32,
    }

    #[repr(C)]
    struct DataObjectObj {
        vtbl: &'static IDataObjectVtbl,
        ref_count: AtomicU32,
        wide_blob: Vec<u16>,
    }

    #[repr(C)]
    struct EnumFormatObj {
        vtbl: &'static IEnumFormatEtcVtbl,
        ref_count: AtomicU32,
        index: AtomicU32,
    }

    static DROP_SOURCE_VTBL: IDropSourceVtbl = IDropSourceVtbl {
        base: IUnknownVtbl {
            query_interface: ds_qi,
            add_ref: ds_add_ref,
            release: ds_release,
        },
        query_continue_drag: ds_query_continue,
        give_feedback: ds_give_feedback,
    };

    static DATA_OBJECT_VTBL: IDataObjectVtbl = IDataObjectVtbl {
        base: IUnknownVtbl {
            query_interface: do_qi,
            add_ref: do_add_ref,
            release: do_release,
        },
        get_data: do_get_data,
        get_data_here: do_not_impl_3,
        query_get_data: do_query_get_data,
        get_canonical_format_etc: do_get_canon,
        set_data: do_not_impl_set,
        enum_format_etc: do_enum_format,
        d_advise: do_not_impl_advise,
        d_unadvise: do_not_impl_unadvise,
        enum_d_advise: do_not_impl_enum_adv,
    };

    static ENUM_FORMAT_VTBL: IEnumFormatEtcVtbl = IEnumFormatEtcVtbl {
        base: IUnknownVtbl {
            query_interface: ef_qi,
            add_ref: ef_add_ref,
            release: ef_release,
        },
        next: ef_next,
        skip: ef_skip,
        reset: ef_reset,
        clone: ef_clone,
    };

    unsafe extern "system" fn ds_qi(
        this: *mut c_void,
        riid: *const Guid,
        out: *mut *mut c_void,
    ) -> i32 {
        if out.is_null() || riid.is_null() {
            return E_INVALIDARG;
        }
        let id = unsafe { *riid };
        if id == IID_IUNKNOWN || id == IID_IDROP_SOURCE {
            unsafe {
                ds_add_ref(this);
                *out = this;
            }
            S_OK
        } else {
            unsafe { *out = null_mut() };
            E_NOINTERFACE
        }
    }

    unsafe extern "system" fn ds_add_ref(this: *mut c_void) -> u32 {
        let obj = unsafe { &*(this as *const DropSourceObj) };
        obj.ref_count.fetch_add(1, Ordering::Relaxed) + 1
    }

    unsafe extern "system" fn ds_release(this: *mut c_void) -> u32 {
        let obj = unsafe { &*(this as *const DropSourceObj) };
        let prev = obj.ref_count.fetch_sub(1, Ordering::AcqRel);
        if prev == 1 {
            unsafe { drop(Box::from_raw(this as *mut DropSourceObj)) };
        }
        prev - 1
    }

    unsafe extern "system" fn ds_query_continue(
        _this: *mut c_void,
        esc_pressed: i32,
        key_state: u32,
    ) -> i32 {
        if esc_pressed != 0 {
            DRAGDROP_S_CANCEL
        } else if (key_state & MK_LBUTTON) == 0 {
            DRAGDROP_S_DROP
        } else {
            S_OK
        }
    }

    unsafe extern "system" fn ds_give_feedback(_this: *mut c_void, _effect: u32) -> i32 {
        DRAGDROP_S_USEDEFAULTCURSORS
    }

    unsafe extern "system" fn do_qi(
        this: *mut c_void,
        riid: *const Guid,
        out: *mut *mut c_void,
    ) -> i32 {
        if out.is_null() || riid.is_null() {
            return E_INVALIDARG;
        }
        let id = unsafe { *riid };
        if id == IID_IUNKNOWN || id == IID_IDAT_OBJECT {
            unsafe {
                do_add_ref(this);
                *out = this;
            }
            S_OK
        } else {
            unsafe { *out = null_mut() };
            E_NOINTERFACE
        }
    }

    unsafe extern "system" fn do_add_ref(this: *mut c_void) -> u32 {
        let obj = unsafe { &*(this as *const DataObjectObj) };
        obj.ref_count.fetch_add(1, Ordering::Relaxed) + 1
    }

    unsafe extern "system" fn do_release(this: *mut c_void) -> u32 {
        let obj = unsafe { &*(this as *const DataObjectObj) };
        let prev = obj.ref_count.fetch_sub(1, Ordering::AcqRel);
        if prev == 1 {
            unsafe { drop(Box::from_raw(this as *mut DataObjectObj)) };
        }
        prev - 1
    }

    fn matches_hdrop(fmt: *const FormatEtc) -> bool {
        if fmt.is_null() {
            return false;
        }
        let f = unsafe { &*fmt };
        f.cf_format == CF_HDROP
            && (f.tymed & TYMED_HGLOBAL) != 0
            && (f.lindex == -1 || f.lindex == 0)
            && (f.dw_aspect == DVASPECT_CONTENT || f.dw_aspect == 0)
    }

    unsafe extern "system" fn do_query_get_data(
        _this: *mut c_void,
        fmt: *const FormatEtc,
    ) -> i32 {
        if matches_hdrop(fmt) { S_OK } else { DV_E_FORMATETC }
    }

    unsafe extern "system" fn do_get_data(
        this: *mut c_void,
        fmt: *const FormatEtc,
        medium: *mut StgMedium,
    ) -> i32 {
        if medium.is_null() {
            return E_INVALIDARG;
        }
        unsafe {
            *medium = StgMedium {
                tymed: 0,
                h_global: null_mut(),
                p_unk_for_release: null_mut(),
            };
        }
        if !matches_hdrop(fmt) {
            return DV_E_FORMATETC;
        }
        let obj = unsafe { &*(this as *const DataObjectObj) };
        let hdr_size = std::mem::size_of::<DropFiles>();
        let str_bytes = obj.wide_blob.len() * std::mem::size_of::<u16>();
        let total = hdr_size + str_bytes;

        let hmem = unsafe { GlobalAlloc(GHND, total) };
        if hmem.is_null() {
            return E_OUTOFMEMORY;
        }
        let ptr = unsafe { GlobalLock(hmem) } as *mut u8;
        if ptr.is_null() {
            unsafe { GlobalFree(hmem) };
            return E_OUTOFMEMORY;
        }
        unsafe {
            let hdr = DropFiles {
                p_files: hdr_size as u32,
                pt_x: 0,
                pt_y: 0,
                f_nc: 0,
                f_wide: 1,
            };
            std::ptr::copy_nonoverlapping((&raw const hdr).cast::<u8>(), ptr, hdr_size);
            std::ptr::copy_nonoverlapping(
                obj.wide_blob.as_ptr().cast::<u8>(),
                ptr.add(hdr_size),
                str_bytes,
            );
            GlobalUnlock(hmem);
            *medium = StgMedium {
                tymed: TYMED_HGLOBAL,
                h_global: hmem,
                p_unk_for_release: null_mut(),
            };
        }
        S_OK
    }

    unsafe extern "system" fn do_get_canon(
        _this: *mut c_void,
        in_fmt: *const FormatEtc,
        out_fmt: *mut FormatEtc,
    ) -> i32 {
        if !out_fmt.is_null() {
            unsafe {
                if !in_fmt.is_null() {
                    *out_fmt = *in_fmt;
                }
                (*out_fmt).ptd = null_mut();
            }
        }
        const DATA_S_SAMEFORMATETC: i32 = 0x0004_0130;
        DATA_S_SAMEFORMATETC
    }

    unsafe extern "system" fn do_not_impl_3(
        _this: *mut c_void,
        _fmt: *const FormatEtc,
        _m: *mut StgMedium,
    ) -> i32 {
        E_NOTIMPL
    }
    unsafe extern "system" fn do_not_impl_set(
        _this: *mut c_void,
        _fmt: *const FormatEtc,
        _m: *const StgMedium,
        _release: i32,
    ) -> i32 {
        E_NOTIMPL
    }
    unsafe extern "system" fn do_not_impl_advise(
        _this: *mut c_void,
        _fmt: *const FormatEtc,
        _advf: u32,
        _sink: *mut c_void,
        _conn: *mut u32,
    ) -> i32 {
        const OLE_E_ADVISENOTSUPPORTED: i32 = 0x8004_0003u32 as i32;
        OLE_E_ADVISENOTSUPPORTED
    }
    unsafe extern "system" fn do_not_impl_unadvise(_this: *mut c_void, _conn: u32) -> i32 {
        const OLE_E_ADVISENOTSUPPORTED: i32 = 0x8004_0003u32 as i32;
        OLE_E_ADVISENOTSUPPORTED
    }
    unsafe extern "system" fn do_not_impl_enum_adv(
        _this: *mut c_void,
        out: *mut *mut c_void,
    ) -> i32 {
        if !out.is_null() {
            unsafe { *out = null_mut() };
        }
        const OLE_E_ADVISENOTSUPPORTED: i32 = 0x8004_0003u32 as i32;
        OLE_E_ADVISENOTSUPPORTED
    }

    unsafe extern "system" fn do_enum_format(
        _this: *mut c_void,
        dir: u32,
        out: *mut *mut c_void,
    ) -> i32 {
        if out.is_null() {
            return E_INVALIDARG;
        }
        if dir != 1 {
            unsafe { *out = null_mut() };
            return E_NOTIMPL;
        }
        let enum_obj = Box::into_raw(Box::new(EnumFormatObj {
            vtbl: &ENUM_FORMAT_VTBL,
            ref_count: AtomicU32::new(1),
            index: AtomicU32::new(0),
        }));
        unsafe { *out = enum_obj.cast() };
        S_OK
    }

    unsafe extern "system" fn ef_qi(
        this: *mut c_void,
        riid: *const Guid,
        out: *mut *mut c_void,
    ) -> i32 {
        if out.is_null() || riid.is_null() {
            return E_INVALIDARG;
        }
        let id = unsafe { *riid };
        if id == IID_IUNKNOWN || id == IID_IENUM_FORMATETC {
            unsafe {
                ef_add_ref(this);
                *out = this;
            }
            S_OK
        } else {
            unsafe { *out = null_mut() };
            E_NOINTERFACE
        }
    }

    unsafe extern "system" fn ef_add_ref(this: *mut c_void) -> u32 {
        let obj = unsafe { &*(this as *const EnumFormatObj) };
        obj.ref_count.fetch_add(1, Ordering::Relaxed) + 1
    }

    unsafe extern "system" fn ef_release(this: *mut c_void) -> u32 {
        let obj = unsafe { &*(this as *const EnumFormatObj) };
        let prev = obj.ref_count.fetch_sub(1, Ordering::AcqRel);
        if prev == 1 {
            unsafe { drop(Box::from_raw(this as *mut EnumFormatObj)) };
        }
        prev - 1
    }

    unsafe extern "system" fn ef_next(
        this: *mut c_void,
        celt: u32,
        rgelt: *mut FormatEtc,
        fetched: *mut u32,
    ) -> i32 {
        if rgelt.is_null() {
            return E_INVALIDARG;
        }
        let obj = unsafe { &*(this as *const EnumFormatObj) };
        if celt == 0 {
            if !fetched.is_null() {
                unsafe { *fetched = 0 };
            }
            return S_OK;
        }
        let cur = obj.index.load(Ordering::Relaxed);
        if cur == 0 {
            obj.index.store(1, Ordering::Relaxed);
            unsafe {
                *rgelt = FormatEtc {
                    cf_format: CF_HDROP,
                    ptd: null_mut(),
                    dw_aspect: DVASPECT_CONTENT,
                    lindex: -1,
                    tymed: TYMED_HGLOBAL,
                };
                if !fetched.is_null() {
                    *fetched = 1;
                }
            }
            if celt == 1 { S_OK } else { S_FALSE }
        } else {
            if !fetched.is_null() {
                unsafe { *fetched = 0 };
            }
            S_FALSE
        }
    }

    unsafe extern "system" fn ef_skip(this: *mut c_void, celt: u32) -> i32 {
        let obj = unsafe { &*(this as *const EnumFormatObj) };
        let prev = obj
            .index
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |cur| {
                Some(cur.saturating_add(celt))
            })
            .unwrap_or(0);
        let next = prev.saturating_add(celt);
        if next <= 1 { S_OK } else { S_FALSE }
    }

    unsafe extern "system" fn ef_reset(this: *mut c_void) -> i32 {
        let obj = unsafe { &*(this as *const EnumFormatObj) };
        obj.index.store(0, Ordering::Relaxed);
        S_OK
    }

    unsafe extern "system" fn ef_clone(this: *mut c_void, out: *mut *mut c_void) -> i32 {
        if out.is_null() {
            return E_INVALIDARG;
        }
        let obj = unsafe { &*(this as *const EnumFormatObj) };
        let cloned = Box::into_raw(Box::new(EnumFormatObj {
            vtbl: &ENUM_FORMAT_VTBL,
            ref_count: AtomicU32::new(1),
            index: AtomicU32::new(obj.index.load(Ordering::Relaxed)),
        }));
        unsafe { *out = cloned.cast() };
        S_OK
    }

    pub fn start_external_file_drag(_frame: Option<&eframe::Frame>, paths: &[PathBuf]) -> bool {
        let mut wide_blob: Vec<u16> = Vec::new();
        for p in paths {
            let abs = ensure_absolute_for_exec(p);
            let clean = strip_verbatim_prefix(&abs);
            wide_blob.extend(clean.encode_utf16());
            wide_blob.push(0);
        }
        if wide_blob.is_empty() {
            return false;
        }
        wide_blob.push(0); // double-null terminator

        struct OleGuard(bool);
        impl Drop for OleGuard {
            fn drop(&mut self) {
                if self.0 {
                    unsafe { OleUninitialize() };
                }
            }
        }
        let hr_ole = unsafe { OleInitialize(null_mut()) };
        let _ole = OleGuard(hr_ole == S_OK || hr_ole == S_FALSE);

        let data_obj = Box::into_raw(Box::new(DataObjectObj {
            vtbl: &DATA_OBJECT_VTBL,
            ref_count: AtomicU32::new(1),
            wide_blob,
        }));
        let drop_src = Box::into_raw(Box::new(DropSourceObj {
            vtbl: &DROP_SOURCE_VTBL,
            ref_count: AtomicU32::new(1),
        }));

        let mut effect: u32 = 0;
        let hr = unsafe {
            DoDragDrop(
                data_obj.cast(),
                drop_src.cast(),
                DROPEFFECT_COPY | DROPEFFECT_MOVE,
                &raw mut effect,
            )
        };
        unsafe {
            do_release(data_obj.cast());
            ds_release(drop_src.cast());
        }
        hr == DRAGDROP_S_DROP || hr == DRAGDROP_S_CANCEL
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn OpenClipboard(hwnd_new_owner: *mut c_void) -> i32;
        fn EmptyClipboard() -> i32;
        fn SetClipboardData(u_format: u32, h_mem: *mut c_void) -> *mut c_void;
        fn GetClipboardData(u_format: u32) -> *mut c_void;
        fn CloseClipboard() -> i32;
    }

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn DragQueryFileW(h_drop: *mut c_void, i_file: u32, lpsz_file: *mut u16, cch: u32) -> u32;
    }

    pub fn set_clipboard_files(paths: &[PathBuf]) -> bool {
        let mut wide_blob: Vec<u16> = Vec::new();
        for p in paths {
            let abs = ensure_absolute_for_exec(p);
            let clean = strip_verbatim_prefix(&abs);
            wide_blob.extend(clean.encode_utf16());
            wide_blob.push(0);
        }
        if wide_blob.is_empty() {
            return false;
        }
        wide_blob.push(0);

        let hdr_size = std::mem::size_of::<DropFiles>();
        let str_bytes = wide_blob.len() * std::mem::size_of::<u16>();
        let total = hdr_size + str_bytes;

        let hmem = unsafe { GlobalAlloc(GHND, total) };
        if hmem.is_null() {
            return false;
        }
        let ptr = unsafe { GlobalLock(hmem) } as *mut u8;
        if ptr.is_null() {
            unsafe { GlobalFree(hmem) };
            return false;
        }
        unsafe {
            let hdr = DropFiles {
                p_files: hdr_size as u32,
                pt_x: 0,
                pt_y: 0,
                f_nc: 0,
                f_wide: 1,
            };
            std::ptr::copy_nonoverlapping((&raw const hdr).cast::<u8>(), ptr, hdr_size);
            std::ptr::copy_nonoverlapping(
                wide_blob.as_ptr().cast::<u8>(),
                ptr.add(hdr_size),
                str_bytes,
            );
            GlobalUnlock(hmem);
        }

        if unsafe { OpenClipboard(null_mut()) } == 0 {
            unsafe { GlobalFree(hmem) };
            return false;
        }
        unsafe { EmptyClipboard() };
        let res = unsafe { SetClipboardData(u32::from(CF_HDROP), hmem) };
        unsafe { CloseClipboard() };
        if res.is_null() {
            unsafe { GlobalFree(hmem) };
            return false;
        }
        true
    }

    pub fn get_clipboard_files() -> Vec<PathBuf> {
        if unsafe { OpenClipboard(null_mut()) } == 0 {
            return Vec::new();
        }
        let mut out = Vec::new();
        let hdrop = unsafe { GetClipboardData(u32::from(CF_HDROP)) };
        if !hdrop.is_null() {
            let count = unsafe { DragQueryFileW(hdrop, u32::MAX, null_mut(), 0) };
            for idx in 0..count {
                let len = unsafe { DragQueryFileW(hdrop, idx, null_mut(), 0) };
                if len == 0 {
                    continue;
                }
                let mut buf = vec![0u16; len as usize + 1];
                let copied = unsafe { DragQueryFileW(hdrop, idx, buf.as_mut_ptr(), len + 1) };
                if copied > 0 {
                    let s = String::from_utf16_lossy(&buf[..copied as usize]);
                    if !s.is_empty() {
                        out.push(PathBuf::from(s));
                    }
                }
            }
        }
        unsafe { CloseClipboard() };
        out
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::{AppChoice, ensure_absolute_for_exec, parse_desktop_exec_bin, split_command_tokens};
    use std::collections::HashSet;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};

    pub fn list_open_with_apps(_path: &Path) -> Vec<AppChoice> {
        let mut dirs = vec![
            PathBuf::from("/usr/share/applications"),
            PathBuf::from("/usr/local/share/applications"),
        ];
        if let Some(home_data) = dirs::data_local_dir() {
            dirs.push(home_data.join("applications"));
        }

        let mut choices = Vec::new();
        let mut seen = HashSet::new();
        for dir in dirs {
            let Ok(rd) = fs::read_dir(dir) else {
                continue;
            };
            for entry in rd.flatten().take(180) {
                let p = entry.path();
                if p.extension().and_then(|e| e.to_str()) != Some("desktop") {
                    continue;
                }
                let Ok(raw) = fs::read_to_string(&p) else {
                    continue;
                };
                let mut in_desktop_entry = false;
                let mut name = None;
                let mut exec_bin = None;
                let mut nodisplay = false;
                for line in raw.lines() {
                    let trimmed = line.trim();
                    if trimmed.is_empty() || trimmed.starts_with('#') {
                        continue;
                    }
                    if trimmed.starts_with('[') && trimmed.ends_with(']') {
                        if in_desktop_entry {
                            break;
                        }
                        in_desktop_entry = trimmed == "[Desktop Entry]";
                        continue;
                    }
                    if !in_desktop_entry {
                        continue;
                    }
                    if trimmed.eq_ignore_ascii_case("NoDisplay=true")
                        || trimmed.eq_ignore_ascii_case("Hidden=true")
                    {
                        nodisplay = true;
                        break;
                    }
                    if name.is_none()
                        && let Some(val) = trimmed.strip_prefix("Name=")
                    {
                        name = Some(val.trim().to_string());
                    } else if exec_bin.is_none()
                        && let Some(val) = trimmed.strip_prefix("Exec=")
                    {
                        exec_bin = parse_desktop_exec_bin(val);
                    }
                }
                if !nodisplay
                    && let (Some(n), Some(bin)) = (name, exec_bin)
                    && seen.insert(bin.clone())
                {
                    choices.push(AppChoice {
                        name: n,
                        target: bin,
                    });
                    if choices.len() >= 18 {
                        return choices;
                    }
                }
            }
        }
        choices
    }

    pub fn open_with_app(path: &Path, app_target: &str) -> Result<(), String> {
        let abs = ensure_absolute_for_exec(path);
        let trimmed = app_target.trim();
        if trimmed.is_empty() || trimmed.contains('\0') {
            return Err(String::from("Invalid application command"));
        }
        if Path::new(trimmed).exists() {
            Command::new(trimmed)
                .arg(&abs)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| format!("Failed to open with {app_target}: {e}"))?;
            return Ok(());
        }
        let tokens = split_command_tokens(trimmed);
        let Some((prog, args)) = tokens.split_first() else {
            return Err(String::from("Empty application command"));
        };
        Command::new(prog)
            .args(args)
            .arg(&abs)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("Failed to open with {app_target}: {e}"))?;
        Ok(())
    }

    pub fn open_with_os_picker(
        _frame: Option<&eframe::Frame>,
        _path: &Path,
    ) -> Result<bool, String> {
        Ok(false)
    }

    pub fn start_external_file_drag(_frame: Option<&eframe::Frame>, _paths: &[PathBuf]) -> bool {
        false
    }

    pub fn set_clipboard_files(paths: &[PathBuf]) -> bool {
        use std::io::Write;
        let payload: String = paths
            .iter()
            .map(|p| super::path_to_file_uri(p))
            .collect::<Vec<_>>()
            .join("\r\n");
        if payload.is_empty() {
            return false;
        }
        for (bin, args) in [
            ("wl-copy", vec!["--type", "text/uri-list"]),
            ("xclip", vec!["-selection", "clipboard", "-t", "text/uri-list"]),
        ] {
            if let Ok(mut child) = Command::new(bin)
                .args(&args)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                && let Some(mut stdin) = child.stdin.take()
            {
                let _ = stdin.write_all(payload.as_bytes());
                drop(stdin);
                if child.wait().is_ok_and(|st| st.success()) {
                    return true;
                }
            }
        }
        false
    }

    /// Runs `bin` with `args` and returns its stdout, but only if it finishes
    /// within `timeout`. Clipboard tools like `xclip -o` block until they can
    /// take ownership of the selection, so a stuck clipboard owner would
    /// otherwise freeze the UI thread indefinitely; killing it on timeout turns
    /// that into an empty result. The expected output (a URI list) is tiny, so
    /// draining stdout after exit cannot deadlock on a full pipe.
    fn run_clipboard_tool(
        bin: &str,
        args: &[&str],
        timeout: std::time::Duration,
    ) -> Option<Vec<u8>> {
        let mut child = Command::new(bin)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let deadline = std::time::Instant::now() + timeout;
        loop {
            match child.try_wait() {
                Ok(Some(_)) => {
                    let mut out = Vec::new();
                    if let Some(mut so) = child.stdout.take() {
                        let _ = std::io::Read::read_to_end(&mut so, &mut out);
                    }
                    return Some(out);
                }
                Ok(None) => {
                    if std::time::Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        return None;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(_) => return None,
            }
        }
    }

    pub fn get_clipboard_files() -> Vec<PathBuf> {
        for (bin, args) in [
            ("wl-paste", vec!["--no-newline", "--type", "text/uri-list"]),
            (
                "xclip",
                vec!["-selection", "clipboard", "-o", "-t", "text/uri-list"],
            ),
        ] {
            // A 2s cap keeps a hung clipboard owner from freezing the UI; a
            // healthy clipboard returns in a few ms, so this never trips in
            // practice.
            if let Some(out) =
                run_clipboard_tool(bin, &args, std::time::Duration::from_millis(2_000))
            {
                let parsed = super::parse_file_uri_list(&String::from_utf8_lossy(&out));
                if !parsed.is_empty() {
                    return parsed;
                }
            }
        }
        Vec::new()
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
mod platform {
    use super::AppChoice;
    use std::path::{Path, PathBuf};

    pub fn list_open_with_apps(_path: &Path) -> Vec<AppChoice> {
        Vec::new()
    }

    pub fn open_with_app(_path: &Path, _app_target: &str) -> Result<(), String> {
        Err(String::from("Open with is unsupported on this OS"))
    }

    pub fn open_with_os_picker(
        _frame: Option<&eframe::Frame>,
        _path: &Path,
    ) -> Result<bool, String> {
        Ok(false)
    }

    pub fn start_external_file_drag(_frame: Option<&eframe::Frame>, _paths: &[PathBuf]) -> bool {
        false
    }

    pub fn set_clipboard_files(_paths: &[PathBuf]) -> bool {
        false
    }

    pub fn get_clipboard_files() -> Vec<PathBuf> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        parse_desktop_exec_bin, parse_file_uri_list, path_to_file_uri, split_command_tokens,
        strip_verbatim_prefix,
    };
    use std::path::{Path, PathBuf};

    #[test]
    fn command_and_desktop_exec_parsing_handles_quotes() {
        assert_eq!(
            split_command_tokens(r#""/opt/My App/bin" --wait 'foo bar'"#),
            vec!["/opt/My App/bin", "--wait", "foo bar"]
        );
        assert_eq!(
            parse_desktop_exec_bin(r#"env QT_QPA=wayland "/opt/Sublime Text/subl" %F"#),
            Some(String::from("/opt/Sublime Text/subl"))
        );
        assert_eq!(
            strip_verbatim_prefix(Path::new(r"\\?\C:\Users\demo\test.txt")),
            r"C:\Users\demo\test.txt"
        );
        assert_eq!(
            strip_verbatim_prefix(Path::new(r"\\?\UNC\server\share\a.txt")),
            r"\\server\share\a.txt"
        );
        #[cfg(not(windows))]
        let sample_path = Path::new("/tmp/hello world/test file.txt");
        #[cfg(windows)]
        let sample_path = Path::new(r"C:\hello world\test file.txt");
        let uri = path_to_file_uri(sample_path);
        #[cfg(not(windows))]
        assert_eq!(uri, "file:///tmp/hello%20world/test%20file.txt");
        #[cfg(windows)]
        assert_eq!(uri, "file:///C:/hello%20world/test%20file.txt");
        assert_eq!(
            parse_file_uri_list(&format!(
                "#comment\n{uri}\r\nfile://evil-host/share/pwn.txt\nfile:///tmp/nul%00bad\n"
            )),
            vec![PathBuf::from(if cfg!(windows) {
                "C:/hello world/test file.txt"
            } else {
                "/tmp/hello world/test file.txt"
            })]
        );
    }

    #[test]
    fn parse_file_uri_list_rejects_remote_and_handles_localhost_utf8() {
        assert!(parse_file_uri_list("http://example.com/a\nfile://10.0.0.1/share/x").is_empty());
        let ok = parse_file_uri_list("file://localhost/tmp/%D0%BF%D1%80%D0%B8%D0%B2%D0%B5%D1%82.txt\n");
        assert_eq!(ok.len(), 1);
        assert!(ok[0].to_string_lossy().contains("привет.txt"));
    }

    #[test]
    fn split_command_tokens_handles_backslash_escapes_and_empty_quotes() {
        assert!(split_command_tokens("   \t\n  ").is_empty());
        assert_eq!(
            split_command_tokens(r#"vim --arg="" foo\ bar"#),
            vec!["vim", "--arg=", "foo bar"]
        );
    }

    #[test]
    fn parse_file_uri_list_ignores_comments_non_file_schemes_and_invalid_hex() {
        #[cfg(windows)]
        let (raw, expected0, expected1) = (
            "# comment\r\nhttps://example.com/ignored\r\nfile:///C:/tmp/hello%20world.txt\r\nfile:///C:/tmp/bad%ZZescape.txt\r\n",
            PathBuf::from(r"C:\tmp\hello world.txt"),
            PathBuf::from(r"C:\tmp\bad%ZZescape.txt"),
        );
        #[cfg(not(windows))]
        let (raw, expected0, expected1) = (
            "# comment\r\nhttps://example.com/ignored\r\nfile:///tmp/hello%20world.txt\r\nfile:///tmp/bad%ZZescape.txt\r\n",
            PathBuf::from("/tmp/hello world.txt"),
            PathBuf::from("/tmp/bad%ZZescape.txt"),
        );

        let paths = parse_file_uri_list(raw);
        assert_eq!(paths.len(), 2);
        assert_eq!(paths[0], expected0);
        assert_eq!(paths[1], expected1);
    }

    #[test]
    fn path_to_file_uri_percent_encodes_spaces_hashes_and_percent() {
        #[cfg(windows)]
        let (sample, expected_prefix) = (
            Path::new(r"C:\tmp\100% #1 dir\a b.txt"),
            "file:///C:/tmp/",
        );
        #[cfg(not(windows))]
        let (sample, expected_prefix) = (
            Path::new("/tmp/100% #1 dir/a b.txt"),
            "file:///tmp/",
        );

        let uri = path_to_file_uri(sample);
        assert!(uri.starts_with(expected_prefix));
        assert!(uri.contains("100%25%20%231%20dir/a%20b.txt"));
        let round = parse_file_uri_list(&uri);
        assert_eq!(round, vec![sample.to_path_buf()]);
    }

    #[test]
    fn parse_desktop_exec_bin_strips_env_prefix_and_field_codes() {
        assert_eq!(
            parse_desktop_exec_bin("env FOO=1 /usr/bin/code --new-window %F").as_deref(),
            Some("/usr/bin/code")
        );
        assert_eq!(parse_desktop_exec_bin("%f"), None);
    }

    #[test]
    fn strip_verbatim_prefix_preserves_regular_and_strips_extended_paths() {
        assert_eq!(strip_verbatim_prefix(Path::new("/Users/test/a")), "/Users/test/a");
        assert_eq!(strip_verbatim_prefix(Path::new(r"\\?\C:\Temp\a")), r"C:\Temp\a");
    }

    #[test]
    fn split_command_tokens_respects_single_and_double_quotes() {
        let toks = split_command_tokens(r#""/opt/My App/bin" --flag='a b' plain"#);
        assert_eq!(toks, vec!["/opt/My App/bin", "--flag=a b", "plain"]);
    }
}
