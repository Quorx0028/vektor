//! OS-level integration helpers.
//!
//! Currently provides the Linux "default file manager" registration: making
//! Vektor the handler for `inode/directory` so that double-clicking a folder
//! (or a file manager asking the OS to "open this folder") launches Vektor
//! instead of the desktop's built-in file manager.
//!
//! The functions here are intentionally `#[cfg(target_os = "linux")]` only —
//! macOS and Windows builds never compile or call them, keeping those binaries
//! free of Linux-specific integration code.

#[cfg(target_os = "linux")]
use std::path::{Path, PathBuf};
#[cfg(target_os = "linux")]
use std::process::Command;

/// Per-user `.desktop` launcher directory (`~/.local/share/applications`), or
/// `None` when neither `$XDG_DATA_HOME` nor `$HOME` can be resolved.
///
/// We deliberately do **not** fall back to a shared `/tmp` directory: a
/// world-writable location would let another user pre-create the `.desktop`
/// file (or a symlink at it) and hijack the default-handler registration.
#[cfg(target_os = "linux")]
fn desktop_app_dir() -> Option<PathBuf> {
    dirs::data_local_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join(".local/share")))
        .map(|base| base.join("applications"))
}

/// Queries the default application for `inode/directory` via `xdg-mime`.
///
/// Returns the desktop-file name (e.g. `org.gnome.nautilus.desktop`) or `None`
/// when `xdg-mime` is unavailable, fails, or reports no default.
#[cfg(target_os = "linux")]
pub fn query_default_mime() -> Option<String> {
    let out = Command::new("xdg-mime")
        .args(["query", "default", "inode/directory"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

/// Registers Vektor as the default handler for directories on Linux.
///
/// Writes (or refreshes) `~/.local/share/applications/vektor.desktop` pointing
/// at the current executable, then marks it as the default for
/// `inode/directory` through `xdg-mime`. Returns a human-readable error on
/// failure so the UI can surface it.
#[cfg(target_os = "linux")]
pub fn set_default_file_manager() -> Result<(), String> {
    let app_dir = desktop_app_dir().ok_or_else(|| {
        String::from("Cannot determine the per-user applications directory (set HOME or XDG_DATA_HOME)")
    })?;
    std::fs::create_dir_all(&app_dir)
        .map_err(|e| format!("Cannot create {}: {e}", app_dir.display()))?;

    let exe = std::env::current_exe()
        .map_err(|e| format!("Cannot resolve the Vektor executable path: {e}"))?;
    let exec = format_exec_path(&exe)?;

    let desktop_path = app_dir.join("vektor.desktop");
    let desktop_body = format!(
        "[Desktop Entry]\n\
         Name=Vektor\n\
         Comment=Fast file manager with Assembly SIMD search\n\
         Exec={exec} %f\n\
         Icon=vektor\n\
         Terminal=false\n\
         Type=Application\n\
         Categories=System;FileManager;Utility;\n\
         MimeType=inode/directory;\n\
         StartupNotify=true\n"
    );
    write_desktop_atomic(&desktop_path, &desktop_body)
        .map_err(|e| format!("Cannot write {}: {e}", desktop_path.display()))?;

    let status = Command::new("xdg-mime")
        .args(["default", "vektor.desktop", "inode/directory"])
        .status()
        .map_err(|e| format!("Could not start xdg-mime (install xdg-utils): {e}"))?;
    if !status.success() {
        return Err("xdg-mime reported a failure while setting the default".to_string());
    }

    // Best-effort cache refresh so menus and pickers pick up the change at once.
    let _ = Command::new("update-desktop-database").arg(&app_dir).status();
    Ok(())
}

/// Atomically writes `body` to `path` without ever writing *through* a
/// pre-existing symlink at the destination.
///
/// The content is written to a uniquely-named temp file in the same directory
/// (created with `O_CREAT|O_EXCL`, so a planted symlink at that name makes the
/// open fail instead of being followed), flushed to disk, then `rename`d over
/// the destination. `rename` replaces the destination entry itself, so a
/// `vektor.desktop` symlink cannot be used to clobber another file, and a crash
/// mid-write never leaves a half-written `.desktop` in place.
#[cfg(target_os = "linux")]
fn write_desktop_atomic(path: &Path, body: &str) -> std::io::Result<()> {
    use std::io::Write;
    let parent = path.parent().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid .desktop path")
    })?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("vektor.desktop");
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp_path = parent.join(format!(".{file_name}.{}.{}.tmp", std::process::id(), seq));

    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)?;
    let write_result = (|| {
        file.write_all(body.as_bytes())?;
        file.sync_all()
    })();
    drop(file);
    if let Err(e) = write_result {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e);
    }
    if let Err(e) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e);
    }
    Ok(())
}

/// Formats an executable path for a Desktop Entry `Exec=` value.
///
/// Per the Desktop Entry spec the `Exec` value is a single line whose arguments
/// may be wrapped in `"` (escaping `\` and `"` inside), and where `%` introduces
/// field codes (a literal `%` must be written `%%`). We therefore **always**
/// quote the path and escape `\`, `"`, and `%`. Paths that cannot be represented
/// safely on one line — non-UTF-8, or containing a newline / carriage return /
/// NUL — are rejected with an error rather than written, because an injected
/// newline could append arbitrary `Key=value` lines to the generated file.
#[cfg(target_os = "linux")]
fn format_exec_path(exe: &Path) -> Result<String, String> {
    let raw = exe.to_str().ok_or_else(|| {
        String::from("Executable path is not valid UTF-8; cannot write a safe .desktop Exec entry")
    })?;
    if raw.contains(['\n', '\r', '\0']) {
        return Err(String::from(
            "Executable path contains a control character; cannot write a safe .desktop Exec entry",
        ));
    }
    let escaped = raw
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%");
    Ok(format!("\"{escaped}\""))
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn format_exec_path_always_quotes_and_escapes() {
        assert_eq!(
            format_exec_path(Path::new("/usr/bin/vektor")).unwrap(),
            "\"/usr/bin/vektor\""
        );
        assert_eq!(
            format_exec_path(Path::new("/home/a b/vektor")).unwrap(),
            "\"/home/a b/vektor\""
        );
        // Backslash and double-quote inside the path are escaped.
        assert_eq!(
            format_exec_path(Path::new("/opt/a\"b\\c/vektor")).unwrap(),
            "\"/opt/a\\\"b\\\\c/vektor\""
        );
        // Percent signs are field-code markers and get doubled.
        assert_eq!(
            format_exec_path(Path::new("/opt/50%/vektor")).unwrap(),
            "\"/opt/50%%/vektor\""
        );
    }

    #[test]
    fn format_exec_path_rejects_control_characters_and_non_utf8() {
        assert!(format_exec_path(Path::new("/tmp/bad\npath")).is_err());
        assert!(format_exec_path(Path::new("/tmp/bad\rpath")).is_err());
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let non_utf8 = std::ffi::OsStr::from_bytes(b"/tmp/bad\xffpath");
            assert!(format_exec_path(Path::new(non_utf8)).is_err());
        }
    }

    #[test]
    fn desktop_app_dir_is_under_local_share_when_available() {
        if let Some(dir) = desktop_app_dir() {
            assert!(dir.ends_with("applications"));
            assert!(dir.to_string_lossy().contains(".local/share") || dir.is_absolute());
        }
    }
}