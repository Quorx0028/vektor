use std::collections::HashSet;
use std::path::{Path, PathBuf};
use sysinfo::Disks;

#[derive(Debug, Clone)]
pub struct DriveInfo {
    pub name: String,
    pub mount_point: PathBuf,
    pub fs_type: String,
    pub total_bytes: u64,
    pub available_bytes: u64,
    pub is_removable: bool,
}

impl DriveInfo {
    pub fn used_bytes(&self) -> u64 {
        self.total_bytes.saturating_sub(self.available_bytes)
    }

    pub fn used_fraction(&self) -> f32 {
        if self.total_bytes == 0 {
            0.0
        } else {
            (self.used_bytes() as f64 / self.total_bytes as f64).clamp(0.0, 1.0) as f32
        }
    }
}

#[derive(Debug, Clone)]
pub struct StandardFolder {
    pub label: &'static str,
    pub kind: FolderKind,
    pub path: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderKind {
    Home,
    Desktop,
    Downloads,
    Documents,
    Pictures,
    Videos,
    Music,
}

/// Lists mounted user-relevant disks/volumes, filtering out OS virtual sub-mounts.
pub fn list_drives() -> Vec<DriveInfo> {
    let Ok(disks) = Disks::new_with_refreshed_list() else {
        return Vec::new();
    };
    let mut seen_mounts = HashSet::new();
    let mut out = Vec::new();

    for d in disks.iter() {
        let mount = d.mount_point().to_path_buf();
        if !seen_mounts.insert(mount.clone()) {
            continue;
        }

        #[cfg(target_os = "macos")]
        {
            let mp = mount.to_string_lossy();
            if mp.starts_with("/System/Volumes/")
                || mp.starts_with("/private/var/")
                || mp == "/dev"
            {
                continue;
            }
        }

        #[cfg(target_os = "linux")]
        {
            let mp = mount.to_string_lossy();
            let fs = d.file_system().to_string_lossy();
            if mp.starts_with("/snap")
                || mp.starts_with("/sys")
                || mp.starts_with("/proc")
                || mp.starts_with("/dev")
                || fs == "tmpfs"
                || fs == "squashfs"
                || fs == "overlay"
            {
                continue;
            }
        }

        let total = d.total_space();
        if total == 0 {
            continue;
        }

        let raw_name = d.name().to_string_lossy().trim().to_string();
        let name = if raw_name.is_empty() {
            mount.to_string_lossy().to_string()
        } else {
            raw_name
        };

        out.push(DriveInfo {
            name,
            mount_point: mount,
            fs_type: d.file_system().to_string_lossy().to_string(),
            total_bytes: total,
            available_bytes: d.available_space(),
            is_removable: d.is_removable(),
        });
    }

    out.sort_by(|a, b| a.mount_point.cmp(&b.mount_point));
    out
}

/// Returns standard user folders available on the current OS.
pub fn standard_folders() -> Vec<StandardFolder> {
    let candidates = [
        ("Home", FolderKind::Home, dirs::home_dir()),
        ("Desktop", FolderKind::Desktop, dirs::desktop_dir()),
        ("Downloads", FolderKind::Downloads, dirs::download_dir()),
        ("Documents", FolderKind::Documents, dirs::document_dir()),
        ("Pictures", FolderKind::Pictures, dirs::picture_dir()),
        ("Videos", FolderKind::Videos, dirs::video_dir()),
        ("Music", FolderKind::Music, dirs::audio_dir()),
    ];

    candidates
        .into_iter()
        .filter_map(|(label, kind, maybe_path)| {
            let path = maybe_path?;
            if path.exists() {
                Some(StandardFolder { label, kind, path })
            } else {
                None
            }
        })
        .collect()
}

/// Returns a localized display name for standard user directories (Desktop,
/// Downloads, etc.) and falls back to the folder's actual name.
pub fn localized_folder_name(path: &Path, is_ru: bool) -> String {
    if is_ru {
        if dirs::home_dir().as_deref() == Some(path) {
            return String::from("Домашняя");
        }
        if dirs::desktop_dir().as_deref() == Some(path) {
            return String::from("Рабочий стол");
        }
        if dirs::download_dir().as_deref() == Some(path) {
            return String::from("Загрузки");
        }
        if dirs::document_dir().as_deref() == Some(path) {
            return String::from("Документы");
        }
        if dirs::picture_dir().as_deref() == Some(path) {
            return String::from("Фото");
        }
        if dirs::video_dir().as_deref() == Some(path) {
            return String::from("Видео");
        }
        if dirs::audio_dir().as_deref() == Some(path) {
            return String::from("Музыка");
        }
    }
    path.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| path.to_string_lossy().to_string())
}

pub fn format_bytes(bytes: u64) -> String {
    format_bytes_localized(bytes, false)
}

pub fn format_bytes_localized(bytes: u64, is_ru: bool) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    const TB: f64 = GB * 1024.0;
    let b = bytes as f64;
    if b >= TB {
        format!("{:.2} {}", b / TB, if is_ru { "ТБ" } else { "TB" })
    } else if b >= GB {
        format!("{:.1} {}", b / GB, if is_ru { "ГБ" } else { "GB" })
    } else if b >= MB {
        format!("{:.1} {}", b / MB, if is_ru { "МБ" } else { "MB" })
    } else if b >= KB {
        format!("{:.1} {}", b / KB, if is_ru { "КБ" } else { "KB" })
    } else {
        format!("{bytes} {}", if is_ru { "Б" } else { "B" })
    }
}
