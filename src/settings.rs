pub use crate::i18n::Language;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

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
    pub pinned_folders: Vec<PathBuf>,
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
            pinned_folders: Vec::new(),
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

    pub fn sanitize(&mut self) {
        let mut seen_pins = std::collections::HashSet::new();
        self.pinned_folders
            .retain(|p| !p.as_os_str().is_empty() && seen_pins.insert(p.clone()));
        self.pinned_folders.truncate(256);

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
            ..AppSettings::default()
        };
        s.sanitize();
        assert!(!s.indexed_roots.is_empty());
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
    }
}
