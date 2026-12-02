use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    Ru,
    En,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeMode {
    Light,
    Dark,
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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub language: Language,
    pub theme: ThemeMode,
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
    pub pinned_folders: Vec<PathBuf>,
    pub indexed_roots: Vec<PathBuf>,
}

impl Default for AppSettings {
    fn default() -> Self {
        let mut pinned = Vec::new();
        if let Some(p) = dirs::desktop_dir() {
            pinned.push(p);
        }
        if let Some(p) = dirs::download_dir() {
            pinned.push(p);
        }
        if let Some(p) = dirs::document_dir() {
            pinned.push(p);
        }

        Self {
            language: Language::Ru,
            theme: ThemeMode::Light,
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
            pinned_folders: pinned,
            indexed_roots: default_index_roots(),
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
        use sysinfo::Disks;
        let mut roots: Vec<PathBuf> = Disks::new_with_refreshed_list()
            .map(|disks| disks.iter().map(|d| d.mount_point().to_path_buf()).collect())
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
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("vektor")
}

pub fn settings_path() -> PathBuf {
    app_data_dir().join("settings.json")
}

pub fn index_cache_path() -> PathBuf {
    app_data_dir().join("index.bin")
}

impl AppSettings {
    pub fn load() -> Self {
        let path = settings_path();
        if let Ok(raw) = fs::read_to_string(&path)
            && let Ok(parsed) = serde_json::from_str::<Self>(&raw)
        {
            return parsed;
        }
        Self::default()
    }

    pub fn save(&self) -> Result<(), String> {
        let path = settings_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("Failed to create config dir: {e}"))?;
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("Failed to serialize settings: {e}"))?;
        fs::write(&path, json).map_err(|e| format!("Failed to write settings: {e}"))
    }
}
