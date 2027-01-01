use crate::settings::{AutoUpdateMode, app_data_dir, ensure_private_dir};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const MANIFEST_URL: &str =
    "https://github.com/Quorx0028/vektor/releases/latest/download/manifest.json";
const RELEASES_API_URL: &str =
    "https://api.github.com/repos/Quorx0028/vektor/releases?per_page=10";
const ALLOWED_URL_PREFIX: &str = "https://github.com/Quorx0028/vektor/releases/download/";
const CHECK_INTERVAL_SECS: u64 = 6 * 3600;
const MAX_MANIFEST_BYTES: usize = 256 * 1024;
const MAX_RELEASES_JSON_BYTES: usize = 512 * 1024;
const MAX_ARCHIVE_BYTES: usize = 128 * 1024 * 1024;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct UpdateTarget {
    pub url: String,
    pub sha256: String,
    #[serde(default)]
    pub size: u64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct UpdateManifest {
    pub version: String,
    #[serde(default)]
    pub tag: String,
    pub targets: HashMap<String, UpdateTarget>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StagedUpdate {
    pub version: String,
    pub sha256: String,
    pub payload_path: PathBuf,
    pub is_app_bundle: bool,
    /// Deterministic digest of the *extracted payload* (see
    /// `payload_digest`). `sha256` only proves the downloaded archive was
    /// intact at download time; this closes the window where anything with
    /// user-level write access swaps the staged payload before install.
    /// Optional so staged.json files written by older versions still load.
    #[serde(default)]
    pub payload_sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateStatus {
    Idle,
    Checking,
    Available {
        version: String,
        url: String,
        sha256: String,
        size: u64,
    },
    Downloading {
        version: String,
    },
    ReadyToInstall {
        version: String,
    },
    UpToDate {
        version: String,
    },
    Error(String),
}

struct SharedUpdateState {
    status: UpdateStatus,
    staged: Option<StagedUpdate>,
    in_flight: bool,
    applied_on_this_run: bool,
    checked_secs_to_persist: Option<u64>,
}

/// Poison-tolerant lock for the updater's shared state.
///
/// The state holds only plain data (status enum, staged metadata), so
/// recovering from a poisoned mutex is safe — and necessary: bailing out on
/// poison would strand `in_flight = true` on every early-return path and
/// silently disable all future update checks for the rest of the session.
fn lock_state(
    shared: &Arc<Mutex<SharedUpdateState>>,
) -> std::sync::MutexGuard<'_, SharedUpdateState> {
    shared.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct UpdateManager {
    shared: Arc<Mutex<SharedUpdateState>>,
    updates_dir: PathBuf,
}

pub struct UpdatePollResult {
    pub status: UpdateStatus,
    pub checked_secs: Option<u64>,
}

impl Default for UpdateManager {
    fn default() -> Self {
        Self::new()
    }
}

impl UpdateManager {
    pub fn new() -> Self {
        let updates_dir = app_data_dir().join("updates");
        cleanup_old_binary();
        let staged = load_valid_staged(&updates_dir);
        let initial_status = match &staged {
            Some(s) => UpdateStatus::ReadyToInstall {
                version: s.version.clone(),
            },
            None => UpdateStatus::Idle,
        };
        Self {
            shared: Arc::new(Mutex::new(SharedUpdateState {
                status: initial_status,
                staged,
                in_flight: false,
                applied_on_this_run: false,
                checked_secs_to_persist: None,
            })),
            updates_dir,
        }
    }

    pub fn maybe_schedule_startup_check(
        &self,
        mode: AutoUpdateMode,
        last_check_secs: u64,
        include_dev: bool,
    ) {
        if mode == AutoUpdateMode::Disabled {
            return;
        }
        let now = unix_now_secs();
        if last_check_secs > 0 && now.saturating_sub(last_check_secs) < CHECK_INTERVAL_SECS {
            return;
        }
        self.spawn_check(mode == AutoUpdateMode::Auto, true, include_dev);
    }

    pub fn check_now(&self, auto_download: bool, include_dev: bool) {
        self.spawn_check(auto_download, false, include_dev);
    }

    pub fn download_available(&self) {
        let available = {
            let mut guard = lock_state(&self.shared);
            if guard.in_flight {
                return;
            }
            let UpdateStatus::Available {
                version,
                url,
                sha256,
                size,
            } = guard.status.clone()
            else {
                return;
            };
            guard.in_flight = true;
            guard.status = UpdateStatus::Downloading {
                version: version.clone(),
            };
            (version, url, sha256, size)
        };

        let shared = Arc::clone(&self.shared);
        let updates_dir = self.updates_dir.clone();
        thread::spawn(move || {
            let (version, url, sha256, size) = available;
            // Catch a panic inside download/stage so `in_flight` is always
            // cleared below; a stuck flag would silently disable all future
            // update checks until restart. The update logic itself is unchanged.
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                download_and_stage(&updates_dir, &version, &url, &sha256, size)
            }))
            .unwrap_or_else(|_| Err(String::from("Update download failed unexpectedly")));
            let mut guard = lock_state(&shared);
            guard.in_flight = false;
            match res {
                Ok(staged) => {
                    guard.status = UpdateStatus::ReadyToInstall {
                        version: staged.version.clone(),
                    };
                    guard.staged = Some(staged);
                }
                Err(err) => {
                    guard.status = UpdateStatus::Error(err);
                }
            }
        });
    }

    pub fn poll(&self) -> UpdatePollResult {
        let mut guard = lock_state(&self.shared);
        UpdatePollResult {
            status: guard.status.clone(),
            checked_secs: guard.checked_secs_to_persist.take(),
        }
    }

    pub fn status(&self) -> UpdateStatus {
        lock_state(&self.shared).status.clone()
    }

    pub fn apply_ready_update(&self, relaunch: bool) -> Result<bool, String> {
        let staged = {
            let mut guard = lock_state(&self.shared);
            if guard.applied_on_this_run {
                return Ok(false);
            }
            // Claim the updater before touching the staged payload. Without
            // this, a concurrent check/download (which sees `in_flight == false`)
            // could `remove_dir_all` the staged directory mid-install, wiping
            // the payload out from under us. Bailing when a check is already
            // in flight is safe: the user can retry once it finishes.
            if guard.in_flight {
                return Ok(false);
            }
            let Some(staged) = guard.staged.take() else {
                return Ok(false);
            };
            guard.applied_on_this_run = true;
            guard.in_flight = true;
            staged
        };

        if !staged.payload_path.exists() {
            let mut guard = lock_state(&self.shared);
            guard.in_flight = false;
            return Err(String::from("Staged update payload is missing"));
        }

        // Catch a panic so `in_flight` is always released; a stuck flag would
        // silently disable all future update checks until restart.
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            install_staged_payload(&staged, &self.updates_dir, relaunch)
        }))
        .unwrap_or_else(|_| Err(String::from("Update installation failed unexpectedly")));

        let mut guard = lock_state(&self.shared);
        guard.in_flight = false;
        if res.is_err() {
            guard.applied_on_this_run = false;
            guard.staged = Some(staged);
        }
        res.map(|()| true)
    }

    fn spawn_check(&self, auto_download: bool, initial_delay: bool, include_dev: bool) {
        {
            let mut guard = lock_state(&self.shared);
            if guard.in_flight {
                return;
            }
            guard.in_flight = true;
            if guard.staged.is_none() {
                guard.status = UpdateStatus::Checking;
            }
        }

        let shared = Arc::clone(&self.shared);
        let updates_dir = self.updates_dir.clone();
        thread::spawn(move || {
            if initial_delay {
                thread::sleep(Duration::from_secs(3));
            }
            // Catch a panic inside the manifest fetch so `in_flight` is always
            // cleared by the error branch below; a stuck flag would silently
            // disable future update checks. Update logic itself is unchanged.
            let manifest_res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                fetch_manifest_for_channel(include_dev)
            }))
            .unwrap_or_else(|_| Err(String::from("Update check failed unexpectedly")));
            let now = unix_now_secs();
            match manifest_res {
                Err(err) => {
                    let mut guard = lock_state(&shared);
                    guard.in_flight = false;
                    if let Some(ref s) = guard.staged {
                        guard.status = UpdateStatus::ReadyToInstall {
                            version: s.version.clone(),
                        };
                    } else if !initial_delay {
                        guard.status = UpdateStatus::Error(err);
                    } else {
                        guard.status = UpdateStatus::Idle;
                    }
                }
                Ok(manifest) => {
                    lock_state(&shared).checked_secs_to_persist = Some(now);
                    let clean_ver = manifest.version.trim_start_matches(['v', 'V']).to_string();
                    if !is_newer_for_channel(CURRENT_VERSION, &clean_ver, include_dev) {
                        let _ = clear_staged(&updates_dir);
                        let mut guard = lock_state(&shared);
                        guard.in_flight = false;
                        guard.staged = None;
                        guard.status = UpdateStatus::UpToDate {
                            version: CURRENT_VERSION.to_string(),
                        };
                        return;
                    }

                    let Some(target_key) = current_platform_key() else {
                        let mut guard = lock_state(&shared);
                        guard.in_flight = false;
                        guard.status =
                            UpdateStatus::Error(String::from("Unsupported platform for auto-update"));
                        return;
                    };

                    let Some(target) = manifest.targets.get(target_key).cloned() else {
                        let mut guard = lock_state(&shared);
                        guard.in_flight = false;
                        guard.status = UpdateStatus::Error(format!(
                            "No release target for {target_key}"
                        ));
                        return;
                    };

                    if let Err(err) = validate_target(&target) {
                        let mut guard = lock_state(&shared);
                        guard.in_flight = false;
                        guard.status = UpdateStatus::Error(err);
                        return;
                    }

                    let already_staged = {
                        let guard = lock_state(&shared);
                        guard.staged.as_ref().is_some_and(|s| {
                            s.version == clean_ver
                                && s.sha256.eq_ignore_ascii_case(&target.sha256)
                                && s.payload_path.exists()
                        })
                    };

                    if already_staged {
                        let mut guard = lock_state(&shared);
                        guard.in_flight = false;
                        guard.status = UpdateStatus::ReadyToInstall { version: clean_ver };
                        return;
                    }

                    if !auto_download {
                        let mut guard = lock_state(&shared);
                        guard.in_flight = false;
                        guard.status = UpdateStatus::Available {
                            version: clean_ver,
                            url: target.url,
                            sha256: target.sha256,
                            size: target.size,
                        };
                        return;
                    }

                    lock_state(&shared).status = UpdateStatus::Downloading {
                        version: clean_ver.clone(),
                    };

                    let stage_res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        download_and_stage(
                            &updates_dir,
                            &clean_ver,
                            &target.url,
                            &target.sha256,
                            target.size,
                        )
                    }))
                    .unwrap_or_else(|_| Err(String::from("Update download failed unexpectedly")));
                    let mut guard = lock_state(&shared);
                    guard.in_flight = false;
                    match stage_res {
                        Ok(staged) => {
                            guard.status = UpdateStatus::ReadyToInstall {
                                version: staged.version.clone(),
                            };
                            guard.staged = Some(staged);
                        }
                        Err(err) => {
                            guard.status = UpdateStatus::Error(err);
                        }
                    }
                }
            }
        });
    }
}

pub fn current_platform_key() -> Option<&'static str> {
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some("macos-arm64")
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        Some("macos-x86_64")
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some("linux-x86_64")
    } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        Some("windows-x86_64")
    } else {
        None
    }
}

pub fn parse_version(raw: &str) -> Option<(u64, u64, u64, u64)> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    let without_meta = trimmed.split('+').next()?;
    let (core, rev) = match without_meta.split_once('-') {
        Some((base, suffix)) => {
            let hotfix = suffix.parse::<u64>().ok()?;
            (base, hotfix)
        }
        None => (without_meta, 0),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    let extra = match parts.next() {
        Some(ex) if rev == 0 => {
            if parts.next().is_some() {
                return None;
            }
            ex.parse::<u64>().ok()?
        }
        Some(_) => return None,
        None => rev,
    };
    Some((major, minor, patch, extra))
}

fn prerelease_rank(suffix: &str) -> u64 {
    let lower = suffix.trim().to_ascii_lowercase();
    let band = if lower.starts_with("alpha") {
        100_000
    } else if lower.starts_with("beta") {
        200_000
    } else if lower.starts_with("dev") {
        300_000
    } else if lower.starts_with("rc") {
        400_000
    } else {
        50_000
    };
    let tail_digits: String = lower
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_digit())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let num = tail_digits.parse::<u64>().unwrap_or(0).min(99_999);
    band + num
}

type VersionKey = (u64, u64, u64, u8, u64);

fn parse_version_key(raw: &str, allow_prerelease: bool) -> Option<VersionKey> {
    if let Some((maj, min, pat, rev)) = parse_version(raw) {
        return Some((maj, min, pat, 2, rev));
    }
    if !allow_prerelease {
        return None;
    }
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    let without_meta = trimmed.split('+').next()?;
    let (core, suffix) = without_meta.split_once('-')?;
    if suffix.trim().is_empty() {
        return None;
    }
    let (maj, min, pat, rev) = parse_version(core)?;
    if rev != 0 {
        return None;
    }
    Some((maj, min, pat, 1, prerelease_rank(suffix)))
}

pub fn parse_semver(raw: &str) -> Option<(u64, u64, u64)> {
    let (maj, min, pat, _) = parse_version(raw)?;
    Some((maj, min, pat))
}

pub fn is_newer_for_channel(current: &str, candidate: &str, allow_dev: bool) -> bool {
    match (
        parse_version_key(current, true),
        parse_version_key(candidate, allow_dev),
    ) {
        (Some(cur), Some(cand)) => cand > cur,
        _ => false,
    }
}

pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    is_newer_for_channel(current, candidate, false)
}

fn validate_download_url(url: &str, kind: &str) -> Result<(), String> {
    let lower = url.to_ascii_lowercase();
    if !url.starts_with(ALLOWED_URL_PREFIX)
        || url.chars().any(|c| c.is_control() || c.is_whitespace())
        || url.contains(['?', '#', '\\'])
        || url.contains("..")
        || lower.contains("%2e")
        || lower.contains("%2f")
        || lower.contains("%5c")
    {
        return Err(format!("Untrusted update {kind} URL"));
    }
    Ok(())
}

pub fn validate_target(target: &UpdateTarget) -> Result<(), String> {
    validate_download_url(&target.url, "download")?;
    if target.sha256.len() != 64 || !target.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(String::from("Invalid update checksum in manifest"));
    }
    if target.size > MAX_ARCHIVE_BYTES as u64 {
        return Err(String::from("Update archive exceeds maximum allowed size"));
    }
    Ok(())
}

fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn staged_meta_path(updates_dir: &Path) -> PathBuf {
    updates_dir.join("staged.json")
}

fn load_valid_staged(updates_dir: &Path) -> Option<StagedUpdate> {
    let meta_path = staged_meta_path(updates_dir);
    let raw = fs::read_to_string(&meta_path).ok()?;
    let staged: StagedUpdate = serde_json::from_str(&raw).ok()?;
    let staged_root = fs::canonicalize(updates_dir.join("staged")).ok()?;
    let payload_canon = fs::canonicalize(&staged.payload_path).ok()?;
    let payload_meta = fs::symlink_metadata(&staged.payload_path).ok()?;
    if payload_meta.file_type().is_symlink()
        || !payload_canon.starts_with(&staged_root)
        || !is_newer_for_channel(CURRENT_VERSION, &staged.version, true)
        || !staged.payload_path.exists()
    {
        let _ = clear_staged(updates_dir);
        return None;
    }
    // Re-verify the payload digest: the recorded archive hash only proved
    // integrity at download time, but anything with user-level write access
    // could have swapped the staged payload before this point.
    if let Some(expected) = staged.payload_sha256.as_deref()
        && payload_digest(&staged.payload_path, staged.is_app_bundle)
            .ok()
            .as_deref()
            != Some(expected)
    {
        let _ = clear_staged(updates_dir);
        return None;
    }
    Some(staged)
}

fn clear_staged(updates_dir: &Path) -> std::io::Result<()> {
    let _ = fs::remove_file(staged_meta_path(updates_dir));
    let staged_dir = updates_dir.join("staged");
    if staged_dir.exists() {
        fs::remove_dir_all(staged_dir)?;
    }
    Ok(())
}

#[derive(Debug, Deserialize)]
struct GhReleaseAsset {
    name: String,
    browser_download_url: String,
}

#[derive(Debug, Deserialize)]
struct GhReleaseEntry {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GhReleaseAsset>,
}

fn select_best_manifest_url_from_releases(
    json_bytes: &[u8],
    current_version: &str,
    allow_dev: bool,
) -> Option<String> {
    let releases: Vec<GhReleaseEntry> = serde_json::from_slice(json_bytes).ok()?;
    let mut best: Option<(VersionKey, String)> = None;

    for rel in releases {
        if rel.draft || (!allow_dev && rel.prerelease) {
            continue;
        }
        if !is_newer_for_channel(current_version, &rel.tag_name, allow_dev) {
            continue;
        }
        let Some(ver_key) = parse_version_key(&rel.tag_name, allow_dev) else {
            continue;
        };
        let Some(asset) = rel.assets.iter().find(|a| a.name == "manifest.json") else {
            continue;
        };
        if validate_download_url(&asset.browser_download_url, "manifest").is_err() {
            continue;
        }
        let replace = best
            .as_ref()
            .is_none_or(|(best_key, _)| ver_key > *best_key);
        if replace {
            best = Some((ver_key, asset.browser_download_url.clone()));
        }
    }
    best.map(|(_, url)| url)
}

fn fetch_manifest_for_channel(include_dev: bool) -> Result<UpdateManifest, String> {
    if include_dev
        && let Ok(bytes) = http_get_bytes(RELEASES_API_URL, MAX_RELEASES_JSON_BYTES)
        && let Some(url) = select_best_manifest_url_from_releases(&bytes, CURRENT_VERSION, true)
        && let Ok(manifest) = fetch_manifest(&url)
    {
        return Ok(manifest);
    }
    fetch_manifest(MANIFEST_URL)
}

fn fetch_manifest(url: &str) -> Result<UpdateManifest, String> {
    let bytes = http_get_bytes(url, MAX_MANIFEST_BYTES).map_err(|err| {
        if err.contains("404") {
            String::from("Update manifest not published yet (404)")
        } else {
            err
        }
    })?;
    serde_json::from_slice(&bytes).map_err(|e| format!("Invalid update manifest: {e}"))
}

fn download_and_stage(
    updates_dir: &Path,
    version: &str,
    url: &str,
    expected_sha256: &str,
    expected_size: u64,
) -> Result<StagedUpdate, String> {
    ensure_private_dir(updates_dir)
        .map_err(|e| format!("Failed to create updates dir: {e}"))?;
    let archive_part = updates_dir.join("update.part");
    let _ = fs::remove_file(&archive_part);

    http_download_file(url, &archive_part, MAX_ARCHIVE_BYTES)?;

    let meta = fs::metadata(&archive_part).map_err(|e| format!("Download read error: {e}"))?;
    if expected_size > 0 && meta.len() != expected_size {
        let _ = fs::remove_file(&archive_part);
        return Err(format!(
            "Downloaded size mismatch (expected {expected_size}, got {})",
            meta.len()
        ));
    }

    let actual_sha = sha256_file_hex(&archive_part)?;
    if !actual_sha.eq_ignore_ascii_case(expected_sha256) {
        let _ = fs::remove_file(&archive_part);
        return Err(String::from("Update SHA-256 verification failed"));
    }

    let staged_dir = updates_dir.join("staged");
    if staged_dir.exists() {
        fs::remove_dir_all(&staged_dir).map_err(|e| format!("Failed to clear staging dir: {e}"))?;
    }
    fs::create_dir_all(&staged_dir).map_err(|e| format!("Failed to create staging dir: {e}"))?;

    // The downloaded file is named `update.part` with no extension, so we
    // determine the archive format from the URL instead of the file extension.
    let archive_ext = url
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let (payload_path, is_app_bundle) =
        extract_staged_payload(&archive_part, &staged_dir, &archive_ext)?;
    let payload_sha = payload_digest(&payload_path, is_app_bundle)?;
    let _ = fs::remove_file(&archive_part);

    let staged = StagedUpdate {
        version: version.to_string(),
        sha256: actual_sha,
        payload_path,
        is_app_bundle,
        payload_sha256: Some(payload_sha),
    };
    let json = serde_json::to_string_pretty(&staged)
        .map_err(|e| format!("Failed to encode staged metadata: {e}"))?;
    fs::write(staged_meta_path(updates_dir), json)
        .map_err(|e| format!("Failed to save staged metadata: {e}"))?;
    Ok(staged)
}

/// Recursively copies `src` directory into `dst` (dst must exist as parent).
#[cfg(target_os = "macos")]
fn copy_dir_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let src_path = entry.path();
        let file_name = entry.file_name();
        let dst_path = dst.join(&file_name);
        let ft = entry.file_type()?;
        if ft.is_symlink() {
            // Recreate the link itself; `fs::copy` would follow it and
            // flatten (or fail on) symlinks inside app bundle frameworks.
            let target = fs::read_link(&src_path)?;
            std::os::unix::fs::symlink(target, &dst_path)?;
        } else if ft.is_dir() {
            fs::create_dir_all(&dst_path)?;
            copy_dir_recursive(&src_path, &dst_path)?;
        } else if ft.is_file() {
            fs::copy(&src_path, &dst_path)?;
        }
    }
    Ok(())
}

/// Unpacks a macOS update archive (`.zip` from GitHub releases). `ditto -k`
/// targets xar/PKG, so `.zip` is extracted without `-k`, with `unzip` as a
/// fallback, and `.dmg` is mounted via `hdiutil`.
///
/// `archive_ext` is the file extension taken from the download URL (e.g.
/// `"zip"` or `"dmg"`), because the staged file itself is named `update.part`
/// and has no meaningful extension.
#[cfg(target_os = "macos")]
fn extract_staged_payload(
    archive_path: &Path,
    staged_dir: &Path,
    archive_ext: &str,
) -> Result<(PathBuf, bool), String> {
    let unpack_ok = if archive_ext == "zip" {
        let ditto = Command::new("/usr/bin/ditto")
            .arg("-x")
            .arg(archive_path)
            .arg(staged_dir)
            .status();
        match ditto {
            Ok(s) if s.success() => true,
            _ => {
                let unzip = Command::new("/usr/bin/unzip")
                    .arg("-o")
                    .arg(archive_path)
                    .arg("-d")
                    .arg(staged_dir)
                    .status();
                matches!(unzip, Ok(s) if s.success())
            }
        }
    } else if archive_ext == "dmg" {
        let mount_dir = staged_dir.join("dmg_mount");
        fs::create_dir_all(&mount_dir).map_err(|e| format!("Failed to create dmg mount dir: {e}"))?;
        let attach = Command::new("/usr/bin/hdiutil")
            .args([
                "attach",
                "-nobrowse",
                "-noverify",
                "-noautoopen",
                "-mountpoint",
                mount_dir.to_str().unwrap(),
                archive_path.to_str().unwrap(),
            ])
            .status()
            .map_err(|e| format!("Failed to attach dmg: {e}"))?;
        if !attach.success() {
            return Err(String::from("Failed to attach macOS update disk image"));
        }
        // Copy the app bundle out of the mounted image into its own
        // `Vektor.app` directory inside the staging area, so the payload
        // discovery below finds a real bundle instead of flattened contents.
        let image_app = mount_dir.join("Vektor.app");
        let copy_result = if image_app.exists() {
            let staged_app = staged_dir.join("Vektor.app");
            fs::create_dir_all(&staged_app)
                .and_then(|()| copy_dir_recursive(&image_app, &staged_app))
                .map_err(|e| format!("Failed to copy app from disk image: {e}"))
        } else {
            Err(String::from("Vektor.app not found inside disk image"))
        };
        // Detach the image synchronously before leaving this branch (even on
        // copy failure): a background detach would race the copy and could
        // unmount the volume mid-read, and an early return would leak the
        // mounted image.
        let _ = Command::new("/usr/bin/hdiutil")
            .args(["detach", mount_dir.to_str().unwrap()])
            .status();
        let _ = fs::remove_dir(&mount_dir);
        copy_result?;
        true
    } else {
        false
    };

    if !unpack_ok {
        return Err(String::from("Failed to extract macOS update archive"));
    }

    let running_in_bundle = current_macos_app_bundle().is_some();
    let app_bundle = staged_dir.join("Vektor.app");
    if app_bundle.exists() {
        let _ = Command::new("/usr/bin/xattr")
            .args(["-dr", "com.apple.quarantine"])
            .arg(&app_bundle)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    if running_in_bundle && app_bundle.join("Contents/MacOS/Vektor").is_file() {
        return Ok((app_bundle, true));
    }
    let standalone = staged_dir.join("vektor");
    if standalone.is_file() {
        return Ok((standalone, false));
    }
    if app_bundle.join("Contents/MacOS/Vektor").is_file() {
        return Ok((app_bundle, true));
    }
    Err(String::from("Vektor binary not found in macOS archive"))
}

#[cfg(target_os = "linux")]
fn extract_staged_payload(archive_path: &Path, staged_dir: &Path, _archive_ext: &str) -> Result<(PathBuf, bool), String> {
    let dest = staged_dir.join("vektor");
    extract_tar_gz_entry(archive_path, "vektor", &dest, MAX_ARCHIVE_BYTES)?;
    Ok((dest, false))
}

#[cfg(target_os = "windows")]
fn extract_staged_payload(archive_path: &Path, staged_dir: &Path, _archive_ext: &str) -> Result<(PathBuf, bool), String> {
    let dest = staged_dir.join("vektor.exe");
    extract_zip_entry(archive_path, "vektor.exe", &dest, MAX_ARCHIVE_BYTES)?;
    Ok((dest, false))
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn extract_staged_payload(_archive_path: &Path, _staged_dir: &Path, _archive_ext: &str) -> Result<(PathBuf, bool), String> {
    Err(String::from("Unsupported platform for extraction"))
}

#[cfg(target_os = "macos")]
fn current_macos_app_bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let macos_dir = exe.parent()?;
    if macos_dir.file_name()?.to_str()? != "MacOS" {
        return None;
    }
    let contents_dir = macos_dir.parent()?;
    if contents_dir.file_name()?.to_str()? != "Contents" {
        return None;
    }
    let bundle = contents_dir.parent()?;
    if bundle.extension()?.to_str()? == "app" {
        Some(bundle.to_path_buf())
    } else {
        None
    }
}

#[cfg(target_os = "macos")]
fn install_staged_payload(
    staged: &StagedUpdate,
    updates_dir: &Path,
    relaunch: bool,
) -> Result<(), String> {
    verify_staged_payload_integrity(staged)?;
    // Defense in depth: every release bundle is code-signed by CI
    // (Developer ID or ad-hoc), so a bundle failing verification here was
    // tampered with after signing. Standalone binaries are not checked —
    // unsigned x86_64 builds are legitimate there — the payload digest
    // still covers them.
    if staged.is_app_bundle {
        let verify = Command::new("/usr/bin/codesign")
            .args(["--verify", "--deep", "--strict"])
            .arg(&staged.payload_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| format!("Failed to verify code signature: {e}"))?;
        if !verify.success() {
            return Err(String::from(
                "Staged update failed macOS code signature verification",
            ));
        }
    }

    if staged.is_app_bundle
        && let Some(app_bundle) = current_macos_app_bundle()
    {
        let parent = app_bundle
            .parent()
            .ok_or_else(|| String::from("Invalid app bundle parent"))?;
        let probe = parent.join(".vektor_write_probe");
        fs::write(&probe, b"")
            .map_err(|e| format!("No write permission for {}: {e}", parent.display()))?;
        let _ = fs::remove_file(&probe);

        let pid = std::process::id().to_string();
        let script = r#"pid="$1"; app="$2"; staged="$3"; updates="$4"; relaunch="$5"
i=0
while kill -0 "$pid" 2>/dev/null && [ "$i" -lt 100 ]; do
  sleep 0.1
  i=$((i + 1))
done
bak="${app}.vektor_bak"
rm -rf "$bak" 2>/dev/null || true
if mv "$app" "$bak" && mv "$staged" "$app"; then
  rm -rf "$bak" "$updates" 2>/dev/null || true
  [ "$relaunch" = "1" ] && open -n "$app"
else
  [ ! -e "$app" ] && [ -e "$bak" ] && mv "$bak" "$app"
fi"#;
        let _ = fs::remove_file(staged_meta_path(updates_dir));
        Command::new("/bin/sh")
            .arg("-c")
            .arg(script)
            .arg("vektor-updater")
            .arg(pid)
            .arg(&app_bundle)
            .arg(&staged.payload_path)
            .arg(updates_dir)
            .arg(if relaunch { "1" } else { "0" })
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("Failed to start macOS update helper: {e}"))?;
        return Ok(());
    }

    replace_unix_binary(&staged.payload_path, updates_dir, relaunch)
}

#[cfg(target_os = "linux")]
fn install_staged_payload(
    staged: &StagedUpdate,
    updates_dir: &Path,
    relaunch: bool,
) -> Result<(), String> {
    verify_staged_payload_integrity(staged)?;
    replace_unix_binary(&staged.payload_path, updates_dir, relaunch)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn replace_unix_binary(
    staged_bin: &Path,
    updates_dir: &Path,
    relaunch: bool,
) -> Result<(), String> {
    use std::ffi::OsString;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

    let current_exe =
        std::env::current_exe().map_err(|e| format!("Cannot resolve current executable: {e}"))?;
    let parent = current_exe
        .parent()
        .ok_or_else(|| String::from("Invalid executable directory"))?;
    let file_name = current_exe
        .file_name()
        .ok_or_else(|| String::from("Invalid executable name"))?;

    let mut tmp_name = OsString::from(".");
    tmp_name.push(file_name);
    tmp_name.push(".vektor_new");
    let sibling_tmp = parent.join(tmp_name);

    let _ = fs::remove_file(&sibling_tmp);
    let mut tmp_opts = fs::OpenOptions::new();
    tmp_opts.write(true).create_new(true).mode(0o755);
    {
        let mut src_f = File::open(staged_bin)
            .map_err(|e| format!("Failed to read staged binary: {e}"))?;
        let mut dst_f = tmp_opts
            .open(&sibling_tmp)
            .map_err(|e| format!("Failed to create temporary executable: {e}"))?;
        std::io::copy(&mut src_f, &mut dst_f)
            .map_err(|e| format!("Failed to stage binary next to executable: {e}"))?;
        dst_f
            .sync_all()
            .map_err(|e| format!("Failed to flush temporary executable: {e}"))?;
    }
    if let Err(e) = fs::set_permissions(&sibling_tmp, fs::Permissions::from_mode(0o755)) {
        let _ = fs::remove_file(&sibling_tmp);
        return Err(format!("Failed to set executable permissions: {e}"));
    }
    if let Err(e) = fs::rename(&sibling_tmp, &current_exe) {
        let _ = fs::remove_file(&sibling_tmp);
        return Err(format!("Failed to replace executable: {e}"));
    }

    let _ = clear_staged(updates_dir);
    if relaunch {
        Command::new(&current_exe)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("Updated binary, but failed to relaunch: {e}"))?;
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn install_staged_payload(
    staged: &StagedUpdate,
    updates_dir: &Path,
    relaunch: bool,
) -> Result<(), String> {
    verify_staged_payload_integrity(staged)?;
    let current_exe =
        std::env::current_exe().map_err(|e| format!("Cannot resolve current executable: {e}"))?;
    let parent = current_exe
        .parent()
        .ok_or_else(|| String::from("Invalid executable directory"))?;
    let file_name = current_exe
        .file_name()
        .ok_or_else(|| String::from("Invalid executable name"))?;

    let mut old_name = file_name.to_os_string();
    old_name.push(".old");
    let old_exe = parent.join(old_name);
    let _ = fs::remove_file(&old_exe);

    let mut new_name = file_name.to_os_string();
    new_name.push(".new");
    let sibling_new = parent.join(new_name);
    let _ = fs::remove_file(&sibling_new);

    fs::copy(&staged.payload_path, &sibling_new)
        .map_err(|e| format!("Failed to stage executable in {}: {e}", parent.display()))?;

    if let Err(e) = fs::rename(&current_exe, &old_exe) {
        let _ = fs::remove_file(&sibling_new);
        return Err(format!("Failed to move running executable: {e}"));
    }

    if let Err(e) = fs::rename(&sibling_new, &current_exe) {
        let _ = fs::rename(&old_exe, &current_exe);
        let _ = fs::remove_file(&sibling_new);
        return Err(format!("Failed to place updated executable: {e}"));
    }

    let _ = clear_staged(updates_dir);
    if relaunch {
        Command::new(&current_exe)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("Updated executable, but failed to relaunch: {e}"))?;
    }
    Ok(())
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn install_staged_payload(
    _staged: &StagedUpdate,
    _updates_dir: &Path,
    _relaunch: bool,
) -> Result<(), String> {
    Err(String::from("Unsupported platform for installation"))
}

fn cleanup_old_binary() {
    if let Ok(exe) = std::env::current_exe()
        && let (Some(parent), Some(file_name)) = (exe.parent(), exe.file_name())
    {
        let mut old_name = file_name.to_os_string();
        old_name.push(".old");
        let old_exe = parent.join(old_name);
        let _ = fs::remove_file(old_exe);
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn wget_bounded_into<W: std::io::Write>(
    url: &str,
    ua: &str,
    max_bytes: usize,
    sink: &mut W,
) -> Result<(), String> {
    let mut child = Command::new("wget")
        .args([
            "--https-only",
            "--max-redirect=5",
            "--timeout=15",
            "--quiet",
            "--user-agent",
            ua,
            "-O",
            "-",
        ])
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|we| format!("Neither curl nor wget available: {we}"))?;
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(String::from("wget stdout unavailable"));
    };
    let mut buf = [0u8; 32 * 1024];
    let mut total = 0usize;
    let mut reader = stdout.take((max_bytes as u64).saturating_add(1));
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("wget read error: {e}"))?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n);
        if total > max_bytes {
            let _ = child.kill();
            let _ = child.wait();
            return Err(String::from("Downloaded payload exceeds size limit"));
        }
        sink.write_all(&buf[..n])
            .map_err(|e| format!("Write error: {e}"))?;
    }
    let st = child.wait().map_err(|e| format!("wget wait error: {e}"))?;
    if !st.success() {
        return Err(format!("wget failed with {st}"));
    }
    Ok(())
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn http_get_bytes(url: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
    let curl_bin = if cfg!(target_os = "macos") {
        "/usr/bin/curl"
    } else {
        "curl"
    };
    let ua = format!("Vektor/{CURRENT_VERSION}");
    let out = match Command::new(curl_bin)
        .args([
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--max-redirs",
            "5",
            "--proto",
            "=https",
            "--tlsv1.2",
            "--connect-timeout",
            "10",
            "--max-time",
            "30",
            "--max-filesize",
            &max_bytes.to_string(),
            "--user-agent",
            &ua,
        ])
        .arg(url)
        .output()
    {
        Ok(o) => o,
        Err(e) if cfg!(target_os = "linux") && e.kind() == std::io::ErrorKind::NotFound => {
            let mut bytes = Vec::new();
            wget_bounded_into(url, &ua, max_bytes, &mut bytes)?;
            return Ok(bytes);
        }
        Err(e) => return Err(format!("Failed to execute curl: {e}")),
    };
    if !out.status.success() {
        let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if msg.is_empty() {
            format!("HTTP fetch failed ({})", out.status)
        } else {
            msg
        });
    }
    if out.stdout.len() > max_bytes {
        return Err(String::from("Manifest payload exceeds size limit"));
    }
    Ok(out.stdout)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn http_download_file(url: &str, dest: &Path, max_bytes: usize) -> Result<(), String> {
    use std::io::{BufWriter, Write};

    let curl_bin = if cfg!(target_os = "macos") {
        "/usr/bin/curl"
    } else {
        "curl"
    };
    let ua = format!("Vektor/{CURRENT_VERSION}");

    // `--max-filesize` is only enforced when the server declares
    // Content-Length, so probe the headers first: an oversized payload is
    // rejected before a single byte hits the disk. Probes that fail or omit
    // Content-Length (chunked responses) fall through to the download, which
    // still enforces the cap after the fact.
    let head = Command::new(curl_bin)
        .args([
            "--fail",
            "--silent",
            "--show-error",
            "--head",
            "--location",
            "--max-redirs",
            "5",
            "--proto",
            "=https",
            "--connect-timeout",
            "10",
            "--max-time",
            "30",
            "--user-agent",
            &ua,
        ])
        .arg(url)
        .output();
    if let Ok(out) = &head
        && out.status.success()
    {
        let headers = String::from_utf8_lossy(&out.stdout).to_ascii_lowercase();
        for line in headers.lines() {
            if let Some(val) = line.strip_prefix("content-length:")
                && let Ok(len) = val.trim().parse::<u64>()
            {
                if len > max_bytes as u64 {
                    return Err(String::from("Downloaded payload exceeds size limit"));
                }
                break;
            }
        }
    }

    let curl_attempt = Command::new(curl_bin)
        .args([
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--max-redirs",
            "5",
            "--proto",
            "=https",
            "--tlsv1.2",
            "--connect-timeout",
            "10",
            "--max-time",
            "180",
            "--max-filesize",
            &max_bytes.to_string(),
            "--user-agent",
            &ua,
            "--output",
        ])
        .arg(dest)
        .arg(url)
        .output();

    match curl_attempt {
        Ok(out) if out.status.success() => {
            let len = fs::metadata(dest).map(|m| m.len()).unwrap_or(u64::MAX);
            if len > max_bytes as u64 {
                let _ = fs::remove_file(dest);
                return Err(String::from("Downloaded payload exceeds size limit"));
            }
            Ok(())
        }
        Ok(out) => {
            let _ = fs::remove_file(dest);
            let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
            Err(if msg.is_empty() {
                format!("curl exited with {}", out.status)
            } else {
                msg
            })
        }
        Err(e) if cfg!(target_os = "linux") && e.kind() == std::io::ErrorKind::NotFound => {
            let file = File::create(dest).map_err(|fe| format!("Create error: {fe}"))?;
            let mut writer = BufWriter::new(file);
            let res = wget_bounded_into(url, &ua, max_bytes, &mut writer)
                .and_then(|()| writer.flush().map_err(|fe| format!("Flush error: {fe}")));
            if res.is_err() {
                let _ = fs::remove_file(dest);
            }
            res
        }
        Err(e) => Err(format!("Failed to execute curl: {e}")),
    }
}

#[cfg(target_os = "windows")]
fn http_get_bytes(url: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    winhttp_download_into(url, max_bytes, &mut out)?;
    Ok(out)
}

#[cfg(target_os = "windows")]
fn http_download_file(url: &str, dest: &Path, max_bytes: usize) -> Result<(), String> {
    use std::io::{BufWriter, Write};
    let file = File::create(dest).map_err(|e| format!("Failed to create temp file: {e}"))?;
    let mut writer = BufWriter::new(file);
    let res = winhttp_download_into(url, max_bytes, &mut writer)
        .and_then(|()| writer.flush().map_err(|e| format!("Flush error: {e}")));
    if res.is_err() {
        let _ = fs::remove_file(dest);
    }
    res
}

#[cfg(target_os = "windows")]
fn winhttp_download_into<W: std::io::Write>(
    url: &str,
    max_bytes: usize,
    sink: &mut W,
) -> Result<(), String> {
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};

    type Hinternet = *mut c_void;
    const WINHTTP_ACCESS_TYPE_DEFAULT_PROXY: u32 = 0;
    const WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY: u32 = 4;
    const WINHTTP_FLAG_SECURE: u32 = 0x0080_0000;
    const WINHTTP_QUERY_STATUS_CODE_NUM: u32 = 19 | 0x2000_0000;
    const WINHTTP_OPTION_REDIRECT_POLICY: u32 = 88;
    const WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP: u32 = 1;
    const WINHTTP_OPTION_SECURE_PROTOCOLS: u32 = 84;
    const WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2: u32 = 0x0000_0800;
    const WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3: u32 = 0x0000_2000;

    #[link(name = "winhttp")]
    unsafe extern "system" {
        fn WinHttpOpen(
            agent: *const u16,
            access_type: u32,
            proxy: *const u16,
            proxy_bypass: *const u16,
            flags: u32,
        ) -> Hinternet;
        fn WinHttpSetTimeouts(
            internet: Hinternet,
            resolve: i32,
            connect: i32,
            send: i32,
            receive: i32,
        ) -> i32;
        fn WinHttpSetOption(
            internet: Hinternet,
            option: u32,
            buffer: *const c_void,
            buffer_len: u32,
        ) -> i32;
        fn WinHttpConnect(
            session: Hinternet,
            server_name: *const u16,
            server_port: u16,
            reserved: u32,
        ) -> Hinternet;
        fn WinHttpOpenRequest(
            connect: Hinternet,
            verb: *const u16,
            object_name: *const u16,
            version: *const u16,
            referrer: *const u16,
            accept_types: *const *const u16,
            flags: u32,
        ) -> Hinternet;
        fn WinHttpSendRequest(
            request: Hinternet,
            headers: *const u16,
            headers_len: u32,
            optional: *mut c_void,
            optional_len: u32,
            total_len: u32,
            context: usize,
        ) -> i32;
        fn WinHttpReceiveResponse(request: Hinternet, reserved: *mut c_void) -> i32;
        fn WinHttpQueryHeaders(
            request: Hinternet,
            info_level: u32,
            name: *const u16,
            buffer: *mut c_void,
            buffer_len: *mut u32,
            index: *mut u32,
        ) -> i32;
        fn WinHttpReadData(
            request: Hinternet,
            buffer: *mut c_void,
            bytes_to_read: u32,
            bytes_read: *mut u32,
        ) -> i32;
        fn WinHttpCloseHandle(internet: Hinternet) -> i32;
    }

    struct HttpGuard(Hinternet);
    impl Drop for HttpGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    WinHttpCloseHandle(self.0);
                }
            }
        }
    }

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    let (host, port, path) = split_https_url(url)?;
    let ua_w = to_wide(&format!("Vektor/{CURRENT_VERSION}"));
    let host_w = to_wide(host);
    let verb_w = to_wide("GET");
    let path_w = to_wide(path);

    let session_raw = unsafe {
        let h = WinHttpOpen(
            ua_w.as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            null(),
            null(),
            0,
        );
        if h.is_null() {
            WinHttpOpen(
                ua_w.as_ptr(),
                WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
                null(),
                null(),
                0,
            )
        } else {
            h
        }
    };
    if session_raw.is_null() {
        return Err(String::from("WinHttpOpen failed"));
    }
    let session = HttpGuard(session_raw);
    unsafe {
        WinHttpSetTimeouts(session.0, 10_000, 10_000, 30_000, 120_000);
        let tls12_13 = WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2 | WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3;
        if WinHttpSetOption(
            session.0,
            WINHTTP_OPTION_SECURE_PROTOCOLS,
            (&raw const tls12_13).cast(),
            std::mem::size_of::<u32>() as u32,
        ) == 0
        {
            let tls12 = WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2;
            let _ = WinHttpSetOption(
                session.0,
                WINHTTP_OPTION_SECURE_PROTOCOLS,
                (&raw const tls12).cast(),
                std::mem::size_of::<u32>() as u32,
            );
        }
        let redir_policy = WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP;
        let _ = WinHttpSetOption(
            session.0,
            WINHTTP_OPTION_REDIRECT_POLICY,
            (&raw const redir_policy).cast(),
            std::mem::size_of::<u32>() as u32,
        );
    }

    let connect_raw = unsafe { WinHttpConnect(session.0, host_w.as_ptr(), port, 0) };
    if connect_raw.is_null() {
        return Err(String::from("WinHttpConnect failed"));
    }
    let connect = HttpGuard(connect_raw);

    let request_raw = unsafe {
        WinHttpOpenRequest(
            connect.0,
            verb_w.as_ptr(),
            path_w.as_ptr(),
            null(),
            null(),
            null(),
            WINHTTP_FLAG_SECURE,
        )
    };
    if request_raw.is_null() {
        return Err(String::from("WinHttpOpenRequest failed"));
    }
    let request = HttpGuard(request_raw);

    let sent = unsafe { WinHttpSendRequest(request.0, null(), 0, null_mut(), 0, 0, 0) };
    if sent == 0 {
        return Err(String::from("WinHttpSendRequest failed"));
    }
    let recv = unsafe { WinHttpReceiveResponse(request.0, null_mut()) };
    if recv == 0 {
        return Err(String::from("WinHttpReceiveResponse failed"));
    }

    let mut status_code: u32 = 0;
    let mut status_len: u32 = std::mem::size_of::<u32>() as u32;
    let queried = unsafe {
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE_NUM,
            null(),
            (&raw mut status_code).cast(),
            &raw mut status_len,
            null_mut(),
        )
    };
    if queried == 0 || !(200..300).contains(&status_code) {
        return Err(format!("HTTP error status {status_code}"));
    }

    let mut buf = [0u8; 32 * 1024];
    let mut total: usize = 0;
    loop {
        let mut read_bytes: u32 = 0;
        let ok = unsafe {
            WinHttpReadData(
                request.0,
                buf.as_mut_ptr().cast(),
                buf.len() as u32,
                &raw mut read_bytes,
            )
        };
        if ok == 0 {
            return Err(String::from("WinHttpReadData failed"));
        }
        if read_bytes == 0 {
            break;
        }
        let n = read_bytes as usize;
        total = total.saturating_add(n);
        if total > max_bytes {
            return Err(String::from("Downloaded payload exceeds size limit"));
        }
        sink.write_all(&buf[..n])
            .map_err(|e| format!("Write error: {e}"))?;
    }
    Ok(())
}

#[cfg(any(target_os = "windows", test))]
fn split_https_url(url: &str) -> Result<(&str, u16, &str), String> {
    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| String::from("Only HTTPS URLs are supported"))?;
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if authority.is_empty()
        || authority.contains('@')
        || authority.chars().any(char::is_whitespace)
    {
        return Err(String::from("Invalid URL host"));
    }
    if let Some((host, port_str)) = authority.rsplit_once(':')
        && !host.is_empty()
    {
        let port = port_str
            .parse::<u16>()
            .map_err(|_| String::from("Invalid port in URL"))?;
        return Ok((host, port, path));
    }
    Ok((authority, 443, path))
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn extract_tar_gz_entry(
    archive_path: &Path,
    target_filename: &str,
    dest: &Path,
    max_entry_bytes: usize,
) -> Result<(), String> {
    use flate2::read::GzDecoder;
    use std::io::{BufReader, BufWriter, Write};

    let file = File::open(archive_path).map_err(|e| format!("Failed to open archive: {e}"))?;
    let mut gz = GzDecoder::new(BufReader::new(file));
    let mut header = [0u8; 512];
    let mut override_name: Option<String> = None;

    loop {
        if !read_exact_or_eof(&mut gz, &mut header)? {
            break;
        }
        if header.iter().all(|&b| b == 0) {
            break;
        }
        let size_u64 = parse_tar_octal(&header[124..136])?;
        let size = usize::try_from(size_u64)
            .map_err(|_| String::from("Tar entry size overflows usize"))?;
        let typeflag = header[156];

        if typeflag == b'L' {
            if size > 64 * 1024 {
                return Err(String::from("Tar long name exceeds limit"));
            }
            let mut buf = vec![0u8; size];
            gz.read_exact(&mut buf)
                .map_err(|e| format!("Corrupt tar long name: {e}"))?;
            skip_tar_padding(&mut gz, size)?;
            override_name = Some(
                String::from_utf8_lossy(&buf)
                    .trim_end_matches('\0')
                    .to_string(),
            );
            continue;
        }

        let name = if let Some(long) = override_name.take() {
            long
        } else {
            let base = cstr_utf8(&header[0..100]);
            let prefix = cstr_utf8(&header[345..500]);
            if prefix.is_empty() {
                base
            } else {
                format!("{prefix}/{base}")
            }
        };

        let is_regular = typeflag == 0 || typeflag == b'0';
        let normalized = name
            .strip_prefix("./")
            .unwrap_or(&name)
            .trim_start_matches('/');
        if is_regular && normalized == target_filename && !name.contains("..") && !name.contains('\0') {
            if size > max_entry_bytes {
                return Err(String::from("Update binary exceeds size limit"));
            }
            if fs::symlink_metadata(dest).is_ok_and(|m| m.file_type().is_symlink()) {
                return Err(String::from("Refusing to write update binary through symlink"));
            }
            let mut out =
                BufWriter::new(File::create(dest).map_err(|e| format!("Create dest error: {e}"))?);
            let mut limited = (&mut gz).take(size as u64);
            std::io::copy(&mut limited, &mut out)
                .map_err(|e| format!("Failed extracting binary: {e}"))?;
            out.flush().map_err(|e| format!("Flush error: {e}"))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(dest, fs::Permissions::from_mode(0o755))
                    .map_err(|e| format!("Chmod error: {e}"))?;
            }
            return Ok(());
        }

        std::io::copy(&mut (&mut gz).take(size as u64), &mut std::io::sink())
            .map_err(|e| format!("Tar skip error: {e}"))?;
        skip_tar_padding(&mut gz, size)?;
    }

    Err(format!("'{target_filename}' not found in tar.gz archive"))
}

#[cfg(any(target_os = "linux", test))]
fn read_exact_or_eof<R: Read>(r: &mut R, buf: &mut [u8]) -> Result<bool, String> {
    let mut filled = 0;
    while filled < buf.len() {
        let n = r
            .read(&mut buf[filled..])
            .map_err(|e| format!("Archive read error: {e}"))?;
        if n == 0 {
            if filled == 0 {
                return Ok(false);
            }
            return Err(String::from("Unexpected EOF inside tar archive"));
        }
        filled += n;
    }
    Ok(true)
}

#[cfg(any(target_os = "linux", test))]
fn skip_tar_padding<R: Read>(r: &mut R, size: usize) -> Result<(), String> {
    let rem = size % 512;
    if rem != 0 {
        let pad = 512 - rem;
        let mut sink = [0u8; 512];
        r.read_exact(&mut sink[..pad])
            .map_err(|e| format!("Tar padding read error: {e}"))?;
    }
    Ok(())
}

#[cfg(any(target_os = "linux", test))]
fn parse_tar_octal(bytes: &[u8]) -> Result<u64, String> {
    let text = cstr_utf8(bytes);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(0);
    }
    u64::from_str_radix(trimmed, 8).map_err(|_| String::from("Invalid tar octal size"))
}

#[cfg(any(target_os = "linux", test))]
fn cstr_utf8(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn extract_zip_entry(
    archive_path: &Path,
    target_filename: &str,
    dest: &Path,
    max_entry_bytes: usize,
) -> Result<(), String> {
    use flate2::read::DeflateDecoder;
    use std::io::{BufWriter, Seek, SeekFrom, Write};

    let mut file = File::open(archive_path).map_err(|e| format!("Failed to open zip: {e}"))?;
    let file_len = file
        .metadata()
        .map_err(|e| format!("Zip metadata error: {e}"))?
        .len();
    let tail_len = file_len.min(65_557) as usize;
    file.seek(SeekFrom::Start(file_len - tail_len as u64))
        .map_err(|e| format!("Zip seek error: {e}"))?;
    let mut tail = vec![0u8; tail_len];
    file.read_exact(&mut tail)
        .map_err(|e| format!("Zip tail read error: {e}"))?;

    let eocd_rel = tail
        .windows(4)
        .rposition(|w| w == [0x50, 0x4b, 0x05, 0x06])
        .ok_or_else(|| String::from("Missing zip EOCD signature"))?;
    if eocd_rel + 22 > tail.len() {
        return Err(String::from("Truncated zip EOCD"));
    }
    let eocd = &tail[eocd_rel..];
    let total_entries = u16::from_le_bytes([eocd[10], eocd[11]]) as usize;
    let cd_size = u32::from_le_bytes([eocd[12], eocd[13], eocd[14], eocd[15]]) as u64;
    let cd_offset = u32::from_le_bytes([eocd[16], eocd[17], eocd[18], eocd[19]]) as u64;
    if cd_offset.saturating_add(cd_size) > file_len || cd_size > 16 * 1024 * 1024 {
        return Err(String::from("Invalid zip central directory bounds"));
    }

    file.seek(SeekFrom::Start(cd_offset))
        .map_err(|e| format!("Zip CD seek error: {e}"))?;
    let mut cd = vec![0u8; cd_size as usize];
    file.read_exact(&mut cd)
        .map_err(|e| format!("Zip CD read error: {e}"))?;

    let mut pos = 0usize;
    for _ in 0..total_entries {
        if pos + 46 > cd.len() || cd[pos..pos + 4] != [0x50, 0x4b, 0x01, 0x02] {
            return Err(String::from("Corrupt zip central directory header"));
        }
        let method = u16::from_le_bytes([cd[pos + 10], cd[pos + 11]]);
        let crc_expected =
            u32::from_le_bytes([cd[pos + 16], cd[pos + 17], cd[pos + 18], cd[pos + 19]]);
        let comp_size =
            u32::from_le_bytes([cd[pos + 20], cd[pos + 21], cd[pos + 22], cd[pos + 23]]) as usize;
        let uncomp_size =
            u32::from_le_bytes([cd[pos + 24], cd[pos + 25], cd[pos + 26], cd[pos + 27]]) as usize;
        let name_len = u16::from_le_bytes([cd[pos + 28], cd[pos + 29]]) as usize;
        let extra_len = u16::from_le_bytes([cd[pos + 30], cd[pos + 31]]) as usize;
        let comment_len = u16::from_le_bytes([cd[pos + 32], cd[pos + 33]]) as usize;
        let local_offset =
            u32::from_le_bytes([cd[pos + 42], cd[pos + 43], cd[pos + 44], cd[pos + 45]]) as u64;

        let name_end = pos + 46 + name_len;
        let next_pos = name_end + extra_len + comment_len;
        if next_pos > cd.len() {
            return Err(String::from("Truncated zip central directory entry"));
        }
        let name = String::from_utf8_lossy(&cd[pos + 46..name_end]);
        let norm = name.replace('\\', "/");
        let base_match = norm == target_filename
            || norm
                .rsplit('/')
                .next()
                .is_some_and(|b| b == target_filename && !norm.contains(".."));

        if base_match && !norm.ends_with('/') {
            if uncomp_size > max_entry_bytes || comp_size > max_entry_bytes {
                return Err(String::from("Zip entry exceeds size limit"));
            }
            file.seek(SeekFrom::Start(local_offset))
                .map_err(|e| format!("Zip local header seek error: {e}"))?;
            let mut lh = [0u8; 30];
            file.read_exact(&mut lh)
                .map_err(|e| format!("Zip local header read error: {e}"))?;
            if lh[0..4] != [0x50, 0x4b, 0x03, 0x04] {
                return Err(String::from("Invalid zip local file header"));
            }
            let lh_name_len = u16::from_le_bytes([lh[26], lh[27]]) as u64;
            let lh_extra_len = u16::from_le_bytes([lh[28], lh[29]]) as u64;
            let data_offset = local_offset
                .checked_add(30)
                .and_then(|v| v.checked_add(lh_name_len))
                .and_then(|v| v.checked_add(lh_extra_len))
                .ok_or_else(|| String::from("Zip offset overflow"))?;
            if data_offset.saturating_add(comp_size as u64) > file_len {
                return Err(String::from("Zip entry extends past EOF"));
            }
            file.seek(SeekFrom::Start(data_offset))
                .map_err(|e| format!("Zip data seek error: {e}"))?;

            if fs::symlink_metadata(dest).is_ok_and(|m| m.file_type().is_symlink()) {
                return Err(String::from("Refusing to write update binary through symlink"));
            }
            let mut out =
                BufWriter::new(File::create(dest).map_err(|e| format!("Create dest error: {e}"))?);
            let mut crc = Crc32::new();
            let written = match method {
                0 => {
                    let mut limited = (&mut file).take(comp_size as u64);
                    copy_with_crc(&mut limited, &mut out, &mut crc, max_entry_bytes)?
                }
                8 => {
                    let limited = (&mut file).take(comp_size as u64);
                    let mut decoder = DeflateDecoder::new(limited);
                    copy_with_crc(&mut decoder, &mut out, &mut crc, max_entry_bytes)?
                }
                other => return Err(format!("Unsupported zip compression method {other}")),
            };

            out.flush().map_err(|e| format!("Flush error: {e}"))?;
            if written != uncomp_size || crc.finish() != crc_expected {
                let _ = fs::remove_file(dest);
                return Err(String::from("Zip entry integrity check failed"));
            }
            return Ok(());
        }

        pos = next_pos;
    }

    Err(format!("'{target_filename}' not found in zip archive"))
}

#[cfg(any(target_os = "windows", test))]
fn copy_with_crc<R: Read, W: std::io::Write>(
    reader: &mut R,
    writer: &mut W,
    crc: &mut Crc32,
    max_bytes: usize,
) -> Result<usize, String> {
    let mut buf = [0u8; 32 * 1024];
    let mut total = 0usize;
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("Zip read error: {e}"))?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n);
        if total > max_bytes {
            return Err(String::from("Zip decompressed stream exceeds size limit"));
        }
        crc.update(&buf[..n]);
        writer
            .write_all(&buf[..n])
            .map_err(|e| format!("Zip write error: {e}"))?;
    }
    Ok(total)
}

#[cfg(any(target_os = "windows", test))]
struct Crc32 {
    state: u32,
}

#[cfg(any(target_os = "windows", test))]
impl Crc32 {
    fn new() -> Self {
        Self { state: 0xffff_ffff }
    }

    fn update(&mut self, data: &[u8]) {
        for &b in data {
            self.state ^= u32::from(b);
            for _ in 0..8 {
                let mask = (self.state & 1).wrapping_neg();
                self.state = (self.state >> 1) ^ (0xedb8_8320 & mask);
            }
        }
    }

    fn finish(self) -> u32 {
        !self.state
    }
}

pub fn sha256_file_hex(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|e| format!("Failed opening file for hash: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("Failed reading file for hash: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finish_hex())
}

pub fn sha256_bytes_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hasher.finish_hex()
}

/// Computes a deterministic SHA-256 over a staged payload. For a single
/// file it is the plain file hash; for an app bundle it covers the sorted
/// relative paths, entry types, symlink targets and file contents, so any
/// post-staging swap of bundle internals changes the digest.
fn payload_digest(payload: &Path, is_app_bundle: bool) -> Result<String, String> {
    if !is_app_bundle {
        return sha256_file_hex(payload);
    }
    let mut records: Vec<String> = Vec::new();
    let mut stack: Vec<(PathBuf, String)> = vec![(payload.to_path_buf(), String::new())];
    while let Some((dir, rel_prefix)) = stack.pop() {
        let rd =
            fs::read_dir(&dir).map_err(|e| format!("Failed reading payload dir for hash: {e}"))?;
        let mut entries: Vec<_> = rd.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            let name = entry.file_name().to_string_lossy().into_owned();
            let rel = if rel_prefix.is_empty() {
                name.clone()
            } else {
                format!("{rel_prefix}/{name}")
            };
            let path = entry.path();
            if ft.is_symlink() {
                let target = fs::read_link(&path)
                    .map_err(|e| format!("Failed reading symlink for hash: {e}"))?;
                records.push(format!("l\0{rel}\0{}\0", target.to_string_lossy()));
            } else if ft.is_dir() {
                records.push(format!("d\0{rel}\0"));
                stack.push((path, rel));
            } else if ft.is_file() {
                let mut file = File::open(&path)
                    .map_err(|e| format!("Failed opening payload file for hash: {e}"))?;
                let mut file_hasher = Sha256::new();
                let mut buf = [0u8; 64 * 1024];
                loop {
                    let n = file
                        .read(&mut buf)
                        .map_err(|e| format!("Failed reading payload file for hash: {e}"))?;
                    if n == 0 {
                        break;
                    }
                    file_hasher.update(&buf[..n]);
                }
                records.push(format!("h\0{rel}\0{}\0", file_hasher.finish_hex()));
            }
        }
    }
    // Sorting the flattened records makes the digest independent of the
    // traversal order.
    records.sort();
    let mut hasher = Sha256::new();
    for r in &records {
        hasher.update(r.as_bytes());
    }
    Ok(hasher.finish_hex())
}

/// Re-verifies the staged payload digest before installation so a payload
/// swapped after staging is never installed.
fn verify_staged_payload_integrity(staged: &StagedUpdate) -> Result<(), String> {
    if let Some(expected) = staged.payload_sha256.as_deref() {
        let actual = payload_digest(&staged.payload_path, staged.is_app_bundle)?;
        if !actual.eq_ignore_ascii_case(expected) {
            return Err(String::from(
                "Staged update payload failed integrity re-verification",
            ));
        }
    }
    Ok(())
}

struct Sha256 {
    state: [u32; 8],
    block: [u8; 64],
    block_len: usize,
    total_len: u64,
}

impl Sha256 {
    const INIT: [u32; 8] = [
        0x6a09_e667,
        0xbb67_ae85,
        0x3c6e_f372,
        0xa54f_f53a,
        0x510e_527f,
        0x9b05_688c,
        0x1f83_d9ab,
        0x5be0_cd19,
    ];

    #[rustfmt::skip]
    const K: [u32; 64] = [
        0x428a_2f98, 0x7137_4491, 0xb5c0_fbcf, 0xe9b5_dba5,
        0x3956_c25b, 0x59f1_11f1, 0x923f_82a4, 0xab1c_5ed5,
        0xd807_aa98, 0x1283_5b01, 0x2431_85be, 0x550c_7dc3,
        0x72be_5d74, 0x80de_b1fe, 0x9bdc_06a7, 0xc19b_f174,
        0xe49b_69c1, 0xefbe_4786, 0x0fc1_9dc6, 0x240c_a1cc,
        0x2de9_2c6f, 0x4a74_84aa, 0x5cb0_a9dc, 0x76f9_88da,
        0x983e_5152, 0xa831_c66d, 0xb003_27c8, 0xbf59_7fc7,
        0xc6e0_0bf3, 0xd5a7_9147, 0x06ca_6351, 0x1429_2967,
        0x27b7_0a85, 0x2e1b_2138, 0x4d2c_6dfc, 0x5338_0d13,
        0x650a_7354, 0x766a_0abb, 0x81c2_c92e, 0x9272_2c85,
        0xa2bf_e8a1, 0xa81a_664b, 0xc24b_8b70, 0xc76c_51a3,
        0xd192_e819, 0xd699_0624, 0xf40e_3585, 0x106a_a070,
        0x19a4_c116, 0x1e37_6c08, 0x2748_774c, 0x34b0_bcb5,
        0x391c_0cb3, 0x4ed8_aa4a, 0x5b9c_ca4f, 0x682e_6ff3,
        0x748f_82ee, 0x78a5_636f, 0x84c8_7814, 0x8cc7_0208,
        0x90be_fffa, 0xa450_6ceb, 0xbef9_a3f7, 0xc671_78f2,
    ];

    fn new() -> Self {
        Self {
            state: Self::INIT,
            block: [0u8; 64],
            block_len: 0,
            total_len: 0,
        }
    }

    fn update(&mut self, data: &[u8]) {
        self.total_len = self.total_len.wrapping_add(data.len() as u64);
        let mut idx = 0;
        if self.block_len > 0 {
            let take = (64 - self.block_len).min(data.len());
            self.block[self.block_len..self.block_len + take].copy_from_slice(&data[..take]);
            self.block_len += take;
            idx += take;
            if self.block_len == 64 {
                let block = self.block;
                self.compress(&block);
                self.block_len = 0;
            }
        }
        while idx + 64 <= data.len() {
            let block: [u8; 64] = data[idx..idx + 64].try_into().unwrap_or([0; 64]);
            self.compress(&block);
            idx += 64;
        }
        if idx < data.len() {
            let rem = data.len() - idx;
            self.block[..rem].copy_from_slice(&data[idx..]);
            self.block_len = rem;
        }
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for (i, chunk) in block.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*chunk);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for (&k, &wi) in Self::K.iter().zip(w.iter()) {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(k)
                .wrapping_add(wi);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
        self.state[4] = self.state[4].wrapping_add(e);
        self.state[5] = self.state[5].wrapping_add(f);
        self.state[6] = self.state[6].wrapping_add(g);
        self.state[7] = self.state[7].wrapping_add(h);
    }

    fn finish_hex(mut self) -> String {
        let bit_len = self.total_len.wrapping_mul(8);
        self.update(&[0x80]);
        while self.block_len != 56 {
            self.update(&[0x00]);
        }
        self.update(&bit_len.to_be_bytes());
        let mut hex = String::with_capacity(64);
        for word in self.state {
            use std::fmt::Write as _;
            let _ = write!(hex, "{word:08x}");
        }
        hex
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::{DeflateEncoder, GzEncoder};
    use std::io::Write as _;

    #[test]
    fn sha256_matches_nist_vectors() {
        assert_eq!(
            sha256_bytes_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_bytes_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_bytes_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn semver_comparison_and_url_validation_work() {
        assert!(is_newer_version("0.2.3", "0.2.4"));
        assert!(is_newer_version("0.2.4", "0.2.5-1"));
        assert!(is_newer_version("0.2.5", "0.2.5-1"));
        assert!(is_newer_version("0.2.5-1", "0.2.5-2"));
        assert!(is_newer_version("0.2.5-1", "0.2.6"));
        assert!(is_newer_version("0.2.9", "0.10.0"));
        assert!(!is_newer_version("0.2.5-1", "0.2.5"));
        assert!(!is_newer_version("0.2.5-1", "0.2.5-1"));
        assert!(!is_newer_version("0.2.5", "0.2.6-alpha"));
        assert!(!is_newer_version("0.2.4", "0.2.4"));
        assert!(!is_newer_version("0.2.4", "0.2.3"));
        assert!(!is_newer_version("0.2.4", "invalid"));

        assert_eq!(
            split_https_url("https://github.com/Quorx0028/vektor/releases/latest/download/manifest.json"),
            Ok((
                "github.com",
                443,
                "/Quorx0028/vektor/releases/latest/download/manifest.json"
            ))
        );
        assert!(split_https_url("http://github.com/test").is_err());

        let valid = UpdateTarget {
            url: String::from(
                "https://github.com/Quorx0028/vektor/releases/download/v0.2.5-1/vektor-v0.2.5-1-macos-arm64.zip",
            ),
            sha256: "a".repeat(64),
            size: 1024,
        };
        assert!(validate_target(&valid).is_ok());

        let evil = UpdateTarget {
            url: String::from("https://evil.example/vektor.zip"),
            sha256: "a".repeat(64),
            size: 1024,
        };
        assert!(validate_target(&evil).is_err());

        let query_bypass = UpdateTarget {
            url: String::from(
                "https://github.com/Quorx0028/vektor/releases/download/v0.2.4/../evil.zip",
            ),
            sha256: "a".repeat(64),
            size: 1024,
        };
        assert!(validate_target(&query_bypass).is_err());
    }

    #[test]
    fn tar_gz_extractor_pulls_target_binary_safely() {
        let dir = std::env::temp_dir().join(format!("vektor_tar_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let tgz = dir.join("release.tar.gz");
        let out = dir.join("vektor");

        let payload = b"ELF_DEMO_BINARY_DATA_123456";
        {
            let mut gz = GzEncoder::new(File::create(&tgz).unwrap(), Compression::default());
            let mut hdr = [0u8; 512];
            let name = b"./vektor";
            hdr[..name.len()].copy_from_slice(name);
            let mode = b"0000755\0";
            hdr[100..108].copy_from_slice(mode);
            let size_str = format!("{:011o}\0", payload.len());
            hdr[124..136].copy_from_slice(size_str.as_bytes());
            hdr[156] = b'0';
            hdr[257..263].copy_from_slice(b"ustar\0");
            let sum: u32 = hdr
                .iter()
                .enumerate()
                .map(|(i, &b)| if (148..156).contains(&i) { 32 } else { u32::from(b) })
                .sum();
            let cksum = format!("{sum:06o}\0 ");
            hdr[148..156].copy_from_slice(cksum.as_bytes());

            gz.write_all(&hdr).unwrap();
            gz.write_all(payload).unwrap();
            let pad = 512 - (payload.len() % 512);
            gz.write_all(&vec![0u8; pad]).unwrap();
            gz.write_all(&[0u8; 1024]).unwrap();
            gz.finish().unwrap();
        }

        extract_tar_gz_entry(&tgz, "vektor", &out, 1024 * 1024).unwrap();
        assert_eq!(fs::read(&out).unwrap(), payload);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn zip_extractor_pulls_deflated_windows_exe_and_checks_crc() {
        let dir = std::env::temp_dir().join(format!("vektor_zip_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let zip_path = dir.join("win.zip");
        let out_path = dir.join("vektor.exe");

        let raw = b"MZ_WINDOWS_BINARY_TEST_PAYLOAD_REPEAT_REPEAT_REPEAT";
        let mut crc = Crc32::new();
        crc.update(raw);
        let crc_val = crc.finish();

        let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(raw).unwrap();
        let compressed = encoder.finish().unwrap();

        let name = b"vektor.exe";
        let mut buf = Vec::new();
        // Local file header
        buf.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04]);
        buf.extend_from_slice(&20u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&8u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&crc_val.to_le_bytes());
        buf.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
        buf.extend_from_slice(&(raw.len() as u32).to_le_bytes());
        buf.extend_from_slice(&(name.len() as u16).to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(name);
        buf.extend_from_slice(&compressed);

        let cd_offset = buf.len() as u32;
        buf.extend_from_slice(&[0x50, 0x4b, 0x01, 0x02]);
        buf.extend_from_slice(&20u16.to_le_bytes());
        buf.extend_from_slice(&20u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&8u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&crc_val.to_le_bytes());
        buf.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
        buf.extend_from_slice(&(raw.len() as u32).to_le_bytes());
        buf.extend_from_slice(&(name.len() as u16).to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(name);

        let cd_size = (buf.len() as u32) - cd_offset;
        buf.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06]);
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes());
        buf.extend_from_slice(&cd_size.to_le_bytes());
        buf.extend_from_slice(&cd_offset.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());

        let bs_bypass = UpdateTarget {
            url: String::from(
                "https://github.com/Quorx0028/vektor/releases/download/v0.2.4/v%5c..%5cevil.zip",
            ),
            sha256: "a".repeat(64),
            size: 100,
        };
        assert!(validate_target(&bs_bypass).is_err());

        fs::write(&zip_path, &buf).unwrap();
        extract_zip_entry(&zip_path, "vektor.exe", &out_path, 1024 * 1024).unwrap();
        assert_eq!(fs::read(&out_path).unwrap(), raw);
        let _ = fs::remove_dir_all(&dir);
    }

    struct TempDirGuard(PathBuf);
    impl TempDirGuard {
        fn new(tag: &str) -> Self {
            static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
            let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let p = std::env::temp_dir().join(format!("vektor_upd_{tag}_{}_{n}", std::process::id()));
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
    fn validate_target_blocks_all_bypass_tricks() {
        let base_url = "https://github.com/Quorx0028/vektor/releases/download/v0.2.6/app.zip";
        let bad_cases = [
            ("http://github.com/Quorx0028/vektor/releases/download/v0.2.6/app.zip", "a".repeat(64), 100),
            ("https://github.com/Quorx0028/vektor/releases/download/v0.2.6/app.zip?x=1", "a".repeat(64), 100),
            ("https://github.com/Quorx0028/vektor/releases/download/v0.2.6/app.zip#frag", "a".repeat(64), 100),
            ("https://github.com/Quorx0028/vektor/releases/download/v0.2.6/a%2e%2e/app.zip", "a".repeat(64), 100),
            ("https://github.com/Quorx0028/vektor/releases/download/v0.2.6/a%2fb.zip", "a".repeat(64), 100),
            ("https://github.com/Quorx0028/vektor/releases/download/v0.2.6/app.zip\n", "a".repeat(64), 100),
            (base_url, "z".repeat(64), 100),
            (base_url, "a".repeat(63), 100),
            (base_url, "a".repeat(64), (MAX_ARCHIVE_BYTES as u64) + 1),
        ];
        for (url, sha256, size) in bad_cases {
            let t = UpdateTarget {
                url: url.to_string(),
                sha256,
                size,
            };
            assert!(validate_target(&t).is_err(), "Should reject {url}");
        }
    }

    #[test]
    fn semver_rejects_downgrades_and_invalid_strings() {
        assert!(!is_newer_version("0.2.6", "0.2.6"));
        assert!(!is_newer_version("0.2.6", "0.2.5"));
        assert!(!is_newer_version("0.2.6", "0.2.6-rc1"));
        assert!(!is_newer_version("0.2.9-dev", "0.2.8"));
        assert!(is_newer_version("0.2.9-dev", "0.2.9"));
        assert!(!is_newer_version("0.2.9-dev", "0.2.9-dev"));
        assert!(!is_newer_version("0.2.6", "not-a-version"));
        assert!(!is_newer_version("0.2.6", "0.2"));
        assert!(is_newer_version("0.2.6", "v0.2.10"));
        assert!(is_newer_version("0.2.6", "0.2.6-1"));
        assert!(is_newer_version("0.2.6-1", "0.2.6-2"));

        // Dev / pre-release channel comparisons
        assert!(!is_newer_for_channel("0.2.8", "0.2.9-dev", false));
        assert!(is_newer_for_channel("0.2.8", "0.2.9-dev", true));
        assert!(is_newer_for_channel("0.2.9-dev", "0.2.9-dev2", true));
        assert!(is_newer_for_channel("0.2.9-dev", "0.2.9", true));
        assert!(!is_newer_for_channel("0.2.9", "0.2.9-dev", true));

        let api_sample = br#"[
          {
            "tag_name": "v0.2.9-dev",
            "draft": false,
            "prerelease": true,
            "assets": [
              {"name": "manifest.json", "browser_download_url": "https://github.com/Quorx0028/vektor/releases/download/v0.2.9-dev/manifest.json"}
            ]
          },
          {
            "tag_name": "v0.2.8",
            "draft": false,
            "prerelease": false,
            "assets": [
              {"name": "manifest.json", "browser_download_url": "https://github.com/Quorx0028/vektor/releases/download/v0.2.8/manifest.json"}
            ]
          }
        ]"#;
        assert_eq!(
            select_best_manifest_url_from_releases(api_sample, "0.2.7", false).as_deref(),
            Some("https://github.com/Quorx0028/vektor/releases/download/v0.2.8/manifest.json")
        );
        assert_eq!(
            select_best_manifest_url_from_releases(api_sample, "0.2.8", false),
            None
        );
        assert_eq!(
            select_best_manifest_url_from_releases(api_sample, "0.2.8", true).as_deref(),
            Some("https://github.com/Quorx0028/vektor/releases/download/v0.2.9-dev/manifest.json")
        );
    }

    #[test]
    fn tar_gz_updater_rejects_traversal_symlinks_and_oversize() {
        use flate2::Compression;
        use flate2::write::GzEncoder;

        let dir = TempDirGuard::new("tgz_sec");
        let tgz = dir.path().join("evil.tar.gz");
        {
            let mut gz = GzEncoder::new(File::create(&tgz).unwrap(), Compression::default());
            // Write a symlink entry named vektor (typeflag '2') followed by traversal regular file
            let mut sym = [0u8; 512];
            sym[..6].copy_from_slice(b"vektor");
            sym[124..136].copy_from_slice(b"00000000000\0");
            sym[156] = b'2';
            gz.write_all(&sym).unwrap();
            let mut trav = [0u8; 512];
            trav[..9].copy_from_slice(b"../vektor");
            trav[124..136].copy_from_slice(b"00000000002\0");
            trav[156] = b'0';
            gz.write_all(&trav).unwrap();
            gz.write_all(b"hi").unwrap();
            gz.write_all(&[0u8; 510]).unwrap();
            gz.write_all(&[0u8; 1024]).unwrap();
            gz.finish().unwrap();
        }
        let out = dir.path().join("vektor_out");
        assert!(extract_tar_gz_entry(&tgz, "vektor", &out, 1024 * 1024).is_err());
        assert!(!out.exists());

        #[cfg(unix)]
        {
            let ok_tgz = dir.path().join("ok.tar.gz");
            let mut gz = GzEncoder::new(File::create(&ok_tgz).unwrap(), Compression::default());
            let mut hdr = [0u8; 512];
            hdr[..6].copy_from_slice(b"vektor");
            hdr[124..136].copy_from_slice(b"00000000002\0");
            hdr[156] = b'0';
            gz.write_all(&hdr).unwrap();
            gz.write_all(b"ok").unwrap();
            gz.write_all(&[0u8; 510]).unwrap();
            gz.write_all(&[0u8; 1024]).unwrap();
            gz.finish().unwrap();

            let real_victim = dir.path().join("victim");
            let sym_dest = dir.path().join("out_sym");
            std::os::unix::fs::symlink(&real_victim, &sym_dest).unwrap();
            assert!(extract_tar_gz_entry(&ok_tgz, "vektor", &sym_dest, 1024).is_err());
            assert!(!real_victim.exists());
        }
    }

    #[test]
    fn tar_gz_updater_rejects_oversized_binary_and_nul_name() {
        use flate2::Compression;
        use flate2::write::GzEncoder;

        let dir = TempDirGuard::new("tgz_cap");
        let tgz = dir.path().join("big.tar.gz");
        {
            let mut gz = GzEncoder::new(File::create(&tgz).unwrap(), Compression::default());
            let mut hdr = [0u8; 512];
            hdr[..6].copy_from_slice(b"vektor");
            hdr[124..136].copy_from_slice(b"00000020000\0"); // 8192 bytes octal
            hdr[156] = b'0';
            gz.write_all(&hdr).unwrap();
            gz.write_all(&vec![0u8; 8192]).unwrap();
            gz.write_all(&[0u8; 1024]).unwrap();
            gz.finish().unwrap();
        }
        assert!(extract_tar_gz_entry(&tgz, "vektor", &dir.path().join("out"), 1024).is_err());
    }

    #[test]
    fn zip_updater_rejects_crc_mismatch_oversize_and_symlink_dest() {
        use flate2::Compression;
        use flate2::write::DeflateEncoder;

        let dir = TempDirGuard::new("zip_upd_sec");
        let raw = b"VEKTOR_UPD_PAYLOAD";
        let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
        enc.write_all(raw).unwrap();
        let comp = enc.finish().unwrap();
        let mut crc = Crc32::new();
        crc.update(raw);
        let bad_crc = crc.finish() ^ 0x1234_5678;

        let name = b"vektor.exe";
        let mut buf = Vec::new();
        buf.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04, 20, 0, 0, 0, 8, 0, 0, 0, 0, 0]);
        buf.extend_from_slice(&bad_crc.to_le_bytes());
        buf.extend_from_slice(&(comp.len() as u32).to_le_bytes());
        buf.extend_from_slice(&(raw.len() as u32).to_le_bytes());
        buf.extend_from_slice(&(name.len() as u16).to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(name);
        buf.extend_from_slice(&comp);
        let cd_off = buf.len() as u32;
        buf.extend_from_slice(&[0x50, 0x4b, 0x01, 0x02, 20, 0, 20, 0, 0, 0, 8, 0, 0, 0, 0, 0]);
        buf.extend_from_slice(&bad_crc.to_le_bytes());
        buf.extend_from_slice(&(comp.len() as u32).to_le_bytes());
        buf.extend_from_slice(&(raw.len() as u32).to_le_bytes());
        buf.extend_from_slice(&(name.len() as u16).to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(name);
        let cd_sz = (buf.len() as u32) - cd_off;
        buf.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06, 0, 0, 0, 0, 1, 0, 1, 0]);
        buf.extend_from_slice(&cd_sz.to_le_bytes());
        buf.extend_from_slice(&cd_off.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());

        let zip_path = dir.path().join("bad.zip");
        fs::write(&zip_path, &buf).unwrap();
        let out = dir.path().join("vektor.exe");
        assert!(extract_zip_entry(&zip_path, "vektor.exe", &out, 1024 * 1024).is_err());
        assert!(!out.exists());
        assert!(extract_zip_entry(&zip_path, "vektor.exe", &out, 4).is_err());
    }

    #[test]
    fn staged_metadata_rejects_symlink_escape_and_downgrade() {
        let dir = TempDirGuard::new("staged_sec");
        let staged_dir = dir.path().join("staged");
        fs::create_dir_all(&staged_dir).unwrap();
        let outside = dir.path().join("outside_bin");
        fs::write(&outside, b"evil").unwrap();

        #[cfg(unix)]
        {
            let sym_payload = staged_dir.join("vektor");
            std::os::unix::fs::symlink(&outside, &sym_payload).unwrap();
            let meta = StagedUpdate {
                version: String::from("99.0.0"),
                sha256: "a".repeat(64),
                payload_path: sym_payload,
                is_app_bundle: false,
                payload_sha256: None,
            };
            fs::write(staged_meta_path(dir.path()), serde_json::to_string(&meta).unwrap()).unwrap();
            assert!(load_valid_staged(dir.path()).is_none());
            // Rejecting symlink escape also scrubs the staged folder cleanly
            assert!(!staged_dir.exists());
        }

        fs::create_dir_all(&staged_dir).unwrap();
        let downgraded_payload = staged_dir.join("vektor_old");
        fs::write(&downgraded_payload, b"old").unwrap();
        let old_meta = StagedUpdate {
            version: String::from("0.0.1"),
            sha256: "a".repeat(64),
            payload_path: downgraded_payload,
            is_app_bundle: false,
            payload_sha256: None,
        };
        fs::write(staged_meta_path(dir.path()), serde_json::to_string(&old_meta).unwrap()).unwrap();
        assert!(load_valid_staged(dir.path()).is_none());
    }

    #[test]
    fn staged_payload_digest_is_reverified_on_load() {
        let dir = TempDirGuard::new("staged_digest");
        let staged_dir = dir.path().join("staged");
        fs::create_dir_all(&staged_dir).unwrap();
        let payload = staged_dir.join("vektor");
        fs::write(&payload, b"genuine").unwrap();

        let good = StagedUpdate {
            version: String::from("99.0.0"),
            sha256: "a".repeat(64),
            payload_path: payload.clone(),
            is_app_bundle: false,
            payload_sha256: Some(sha256_bytes_hex(b"genuine")),
        };
        fs::write(
            staged_meta_path(dir.path()),
            serde_json::to_string(&good).unwrap(),
        )
        .unwrap();
        assert!(load_valid_staged(dir.path()).is_some());

        // Swap the payload after staging: the recorded digest must reject it.
        fs::write(&payload, b"swapped").unwrap();
        assert!(load_valid_staged(dir.path()).is_none());
        assert!(!staged_dir.exists());

        // Bundle payloads are digested over their sorted tree contents.
        let bundle = staged_dir.join("Vektor.app");
        fs::create_dir_all(bundle.join("Contents/MacOS")).unwrap();
        fs::write(bundle.join("Contents/MacOS/Vektor"), b"bin").unwrap();
        let bundle_meta = StagedUpdate {
            version: String::from("99.0.0"),
            sha256: "a".repeat(64),
            payload_path: bundle.clone(),
            is_app_bundle: true,
            payload_sha256: Some(payload_digest(&bundle, true).unwrap()),
        };
        fs::write(
            staged_meta_path(dir.path()),
            serde_json::to_string(&bundle_meta).unwrap(),
        )
        .unwrap();
        assert!(load_valid_staged(dir.path()).is_some());
        fs::write(bundle.join("Contents/MacOS/Vektor"), b"evil!").unwrap();
        assert!(load_valid_staged(dir.path()).is_none());
    }

    #[test]
    fn sha256_file_and_split_https_edge_cases() {
        let dir = TempDirGuard::new("sha_file");
        let f = dir.path().join("abc.bin");
        fs::write(&f, b"abc").unwrap();
        assert_eq!(
            sha256_file_hex(&f).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert!(sha256_file_hex(&dir.path().join("missing")).is_err());

        assert!(split_https_url("https://").is_err());
        assert!(split_https_url("https://host:99999/path").is_err());
        assert_eq!(split_https_url("https://example.com").unwrap(), ("example.com", 443, "/"));
    }

    #[test]
    fn channel_aware_version_comparison_gates_dev_builds() {
        assert!(!is_newer_for_channel("0.2.8", "0.2.9-dev", false));
        assert!(is_newer_for_channel("0.2.8", "0.2.9-dev", true));
        assert!(is_newer_for_channel("0.2.9-dev", "0.2.9", false));
        assert!(!is_newer_for_channel("0.2.9", "0.2.9-dev", true));
    }

    #[test]
    fn prerelease_rank_orders_dev_alpha_beta_rc_before_stable() {
        let alpha = parse_version_key("0.3.0-alpha.1", true).unwrap();
        let beta = parse_version_key("0.3.0-beta.2", true).unwrap();
        let dev = parse_version_key("0.3.0-dev", true).unwrap();
        let rc = parse_version_key("0.3.0-rc.1", true).unwrap();
        let stable = parse_version_key("0.3.0", true).unwrap();
        assert!(alpha < beta);
        assert!(beta < dev);
        assert!(dev < rc);
        assert!(rc < stable);
        assert!(parse_version_key("0.3.0-rc.1", false).is_none());
    }

    #[test]
    fn validate_target_rejects_untrusted_urls_and_bad_sha256() {
        let bad_scheme = UpdateTarget {
            url: format!("{ALLOWED_URL_PREFIX}v1/app.zip").replace("https://", "http://"),
            sha256: "a".repeat(64),
            size: 100,
        };
        assert!(validate_target(&bad_scheme).is_err());

        let bad_hash = UpdateTarget {
            url: format!("{ALLOWED_URL_PREFIX}v1/app.zip"),
            sha256: String::from("not_a_sha256"),
            size: 100,
        };
        assert!(validate_target(&bad_hash).is_err());

        let ok = UpdateTarget {
            url: format!("{ALLOWED_URL_PREFIX}v1/app.zip"),
            sha256: "0123456789abcdef".repeat(4),
            size: 100,
        };
        assert!(validate_target(&ok).is_ok());
    }

    #[test]
    fn sha256_bytes_hex_matches_known_nist_vectors() {
        assert_eq!(
            sha256_bytes_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_bytes_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn parse_tar_octal_rejects_non_octal_and_parses_padded_digits() {
        assert_eq!(parse_tar_octal(b"0000644\0").unwrap(), 0o644);
        assert!(parse_tar_octal(b"0089").is_err());
        assert_eq!(parse_tar_octal(b"   \0").unwrap(), 0);
    }

    #[test]
    fn split_https_url_handles_custom_port_query_and_rejects_userinfo() {
        assert!(split_https_url("https://user@example.com/a").is_err());
        assert_eq!(
            split_https_url("https://api.github.com:8443/repos/a?x=1").unwrap(),
            ("api.github.com", 8443, "/repos/a?x=1")
        );
    }
}
