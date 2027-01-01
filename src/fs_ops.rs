use crate::settings::SortField;
use chrono::{DateTime, Local};
use std::collections::HashSet;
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
        // Case-insensitive: APFS is case-insensitive by default and
        // `canonicalize` does not normalize case, so "/USERS" or "/users/…"
        // must not slip past the protected list.
        if PROTECTED.iter().any(|&p| s.eq_ignore_ascii_case(p)) {
            return true;
        }
        // A direct child of /Users is a user home directory (including other
        // users' profiles, Shared, Public, Default) — never deletable/trashable/
        // renamable/cut-movable. The current user's own home is already covered
        // above; this closes the gap for sibling profiles.
        if let Some(parent) = canon.parent()
            && parent.to_string_lossy().eq_ignore_ascii_case("/Users")
        {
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
        // A direct child of /home is a user home directory (including other
        // users' profiles) — never deletable/trashable/renamable/cut-movable.
        if let Some(parent) = canon.parent()
            && parent.to_string_lossy() == "/home"
        {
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
        // A direct child of any ":\users" is a user profile directory (including
        // other users') — never deletable/trashable/renamable/cut-movable.
        if let Some(parent) = canon.parent()
            && parent.to_string_lossy().to_ascii_lowercase().ends_with(":\\users")
        {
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

fn is_same_case_only_target(src: &Path, dst: &Path) -> bool {
    if src == dst {
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let (Ok(sm), Ok(dm)) = (fs::symlink_metadata(src), fs::symlink_metadata(dst)) {
            return sm.dev() == dm.dev() && sm.ino() == dm.ino();
        }
        false
    }
    #[cfg(windows)]
    {
        src.to_string_lossy()
            .eq_ignore_ascii_case(&dst.to_string_lossy())
    }
    #[cfg(not(any(unix, windows)))]
    {
        false
    }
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
    if fs::symlink_metadata(&dst).is_ok() && !is_same_case_only_target(src, &dst) {
        return Err(format!("Target already exists: {}", dst.display()));
    }
    fs::rename(src, &dst).map_err(|e| format!("Failed to rename: {e}"))?;
    Ok(dst)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatchCaseMode {
    Unchanged,
    Lowercase,
    Uppercase,
    TitleCase,
}

#[derive(Debug, Clone)]
pub struct BatchRenameOptions {
    pub find: String,
    pub replace: String,
    pub case_sensitive: bool,
    pub template: String,
    pub start_num: usize,
    pub pad_digits: usize,
    pub case_mode: BatchCaseMode,
    pub include_ext: bool,
}

impl Default for BatchRenameOptions {
    fn default() -> Self {
        Self {
            find: String::new(),
            replace: String::new(),
            case_sensitive: false,
            template: String::new(),
            start_num: 1,
            pad_digits: 3,
            case_mode: BatchCaseMode::Unchanged,
            include_ext: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct BatchRenameRow {
    pub src: PathBuf,
    pub old_name: String,
    pub new_name: String,
    pub conflict: Option<String>,
    pub changed: bool,
}

fn replace_case_insensitive(haystack: &str, needle: &str, repl: &str) -> String {
    if needle.is_empty() {
        return haystack.to_string();
    }
    let h_lower = haystack.to_lowercase();
    let n_lower = needle.to_lowercase();
    if h_lower.len() != haystack.len() {
        // Fallback char-by-char matching when Unicode lowercasing shifts byte length.
        let h_chars: Vec<char> = haystack.chars().collect();
        let n_chars: Vec<char> = needle.chars().flat_map(char::to_lowercase).collect();
        if n_chars.is_empty() {
            return haystack.to_string();
        }
        let mut out = String::with_capacity(haystack.len());
        let mut i = 0;
        while i < h_chars.len() {
            let mut matched = true;
            if i + n_chars.len() <= h_chars.len() {
                for (j, &nc) in n_chars.iter().enumerate() {
                    let hc_low: Vec<char> = h_chars[i + j].to_lowercase().collect();
                    if hc_low.len() != 1 || hc_low[0] != nc {
                        matched = false;
                        break;
                    }
                }
            } else {
                matched = false;
            }
            if matched {
                out.push_str(repl);
                i += n_chars.len();
            } else {
                out.push(h_chars[i]);
                i += 1;
            }
        }
        return out;
    }

    let mut out = String::with_capacity(haystack.len());
    let mut last = 0;
    for (idx, _) in h_lower.match_indices(&n_lower) {
        if haystack.is_char_boundary(idx) && haystack.is_char_boundary(idx + n_lower.len()) {
            out.push_str(&haystack[last..idx]);
            out.push_str(repl);
            last = idx + n_lower.len();
        }
    }
    out.push_str(&haystack[last..]);
    out
}

fn to_title_case(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut cap_next = true;
    for ch in s.chars() {
        if !ch.is_alphanumeric() {
            out.push(ch);
            cap_next = true;
        } else if cap_next {
            for up in ch.to_uppercase() {
                out.push(up);
            }
            cap_next = false;
        } else {
            for lo in ch.to_lowercase() {
                out.push(lo);
            }
        }
    }
    out
}

fn batch_target_key(path: &Path) -> String {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        path.to_string_lossy().to_lowercase()
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        path.to_string_lossy().into_owned()
    }
}

/// Opens an existing regular file without blocking on Unix FIFOs/devices (`O_NONBLOCK` + `fstat`).
pub(crate) fn open_regular_file_no_block(
    path: &Path,
    follow_symlinks: bool,
) -> std::io::Result<fs::File> {
    let mut opts = fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut flags = libc::O_NONBLOCK;
        if !follow_symlinks {
            flags |= libc::O_NOFOLLOW;
        }
        opts.custom_flags(flags);
    }
    #[cfg(not(unix))]
    if !follow_symlinks {
        let meta = fs::symlink_metadata(path)?;
        if meta.file_type().is_symlink() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Refusing symlink file",
            ));
        }
    }
    let file = opts.open(path)?;
    if !file.metadata()?.file_type().is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Refusing non-regular/special file",
        ));
    }
    Ok(file)
}

/// Computes live preview rows for batch rename with collision/validity checking before disk writes.
pub fn compute_batch_rename_plan(
    targets: &[PathBuf],
    opts: &BatchRenameOptions,
) -> Vec<BatchRenameRow> {
    use std::collections::{HashMap, HashSet};

    let moving_sources: HashSet<String> = targets.iter().map(|p| batch_target_key(p)).collect();
    let mut planned: Vec<BatchRenameRow> = Vec::with_capacity(targets.len());
    let mut dest_counts: HashMap<String, usize> = HashMap::new();

    for (idx, src) in targets.iter().enumerate() {
        let old_name = src
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let is_dir = fs::symlink_metadata(src).is_ok_and(|m| !m.file_type().is_symlink() && m.is_dir());

        let (orig_base, orig_ext) = if opts.include_ext || is_dir {
            (old_name.clone(), String::new())
        } else if let Some(dot) = old_name.rfind('.')
            && dot > 0
        {
            (
                old_name[..dot].to_string(),
                old_name[dot + 1..].to_string(),
            )
        } else {
            (old_name.clone(), String::new())
        };

        let mut base = if opts.find.is_empty() {
            orig_base
        } else if opts.case_sensitive {
            orig_base.replace(&opts.find, &opts.replace)
        } else {
            replace_case_insensitive(&orig_base, &opts.find, &opts.replace)
        };

        if !opts.template.trim().is_empty() {
            let num = opts.start_num.saturating_add(idx);
            let width = opts.pad_digits.clamp(1, 8);
            let num_str = format!("{num:0width$}");
            base = opts
                .template
                .replace("{name}", &base)
                .replace("{n}", &num_str)
                .replace("{ext}", &orig_ext);
        }

        base = match opts.case_mode {
            BatchCaseMode::Unchanged => base,
            BatchCaseMode::Lowercase => base.to_lowercase(),
            BatchCaseMode::Uppercase => base.to_uppercase(),
            BatchCaseMode::TitleCase => to_title_case(&base),
        };

        let mut new_name = if opts.include_ext || is_dir || orig_ext.is_empty() || opts.template.contains("{ext}") {
            base
        } else {
            format!("{base}.{orig_ext}")
        };

        let mut conflict = if is_protected_system_path(src) {
            Some(String::from("Protected system path"))
        } else {
            validate_single_name(&new_name).err()
        };

        if conflict.is_none()
            && let Ok(valid) = validate_single_name(&new_name)
        {
            // The executor renames to the validated (trimmed) name, so the
            // plan must preview and disk-check the very same target string;
            // otherwise a name with leading/trailing spaces makes the
            // conflict check and the actual rename disagree.
            new_name = valid.to_string();
        }

        let changed = new_name != old_name;
        if let Some(parent) = src.parent() {
            let dst = parent.join(&new_name);
            let dst_key = batch_target_key(&dst);
            if changed {
                *dest_counts.entry(dst_key.clone()).or_insert(0) += 1;
                if conflict.is_none()
                    && !moving_sources.contains(&dst_key)
                    && fs::symlink_metadata(&dst).is_ok()
                    && !is_same_case_only_target(src, &dst)
                {
                    conflict = Some(String::from("Already exists on disk"));
                }
            } else {
                // Keep count accurate if another file tries to rename onto an unchanged source.
                *dest_counts.entry(dst_key).or_insert(0) += 1;
            }
        }

        planned.push(BatchRenameRow {
            src: src.clone(),
            old_name,
            new_name,
            conflict,
            changed,
        });
    }

    for row in &mut planned {
        if row.changed
            && row.conflict.is_none()
            && let Some(parent) = row.src.parent()
        {
            let dst_key = batch_target_key(&parent.join(&row.new_name));
            if dest_counts.get(&dst_key).copied().unwrap_or(0) > 1 {
                row.conflict = Some(String::from("Duplicate target name"));
            }
        }
    }

    planned
}

/// Executes a conflict-free batch rename using two-phase temp names so swaps and case changes succeed safely.
pub fn execute_batch_rename(plan: &[BatchRenameRow]) -> Result<Vec<(PathBuf, PathBuf)>, String> {
    if let Some(bad) = plan.iter().find(|r| r.changed && r.conflict.is_some()) {
        return Err(format!(
            "{}: {}",
            bad.old_name,
            bad.conflict.as_deref().unwrap_or("Invalid target name")
        ));
    }
    let mut seen_targets: HashSet<String> = HashSet::with_capacity(plan.len());
    let mut ops: Vec<(PathBuf, PathBuf)> = Vec::new();
    for r in plan.iter().filter(|r| r.changed) {
        if is_protected_system_path(&r.src) {
            return Err(format!("Protected system path cannot be renamed: {}", r.src.display()));
        }
        let valid = validate_single_name(&r.new_name)?;
        let Some(parent) = r.src.parent() else {
            return Err(String::from("Cannot rename root item"));
        };
        let dst = parent.join(valid);
        if !seen_targets.insert(batch_target_key(&dst)) {
            return Err(format!("Duplicate target name: {}", valid));
        }
        ops.push((r.src.clone(), dst));
    }
    if ops.is_empty() {
        return Ok(Vec::new());
    }

    // Phase 1: move all sources to unique staging names inside their own parent folder.
    let pid = std::process::id();
    let mut staged: Vec<(PathBuf, PathBuf, PathBuf)> = Vec::with_capacity(ops.len());
    for (idx, (src, dst)) in ops.iter().enumerate() {
        let Some(parent) = src.parent() else {
            return Err(String::from("Cannot rename root item"));
        };
        let mut temp_path = parent.join(format!(".vektor_br_tmp_{pid}_{idx}"));
        let mut salt = 0usize;
        while fs::symlink_metadata(&temp_path).is_ok() {
            salt += 1;
            temp_path = parent.join(format!(".vektor_br_tmp_{pid}_{idx}_{salt}"));
        }
        if let Err(e) = fs::rename(src, &temp_path) {
            for (orig, tmp, _) in staged.into_iter().rev() {
                let _ = fs::rename(&tmp, &orig);
            }
            return Err(format!("Failed preparing {}: {e}", src.display()));
        }
        staged.push((src.clone(), temp_path, dst.clone()));
    }

    // Phase 2: move staged items into their final destinations, rolling back if any fails.
    let mut completed: Vec<(PathBuf, PathBuf)> = Vec::with_capacity(staged.len());
    for idx in 0..staged.len() {
        let (_, ref tmp, ref dst) = staged[idx];
        if fs::symlink_metadata(dst).is_ok() {
            for (final_dst, orig) in completed.into_iter().rev() {
                let _ = fs::rename(&final_dst, &orig);
            }
            for (orig, rem_tmp, _) in staged.iter().skip(idx).rev() {
                let _ = fs::rename(rem_tmp, orig);
            }
            return Err(format!("Target already exists: {}", dst.display()));
        }
        if let Err(e) = fs::rename(tmp, dst) {
            for (final_dst, orig) in completed.into_iter().rev() {
                let _ = fs::rename(&final_dst, &orig);
            }
            for (orig, rem_tmp, _) in staged.iter().skip(idx).rev() {
                let _ = fs::rename(rem_tmp, orig);
            }
            return Err(format!("Failed renaming to {}: {e}", dst.display()));
        }
        completed.push((dst.clone(), staged[idx].0.clone()));
    }

    Ok(completed)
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
    // On case-insensitive filesystems (macOS/Windows) the original path still
    // resolves to the same file after a case-only rename, so it is not a real
    // conflict — mirror `rename_item` and allow the undo (a direct rename
    // updates the case there).
    if fs::symlink_metadata(original_path).is_ok()
        && !is_same_case_only_target(original_path, current_path)
    {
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

/// Trashes a single path with the protected-path guard. Used by the delete
/// job so a batch can report per-item results (how many succeeded, what
/// failed first) instead of failing the whole batch on the first error.
pub fn move_to_trash_item(p: &Path) -> Result<(), String> {
    if is_protected_system_path(p) {
        return Err(format!(
            "Refusing to trash protected system path: {}",
            p.display()
        ));
    }
    trash::delete(p).map_err(|e| format!("Failed to move to trash: {e}"))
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

pub fn strip_windows_verbatim(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path.to_path_buf()
    }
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
    paste_items_mapped_with_progress(clipboard, dest_dir, bytes_done, items_done, cancelled)
        .map(|pairs| pairs.into_iter().map(|(_, dst)| dst).collect())
}

pub fn paste_items_mapped_with_progress(
    clipboard: &FileClipboard,
    dest_dir: &Path,
    bytes_done: Option<&std::sync::atomic::AtomicU64>,
    items_done: Option<&std::sync::atomic::AtomicUsize>,
    cancelled: Option<&std::sync::atomic::AtomicBool>,
) -> Result<Vec<(PathBuf, PathBuf)>, String> {
    paste_items_tracked_with_progress(clipboard, dest_dir, bytes_done, items_done, cancelled, None)
}

pub fn paste_items_tracked_with_progress(
    clipboard: &FileClipboard,
    dest_dir: &Path,
    bytes_done: Option<&std::sync::atomic::AtomicU64>,
    items_done: Option<&std::sync::atomic::AtomicUsize>,
    cancelled: Option<&std::sync::atomic::AtomicBool>,
    transferred_sink: Option<&std::sync::Mutex<Vec<(PathBuf, PathBuf)>>>,
) -> Result<Vec<(PathBuf, PathBuf)>, String> {
    use std::sync::atomic::Ordering;

    if !dest_dir.is_dir() {
        return Err(format!("Destination is not a directory: {}", dest_dir.display()));
    }
    let dest_canon = fs::canonicalize(dest_dir).unwrap_or_else(|_| dest_dir.to_path_buf());
    if clipboard.op == ClipboardOp::Copy {
        let (_, est_bytes) = estimate_workload(&clipboard.paths, cancelled);
        if cancelled.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(String::from("Cancelled"));
        }
        crate::drives::check_dest_disk_space(dest_dir, est_bytes)?;
    }
    let mut created = Vec::new();

    // Pre-validate move safety for every item before moving anything: a
    // protected path or a folder-pasted-into-itself cycle discovered late in
    // the list must not abort a Cut after earlier items were already moved.
    // Inaccessible paths are intentionally tolerated here; they still fail in
    // the move loop below, after earlier valid items were processed.
    for src in &clipboard.paths {
        if clipboard.op == ClipboardOp::Cut && is_protected_system_path(src) {
            return Err(format!("Protected system path cannot be moved: {}", src.display()));
        }
        if let Ok(src_meta) = fs::symlink_metadata(src)
            && !src_meta.file_type().is_symlink()
            && src_meta.is_dir()
        {
            let src_canon = fs::canonicalize(src).unwrap_or_else(|_| src.to_path_buf());
            if dest_canon == src_canon || dest_canon.starts_with(&src_canon) {
                return Err(format!(
                    "Cannot paste folder '{}' into itself or a subfolder",
                    src.display()
                ));
            }
        }
    }

    for src in &clipboard.paths {
        if cancelled.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(String::from("Cancelled"));
        }
        let Some(file_name) = src.file_name() else {
            continue;
        };
        if clipboard.op == ClipboardOp::Cut
            && let Some(src_parent) = src.parent()
        {
            let src_parent_canon =
                fs::canonicalize(src_parent).unwrap_or_else(|_| src_parent.to_path_buf());
            if src_parent_canon == dest_canon {
                continue;
            }
        }
        let src_meta = fs::symlink_metadata(src)
            .map_err(|e| format!("Cannot access {}: {e}", src.display()))?;
        let mut target = dest_dir.join(file_name);
        if fs::symlink_metadata(&target).is_ok() {
            target = unique_target_path(dest_dir, &file_name.to_string_lossy());
        }

        match clipboard.op {
            ClipboardOp::Copy => {
                copy_recursive_with_progress(src, &target, bytes_done, items_done, cancelled)?;
            }
            ClipboardOp::Cut => {
                // `rename` silently replaces an existing target on Unix, so
                // re-check right before the move: a destination that appeared
                // since the unique name was chosen must never be clobbered.
                if fs::symlink_metadata(&target).is_ok() {
                    target = unique_target_path(dest_dir, &file_name.to_string_lossy());
                    if fs::symlink_metadata(&target).is_ok() {
                        return Err(format!("Target already exists: {}", target.display()));
                    }
                }
                match fs::rename(src, &target) {
                    Ok(()) => {
                        if let Some(it) = items_done {
                            it.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                    Err(e) if is_cross_device_error(&e) => {
                        // Only a cross-device rename may fall back to
                        // copy+delete; any other failure (permissions, busy
                        // file, ...) is a real error, not a different device.
                        let (_, item_bytes) = estimate_workload(std::slice::from_ref(src), cancelled);
                        if cancelled.is_some_and(|c| c.load(Ordering::Relaxed)) {
                            return Err(String::from("Cancelled"));
                        }
                        crate::drives::check_dest_disk_space(dest_dir, item_bytes)?;
                        copy_recursive_with_progress(
                            src,
                            &target,
                            bytes_done,
                            items_done,
                            cancelled,
                        )?;
                        // Record the completed copy before deleting the
                        // source: if the deletion fails, the app must still
                        // know the duplicate exists instead of silently
                        // losing track of it and creating more on retry.
                        let pair = (src.clone(), target.clone());
                        if let Some(sink) = transferred_sink
                            && let Ok(mut guard) = sink.lock()
                        {
                            guard.push(pair.clone());
                        }
                        created.push(pair);
                        remove_cut_source(src, &src_meta).map_err(|e| {
                            format!("Copied, but failed to remove source: {e}")
                        })?;
                        continue;
                    }
                    Err(e) => {
                        return Err(format!("Cannot move {}: {e}", src.display()));
                    }
                }
            }
        }
        let pair = (src.clone(), target);
        if let Some(sink) = transferred_sink
            && let Ok(mut guard) = sink.lock()
        {
            guard.push(pair.clone());
        }
        created.push(pair);
    }
    Ok(created)
}

/// True when a rename failed because source and target live on different
/// devices (EXDEV on Unix, ERROR_NOT_SAME_DEVICE / ERROR_PRIVILEGE_NOT_HELD
/// on Windows) — the only case where a copy+delete fallback is safe.
fn is_cross_device_error(e: &std::io::Error) -> bool {
    #[cfg(windows)]
    {
        // ERROR_NOT_SAME_DEVICE (17) or ERROR_PRIVILEGE_NOT_HELD (1314).
        matches!(e.raw_os_error(), Some(17) | Some(1314))
    }
    #[cfg(not(windows))]
    {
        // EXDEV (18). Unix uses 17 for EEXIST, which is *not* a cross-device
        // condition, so it must not be matched here (doing so would turn a
        // rename race into a silent copy+delete and leave duplicates).
        matches!(e.raw_os_error(), Some(18))
    }
}

/// Deletes the source of a cross-device cut after its copy completed.
fn remove_cut_source(src: &Path, meta: &fs::Metadata) -> std::io::Result<()> {
    if meta.file_type().is_symlink() {
        #[cfg(windows)]
        {
            return fs::remove_file(src).or_else(|_| fs::remove_dir(src));
        }
        #[cfg(not(windows))]
        {
            return fs::remove_file(src);
        }
    }
    if meta.is_dir() {
        return fs::remove_dir_all(src);
    }
    fs::remove_file(src)
}

pub fn unique_target_path(dir: &Path, orig_name: &str) -> PathBuf {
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
    let suffix = std::process::id();
    for n in 0..10_000usize {
        let candidate = if n == 0 {
            dir.join(format!("{orig_name}_copy_{suffix}"))
        } else {
            dir.join(format!("{orig_name}_copy_{suffix}_{n}"))
        };
        if fs::symlink_metadata(&candidate).is_err() {
            return candidate;
        }
    }
    dir.join(format!("{orig_name}_copy_{suffix}_fallback"))
}

fn copy_recursive_with_progress(
    root_src: &Path,
    root_dst: &Path,
    bytes_done: Option<&std::sync::atomic::AtomicU64>,
    items_done: Option<&std::sync::atomic::AtomicUsize>,
    cancelled: Option<&std::sync::atomic::AtomicBool>,
) -> Result<(), String> {
    // Track the root destination we created exclusively so a failed copy can
    // remove exactly what it created and never touch a pre-existing target.
    let mut owned_root: Option<PathBuf> = None;
    let mut dir_perms: Vec<(PathBuf, std::fs::Permissions)> = Vec::new();
    let result = copy_recursive_inner(
        root_src,
        root_dst,
        bytes_done,
        items_done,
        cancelled,
        &mut owned_root,
        &mut dir_perms,
    );
    match result {
        Ok(()) => {
            // Restore directory modes only after every child was copied, so
            // a read-only source directory never blocks writes into it.
            for (dir, perms) in dir_perms {
                let _ = fs::set_permissions(&dir, perms);
            }
            Ok(())
        }
        Err(e) => {
            if let Some(root) = owned_root {
                remove_tree_quiet(&root);
            }
            Err(e)
        }
    }
}

fn remove_tree_quiet(path: &Path) {
    let Ok(m) = fs::symlink_metadata(path) else {
        return;
    };
    if m.file_type().is_symlink() || !m.is_dir() {
        let _ = fs::remove_file(path);
    } else {
        let _ = fs::remove_dir_all(path);
    }
}

#[allow(clippy::too_many_arguments)]
fn copy_recursive_inner(
    root_src: &Path,
    root_dst: &Path,
    bytes_done: Option<&std::sync::atomic::AtomicU64>,
    items_done: Option<&std::sync::atomic::AtomicUsize>,
    cancelled: Option<&std::sync::atomic::AtomicBool>,
    owned_root: &mut Option<PathBuf>,
    dir_perms: &mut Vec<(PathBuf, std::fs::Permissions)>,
) -> Result<(), String> {
    use std::io::{Read, Write};
    use std::sync::atomic::Ordering;

    let mut stack: Vec<(PathBuf, PathBuf, usize)> =
        vec![(root_src.to_path_buf(), root_dst.to_path_buf(), 0)];
    let mut buf = vec![0u8; 512 * 1024];

    while let Some((src, dst, depth)) = stack.pop() {
        if depth > 512 {
            return Err(String::from("Directory nesting exceeds safe copy depth limit"));
        }
        if cancelled.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(String::from("Cancelled"));
        }

        let meta = fs::symlink_metadata(&src)
            .map_err(|e| format!("Cannot read {}: {e}", src.display()))?;
        if meta.file_type().is_symlink() {
            #[cfg(unix)]
            {
                let target = fs::read_link(&src)
                    .map_err(|e| format!("Cannot read symlink {}: {e}", src.display()))?;
                std::os::unix::fs::symlink(target, &dst)
                    .map_err(|e| format!("Cannot copy symlink {}: {e}", dst.display()))?;
                if depth == 0 {
                    *owned_root = Some(dst.clone());
                }
                if let Some(it) = items_done {
                    it.fetch_add(1, Ordering::Relaxed);
                }
                continue;
            }
            #[cfg(not(unix))]
            {
                return Err(format!("Refusing to copy symlink directly: {}", src.display()));
            }
        }
        if meta.is_dir() {
            if depth == 0 {
                // Create the root exclusively: silently merging into a
                // pre-existing destination (or writing through a symlink
                // planted at the target path) could corrupt foreign data,
                // and a later cleanup must never delete it.
                fs::create_dir(&dst)
                    .map_err(|e| format!("Cannot create dir {}: {e}", dst.display()))?;
                *owned_root = Some(dst.clone());
            } else {
                fs::create_dir_all(&dst)
                    .map_err(|e| format!("Cannot create dir {}: {e}", dst.display()))?;
            }
            dir_perms.push((dst.clone(), meta.permissions()));
            if let Some(it) = items_done {
                it.fetch_add(1, Ordering::Relaxed);
            }
            let entries = fs::read_dir(&src)
                .map_err(|e| format!("Cannot read dir {}: {e}", src.display()))?;
            for entry_res in entries {
                let entry = entry_res
                    .map_err(|e| format!("Cannot read entry in {}: {e}", src.display()))?;
                let child_src = entry.path();
                let child_dst = dst.join(entry.file_name());
                stack.push((child_src, child_dst, depth + 1));
            }
        } else if !meta.is_file() {
            return Err(format!("Refusing to copy special/device file: {}", src.display()));
        } else {
            let mut reader = open_regular_file_no_block(&src, false)
                .map_err(|e| format!("Cannot open {}: {e}", src.display()))?;
            let mut open_opts = fs::OpenOptions::new();
            open_opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
                // Create with the source mode from the start so a private
                // file is never world-readable while it is being written
                // (umask still applies; set_permissions below restores the
                // exact mode afterwards).
                open_opts.mode(meta.permissions().mode() & 0o7777);
            }
            let mut writer = open_opts
                .open(&dst)
                .map_err(|e| format!("Cannot create {}: {e}", dst.display()))?;
            if depth == 0 {
                *owned_root = Some(dst.clone());
            }
            loop {
                if cancelled.is_some_and(|c| c.load(Ordering::Relaxed)) {
                    drop(writer);
                    let _ = fs::remove_file(&dst);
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
                    let _ = fs::remove_file(&dst);
                    return Err(format!("Write error on {}: {e}", dst.display()));
                }
                if let Some(bd) = bytes_done {
                    bd.fetch_add(n as u64, Ordering::Relaxed);
                }
            }
            let _ = fs::set_permissions(&dst, meta.permissions());
            if let Some(it) = items_done {
                it.fetch_add(1, Ordering::Relaxed);
            }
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
        // NOTE: deliberately no indexer skip-list filter here — the actual
        // copy walks every path, so the estimate must count every path too;
        // skipping would understate the disk-space precheck and the
        // progress denominator.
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

#[cfg(target_os = "windows")]
pub fn windows_system32_exe(rel: &str) -> PathBuf {
    let root = std::env::var_os("SystemRoot")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    root.join("System32").join(rel)
}

/// Resolves a bare program name to an absolute path without consulting the
/// current working directory.
///
/// `CreateProcess` searches the *current directory* before System32/PATH when
/// given a bare name, so spawning `notepad.exe` / `code` from a Vektor instance
/// started inside an attacker-controlled folder (e.g. a portable run from an
/// extracted archive) could execute a planted binary. Resolving up front —
/// System32 first, then PATH while skipping empty entries (an empty PATH entry
/// means the CWD on Windows) — removes that hijack vector. Names that already
/// contain a path separator are returned unchanged.
///
/// Returns `Err` when a bare name cannot be found in System32 or PATH: falling
/// back to the bare name would let `CreateProcess` consult the CWD, re-opening
/// the hijack vector this resolver exists to close.
#[cfg(target_os = "windows")]
pub fn resolve_windows_program(name: &str) -> Result<PathBuf, String> {
    if name.contains(['\\', '/']) {
        return Ok(PathBuf::from(name));
    }
    let sys = windows_system32_exe(name);
    if sys.is_file() {
        return Ok(sys);
    }
    let needs_exe = !name.to_ascii_lowercase().ends_with(".exe");
    if needs_exe {
        let sys_exe = windows_system32_exe(&format!("{name}.exe"));
        if sys_exe.is_file() {
            return Ok(sys_exe);
        }
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            if dir.as_os_str().is_empty() {
                continue;
            }
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Ok(candidate);
            }
            if needs_exe {
                let candidate_exe = dir.join(format!("{name}.exe"));
                if candidate_exe.is_file() {
                    return Ok(candidate_exe);
                }
            }
        }
    }
    Err(format!("Program not found: {name}"))
}

pub fn open_with_system(path: &Path) -> Result<(), String> {
    let abs_path = ensure_absolute_for_exec(path);
    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg("--")
            .arg(&abs_path)
            .spawn()
            .map_err(|e| format!("Failed to open {}: {e}", abs_path.display()))?;
        Ok(())
    }
    #[cfg(target_os = "linux")]
    {
        Command::new("xdg-open")
            .arg("--")
            .arg(&abs_path)
            .spawn()
            .map_err(|e| format!("Failed to open {}: {e}", abs_path.display()))?;
        return Ok(());
    }
    #[cfg(target_os = "windows")]
    {
        // Resolve absolute System32 path to prevent CWD binary-planting hijacking, and
        // pass path via env var to Start-Process -LiteralPath to prevent command injection.
        let ps = windows_system32_exe(r"WindowsPowerShell\v1.0\powershell.exe");
        Command::new(ps)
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
            .args(["-a", "Terminal", "--"])
            .arg(target)
            .spawn()
            .map_err(|e| format!("Failed to open Terminal: {e}"))?;
        Ok(())
    }
    #[cfg(target_os = "windows")]
    {
        // Use explicit System32 binary paths (never bare `cmd.exe`, which searches target CWD
        // before %PATH% -> CWD hijacking), and use PowerShell Set-Location for UNC paths.
        if target.to_string_lossy().starts_with(r"\\") {
            let ps = windows_system32_exe(r"WindowsPowerShell\v1.0\powershell.exe");
            Command::new(ps)
                .args([
                    "-NoExit",
                    "-Command",
                    "Set-Location -LiteralPath $env:VEKTOR_TERM_DIR",
                ])
                .env("VEKTOR_TERM_DIR", target)
                .spawn()
                .map_err(|e| format!("Failed to open terminal: {e}"))?;
        } else {
            let sys_cmd = windows_system32_exe("cmd.exe");
            Command::new(&sys_cmd)
                .args(["/C", "start", ""])
                .arg(&sys_cmd)
                .arg("/K")
                .current_dir(target)
                .spawn()
                .map_err(|e| format!("Failed to open terminal: {e}"))?;
        }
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

    #[test]
    fn batch_rename_handles_swaps_templates_and_conflicts() {
        let base = std::env::temp_dir().join(format!("vektor_batch_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let a = create_empty_file(&base, "Photo_Alpha.jpg").unwrap();
        let b = create_empty_file(&base, "Photo_Beta.jpg").unwrap();
        let conflict_existing = create_empty_file(&base, "taken.jpg").unwrap();

        // Template + numbering preserves extension and formats sequence cleanly.
        let opts = BatchRenameOptions {
            find: String::from("photo_"),
            replace: String::new(),
            case_sensitive: false,
            template: String::from("vac_{n}_{name}"),
            start_num: 1,
            pad_digits: 3,
            case_mode: BatchCaseMode::Lowercase,
            include_ext: false,
        };
        let plan = compute_batch_rename_plan(&[a.clone(), b.clone()], &opts);
        assert_eq!(plan.len(), 2);
        assert_eq!(plan[0].new_name, "vac_001_alpha.jpg");
        assert_eq!(plan[1].new_name, "vac_002_beta.jpg");
        assert!(plan.iter().all(|r| r.conflict.is_none()));

        let done = execute_batch_rename(&plan).unwrap();
        assert_eq!(done.len(), 2);
        assert!(base.join("vac_001_alpha.jpg").exists());
        assert!(base.join("vac_002_beta.jpg").exists());

        // Cyclic swap test: swapping two names succeeds cleanly via 2-phase temp staging.
        let swap_a = base.join("vac_001_alpha.jpg");
        let swap_b = base.join("vac_002_beta.jpg");
        let swap_plan = vec![
            BatchRenameRow {
                src: swap_a.clone(),
                old_name: String::from("vac_001_alpha.jpg"),
                new_name: String::from("vac_002_beta.jpg"),
                conflict: None,
                changed: true,
            },
            BatchRenameRow {
                src: swap_b.clone(),
                old_name: String::from("vac_002_beta.jpg"),
                new_name: String::from("vac_001_alpha.jpg"),
                conflict: None,
                changed: true,
            },
        ];
        execute_batch_rename(&swap_plan).unwrap();
        assert!(swap_a.exists() && swap_b.exists());

        // Conflict detection blocks overwrite on existing unrelated file.
        let bad_opts = BatchRenameOptions {
            template: String::from("taken"),
            ..BatchRenameOptions::default()
        };
        let bad_plan = compute_batch_rename_plan(&[swap_a, swap_b], &bad_opts);
        assert!(bad_plan.iter().any(|r| r.conflict.is_some()));
        assert!(execute_batch_rename(&bad_plan).is_err());
        let _ = conflict_existing;
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn rename_allows_case_only_change_and_blocks_unrelated_overwrite() {
        let base = std::env::temp_dir().join(format!("vektor_case_rename_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        let src = create_empty_file(&base, "alpha.txt").unwrap();
        let other = create_empty_file(&base, "beta.txt").unwrap();
        assert!(rename_item(&src, "beta.txt").is_err());

        let renamed = rename_item(&src, "Alpha.txt").unwrap();
        assert!(renamed.exists());
        assert!(other.exists());

        let _ = fs::remove_dir_all(&base);
    }

    struct TempDirGuard(PathBuf);
    impl TempDirGuard {
        fn new(tag: &str) -> Self {
            static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
            let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let p = std::env::temp_dir().join(format!("vektor_fs_{tag}_{}_{n}", std::process::id()));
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
    fn validate_single_name_rejects_traversal_nul_and_empty() {
        assert_eq!(validate_single_name("  hello.txt  ").unwrap(), "hello.txt");
        assert!(validate_single_name("").is_err());
        assert!(validate_single_name("   ").is_err());
        assert!(validate_single_name(".").is_err());
        assert!(validate_single_name("..").is_err());
        assert!(validate_single_name("../evil").is_err());
        assert!(validate_single_name("a/b").is_err());
        assert!(validate_single_name("a\\b").is_err());
        assert!(validate_single_name("a\0b").is_err());
    }

    #[test]
    fn protected_system_paths_refuse_trash_delete_and_rename() {
        #[cfg(unix)]
        let root = PathBuf::from("/");
        #[cfg(windows)]
        let root = PathBuf::from("C:\\");

        assert!(is_protected_system_path(&root));
        if let Some(home) = dirs::home_dir() {
            assert!(is_protected_system_path(&home));
            assert!(rename_item(&home, "hacked_home").is_err());
            assert!(move_to_trash(std::slice::from_ref(&home)).is_err());
            assert!(move_to_trash_item(&home).is_err());
            assert!(delete_permanently(&[home]).is_err());
        }
        assert!(delete_permanently(std::slice::from_ref(&root)).is_err());
        assert!(move_to_trash_item(&root).is_err());
        assert!(move_to_trash(&[root]).is_err());
    }

    #[test]
    fn paste_blocks_self_and_subfolder_cycles_for_copy_and_cut() {
        let dir = TempDirGuard::new("paste_cycle");
        let a = create_folder(dir.path(), "a").unwrap();
        let sub = create_folder(&a, "sub").unwrap();
        let copy_clip = FileClipboard {
            op: ClipboardOp::Copy,
            paths: vec![a.clone()],
        };
        assert!(paste_items(&copy_clip, &a).is_err());
        assert!(paste_items(&copy_clip, &sub).is_err());

        let cut_clip = FileClipboard {
            op: ClipboardOp::Cut,
            paths: vec![a],
        };
        assert!(paste_items(&cut_clip, &sub).is_err());
    }

    #[test]
    fn paste_cancel_cleans_up_incomplete_target() {
        let dir = TempDirGuard::new("paste_cancel");
        let src_dir = create_folder(dir.path(), "src").unwrap();
        let dst_dir = create_folder(dir.path(), "dst").unwrap();
        let f = create_empty_file(&src_dir, "big.bin").unwrap();
        fs::write(&f, vec![0xAAu8; 4096]).unwrap();

        let clip = FileClipboard {
            op: ClipboardOp::Copy,
            paths: vec![f],
        };
        let cancel = std::sync::atomic::AtomicBool::new(true);
        assert!(paste_items_with_progress(&clip, &dst_dir, None, None, Some(&cancel)).is_err());
        assert!(!dst_dir.join("big.bin").exists());
    }

    #[test]
    fn copy_into_existing_directory_fails_without_touching_it() {
        let dir = TempDirGuard::new("copy_excl_root");
        let src_dir = create_folder(dir.path(), "src").unwrap();
        create_empty_file(&src_dir, "inner.txt").unwrap();
        let dst_root = create_folder(dir.path(), "dst").unwrap();
        // A pre-existing destination directory holding foreign data.
        let existing = create_folder(&dst_root, "src").unwrap();
        let foreign = create_empty_file(&existing, "foreign.txt").unwrap();

        // The root must be created exclusively: merging into (or later
        // deleting) a foreign directory is not allowed.
        let target = dst_root.join("src");
        let err = copy_recursive_with_progress(&src_dir, &target, None, None, None).unwrap_err();
        assert!(err.contains("Cannot create dir"));
        assert!(foreign.exists());
        assert!(!existing.join("inner.txt").exists());
    }

    #[cfg(unix)]
    #[test]
    fn failed_copy_cleans_up_only_its_own_tree() {
        let dir = TempDirGuard::new("copy_fail_clean");
        let src_dir = create_folder(dir.path(), "src").unwrap();
        create_empty_file(&src_dir, "a.txt").unwrap();
        let fifo = src_dir.join("pipe.fifo");
        let c_path = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        let rc = unsafe { libc_mkfifo(c_path.as_ptr(), 0o600) };
        assert_eq!(rc, 0);

        let dst_root = create_folder(dir.path(), "dst").unwrap();
        let target = dst_root.join("src");
        // The FIFO aborts the copy after the root directory was created;
        // cleanup must remove exactly the partially copied root tree.
        let err = copy_recursive_with_progress(&src_dir, &target, None, None, None).unwrap_err();
        assert!(err.contains("Refusing"));
        assert!(!target.exists());
        assert!(dst_root.exists());
        assert!(src_dir.join("a.txt").exists());
    }

    #[cfg(unix)]
    #[test]
    fn copy_restores_file_and_directory_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDirGuard::new("copy_perms");
        let src_dir = create_folder(dir.path(), "src").unwrap();
        let f = create_empty_file(&src_dir, "secret.txt").unwrap();
        fs::set_permissions(&f, fs::Permissions::from_mode(0o600)).unwrap();
        fs::set_permissions(&src_dir, fs::Permissions::from_mode(0o700)).unwrap();

        let dst_root = create_folder(dir.path(), "dst").unwrap();
        let clip = FileClipboard {
            op: ClipboardOp::Copy,
            paths: vec![src_dir],
        };
        let created = paste_items(&clip, &dst_root).unwrap();
        assert_eq!(created.len(), 1);
        let copied = &created[0];
        let dir_mode = fs::metadata(copied).unwrap().permissions().mode() & 0o777;
        let file_mode =
            fs::metadata(copied.join("secret.txt")).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700);
        assert_eq!(file_mode, 0o600);
    }

    #[test]
    fn batch_rename_plan_checks_trimmed_target_like_executor() {
        let dir = TempDirGuard::new("br_trim");
        let a = create_empty_file(dir.path(), "a.txt").unwrap();
        // A file already occupying the *trimmed* target name.
        create_empty_file(dir.path(), "b .txt").unwrap();

        // find/replace yields " b " -> raw new name " b .txt", executor
        // renames to the validated (trimmed) "b .txt".
        let opts = BatchRenameOptions {
            find: String::from("a"),
            replace: String::from(" b "),
            case_sensitive: true,
            template: String::new(),
            start_num: 1,
            pad_digits: 1,
            case_mode: BatchCaseMode::Unchanged,
            include_ext: false,
        };
        let plan = compute_batch_rename_plan(&[a], &opts);
        assert_eq!(plan.len(), 1);
        assert_eq!(plan[0].new_name, "b .txt");
        assert_eq!(plan[0].conflict.as_deref(), Some("Already exists on disk"));
    }

    #[test]
    fn execute_batch_rename_rejects_crafted_traversal_or_duplicates() {
        let dir = TempDirGuard::new("br_fail");
        let a = create_empty_file(dir.path(), "a.txt").unwrap();
        let b = create_empty_file(dir.path(), "b.txt").unwrap();

        let bad_traversal = vec![BatchRenameRow {
            src: a.clone(),
            old_name: String::from("a.txt"),
            new_name: String::from("../escape.txt"),
            conflict: None,
            changed: true,
        }];
        assert!(execute_batch_rename(&bad_traversal).is_err());
        assert!(a.exists());

        let bad_dup = vec![
            BatchRenameRow {
                src: a,
                old_name: String::from("a.txt"),
                new_name: String::from("same.txt"),
                conflict: None,
                changed: true,
            },
            BatchRenameRow {
                src: b,
                old_name: String::from("b.txt"),
                new_name: String::from("same.txt"),
                conflict: None,
                changed: true,
            },
        ];
        assert!(execute_batch_rename(&bad_dup).is_err());
    }

    #[test]
    fn create_folder_and_file_reject_duplicates_and_bad_names() {
        let dir = TempDirGuard::new("create_chk");
        create_folder(dir.path(), "fold").unwrap();
        assert!(create_folder(dir.path(), "fold").is_err());
        assert!(create_folder(dir.path(), "../bad").is_err());

        create_empty_file(dir.path(), "doc.txt").unwrap();
        assert!(create_empty_file(dir.path(), "doc.txt").is_err());
        assert!(create_empty_file(dir.path(), "a/b.txt").is_err());
    }

    #[test]
    fn duplicate_items_generates_non_colliding_names() {
        let dir = TempDirGuard::new("dup_names");
        let orig = create_empty_file(dir.path(), "note.txt").unwrap();
        let c1 = duplicate_items(std::slice::from_ref(&orig)).unwrap();
        let c2 = duplicate_items(&[orig]).unwrap();
        assert_eq!(c1.len(), 1);
        assert_eq!(c2.len(), 1);
        assert_ne!(c1[0], c2[0]);
        assert!(c1[0].exists() && c2[0].exists());
    }

    #[test]
    fn copy_refuses_unix_fifo_special_file_without_hanging() {
        #[cfg(unix)]
        {
            let dir = TempDirGuard::new("fifo_guard");
            let fifo_path = dir.path().join("pipe.fifo");
            let c_path = std::ffi::CString::new(fifo_path.to_str().unwrap()).unwrap();
            let rc = unsafe { libc_mkfifo(c_path.as_ptr(), 0o600) };
            if rc == 0 {
                let dst = create_folder(dir.path(), "dst").unwrap();
                let clip = FileClipboard {
                    op: ClipboardOp::Copy,
                    paths: vec![fifo_path],
                };
                assert!(paste_items(&clip, &dst).is_err());
            }
        }
    }

    #[cfg(unix)]
    unsafe extern "C" {
        #[link_name = "mkfifo"]
        fn libc_mkfifo(path: *const std::ffi::c_char, mode: u16) -> std::ffi::c_int;
    }

    #[test]
    fn format_timestamp_and_classify_kind_cover_edge_values() {
        assert_eq!(format_timestamp(0), "-");
        assert_eq!(format_timestamp(-5), "-");
        assert!(!format_timestamp(1_700_000_000).is_empty());

        let (k_rs, ext_rs) = classify_kind("main.RS", false);
        assert_eq!(ext_rs, "rs");
        assert_eq!(k_rs, "Code");
        let (k_dir, _) = classify_kind("sub", true);
        assert_eq!(k_dir, "Folder");
    }

    #[test]
    fn paste_cut_across_unique_target_renames_cleanly() {
        let dir = TempDirGuard::new("cut_move");
        let a = create_folder(dir.path(), "a").unwrap();
        let b = create_folder(dir.path(), "b").unwrap();
        let f = create_empty_file(&a, "x.txt").unwrap();
        fs::write(&f, b"data").unwrap();
        let clip = FileClipboard {
            op: ClipboardOp::Cut,
            paths: vec![f.clone()],
        };
        let moved = paste_items(&clip, &b).unwrap();
        assert_eq!(moved.len(), 1);
        assert!(!f.exists());
        assert_eq!(fs::read(&moved[0]).unwrap(), b"data");

        let sub = create_folder(&a, "Colored").unwrap();
        let existing_sub = create_folder(&b, "Colored").unwrap();
        assert!(existing_sub.exists());
        let folder_clip = FileClipboard {
            op: ClipboardOp::Cut,
            paths: vec![sub.clone()],
        };
        let pairs = paste_items_mapped_with_progress(&folder_clip, &b, None, None, None).unwrap();
        assert_eq!(pairs.len(), 1);
        assert_eq!(pairs[0].0, sub);
        assert_ne!(pairs[0].1, existing_sub);
        assert!(pairs[0].1.exists());

        let ok_dir = create_folder(&a, "OkColored").unwrap();
        let missing = a.join("MissingDir");
        let sink = std::sync::Mutex::new(Vec::new());
        let partial_clip = FileClipboard {
            op: ClipboardOp::Cut,
            paths: vec![ok_dir.clone(), missing],
        };
        assert!(
            paste_items_tracked_with_progress(&partial_clip, &b, None, None, None, Some(&sink))
                .is_err()
        );
        let recorded = sink.lock().unwrap();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0], (ok_dir, b.join("OkColored")));
    }

    #[test]
    fn read_directory_sorts_by_size_and_excludes_hidden_when_disabled() {
        let dir = TempDirGuard::new("sort_size");
        let small = create_empty_file(dir.path(), "s.txt").unwrap();
        let big = create_empty_file(dir.path(), "b.txt").unwrap();
        create_empty_file(dir.path(), ".secret").unwrap();
        fs::write(&small, b"1").unwrap();
        fs::write(&big, b"123456").unwrap();

        let entries = read_directory(dir.path(), false, SortField::Size, false, false).unwrap();
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["b.txt", "s.txt"]);
    }

    #[test]
    fn tier3_mutual_symlink_cycles_survive_workload_read_and_delete() {
        let dir = TempDirGuard::new("sym_cycle");
        let d_a = create_folder(dir.path(), "a").unwrap();
        let d_b = create_folder(dir.path(), "b").unwrap();
        create_empty_file(&d_a, "f.txt").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&d_b, d_a.join("to_b")).unwrap();
            std::os::unix::fs::symlink(&d_a, d_b.join("to_a")).unwrap();
        }

        let (items, _) = estimate_workload(&[d_a.clone(), d_b.clone()], None);
        assert!(items < 20);
        let listed = read_directory(&d_a, true, SortField::Name, true, true).unwrap();
        #[cfg(unix)]
        assert_eq!(listed.len(), 2);
        #[cfg(not(unix))]
        assert_eq!(listed.len(), 1);
        delete_permanently(&[d_a, d_b]).unwrap();
    }

    #[test]
    fn tier4_excessive_520_nesting_depth_blocks_copy_without_stack_overflow() {
        let dir = TempDirGuard::new("depth_520");
        let src_root = create_folder(dir.path(), "deep_src").unwrap();
        let mut cur = src_root.clone();
        let mut created_depth = 0usize;
        for i in 0..520usize {
            cur.push(format!("x{i}"));
            if fs::create_dir(&cur).is_err() {
                cur.pop();
                break;
            }
            created_depth += 1;
        }
        if created_depth >= 515 {
            let dst_root = create_folder(dir.path(), "dst").unwrap();
            let clip = FileClipboard {
                op: ClipboardOp::Copy,
                paths: std::slice::from_ref(&src_root).to_vec(),
            };
            assert!(paste_items(&clip, &dst_root).is_err());
        }
        while cur >= src_root {
            let _ = fs::remove_dir(&cur);
            if cur == src_root {
                break;
            }
            let Some(p) = cur.parent() else {
                break;
            };
            cur = p.to_path_buf();
        }
    }

    #[test]
    fn strip_windows_verbatim_removes_unc_and_drive_prefixes() {
        assert_eq!(
            strip_windows_verbatim(Path::new(r"\\?\C:\Users\demo\file.txt")),
            PathBuf::from(r"C:\Users\demo\file.txt")
        );
        assert_eq!(
            strip_windows_verbatim(Path::new(r"\\?\UNC\server\share\dir")),
            PathBuf::from(r"\\server\share\dir")
        );
        assert_eq!(
            strip_windows_verbatim(Path::new("/Users/demo/file.txt")),
            PathBuf::from("/Users/demo/file.txt")
        );
    }

    #[test]
    fn validate_single_name_rejects_traversal_and_separators() {
        assert!(validate_single_name("").is_err());
        assert!(validate_single_name("   ").is_err());
        assert!(validate_single_name(".").is_err());
        assert!(validate_single_name("..").is_err());
        assert!(validate_single_name("a/b").is_err());
        assert!(validate_single_name("a\\b").is_err());
        assert!(validate_single_name("a\0b").is_err());
        assert_eq!(validate_single_name("  report.txt  ").unwrap(), "report.txt");
    }

    #[test]
    fn protected_system_path_guards_roots_and_home() {
        assert!(is_protected_system_path(Path::new("/")));
        if let Some(home) = dirs::home_dir() {
            assert!(is_protected_system_path(&home));
        }
        assert!(!is_protected_system_path(&std::env::temp_dir().join("vektor_safe_child")));
    }

    #[test]
    fn batch_rename_case_insensitive_collision_and_case_only_swap() {
        let dir = TempDirGuard::new("batch_case");
        let a = dir.path().join("Alpha.txt");
        let b = dir.path().join("beta.txt");
        fs::write(&a, b"1").unwrap();
        fs::write(&b, b"2").unwrap();

        // Both map to lowercase or same target on case-insensitive FS
        let opts_dup = BatchRenameOptions {
            template: String::from("same_{n}"),
            start_num: 1,
            pad_digits: 2,
            ..Default::default()
        };
        let plan = compute_batch_rename_plan(&[a.clone(), b.clone()], &opts_dup);
        assert!(plan.iter().all(|r| r.conflict.is_none()));
        let pairs = execute_batch_rename(&plan).unwrap();
        assert_eq!(pairs.len(), 2);
        assert!(dir.path().join("same_01.txt").is_file());
        assert!(dir.path().join("same_02.txt").is_file());
    }

    #[test]
    fn batch_rename_detects_case_collision_against_existing_unselected_file() {
        let dir = TempDirGuard::new("batch_existing_case");
        let sel = dir.path().join("src.txt");
        let other = dir.path().join("TARGET.txt");
        fs::write(&sel, b"1").unwrap();
        fs::write(&other, b"2").unwrap();

        let opts = BatchRenameOptions {
            find: String::from("src"),
            replace: String::from("target"),
            ..Default::default()
        };
        let plan = compute_batch_rename_plan(std::slice::from_ref(&sel), &opts);
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        assert!(plan[0].conflict.is_some());
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        assert!(plan[0].conflict.is_none());
    }

    #[test]
    fn execute_batch_rename_performs_cyclic_swap_and_undo_reverses_it() {
        let dir = TempDirGuard::new("cyclic_swap");
        let a = dir.path().join("a.txt");
        let b = dir.path().join("b.txt");
        fs::write(&a, b"AAA").unwrap();
        fs::write(&b, b"BBB").unwrap();

        let plan = vec![
            BatchRenameRow {
                src: a.clone(),
                old_name: String::from("a.txt"),
                new_name: String::from("b.txt"),
                conflict: None,
                changed: true,
            },
            BatchRenameRow {
                src: b.clone(),
                old_name: String::from("b.txt"),
                new_name: String::from("a.txt"),
                conflict: None,
                changed: true,
            },
        ];
        let done = execute_batch_rename(&plan).unwrap();
        assert_eq!(done.len(), 2);
        assert_eq!(fs::read(&a).unwrap(), b"BBB");
        assert_eq!(fs::read(&b).unwrap(), b"AAA");

        // Undo via 2-phase batch rename reverses cyclic swap losslessly
        let undo_plan: Vec<BatchRenameRow> = done
            .iter()
            .filter_map(|(old_p, new_p)| {
                let cur_name = new_p.file_name()?.to_string_lossy().into_owned();
                let orig_name = old_p.file_name()?.to_string_lossy().into_owned();
                Some(BatchRenameRow {
                    src: new_p.clone(),
                    old_name: cur_name,
                    new_name: orig_name,
                    conflict: None,
                    changed: true,
                })
            })
            .collect();
        execute_batch_rename(&undo_plan).unwrap();
        assert_eq!(fs::read(&a).unwrap(), b"AAA");
        assert_eq!(fs::read(&b).unwrap(), b"BBB");
    }

    #[test]
    fn display_name_handles_dotfiles_and_directories() {
        assert_eq!(display_name(".gitignore", false, false), ".gitignore");
        assert_eq!(display_name("archive.tar.gz", false, false), "archive.tar");
        assert_eq!(display_name("archive.tar.gz", false, true), "archive.tar.gz");
        assert_eq!(display_name("v1.2.dir", true, false), "v1.2.dir");
    }

    #[test]
    fn unique_target_path_increments_on_collisions() {
        let dir = TempDirGuard::new("uniq_target");
        fs::write(dir.path().join("note.txt"), b"0").unwrap();
        let u1 = unique_target_path(dir.path(), "note.txt");
        assert_ne!(u1, dir.path().join("note.txt"));
        fs::write(&u1, b"1").unwrap();
        let u2 = unique_target_path(dir.path(), "note.txt");
        assert_ne!(u2, u1);
        assert_ne!(u2, dir.path().join("note.txt"));
    }

    #[cfg(unix)]
    #[test]
    fn open_regular_file_no_block_rejects_fifo_and_symlinks_when_disabled() {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;

        let dir = TempDirGuard::new("open_fifo");
        let fifo = dir.path().join("named_pipe");
        let c_fifo = CString::new(fifo.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) }, 0);
        assert!(open_regular_file_no_block(&fifo, false).is_err());
        assert!(open_regular_file_no_block(&fifo, true).is_err());

        let reg = dir.path().join("real.txt");
        fs::write(&reg, b"ok").unwrap();
        let link = dir.path().join("sym.txt");
        std::os::unix::fs::symlink(&reg, &link).unwrap();
        assert!(open_regular_file_no_block(&link, false).is_err());
        assert!(open_regular_file_no_block(&link, true).is_ok());
    }
}
