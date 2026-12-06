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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum AccentPreset {
    #[default]
    Blue,
    Lime,
    Violet,
    Amber,
    Custom([u8; 3]),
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
    pub auto_update: AutoUpdateMode,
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
            auto_update: AutoUpdateMode::Auto,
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

pub fn set_private_file_perms(path: &std::path::Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    let _ = path;
}

impl AppSettings {
    pub fn load() -> Self {
        use std::io::Read;
        let path = settings_path();
        if let Ok(file) = fs::File::open(&path) {
            let mut raw = String::new();
            if file.take(2 * 1024 * 1024).read_to_string(&mut raw).is_ok()
                && let Some(parsed) = Self::from_json_str(&raw)
            {
                return parsed;
            }
        }
        Self::default()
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
            for pin in &mut self.pinned_folders {
                if pin.starts_with(old_p) {
                    *pin = match pin.strip_prefix(old_p) {
                        Ok(rel) if !rel.as_os_str().is_empty() => new_p.join(rel),
                        _ => new_p.clone(),
                    };
                    changed = true;
                }
            }
        }
        changed
    }

    pub fn sanitize(&mut self) {
        self.tile_icon_size = self.tile_icon_size.clamp(24, 72);
        self.tile_name_chars = self.tile_name_chars.clamp(12, 64);
        let mut seen_pins = std::collections::HashSet::new();
        self.pinned_folders
            .retain(|p| !p.as_os_str().is_empty() && seen_pins.insert(p.clone()));
        self.pinned_folders.truncate(256);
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

        let mut seen_roots = std::collections::HashSet::new();
        self.indexed_roots
            .retain(|p| !p.as_os_str().is_empty() && seen_roots.insert(p.clone()));
        self.indexed_roots.truncate(128);
        if self.indexed_roots.is_empty() {
            self.indexed_roots = default_index_roots();
        }
    }

    pub fn save(&self) -> Result<(), String> {
        let path = settings_path();
        if let Some(parent) = path.parent() {
            ensure_private_dir(parent)
                .map_err(|e| format!("Failed to create config dir: {e}"))?;
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("Failed to serialize settings: {e}"))?;
        let tmp_path = path.with_extension("json.tmp");
        if fs::write(&tmp_path, &json).is_ok() {
            set_private_file_perms(&tmp_path);
            if fs::rename(&tmp_path, &path).is_ok() {
                set_private_file_perms(&path);
                return Ok(());
            }
        }
        let _ = fs::remove_file(&tmp_path);
        fs::write(&path, json).map_err(|e| format!("Failed to write settings: {e}"))?;
        set_private_file_perms(&path);
        Ok(())
    }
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
}
