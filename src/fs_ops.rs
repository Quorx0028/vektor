use crate::settings::SortField;
use chrono::{DateTime, Local};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone)]
pub struct FileItem {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub is_hidden: bool,
    pub is_symlink: bool,
    pub size: u64,
    pub modified_secs: i64,
    pub kind_label: String,
    pub extension: String,
}

#[derive(Debug, Clone)]
pub struct ItemProperties {
    pub name: String,
    pub full_path: String,
    pub kind: String,
    pub size_bytes: u64,
    pub modified_text: String,
    pub created_text: String,
    pub is_hidden: bool,
    pub is_readonly: bool,
    pub permissions_text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardOp {
    Copy,
    Cut,
}

#[derive(Debug, Clone)]
pub struct FileClipboard {
    pub op: ClipboardOp,
    pub paths: Vec<PathBuf>,
}

/// Checks whether a file or directory is hidden on the current platform.
pub fn is_hidden_meta(name: &str, meta: Option<&fs::Metadata>) -> bool {
    if name.starts_with('.') {
        return true;
    }
    #[cfg(target_os = "macos")]
    if let Some(m) = meta {
        use std::os::macos::fs::MetadataExt;
        const UF_HIDDEN: u32 = 0x8000;
        if (m.st_flags() & UF_HIDDEN) != 0 {
            return true;
        }
    }
    #[cfg(target_os = "windows")]
    if let Some(m) = meta {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
        if (m.file_attributes() & FILE_ATTRIBUTE_HIDDEN) != 0 {
            return true;
        }
    }
    let _ = meta;
    false
}

pub fn system_time_to_secs(st: Option<SystemTime>) -> i64 {
    st.and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn format_timestamp(secs: i64) -> String {
    if secs <= 0 {
        return String::from("-");
    }
    if let Some(dt) = DateTime::from_timestamp(secs, 0) {
        let local: DateTime<Local> = dt.with_timezone(&Local);
        local.format("%Y-%m-%d %H:%M").to_string()
    } else {
        String::from("-")
    }
}

pub fn classify_kind(name: &str, is_dir: bool) -> (String, String) {
    if is_dir {
        return (String::from("Folder"), String::new());
    }
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let label = match ext.as_str() {
        "" => String::from("File"),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "ico" | "heic" | "tiff"
        | "tif" | "avif" => String::from("Image"),
        "mp4" | "mkv" | "mov" | "avi" | "webm" | "m4v" => String::from("Video"),
        "mp3" | "wav" | "flac" | "ogg" | "aac" | "m4a" | "opus" => String::from("Audio"),
        "zip" | "tar" | "gz" | "xz" | "bz2" | "7z" | "rar" | "zst" | "iso" => {
            String::from("Archive")
        }
        "dmg" | "pkg" | "exe" | "msi" | "deb" | "rpm" | "appimage" => {
            String::from("Installer")
        }
        "app" | "bundle" | "framework" => String::from("Application"),
        "rs" | "c" | "cpp" | "h" | "hpp" | "s" | "asm" | "py" | "js" | "ts" | "tsx"
        | "jsx" | "go" | "java" | "kt" | "swift" | "sh" | "zsh" | "bash" | "html" | "css"
        | "scss" | "sql" => String::from("Code"),
        "txt" | "md" | "log" | "json" | "toml" | "yaml" | "yml" | "xml" | "csv" | "ini"
        | "conf" | "cfg" | "env" | "lock" => String::from("Text"),
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "rtf" | "pages"
        | "numbers" | "key" => String::from("Document"),
        _ => format!("{} File", ext.to_ascii_uppercase()),
    };
    (label, ext)
}

pub fn display_name(name: &str, is_dir: bool, show_extensions: bool) -> String {
    if show_extensions || is_dir {
        return name.to_string();
    }
    if name.starts_with('.') && name[1..].find('.').is_none() {
        return name.to_string();
    }
    match Path::new(name).file_stem().and_then(|s| s.to_str()) {
        Some(stem) if !stem.is_empty() => stem.to_string(),
        _ => name.to_string(),
    }
}

pub fn read_directory(
    dir: &Path,
    show_hidden: bool,
    sort_by: SortField,
    sort_asc: bool,
    folders_first: bool,
) -> Result<Vec<FileItem>, String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("Cannot read {}: {e}", dir.display()))?;
    let mut items = Vec::new();

    for entry_res in entries {
        let Ok(entry) = entry_res else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().to_string();
        let path = entry.path();
        let sym_meta = fs::symlink_metadata(&path).ok();
        let is_symlink = sym_meta
            .as_ref()
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false);
        let meta = if is_symlink {
            fs::metadata(&path).ok().or(sym_meta)
        } else {
            sym_meta
        };

        let is_hidden = is_hidden_meta(&name, meta.as_ref());
        if !show_hidden && is_hidden {
            continue;
        }

        let is_dir = meta.as_ref().map(|m| m.is_dir()).unwrap_or(false);
        let size = if is_dir {
            0
        } else {
            meta.as_ref().map(|m| m.len()).unwrap_or(0)
        };
        let modified_secs = system_time_to_secs(meta.as_ref().and_then(|m| m.modified().ok()));
        let (kind_label, extension) = classify_kind(&name, is_dir);

        items.push(FileItem {
            name,
            path,
            is_dir,
            is_hidden,
            is_symlink,
            size,
            modified_secs,
            kind_label,
            extension,
        });
    }

    sort_items(&mut items, sort_by, sort_asc, folders_first);
    Ok(items)
}

pub fn sort_items(
    items: &mut [FileItem],
    sort_by: SortField,
    sort_asc: bool,
    folders_first: bool,
) {
    items.sort_by(|a, b| {
        if folders_first && a.is_dir != b.is_dir {
            return b.is_dir.cmp(&a.is_dir);
        }
        let ord = match sort_by {
            SortField::Name => a
                .name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
                .then_with(|| a.name.cmp(&b.name)),
            SortField::Size => a.size.cmp(&b.size).then_with(|| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            }),
            SortField::Modified => a.modified_secs.cmp(&b.modified_secs).then_with(|| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            }),
            SortField::Kind => a.kind_label.cmp(&b.kind_label).then_with(|| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            }),
        };
        if sort_asc { ord } else { ord.reverse() }
    });
}

pub fn inspect_properties(path: &Path) -> Result<ItemProperties, String> {
    let meta = fs::symlink_metadata(path)
        .map_err(|e| format!("Failed to read metadata for {}: {e}", path.display()))?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string_lossy().to_string());
    let is_dir = meta.is_dir();
    let is_hidden = is_hidden_meta(&name, Some(&meta));
    let (kind, _) = classify_kind(&name, is_dir);
    let size_bytes = if is_dir {
        compute_dir_size_bounded(path, 50_000)
    } else {
        meta.len()
    };

    #[cfg(unix)]
    let permissions_text = {
        use std::os::unix::fs::PermissionsExt;
        format!("{:o}", meta.permissions().mode() & 0o777)
    };
    #[cfg(not(unix))]
    let permissions_text = if meta.permissions().readonly() {
        String::from("Read-only")
    } else {
        String::from("Read/Write")
    };

    Ok(ItemProperties {
        name,
        full_path: path.to_string_lossy().to_string(),
        kind,
        size_bytes,
        modified_text: format_timestamp(system_time_to_secs(meta.modified().ok())),
        created_text: format_timestamp(system_time_to_secs(meta.created().ok())),
        is_hidden,
        is_readonly: meta.permissions().readonly(),
        permissions_text,
    })
}

fn compute_dir_size_bounded(root: &Path, max_entries: usize) -> u64 {
    let mut stack = vec![root.to_path_buf()];
    let mut total = 0u64;
    let mut visited = 0usize;
    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            visited += 1;
            if visited > max_entries {
                return total;
            }
            let Ok(m) = fs::symlink_metadata(entry.path()) else {
                continue;
            };
            if !m.file_type().is_symlink() && m.is_dir() {
                stack.push(entry.path());
            } else {
                total = total.saturating_add(m.len());
            }
        }
    }
    total
}

fn validate_single_name(name: &str) -> Result<&str, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(String::from("Name cannot be empty"));
    }
    if trimmed == "." || trimmed == ".." {
        return Err(String::from("Invalid name '.' or '..'"));
    }
    if trimmed.contains('/') || trimmed.contains('\\') || trimmed.contains('\0') {
        return Err(String::from("Name cannot contain path separators or NUL"));
    }
    #[cfg(target_os = "windows")]
    {
        if trimmed
            .chars()
            .any(|c| matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') || (c as u32) < 0x20)
        {
            return Err(String::from("Name contains characters forbidden on Windows"));
        }
        if trimmed.ends_with('.') || trimmed.ends_with(' ') {
            return Err(String::from("Name cannot end with '.' or space on Windows"));
        }
        let stem = trimmed.split('.').next().unwrap_or(trimmed).to_ascii_uppercase();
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
            return Err(format!("Reserved Windows device name: {trimmed}"));
        }
    }
    Ok(trimmed)
}

/// Returns true for filesystem roots, the user's home directory, and core OS
/// directories that must never be deleted, trashed, renamed, or cut-moved.
pub fn is_protected_system_path(path: &Path) -> bool {
    let canon = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if canon.parent().is_none() {
        return true;
    }
    if let Some(home) = dirs::home_dir() {
        let home_canon = fs::canonicalize(&home).unwrap_or(home);
        if canon == home_canon {
            return true;
        }
    }

    let s = canon.to_string_lossy();
    #[cfg(target_os = "macos")]
    {
        const PROTECTED: &[&str] = &[
            "/System",
            "/Library",
            "/Applications",
            "/Users",
            "/bin",
            "/sbin",
            "/usr",
            "/etc",
            "/var",
            "/private",
            "/private/etc",
            "/private/var",
            "/dev",
            "/Volumes",
        ];
        if PROTECTED.iter().any(|&p| s == p) {
            return true;
        }
    }
    #[cfg(target_os = "linux")]
    {
        const PROTECTED: &[&str] = &[
            "/bin", "/boot", "/dev", "/etc", "/home", "/lib", "/lib64", "/opt", "/proc", "/root",
            "/run", "/sbin", "/srv", "/sys", "/tmp", "/usr", "/var",
        ];
        if PROTECTED.iter().any(|&p| s == p) {
            return true;
        }
    }
    #[cfg(target_os = "windows")]
    {
        let lower = s.to_ascii_lowercase();
        let no_unc = lower.strip_prefix("\\\\?\\").unwrap_or(&lower);
        let trimmed = no_unc.trim_end_matches('\\');
        if trimmed.len() <= 2 && trimmed.ends_with(':') {
            return true;
        }
        const PROTECTED_SUFFIXES: &[&str] = &[
            ":\\windows",
            ":\\program files",
            ":\\program files (x86)",
            ":\\programdata",
            ":\\users",
        ];
        if PROTECTED_SUFFIXES.iter().any(|suf| trimmed.ends_with(suf)) {
            return true;
        }
    }
    let _ = s;
    false
}

pub fn create_folder(parent: &Path, name: &str) -> Result<PathBuf, String> {
    let valid = validate_single_name(name)?;
    let target = parent.join(valid);
    fs::create_dir(&target).map_err(|e| format!("Failed to create folder: {e}"))?;
    Ok(target)
}

pub fn create_empty_file(parent: &Path, name: &str) -> Result<PathBuf, String> {
    let valid = validate_single_name(name)?;
    let target = parent.join(valid);
    if fs::symlink_metadata(&target).is_ok() {
        return Err(String::from("File already exists"));
    }
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&target)
        .map_err(|e| format!("Failed to create file: {e}"))?;
    Ok(target)
}

pub fn rename_item(src: &Path, new_name: &str) -> Result<PathBuf, String> {
    if is_protected_system_path(src) {
        return Err(format!("Protected system path cannot be renamed: {}", src.display()));
    }
    let valid = validate_single_name(new_name)?;
    let Some(parent) = src.parent() else {
        return Err(String::from("Cannot rename root path"));
    };
    let dst = parent.join(valid);
    if dst == src {
        return Ok(dst);
    }
    if fs::symlink_metadata(&dst).is_ok() {
        return Err(format!("Target already exists: {}", dst.display()));
    }
    fs::rename(src, &dst).map_err(|e| format!("Failed to rename: {e}"))?;
    Ok(dst)
}

pub fn undo_rename(current_path: &Path, original_path: &Path) -> Result<PathBuf, String> {
    if is_protected_system_path(current_path) {
        return Err(format!(
            "Protected system path cannot be renamed: {}",
            current_path.display()
        ));
    }
    if fs::symlink_metadata(current_path).is_err() {
        return Err(format!(
            "Cannot undo rename: '{}' no longer exists",
            current_path.display()
        ));
    }
    if fs::symlink_metadata(original_path).is_ok() {
        return Err(format!(
            "Cannot undo rename: '{}' already exists",
            original_path.display()
        ));
    }
    fs::rename(current_path, original_path).map_err(|e| format!("Failed to undo rename: {e}"))?;
    Ok(original_path.to_path_buf())
}

pub fn move_to_trash(paths: &[PathBuf]) -> Result<(), String> {
    for p in paths {
        if is_protected_system_path(p) {
            return Err(format!("Refusing to trash protected system path: {}", p.display()));
        }
    }
    trash::delete_all(paths).map_err(|e| format!("Failed to move to trash: {e}"))
}

pub fn delete_permanently(paths: &[PathBuf]) -> Result<(), String> {
    for p in paths {
        if is_protected_system_path(p) {
            return Err(format!("Refusing to delete protected system path: {}", p.display()));
        }
    }
    for p in paths {
        let meta = fs::symlink_metadata(p)
            .map_err(|e| format!("Cannot access {}: {e}", p.display()))?;
        if meta.file_type().is_symlink() {
            #[cfg(windows)]
            if fs::remove_file(p).is_err() {
                fs::remove_dir(p)
                    .map_err(|e| format!("Failed to delete symlink {}: {e}", p.display()))?;
            }
            #[cfg(not(windows))]
            fs::remove_file(p)
                .map_err(|e| format!("Failed to delete symlink {}: {e}", p.display()))?;
        } else if meta.is_dir() {
            fs::remove_dir_all(p)
                .map_err(|e| format!("Failed to delete folder {}: {e}", p.display()))?;
        } else {
            fs::remove_file(p)
                .map_err(|e| format!("Failed to delete file {}: {e}", p.display()))?;
        }
    }
    Ok(())
}

pub fn paste_items(clipboard: &FileClipboard, dest_dir: &Path) -> Result<Vec<PathBuf>, String> {
    paste_items_with_progress(clipboard, dest_dir, None, None, None)
}

pub fn duplicate_items(paths: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    let mut created = Vec::new();
    for src in paths {
        let Some(parent) = src.parent() else {
            continue;
        };
        let clip = FileClipboard {
            op: ClipboardOp::Copy,
            paths: vec![src.clone()],
        };
        let mut res = paste_items(&clip, parent)?;
        created.append(&mut res);
    }
    Ok(created)
}

pub fn paste_items_with_progress(
    clipboard: &FileClipboard,
    dest_dir: &Path,
    bytes_done: Option<&std::sync::atomic::AtomicU64>,
    items_done: Option<&std::sync::atomic::AtomicUsize>,
    cancelled: Option<&std::sync::atomic::AtomicBool>,
) -> Result<Vec<PathBuf>, String> {
    use std::sync::atomic::Ordering;

    if !dest_dir.is_dir() {
        return Err(format!("Destination is not a directory: {}", dest_dir.display()));
    }
    let dest_canon = fs::canonicalize(dest_dir).unwrap_or_else(|_| dest_dir.to_path_buf());
    let mut created = Vec::new();
    for src in &clipboard.paths {
        if cancelled.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(String::from("Cancelled"));
        }
        let Some(file_name) = src.file_name() else {
            continue;
        };
        if clipboard.op == ClipboardOp::Cut {
            if is_protected_system_path(src) {
                return Err(format!("Protected system path cannot be moved: {}", src.display()));
            }
            if let Some(src_parent) = src.parent() {
                let src_parent_canon =
                    fs::canonicalize(src_parent).unwrap_or_else(|_| src_parent.to_path_buf());
                if src_parent_canon == dest_canon {
                    continue;
                }
            }
        }
        let src_meta = fs::symlink_metadata(src)
            .map_err(|e| format!("Cannot access {}: {e}", src.display()))?;
        if !src_meta.file_type().is_symlink() && src_meta.is_dir() {
            let src_canon = fs::canonicalize(src).unwrap_or_else(|_| src.to_path_buf());
            if dest_canon == src_canon || dest_canon.starts_with(&src_canon) {
                return Err(format!(
                    "Cannot paste folder '{}' into itself or a subfolder",
                    src.display()
                ));
            }
        }
        let mut target = dest_dir.join(file_name);
        if fs::symlink_metadata(&target).is_ok() {
            target = unique_target_path(dest_dir, &file_name.to_string_lossy());
        }

        match clipboard.op {
            ClipboardOp::Copy => {
                if let Err(e) = copy_recursive_with_progress(
                    src,
                    &target,
                    bytes_done,
                    items_done,
                    cancelled,
                    0,
                ) {
                    cleanup_incomplete_target(&target);
                    return Err(e);
                }
            }
            ClipboardOp::Cut => {
                if fs::rename(src, &target).is_err() {
                    if let Err(e) = copy_recursive_with_progress(
                        src,
                        &target,
                        bytes_done,
                        items_done,
                        cancelled,
                        0,
                    ) {
                        cleanup_incomplete_target(&target);
                        return Err(e);
                    }
                    if src_meta.file_type().is_symlink() {
                        #[cfg(windows)]
                        if fs::remove_file(src).is_err() {
                            fs::remove_dir(src).map_err(|e| {
                                format!("Copied, but failed to remove source: {e}")
                            })?;
                        }
                        #[cfg(not(windows))]
                        fs::remove_file(src)
                            .map_err(|e| format!("Copied, but failed to remove source: {e}"))?;
                    } else if src_meta.is_dir() {
                        fs::remove_dir_all(src)
                            .map_err(|e| format!("Copied, but failed to remove source: {e}"))?;
                    } else {
                        fs::remove_file(src)
                            .map_err(|e| format!("Copied, but failed to remove source: {e}"))?;
                    }
                } else if let Some(it) = items_done {
                    it.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
        created.push(target);
    }
    Ok(created)
}

fn cleanup_incomplete_target(target: &Path) {
    if let Ok(m) = fs::symlink_metadata(target) {
        if !m.file_type().is_symlink() && m.is_dir() {
            let _ = fs::remove_dir_all(target);
        } else {
            let _ = fs::remove_file(target);
        }
    }
}

fn unique_target_path(dir: &Path, orig_name: &str) -> PathBuf {
    let p = Path::new(orig_name);
    let stem = p
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| orig_name.to_string());
    let ext = p.extension().map(|e| e.to_string_lossy().to_string());
    for idx in 1..10_000 {
        let candidate_name = match &ext {
            Some(e) if !orig_name.starts_with('.') => format!("{stem} ({idx}).{e}"),
            _ => format!("{orig_name} ({idx})"),
        };
        let candidate = dir.join(candidate_name);
        if fs::symlink_metadata(&candidate).is_err() {
            return candidate;
        }
    }
    dir.join(format!("{orig_name}_copy"))
}

fn copy_recursive_with_progress(
    src: &Path,
    dst: &Path,
    bytes_done: Option<&std::sync::atomic::AtomicU64>,
    items_done: Option<&std::sync::atomic::AtomicUsize>,
    cancelled: Option<&std::sync::atomic::AtomicBool>,
    depth: usize,
) -> Result<(), String> {
    use std::io::{Read, Write};
    use std::sync::atomic::Ordering;

    if depth > 512 {
        return Err(String::from("Directory nesting exceeds safe copy depth limit"));
    }
    if cancelled.is_some_and(|c| c.load(Ordering::Relaxed)) {
        return Err(String::from("Cancelled"));
    }

    let meta = fs::symlink_metadata(src)
        .map_err(|e| format!("Cannot read {}: {e}", src.display()))?;
    if meta.file_type().is_symlink() {
        #[cfg(unix)]
        {
            let target = fs::read_link(src)
                .map_err(|e| format!("Cannot read symlink {}: {e}", src.display()))?;
            std::os::unix::fs::symlink(target, dst)
                .map_err(|e| format!("Cannot copy symlink {}: {e}", dst.display()))?;
            if let Some(it) = items_done {
                it.fetch_add(1, Ordering::Relaxed);
            }
            return Ok(());
        }
        #[cfg(not(unix))]
        {
            return Err(format!("Refusing to copy symlink directly: {}", src.display()));
        }
    }
    if meta.is_dir() {
        fs::create_dir_all(dst)
            .map_err(|e| format!("Cannot create dir {}: {e}", dst.display()))?;
        if let Some(it) = items_done {
            it.fetch_add(1, Ordering::Relaxed);
        }
        let entries = fs::read_dir(src)
            .map_err(|e| format!("Cannot read dir {}: {e}", src.display()))?;
        for entry_res in entries {
            let entry = entry_res
                .map_err(|e| format!("Cannot read entry in {}: {e}", src.display()))?;
            let child_src = entry.path();
            let child_dst = dst.join(entry.file_name());
            copy_recursive_with_progress(
                &child_src,
                &child_dst,
                bytes_done,
                items_done,
                cancelled,
                depth + 1,
            )?;
        }
    } else if !meta.is_file() {
        return Err(format!("Refusing to copy special/device file: {}", src.display()));
    } else {
        let mut reader = fs::File::open(src)
            .map_err(|e| format!("Cannot open {}: {e}", src.display()))?;
        let mut writer = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(dst)
            .map_err(|e| format!("Cannot create {}: {e}", dst.display()))?;
        let mut buf = vec![0u8; 512 * 1024];
        loop {
            if cancelled.is_some_and(|c| c.load(Ordering::Relaxed)) {
                drop(writer);
                let _ = fs::remove_file(dst);
                return Err(String::from("Cancelled"));
            }
            let n = reader
                .read(&mut buf)
                .map_err(|e| format!("Read error on {}: {e}", src.display()))?;
            if n == 0 {
                break;
            }
            if let Err(e) = writer.write_all(&buf[..n]) {
                drop(writer);
                let _ = fs::remove_file(dst);
                return Err(format!("Write error on {}: {e}", dst.display()));
            }
            if let Some(bd) = bytes_done {
                bd.fetch_add(n as u64, Ordering::Relaxed);
            }
        }
        let _ = fs::set_permissions(dst, meta.permissions());
        if let Some(it) = items_done {
            it.fetch_add(1, Ordering::Relaxed);
        }
    }
    Ok(())
}

/// Estimates total items and bytes for a set of paths (used by background jobs).
pub fn estimate_workload(
    paths: &[PathBuf],
    cancelled: Option<&std::sync::atomic::AtomicBool>,
) -> (usize, u64) {
    use std::sync::atomic::Ordering;
    const MAX_DEPTH: usize = 512;

    let mut stack: Vec<(PathBuf, usize)> = paths.iter().cloned().map(|p| (p, 0)).collect();
    let mut items = 0usize;
    let mut bytes = 0u64;
    while let Some((p, depth)) = stack.pop() {
        if cancelled.is_some_and(|c| c.load(Ordering::Relaxed)) {
            break;
        }
        let Ok(m) = fs::symlink_metadata(&p) else {
            continue;
        };
        items += 1;
        if m.file_type().is_symlink() {
            continue;
        }
        if m.is_dir() {
            if depth < MAX_DEPTH
                && let Ok(rd) = fs::read_dir(&p)
            {
                for e in rd.flatten() {
                    stack.push((e.path(), depth + 1));
                }
            }
        } else {
            bytes = bytes.saturating_add(m.len());
        }
    }
    (items, bytes)
}

pub fn ensure_absolute_for_exec(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    }
}

pub fn open_with_system(path: &Path) -> Result<(), String> {
    let abs_path = ensure_absolute_for_exec(path);
    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg(&abs_path)
            .spawn()
            .map_err(|e| format!("Failed to open {}: {e}", abs_path.display()))?;
        Ok(())
    }
    #[cfg(target_os = "linux")]
    {
        Command::new("xdg-open")
            .arg(&abs_path)
            .spawn()
            .map_err(|e| format!("Failed to open {}: {e}", abs_path.display()))?;
        return Ok(());
    }
    #[cfg(target_os = "windows")]
    {
        // Pass path via environment variable to Start-Process -LiteralPath so filenames
        // containing '&', '|', or '%' cannot trigger cmd.exe command injection.
        Command::new("powershell")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                "Start-Process -LiteralPath $env:VEKTOR_OPEN_TARGET",
            ])
            .env("VEKTOR_OPEN_TARGET", &abs_path)
            .spawn()
            .map_err(|e| format!("Failed to open {}: {e}", abs_path.display()))?;
        return Ok(());
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        let _ = abs_path;
        Err(String::from("Open with system is unsupported on this OS"))
    }
}

pub fn open_in_terminal(dir: &Path) -> Result<(), String> {
    let abs_dir = ensure_absolute_for_exec(dir);
    let target = if abs_dir.is_dir() {
        abs_dir.as_path()
    } else {
        abs_dir.parent().unwrap_or(abs_dir.as_path())
    };
    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .args(["-a", "Terminal"])
            .arg(target)
            .spawn()
            .map_err(|e| format!("Failed to open Terminal: {e}"))?;
        Ok(())
    }
    #[cfg(target_os = "windows")]
    {
        Command::new("cmd")
            .args(["/C", "start", "cmd.exe", "/K"])
            .current_dir(target)
            .spawn()
            .map_err(|e| format!("Failed to open terminal: {e}"))?;
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    {
        for term in ["x-terminal-emulator", "kitty", "alacritty", "gnome-terminal", "konsole", "xterm"] {
            if Command::new(term).current_dir(target).spawn().is_ok() {
                return Ok(());
            }
        }
        return Err(String::from("No supported terminal emulator found in PATH"));
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        let _ = target;
        Err(String::from("Open in terminal is unsupported on this OS"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_and_sorting_and_file_ops_work() {
        let base = std::env::temp_dir().join(format!("vektor_fs_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        create_folder(&base, "beta_dir").unwrap();
        create_folder(&base, ".hidden_dir").unwrap();
        create_empty_file(&base, "alpha.txt").unwrap();
        create_empty_file(&base, ".env").unwrap();

        let with_hidden =
            read_directory(&base, true, SortField::Name, true, true).unwrap();
        assert_eq!(with_hidden.len(), 4);
        assert!(with_hidden[0].is_dir && with_hidden[1].is_dir);
        assert_eq!(with_hidden[0].name, ".hidden_dir");
        assert_eq!(with_hidden[1].name, "beta_dir");
        assert_eq!(with_hidden[2].name, ".env");
        assert_eq!(with_hidden[3].name, "alpha.txt");

        let no_hidden =
            read_directory(&base, false, SortField::Name, true, true).unwrap();
        assert_eq!(no_hidden.len(), 2);
        assert_eq!(no_hidden[0].name, "beta_dir");
        assert_eq!(no_hidden[1].name, "alpha.txt");

        assert_eq!(display_name("archive.tar.gz", false, false), "archive.tar");
        assert_eq!(display_name(".env", false, false), ".env");
        assert_eq!(classify_kind("setup.dmg", false), (String::from("Installer"), String::from("dmg")));
        assert_eq!(classify_kind("pack.zip", false), (String::from("Archive"), String::from("zip")));
        assert_eq!(classify_kind("report.pdf", false), (String::from("Document"), String::from("pdf")));
        assert_eq!(classify_kind("photo.png", false), (String::from("Image"), String::from("png")));
        assert_eq!(classify_kind("Plugin.bundle", false), (String::from("Application"), String::from("bundle")));

        let renamed = rename_item(&base.join("alpha.txt"), "gamma.txt").unwrap();
        assert!(renamed.exists());

        // Undo rename fails safely if original name is now occupied by another file.
        create_empty_file(&base, "alpha.txt").unwrap();
        assert!(undo_rename(&renamed, &base.join("alpha.txt")).is_err());
        fs::remove_file(base.join("alpha.txt")).unwrap();
        let restored = undo_rename(&renamed, &base.join("alpha.txt")).unwrap();
        assert!(restored.exists());
        rename_item(&restored, "gamma.txt").unwrap();

        let clip = FileClipboard {
            op: ClipboardOp::Copy,
            paths: vec![base.join("beta_dir")],
        };
        assert!(paste_items(&clip, &base.join("beta_dir")).is_err());

        // Security checks: path traversal and protected root/home paths must be rejected.
        assert!(create_folder(&base, "../escape").is_err());
        assert!(create_empty_file(&base, "sub/file.txt").is_err());
        assert!(rename_item(&base.join("gamma.txt"), "../bad").is_err());
        assert!(rename_item(&base.join("gamma.txt"), "..").is_err());
        assert!(is_protected_system_path(Path::new("/")));
        assert!(delete_permanently(&[PathBuf::from("/")]).is_err());

        // Cut + paste into the same parent directory must be a safe no-op.
        let same_dir_cut = FileClipboard {
            op: ClipboardOp::Cut,
            paths: vec![base.join("gamma.txt")],
        };
        let created = paste_items(&same_dir_cut, &base).unwrap();
        assert!(created.is_empty());
        assert!(base.join("gamma.txt").exists());
        assert!(!base.join("gamma (1).txt").exists());

        #[cfg(unix)]
        {
            let broken_link = base.join("broken_link.txt");
            std::os::unix::fs::symlink(base.join("nonexistent_target.txt"), &broken_link).unwrap();
            assert!(create_empty_file(&base, "broken_link.txt").is_err());
            delete_permanently(std::slice::from_ref(&broken_link)).unwrap();
            assert!(fs::symlink_metadata(&broken_link).is_err());
        }

        let _ = fs::remove_dir_all(&base);
    }
}
