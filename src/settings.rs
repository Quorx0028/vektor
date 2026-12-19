pub use crate::i18n::Language;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

pub const FOLDER_COLOR_PRESETS: &[(&str, [u8; 3])] = &[
    ("folder-color-blue", [59, 130, 246]),
    ("folder-color-green", [34, 197, 94]),
    ("folder-color-amber", [245, 158, 11]),
    ("folder-color-red", [239, 68, 68]),
    ("folder-color-violet", [168, 85, 247]),
    ("folder-color-pink", [236, 72, 153]),
    ("folder-color-teal", [20, 184, 166]),
    ("folder-color-slate", [100, 116, 139]),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeMode {
    Light,
    Dark,
}

pub const DEFAULT_GRADIENT_FROM: [u8; 3] = [56, 189, 248];
pub const DEFAULT_GRADIENT_TO: [u8; 3] = [168, 85, 247];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum AccentPreset {
    #[default]
    Blue,
    Lime,
    Violet,
    Amber,
    Custom([u8; 3]),
    Rgb,
    Gradient {
        from: [u8; 3],
        to: [u8; 3],
    },
}

impl AccentPreset {
    pub fn is_animated(self) -> bool {
        matches!(self, Self::Rgb)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ViewMode {
    List,
    Tiles,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SortField {
    Name,
    Size,
    Modified,
    Kind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SearchScope {
    AllIndexed,
    CurrentFolder,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RowDensity {
    Compact,
    Normal,
    Comfortable,
}

impl RowDensity {
    pub fn row_height(self) -> f32 {
        match self {
            Self::Compact => 22.0,
            Self::Normal => 28.0,
            Self::Comfortable => 34.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum StartView {
    Home,
    LastFolder,
    Custom(PathBuf),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AutoUpdateMode {
    /// Check in background, download silently, and install on restart or close.
    Auto,
    /// Check in background and show a banner; download/install only on user click.
    NotifyOnly,
    /// Never check or download automatically (manual check in Settings still works).
    Disabled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub language: Language,
    pub theme: ThemeMode,
    pub accent: AccentPreset,
    pub show_hidden: bool,
    pub show_extensions: bool,
    pub folders_first: bool,
    pub view_mode: ViewMode,
    pub sort_by: SortField,
    pub sort_asc: bool,
    pub start_view: StartView,
    pub last_folder: Option<PathBuf>,
    pub search_scope: SearchScope,
    pub search_include_hidden: bool,
    pub row_density: RowDensity,
    pub compact_toolbar: bool,
    pub show_media_thumbnails: bool,
    pub tile_icon_size: u16,
    pub tile_name_chars: u16,
    pub pinned_folders: Vec<PathBuf>,
    pub folder_colors: HashMap<PathBuf, [u8; 3]>,
    pub indexed_roots: Vec<PathBuf>,
    pub shelf_open: bool,
    pub shelf_items: Vec<PathBuf>,
    pub auto_update: AutoUpdateMode,
    pub include_dev_updates: bool,
    pub last_update_check_secs: u64,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            language: Language::Ru,
            theme: ThemeMode::Light,
            accent: AccentPreset::Blue,
            show_hidden: true,
            show_extensions: true,
            folders_first: true,
            view_mode: ViewMode::List,
            sort_by: SortField::Name,
            sort_asc: true,
            start_view: StartView::Home,
            last_folder: dirs::home_dir(),
            search_scope: SearchScope::AllIndexed,
            search_include_hidden: true,
            row_density: RowDensity::Normal,
            compact_toolbar: false,
            show_media_thumbnails: false,
            tile_icon_size: 38,
            tile_name_chars: 24,
            pinned_folders: Vec::new(),
            folder_colors: HashMap::new(),
            indexed_roots: default_index_roots(),
            shelf_open: false,
            shelf_items: Vec::new(),
            auto_update: AutoUpdateMode::Auto,
            include_dev_updates: false,
            last_update_check_secs: 0,
        }
    }
}

pub fn default_index_roots() -> Vec<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        vec![PathBuf::from("/")]
    }
    #[cfg(target_os = "linux")]
    {
        vec![PathBuf::from("/")]
    }
    #[cfg(target_os = "windows")]
    {
        use std::collections::HashSet;
        use sysinfo::Disks;
        let mut seen = HashSet::new();
        let mut roots: Vec<PathBuf> = Disks::new_with_refreshed_list()
            .map(|disks| {
                disks
                    .iter()
                    .filter(|d| d.total_space() > 0)
                    .map(|d| d.mount_point().to_path_buf())
                    .filter(|mp| seen.insert(mp.clone()))
                    .collect()
            })
            .unwrap_or_default();
        if roots.is_empty() {
            roots.push(PathBuf::from("C:\\"));
        }
        roots
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        vec![PathBuf::from("/")]
    }
}

pub fn app_data_dir() -> PathBuf {
    let base = dirs::data_local_dir()
        .or_else(dirs::config_dir)
        .unwrap_or_else(std::env::temp_dir);
    base.join("vektor")
}

pub fn settings_path() -> PathBuf {
    app_data_dir().join("settings.json")
}

pub fn index_cache_path() -> PathBuf {
    app_data_dir().join("index.bin")
}

pub fn ensure_private_dir(path: &std::path::Path) -> std::io::Result<()> {
    fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

/// Creates a unique `0o700` temporary subdirectory inside `app_data_dir()/tmp` without
/// deleting/recreating existing paths on shared `/tmp` (avoids symlink/TOCTOU races).
pub fn create_private_temp_subdir(prefix: &str) -> std::io::Result<PathBuf> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(1);

    let base = app_data_dir().join("tmp");
    ensure_private_dir(&base)?;
    let pid = std::process::id();
    for _ in 0..32 {
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = base.join(format!("{prefix}_{pid}_{seq}"));
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "Exhausted private temporary directory names",
    ))
}

pub fn set_private_file_perms(path: &std::path::Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    let _ = path;
}

fn backup_settings_path(path: &Path) -> PathBuf {
    path.with_extension("json.bak")
}

fn load_settings_file(path: &Path) -> Option<AppSettings> {
    use std::io::Read;
    let file = fs::File::open(path).ok()?;
    let mut raw = String::new();
    file.take(2 * 1024 * 1024).read_to_string(&mut raw).ok()?;
    AppSettings::from_json_str(&raw)
}

/// Writes `bytes` to a temporary sibling file, flushes it to disk, and atomically
/// replaces `path`. Also syncs the parent directory on Unix so the rename survives
/// an abrupt shutdown or OS reboot.
fn write_settings_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        ensure_private_dir(parent)?;
    }
    let file_name = path
        .file_name()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "Invalid path"))?;
    // Unique per write: a fixed ".tmp" name lets two concurrent Vektor
    // instances interleave into the same file, and the first rename then
    // publishes a half-written blob as the real settings.
    static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut tmp_name = file_name.to_os_string();
    tmp_name.push(format!(".{}.{}.tmp", std::process::id(), seq));
    let tmp_path = path.with_file_name(tmp_name);

    let write_result = (|| {
        let mut file = fs::File::create(&tmp_path)?;
        set_private_file_perms(&tmp_path);
        file.write_all(bytes)?;
        file.sync_all()
    })();
    if let Err(err) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(first_err) = fs::rename(&tmp_path, path) {
        #[cfg(windows)]
        {
            // std::fs::rename cannot replace an existing file on Windows.
            // Move the old file aside first, then rename tmp into place, so we
            // never end up with no settings file at all.
            if path.exists() {
                let old_path = path.with_extension("json.old");
                let _ = fs::remove_file(&old_path);
                if fs::rename(path, &old_path).is_ok() {
                    match fs::rename(&tmp_path, path) {
                        Ok(()) => {
                            set_private_file_perms(path);
                            let _ = fs::remove_file(&old_path);
                            return Ok(());
                        }
                        Err(_) => {
                            // Restore the original file if we can't put tmp in place.
                            let _ = fs::rename(&old_path, path);
                        }
                    }
                }
            }
        }
        let _ = fs::remove_file(&tmp_path);
        return Err(first_err);
    }
    set_private_file_perms(path);
    #[cfg(unix)]
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
        && let Ok(dir) = fs::File::open(parent) {
            let _ = dir.sync_all();
        }
    Ok(())
}

impl AppSettings {
    pub fn load() -> Self {
        let path = settings_path();
        load_settings_file(&path)
            .or_else(|| load_settings_file(&backup_settings_path(&path)))
            .unwrap_or_default()
    }

    fn save_to_path(&self, path: &Path) -> Result<(), String> {
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("Failed to serialize settings: {e}"))?;

        // Keep a last-known-good backup in case the main file gets truncated or
        // corrupted by a crash or power loss.
        if let Ok(file) = fs::File::open(path) {
            use std::io::Read;
            let mut raw = String::new();
            if file.take(2 * 1024 * 1024).read_to_string(&mut raw).is_ok()
                && Self::from_json_str(&raw).is_some()
            {
                let _ = write_settings_atomic(&backup_settings_path(path), raw.as_bytes());
            }
        }

        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            ensure_private_dir(parent)
                .map_err(|e| format!("Failed to create config dir: {e}"))?;
        }
        write_settings_atomic(path, json.as_bytes())
            .map_err(|e| format!("Failed to write settings: {e}"))
    }

    pub fn from_json_str(raw: &str) -> Option<Self> {
        let mut parsed = serde_json::from_str::<Self>(raw).ok()?;
        parsed.sanitize();
        Some(parsed)
    }

    pub fn folder_color(&self, path: &Path) -> Option<[u8; 3]> {
        self.folder_colors.get(path).copied()
    }

    pub fn set_folder_colors(&mut self, paths: &[PathBuf], rgb: Option<[u8; 3]>) {
        for p in paths {
            if p.as_os_str().is_empty() {
                continue;
            }
            match rgb {
                Some(c) => {
                    if self.folder_colors.len() >= 1024 && !self.folder_colors.contains_key(p) {
                        continue;
                    }
                    self.folder_colors.insert(p.clone(), c);
                }
                None => {
                    self.folder_colors.remove(p);
                }
            }
        }
    }

    pub fn relocate_paths(&mut self, pairs: &[(PathBuf, PathBuf)]) -> bool {
        let mut changed = false;
        for (old_p, new_p) in pairs {
            if old_p == new_p || old_p.as_os_str().is_empty() || new_p.as_os_str().is_empty() {
                continue;
            }
            let matching: Vec<(PathBuf, [u8; 3])> = self
                .folder_colors
                .iter()
                .filter(|(k, _)| k.starts_with(old_p))
                .map(|(k, v)| (k.clone(), *v))
                .collect();
            if !matching.is_empty() {
                for (k, _) in &matching {
                    self.folder_colors.remove(k);
                }
                for (k, rgb) in matching {
                    let migrated = match k.strip_prefix(old_p) {
                        Ok(rel) if !rel.as_os_str().is_empty() => new_p.join(rel),
                        _ => new_p.clone(),
                    };
                    self.folder_colors.insert(migrated, rgb);
                }
                changed = true;
            }
            changed |= relocate_path_list(&mut self.pinned_folders, old_p, new_p);
            changed |= relocate_path_list(&mut self.shelf_items, old_p, new_p);
        }
        changed
    }

    pub fn sanitize(&mut self) {
        self.tile_icon_size = self.tile_icon_size.clamp(24, 72);
        self.tile_name_chars = self.tile_name_chars.clamp(12, 64);
        sanitize_path_list(&mut self.pinned_folders, 256);
        sanitize_path_list(&mut self.shelf_items, 500);
        self.folder_colors.retain(|p, _| !p.as_os_str().is_empty());
        if self.folder_colors.len() > 1024 {
            let keep: HashMap<PathBuf, [u8; 3]> = self
                .folder_colors
                .iter()
                .take(1024)
                .map(|(k, v)| (k.clone(), *v))
                .collect();
            self.folder_colors = keep;
        }

        sanitize_path_list(&mut self.indexed_roots, 128);
        if self.indexed_roots.is_empty() {
            self.indexed_roots = default_index_roots();
        }
    }

    pub fn save(&self) -> Result<(), String> {
        self.save_to_path(&settings_path())
    }
}

fn sanitize_path_list(list: &mut Vec<PathBuf>, max_len: usize) {
    let mut seen = std::collections::HashSet::new();
    list.retain(|p| !p.as_os_str().is_empty() && seen.insert(p.clone()));
    list.truncate(max_len);
}

fn relocate_path_list(list: &mut [PathBuf], old_p: &Path, new_p: &Path) -> bool {
    let mut changed = false;
    for item in list.iter_mut() {
        if item.starts_with(old_p) {
            *item = match item.strip_prefix(old_p) {
                Ok(rel) if !rel.as_os_str().is_empty() => new_p.join(rel),
                _ => new_p.to_path_buf(),
            };
            changed = true;
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_from_json_rejects_corrupt_and_dedups_limits_paths() {
        assert!(AppSettings::from_json_str("{not valid json").is_none());

        let base = AppSettings {
            pinned_folders: vec![
                PathBuf::from(""),
                PathBuf::from("/tmp/a"),
                PathBuf::from("/tmp/a"),
                PathBuf::from("/tmp/b"),
            ],
            indexed_roots: vec![PathBuf::from(""), PathBuf::from("/")],
            ..Default::default()
        };
        let json = serde_json::to_string(&base).unwrap();
        let loaded = AppSettings::from_json_str(&json).unwrap();
        assert_eq!(loaded.pinned_folders.len(), 2);
        assert_eq!(loaded.indexed_roots, vec![PathBuf::from("/")]);
    }

    #[test]
    fn settings_sanitize_restores_default_roots_when_empty() {
        let mut s = AppSettings {
            indexed_roots: Vec::new(),
            tile_icon_size: 10,
            tile_name_chars: 200,
            ..AppSettings::default()
        };
        s.sanitize();
        assert!(!s.indexed_roots.is_empty());
        assert_eq!(s.tile_icon_size, 24);
        assert_eq!(s.tile_name_chars, 64);
    }

    #[test]
    fn settings_language_migrates_legacy_and_multilingual_codes() {
        let legacy_ru = AppSettings::from_json_str(r#"{"language":"Ru"}"#).unwrap();
        assert_eq!(legacy_ru.language, Language::Ru);
        let legacy_en = AppSettings::from_json_str(r#"{"language":"En"}"#).unwrap();
        assert_eq!(legacy_en.language, Language::En);
        let ja = AppSettings::from_json_str(r#"{"language":"ja"}"#).unwrap();
        assert_eq!(ja.language, Language::Ja);
        let fallback = AppSettings::from_json_str(r#"{"language":"unknown-99"}"#).unwrap();
        assert_eq!(fallback.language, Language::En);
        assert!(!fallback.show_media_thumbnails);
    }

    #[test]
    fn folder_colors_set_reset_persist_and_sanitize() {
        let mut s = AppSettings::default();
        let d1 = PathBuf::from("/tmp/folder_alpha");
        let d2 = PathBuf::from("/tmp/folder_beta");
        s.set_folder_colors(&[d1.clone(), d2.clone()], Some([245, 158, 11]));
        assert_eq!(s.folder_color(&d1), Some([245, 158, 11]));
        assert_eq!(s.folder_color(&d2), Some([245, 158, 11]));

        let json = serde_json::to_string(&s).unwrap();
        let loaded = AppSettings::from_json_str(&json).unwrap();
        assert_eq!(loaded.folder_color(&d1), Some([245, 158, 11]));
        assert_eq!(loaded.folder_color(&d2), Some([245, 158, 11]));

        s.set_folder_colors(std::slice::from_ref(&d1), None);
        assert_eq!(s.folder_color(&d1), None);
        assert_eq!(s.folder_color(&d2), Some([245, 158, 11]));

        s.folder_colors.insert(PathBuf::from(""), [1, 2, 3]);
        s.sanitize();
        assert!(!s.folder_colors.contains_key(&PathBuf::from("")));
    }

    #[test]
    fn relocate_paths_migrates_folder_colors_subfolders_pins_and_swaps() {
        let mut s = AppSettings::default();
        let dir_a = PathBuf::from("/tmp/src/Alpha");
        let nested_a = dir_a.join("Sub");
        let dir_b = PathBuf::from("/tmp/src/Beta");
        let sibling_prefix = PathBuf::from("/tmp/src/AlphaTwo");
        s.set_folder_colors(std::slice::from_ref(&dir_a), Some([10, 20, 30]));
        s.set_folder_colors(std::slice::from_ref(&nested_a), Some([40, 50, 60]));
        s.set_folder_colors(std::slice::from_ref(&dir_b), Some([70, 80, 90]));
        s.set_folder_colors(std::slice::from_ref(&sibling_prefix), Some([1, 2, 3]));
        s.pinned_folders = vec![dir_a.clone(), nested_a.clone()];

        let moved_a = PathBuf::from("/tmp/dst/Alpha");
        assert!(s.relocate_paths(&[(dir_a.clone(), moved_a.clone())]));
        assert_eq!(s.folder_color(&dir_a), None);
        assert_eq!(s.folder_color(&moved_a), Some([10, 20, 30]));
        assert_eq!(s.folder_color(&moved_a.join("Sub")), Some([40, 50, 60]));
        // Must not collide with /tmp/src/AlphaTwo (component boundary check)
        assert_eq!(s.folder_color(&sibling_prefix), Some([1, 2, 3]));
        assert_eq!(s.pinned_folders, vec![moved_a.clone(), moved_a.join("Sub")]);

        // Swap two colored folders sequentially like batch rename does
        let tmp = PathBuf::from("/tmp/src/__swap_tmp");
        assert!(s.relocate_paths(&[
            (moved_a.clone(), tmp.clone()),
            (dir_b.clone(), moved_a.clone()),
            (tmp, dir_b.clone()),
        ]));
        assert_eq!(s.folder_color(&moved_a), Some([70, 80, 90]));
        assert_eq!(s.folder_color(&dir_b), Some([10, 20, 30]));
        assert_eq!(s.folder_color(&dir_b.join("Sub")), Some([40, 50, 60]));
    }

    #[test]
    fn create_private_temp_subdir_creates_unique_dirs_and_respects_mode() {
        let d1 = create_private_temp_subdir("vektor_test_priv").unwrap();
        let d2 = create_private_temp_subdir("vektor_test_priv").unwrap();
        assert_ne!(d1, d2);
        assert!(d1.is_dir());
        assert!(d2.is_dir());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&d1).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700);
        }
        let _ = fs::remove_dir_all(&d1);
        let _ = fs::remove_dir_all(&d2);
    }

    #[test]
    fn settings_sanitize_clamps_rgb_and_preserves_pinned_roots() {
        let mut s = AppSettings {
            tile_icon_size: 999,
            tile_name_chars: 1,
            pinned_folders: vec![PathBuf::from("/tmp/x"), PathBuf::from("/tmp/x")],
            ..AppSettings::default()
        };
        s.sanitize();
        assert_eq!(s.tile_icon_size, 72);
        assert_eq!(s.tile_name_chars, 12);
        assert_eq!(s.pinned_folders, vec![PathBuf::from("/tmp/x")]);
    }

    #[test]
    fn relocate_paths_handles_empty_and_pinned_folders() {
        let mut s = AppSettings::default();
        assert!(!s.relocate_paths(&[]));

        let a = PathBuf::from("/tmp/pin_old");
        let b = PathBuf::from("/tmp/pin_new");
        s.pinned_folders.push(a.clone());
        s.pinned_folders.push(a.join("child"));
        assert!(s.relocate_paths(&[(a.clone(), b.clone())]));
        assert_eq!(s.pinned_folders[0], b);
        assert_eq!(s.pinned_folders[1], b.join("child"));
    }

    #[test]
    fn accent_preset_gradient_and_rgb_roundtrip_json() {
        let mut s = AppSettings {
            accent: AccentPreset::Gradient {
                from: [12, 34, 56],
                to: [200, 100, 50],
            },
            include_dev_updates: true,
            ..AppSettings::default()
        };
        let raw = serde_json::to_string(&s).unwrap();
        let dec = AppSettings::from_json_str(&raw).unwrap();
        assert_eq!(dec.accent, s.accent);
        assert!(dec.include_dev_updates);

        s.accent = AccentPreset::Rgb;
        let raw_rgb = serde_json::to_string(&s).unwrap();
        assert_eq!(
            AppSettings::from_json_str(&raw_rgb).unwrap().accent,
            AccentPreset::Rgb
        );
    }

    #[test]
    fn settings_save_to_disk_is_durable_and_recovers_from_backup() {
        let dir = std::env::temp_dir().join(format!(
            "vektor_settings_persist_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");

        let mut first = AppSettings {
            shelf_open: true,
            shelf_items: vec![PathBuf::from("/tmp/shelf_item_one")],
            ..Default::default()
        };
        first.save_to_path(&path).unwrap();
        assert!(!dir.join("settings.json.tmp").exists());
        let loaded = load_settings_file(&path).unwrap();
        assert!(loaded.shelf_open);
        assert_eq!(loaded.shelf_items, vec![PathBuf::from("/tmp/shelf_item_one")]);

        // Second save must create a valid backup of the previous settings and
        // retain the newest shelf contents in the main file.
        first.shelf_items.push(PathBuf::from("/tmp/shelf_item_two"));
        first.save_to_path(&path).unwrap();
        let loaded = load_settings_file(&path).unwrap();
        assert_eq!(loaded.shelf_items.len(), 2);
        assert!(load_settings_file(&backup_settings_path(&path)).is_some());

        // Simulate a truncated main file after a crash; load() falls back to backup.
        fs::write(&path, b"{\"shelf_items\": [").unwrap();
        assert!(load_settings_file(&path).is_none());
        let recovered = load_settings_file(&path)
            .or_else(|| load_settings_file(&backup_settings_path(&path)))
            .unwrap();
        assert_eq!(recovered.shelf_items, vec![PathBuf::from("/tmp/shelf_item_one")]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn shelf_items_and_open_state_persist_sanitize_and_relocate() {
        let mut s = AppSettings {
            shelf_open: true,
            shelf_items: vec![
                PathBuf::from(""),
                PathBuf::from("/tmp/shelf_a"),
                PathBuf::from("/tmp/shelf_a"),
                PathBuf::from("/tmp/shelf_dir/item.txt"),
            ],
            ..Default::default()
        };
        let raw = serde_json::to_string(&s).unwrap();
        let mut loaded = AppSettings::from_json_str(&raw).unwrap();
        assert!(loaded.shelf_open);
        assert_eq!(
            loaded.shelf_items,
            vec![
                PathBuf::from("/tmp/shelf_a"),
                PathBuf::from("/tmp/shelf_dir/item.txt"),
            ]
        );
        assert!(loaded.relocate_paths(&[(
            PathBuf::from("/tmp/shelf_dir"),
            PathBuf::from("/tmp/shelf_dir_renamed"),
        )]));
        assert_eq!(
            loaded.shelf_items[1],
            PathBuf::from("/tmp/shelf_dir_renamed/item.txt")
        );

        s.shelf_items = (0..600)
            .map(|i| PathBuf::from(format!("/tmp/sh_{i}")))
            .collect();
        s.sanitize();
        assert_eq!(s.shelf_items.len(), 500);
    }
}
