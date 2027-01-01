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
    localized_folder_name_lang(
        path,
        if is_ru {
            crate::i18n::Language::Ru
        } else {
            crate::i18n::Language::En
        },
    )
}

/// Returns a localized display name for standard user directories in the chosen UI language.
pub fn localized_folder_name_lang(path: &Path, lang: crate::i18n::Language) -> String {
    if lang != crate::i18n::Language::En {
        let key = if dirs::home_dir().as_deref() == Some(path) {
            Some("folder-home")
        } else if dirs::desktop_dir().as_deref() == Some(path) {
            Some("folder-desktop")
        } else if dirs::download_dir().as_deref() == Some(path) {
            Some("folder-downloads")
        } else if dirs::document_dir().as_deref() == Some(path) {
            Some("folder-documents")
        } else if dirs::picture_dir().as_deref() == Some(path) {
            Some("folder-pictures")
        } else if dirs::video_dir().as_deref() == Some(path) {
            Some("folder-videos")
        } else if dirs::audio_dir().as_deref() == Some(path) {
            Some("folder-music")
        } else {
            None
        };
        if let Some(k) = key {
            let label = crate::i18n::tr(lang, k);
            if !label.is_empty() {
                return label.to_string();
            }
        }
    }
    path.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| path.to_string_lossy().to_string())
}

pub fn format_bytes(bytes: u64) -> String {
    format_bytes_lang(bytes, crate::i18n::Language::En)
}

pub fn format_bytes_localized(bytes: u64, is_ru: bool) -> String {
    format_bytes_lang(
        bytes,
        if is_ru {
            crate::i18n::Language::Ru
        } else {
            crate::i18n::Language::En
        },
    )
}

pub fn format_bytes_lang(bytes: u64, lang: crate::i18n::Language) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    const TB: f64 = GB * 1024.0;
    let b = bytes as f64;
    if b >= TB {
        format!("{:.2} {}", b / TB, crate::i18n::tr(lang, "unit-tb"))
    } else if b >= GB {
        format!("{:.1} {}", b / GB, crate::i18n::tr(lang, "unit-gb"))
    } else if b >= MB {
        format!("{:.1} {}", b / MB, crate::i18n::tr(lang, "unit-mb"))
    } else if b >= KB {
        format!("{:.1} {}", b / KB, crate::i18n::tr(lang, "unit-kb"))
    } else {
        format!("{bytes} {}", crate::i18n::tr(lang, "unit-b"))
    }
}

const OS_DISK_SAFETY_RESERVE_BYTES: u64 = 256 * 1024 * 1024;
const RESERVE_ENFORCE_THRESHOLD_BYTES: u64 = 10 * 1024 * 1024;

pub(crate) fn validate_disk_space_budget(
    avail_bytes: u64,
    required_bytes: u64,
) -> Result<(), String> {
    if required_bytes == 0 {
        return Ok(());
    }
    if required_bytes > avail_bytes {
        return Err(format!(
            "Not enough free disk space: need {}, available {}",
            format_bytes(required_bytes),
            format_bytes(avail_bytes),
        ));
    }
    if required_bytes > RESERVE_ENFORCE_THRESHOLD_BYTES
        && avail_bytes.saturating_sub(required_bytes) < OS_DISK_SAFETY_RESERVE_BYTES
    {
        return Err(format!(
            "Operation blocked to preserve 256 MB OS safety headroom (need {}, available {})",
            format_bytes(required_bytes),
            format_bytes(avail_bytes),
        ));
    }
    Ok(())
}

/// Returns the available bytes on the volume that contains `dest_dir`, if it can
/// be determined. Walks up from `dest_dir` to the nearest existing ancestor,
/// then picks the deepest matching mount point reported by sysinfo.
pub(crate) fn available_space_for(dest_dir: &Path) -> Option<u64> {
    let mut probe = dest_dir;
    while !probe.exists() {
        let Some(parent) = probe.parent() else {
            break;
        };
        probe = parent;
    }
    let canon = std::fs::canonicalize(probe).unwrap_or_else(|_| probe.to_path_buf());
    let disks = Disks::new_with_refreshed_list().ok()?;
    let mut best_match: Option<(usize, u64)> = None;
    for d in disks.iter() {
        if d.total_space() == 0 {
            continue;
        }
        let mp = d.mount_point();
        let mp_canon = std::fs::canonicalize(mp).unwrap_or_else(|_| mp.to_path_buf());
        if canon == mp_canon || canon.starts_with(&mp_canon) {
            let depth = mp_canon.as_os_str().len();
            if best_match.is_none_or(|(best_d, _)| depth > best_d) {
                best_match = Some((depth, d.available_space()));
            }
        }
    }
    best_match.map(|(_, avail)| avail)
}

/// Checks free space on the destination volume before starting large writes so the OS disk never hits 0 bytes.
pub(crate) fn check_dest_disk_space(dest_dir: &Path, required_bytes: u64) -> Result<(), String> {
    if required_bytes <= RESERVE_ENFORCE_THRESHOLD_BYTES {
        return Ok(());
    }
    if let Some(avail) = available_space_for(dest_dir) {
        validate_disk_space_budget(avail, required_bytes)?;
    }
    Ok(())
}

/// Aborts if free space on the destination volume is at or below `min_free`.
///
/// Used by streaming extractors (TAR/TarGz) that cannot know the total payload
/// size up front: instead of writing until the disk hits ENOSPC, extraction
/// stops while a safety margin is still left. A `None` result from
/// [`available_space_for`] (volume undeterminable) is treated as "ok" so this
/// never blocks a legitimate extraction on an unusual setup.
pub(crate) fn check_dest_min_free_space(dest_dir: &Path, min_free: u64) -> Result<(), String> {
    if let Some(avail) = available_space_for(dest_dir)
        && avail <= min_free
    {
        return Err(format!(
            "Not enough free disk space: {} available, need more to continue extraction",
            format_bytes(avail),
        ));
    }
    Ok(())
}

/// Ejects a mounted volume by its mount point.
///
/// This is a blocking call (it shells out to the platform's eject tool), so
/// callers must run it off the UI thread. macOS uses `diskutil eject` (works
/// for external drives and mounted disk images); Linux tries `eject` first
/// (unprivileged, handles USB/optical media) and falls back to `umount`;
/// Windows asks the shell to eject and polls until the volume is really gone.
/// The `Err` message is human-readable and safe to show directly to the user.
pub fn eject_volume(mount: &Path) -> Result<(), String> {
    let mp = mount.to_string_lossy().to_string();
    #[cfg(target_os = "macos")]
    {
        let out = std::process::Command::new("/usr/sbin/diskutil")
            .args(["eject"])
            .arg(mount)
            .output()
            .map_err(|e| format!("Failed to run diskutil: {e}"))?;
        if out.status.success() {
            Ok(())
        } else {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            if err.is_empty() {
                Err(format!("diskutil could not eject {mp}"))
            } else {
                Err(err)
            }
        }
    }
    #[cfg(target_os = "linux")]
    {
        // Prefer `eject`: it unmounts and pops removable/optical media and works
        // without root for devices the user owns (via udisks). `umount` alone
        // usually fails for ordinary users ("only root can unmount"), so it is
        // only a fallback for systems without `eject`; its error is surfaced
        // honestly rather than hidden.
        let mut last_err = String::new();
        for tool in ["eject", "umount"] {
            match std::process::Command::new(tool).arg(mount).output() {
                Ok(out) if out.status.success() => return Ok(()),
                Ok(out) => {
                    let e = String::from_utf8_lossy(&out.stderr).trim().to_string();
                    if !e.is_empty() {
                        last_err = e;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    last_err = format!("{tool} is not installed");
                }
                Err(e) => {
                    last_err = format!("Failed to run {tool}: {e}");
                }
            }
        }
        if last_err.is_empty() {
            last_err = format!("could not eject {mp}");
        }
        Err(last_err)
    }
    #[cfg(target_os = "windows")]
    {
        // sysinfo (0.40) reports drive mounts as "E:" with no trailing separator,
        // so normalize to that form before handing it to the shell.
        let drive = mp.trim_end_matches('\\');
        let ps = crate::fs_ops::windows_system32_exe(r"WindowsPowerShell\v1.0\powershell.exe");
        // Best-effort eject through the shell's "Eject" verb, then poll until the
        // volume actually disappears. The verb name is localized, so on non-English
        // Windows the verb may be a no-op; the disappearance check turns that into
        // an honest error instead of a false success. Polling (rather than a fixed
        // sleep) avoids false failures when a slow cache flush takes a moment.
        let script = r"
$ErrorActionPreference='Stop'
$drv=$env:VEKTOR_EJECT_DRIVE
try{
  $s=New-Object -ComObject Shell.Application
  $ns=$s.Namespace(0x11)
  $item=$ns.ParseName($drv)
  if(-not $item){foreach($i in $ns.Items()){if(($i.Path -replace '\\+$','') -eq ($drv -replace '\\+$','')){$item=$i;break}}}
  if($item){$item.InvokeVerb('Eject')}
}catch{}
for($n=0;$n -lt 24;$n++){if(-not(Test-Path $drv)){exit 0};Start-Sleep -Milliseconds 250}
if(Test-Path $drv){exit 1}else{exit 0}
";
        let status = std::process::Command::new(ps)
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .env("VEKTOR_EJECT_DRIVE", drive)
            .status()
            .map_err(|e| format!("Failed to run PowerShell: {e}"))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("Windows could not eject {mp}"))
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        let _ = mp;
        Err(String::from("Ejecting volumes is not supported on this OS"))
    }
}

/// Whether a drive should offer an "Eject" action at all.
///
/// The root filesystem can never be unmounted/ejected, and on Windows only
/// removable media is meaningfully ejectable — offering it elsewhere just
/// guarantees a confusing error. On macOS/Linux everything except `/` stays
/// ejectable (external drives, mounted disk images, …).
pub fn drive_is_ejectable(d: &crate::drives::DriveInfo) -> bool {
    #[cfg(target_os = "windows")]
    {
        d.is_removable
    }
    #[cfg(not(target_os = "windows"))]
    {
        d.mount_point != std::path::Path::new("/")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drive_info_handles_zero_and_saturated_space() {
        let zero = DriveInfo {
            name: String::from("zero"),
            mount_point: PathBuf::from("/"),
            fs_type: String::from("apfs"),
            total_bytes: 0,
            available_bytes: 500,
            is_removable: false,
        };
        assert_eq!(zero.used_bytes(), 0);
        assert_eq!(zero.used_fraction(), 0.0);

        let weird = DriveInfo {
            name: String::from("weird"),
            mount_point: PathBuf::from("/mnt"),
            fs_type: String::from("ext4"),
            total_bytes: 100,
            available_bytes: 200,
            is_removable: true,
        };
        assert_eq!(weird.used_bytes(), 0);
        assert_eq!(weird.used_fraction(), 0.0);
    }

    #[test]
    fn format_bytes_localized_covers_all_units() {
        assert_eq!(format_bytes_localized(0, false), "0 B");
        assert_eq!(format_bytes_localized(512, true), "512 Б");
        assert_eq!(format_bytes_localized(2048, false), "2.0 KB");
        assert_eq!(format_bytes_localized(3 * 1024 * 1024, true), "3.0 МБ");
        assert_eq!(format_bytes_localized(2 * 1024 * 1024 * 1024, false), "2.0 GB");
        assert_eq!(format_bytes_localized(2 * 1024u64.pow(4), true), "2.00 ТБ");
    }

    #[test]
    fn disk_space_budget_preserves_os_headroom_and_blocks_exhaustion() {
        let gb = 1024u64 * 1024 * 1024;
        assert!(validate_disk_space_budget(200 * gb, 150 * gb).is_ok());
        // Must refuse leaving less than 256 MB OS safety reserve
        assert!(validate_disk_space_budget(200 * gb, 200 * gb - 64 * 1024 * 1024).is_err());
        assert!(validate_disk_space_budget(10 * gb, 15 * gb).is_err());
        assert!(validate_disk_space_budget(0, 0).is_ok());

        // Non-existent nested folder resolves closest existing mount cleanly
        let nested = std::env::temp_dir().join("vektor_nonexistent_sub/a/b");
        assert!(check_dest_disk_space(&nested, 1024).is_ok());
    }

    #[test]
    fn format_bytes_lang_covers_units_and_languages() {
        use crate::i18n::Language;
        assert_eq!(format_bytes_lang(512, Language::En), "512 B");
        assert_eq!(format_bytes_lang(512, Language::Ru), "512 Б");
        assert!(format_bytes_lang(2048, Language::En).contains("KB"));
        assert!(format_bytes_lang(3 * 1024 * 1024, Language::En).contains("MB"));
        assert!(format_bytes_lang(5 * 1024 * 1024 * 1024, Language::De).contains("GB"));
    }

    #[test]
    fn disk_space_budget_rejects_overflow_near_u64_max() {
        let mb = 1024u64 * 1024;
        assert!(validate_disk_space_budget(500 * mb, u64::MAX).is_err());
        assert!(validate_disk_space_budget(512 * mb, 256 * mb).is_ok());
        assert!(validate_disk_space_budget(512 * mb, 256 * mb + 1).is_err());
    }

    #[test]
    fn localized_folder_name_falls_back_to_dir_name_for_custom_paths() {
        use crate::i18n::Language;
        let p = Path::new("/tmp/CustomWorkspace");
        assert_eq!(localized_folder_name_lang(p, Language::Ja), "CustomWorkspace");
        assert_eq!(localized_folder_name(p, true), "CustomWorkspace");
    }
}
