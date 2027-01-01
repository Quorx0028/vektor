use crate::fs_ops::{is_hidden_meta, system_time_to_secs};
use crate::settings::{ensure_private_dir, index_cache_path, set_private_file_perms};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Instant;

const CACHE_MAGIC: &[u8; 8] = b"VKTRIDX2";
pub(crate) const FLAG_DIR: u8 = 1 << 0;
pub(crate) const FLAG_HIDDEN: u8 = 1 << 1;

#[derive(Debug, Clone, Copy)]
pub struct IndexedEntry {
    pub name_off: u32,
    pub name_len: u16,
    pub parent_id: u32,
    pub flags: u8,
    pub size: u64,
    pub modified_secs: i64,
}

impl IndexedEntry {
    #[inline]
    pub fn is_dir(&self) -> bool {
        (self.flags & FLAG_DIR) != 0
    }

    #[inline]
    pub fn is_hidden(&self) -> bool {
        (self.flags & FLAG_HIDDEN) != 0
    }
}

#[derive(Debug, Default)]
pub struct FileIndex {
    pub parents: Vec<Box<str>>,
    pub parent_lookup: HashMap<Box<str>, u32>,
    pub name_arena: Vec<u8>,
    pub entries: Vec<IndexedEntry>,
    pub last_scan_ms: u64,
}

impl FileIndex {
    pub fn intern_parent(&mut self, parent_str: &str) -> u32 {
        if let Some(&id) = self.parent_lookup.get(parent_str) {
            return id;
        }
        let Ok(id) = u32::try_from(self.parents.len()) else {
            return u32::MAX;
        };
        let owned: Box<str> = parent_str.into();
        self.parents.push(owned.clone());
        self.parent_lookup.insert(owned, id);
        id
    }

    pub fn add_entry(
        &mut self,
        name: &str,
        parent_id: u32,
        flags: u8,
        size: u64,
        modified_secs: i64,
    ) {
        let mut nlen = name.len().min(u16::MAX as usize);
        while nlen > 0 && !name.is_char_boundary(nlen) {
            nlen -= 1;
        }
        let Ok(off) = u32::try_from(self.name_arena.len()) else {
            return;
        };
        if self.name_arena.len().saturating_add(nlen) > u32::MAX as usize {
            return;
        }
        self.name_arena.extend_from_slice(&name.as_bytes()[..nlen]);
        self.entries.push(IndexedEntry {
            name_off: off,
            name_len: nlen as u16,
            parent_id,
            flags,
            size,
            modified_secs,
        });
    }

    #[inline]
    pub fn entry_name(&self, entry: &IndexedEntry) -> &str {
        let start = entry.name_off as usize;
        let end = start.saturating_add(entry.name_len as usize);
        self.name_arena
            .get(start..end)
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
            .unwrap_or("")
    }

    pub fn full_path(&self, entry: &IndexedEntry) -> PathBuf {
        let parent = self
            .parents
            .get(entry.parent_id as usize)
            .map(|s| s.as_ref())
            .unwrap_or("");
        let name = self.entry_name(entry);
        if parent.is_empty() {
            PathBuf::from(name)
        } else {
            Path::new(parent).join(name)
        }
    }

    pub fn parent_path(&self, entry: &IndexedEntry) -> &str {
        self.parents
            .get(entry.parent_id as usize)
            .map(|s| s.as_ref())
            .unwrap_or("")
    }

    pub fn save_to_disk(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            ensure_private_dir(parent)
                .map_err(|e| format!("Cache mkdir error: {e}"))?;
        }
        let tmp_path = path.with_extension("tmp");
        let _ = fs::remove_file(&tmp_path);
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let file = opts
            .open(&tmp_path)
            .map_err(|e| format!("Cache create error: {e}"))?;
        let mut w = BufWriter::with_capacity(256 * 1024, file);

        w.write_all(CACHE_MAGIC).map_err(|e| e.to_string())?;
        w.write_all(&self.last_scan_ms.to_le_bytes())
            .map_err(|e| e.to_string())?;

        let parent_count = u32::try_from(self.parents.len())
            .map_err(|_| String::from("Index parent count exceeds u32 limit"))?;
        w.write_all(&parent_count.to_le_bytes())
            .map_err(|e| e.to_string())?;
        for p in &self.parents {
            let bytes = p.as_bytes();
            let len = u32::try_from(bytes.len())
                .map_err(|_| String::from("Index parent path exceeds u32 limit"))?;
            w.write_all(&len.to_le_bytes()).map_err(|e| e.to_string())?;
            w.write_all(bytes).map_err(|e| e.to_string())?;
        }

        let arena_len = self.name_arena.len() as u64;
        w.write_all(&arena_len.to_le_bytes())
            .map_err(|e| e.to_string())?;
        w.write_all(&self.name_arena).map_err(|e| e.to_string())?;

        let entry_count = u32::try_from(self.entries.len())
            .map_err(|_| String::from("Index entry count exceeds u32 limit"))?;
        w.write_all(&entry_count.to_le_bytes())
            .map_err(|e| e.to_string())?;
        for e in &self.entries {
            w.write_all(&e.name_off.to_le_bytes())
                .map_err(|err| err.to_string())?;
            w.write_all(&e.name_len.to_le_bytes())
                .map_err(|err| err.to_string())?;
            w.write_all(&e.parent_id.to_le_bytes())
                .map_err(|err| err.to_string())?;
            w.write_all(&[e.flags]).map_err(|err| err.to_string())?;
            w.write_all(&e.size.to_le_bytes())
                .map_err(|err| err.to_string())?;
            w.write_all(&e.modified_secs.to_le_bytes())
                .map_err(|err| err.to_string())?;
        }

        w.flush().map_err(|e| e.to_string())?;
        drop(w);
        if let Err(e) = fs::rename(&tmp_path, path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!("Cache rename error: {e}"));
        }
        set_private_file_perms(path);
        Ok(())
    }

    pub fn load_from_disk(path: &Path) -> Result<Self, String> {
        let file = File::open(path).map_err(|e| format!("Cache open error: {e}"))?;
        let file_len = file.metadata().map(|m| m.len()).unwrap_or(u64::MAX);
        let mut r = BufReader::with_capacity(256 * 1024, file);

        let mut magic = [0u8; 8];
        r.read_exact(&mut magic).map_err(|e| e.to_string())?;
        if &magic != CACHE_MAGIC {
            return Err(String::from("Invalid index cache header"));
        }

        const MAX_PARENTS: usize = 10_000_000;
        const MAX_ENTRIES: usize = 50_000_000;
        const MAX_PATH_BYTES: usize = 65_536;
        const MAX_ARENA_BYTES: usize = 1024 * 1024 * 1024;

        let last_scan_ms = read_u64(&mut r)?;
        let parent_count = read_u32(&mut r)? as usize;
        if parent_count > MAX_PARENTS || (parent_count as u64).saturating_mul(4) > file_len {
            return Err(String::from("Corrupt index cache: parent count exceeds limit"));
        }
        let mut parents = Vec::with_capacity(parent_count.min(65_536));
        let mut parent_lookup = HashMap::with_capacity(parent_count.min(65_536));

        for idx in 0..parent_count {
            let len = read_u32(&mut r)? as usize;
            if len > MAX_PATH_BYTES {
                return Err(String::from("Corrupt index cache: parent path length exceeds limit"));
            }
            let mut buf = vec![0u8; len];
            r.read_exact(&mut buf).map_err(|e| e.to_string())?;
            let s: Box<str> = String::from_utf8_lossy(&buf).into_owned().into_boxed_str();
            parent_lookup.insert(s.clone(), idx as u32);
            parents.push(s);
        }

        let arena_len_u64 = read_u64(&mut r)?;
        let arena_len = usize::try_from(arena_len_u64)
            .map_err(|_| String::from("Corrupt index cache: arena overflows usize"))?;
        if arena_len > MAX_ARENA_BYTES || arena_len_u64 > file_len {
            return Err(String::from("Corrupt index cache: arena exceeds limit"));
        }
        let mut name_arena = vec![0u8; arena_len];
        r.read_exact(&mut name_arena).map_err(|e| e.to_string())?;

        let entry_count = read_u32(&mut r)? as usize;
        if entry_count > MAX_ENTRIES || (entry_count as u64).saturating_mul(27) > file_len {
            return Err(String::from("Corrupt index cache: entry count exceeds limit"));
        }
        let mut entries = Vec::with_capacity(entry_count.min(65_536));
        for _ in 0..entry_count {
            let name_off = read_u32(&mut r)?;
            let name_len = read_u16(&mut r)?;
            let parent_id = read_u32(&mut r)?;
            if parent_id as usize >= parents.len() {
                return Err(String::from("Corrupt index cache: invalid parent_id"));
            }
            let start = name_off as usize;
            let end = start
                .checked_add(name_len as usize)
                .ok_or_else(|| String::from("Corrupt index cache: name offset overflow"))?;
            if end > name_arena.len()
                || std::str::from_utf8(&name_arena[start..end]).is_err()
            {
                return Err(String::from("Corrupt index cache: invalid entry name slice"));
            }

            let mut fbuf = [0u8; 1];
            r.read_exact(&mut fbuf).map_err(|e| e.to_string())?;
            let size = read_u64(&mut r)?;
            let modified_secs = read_i64(&mut r)?;

            entries.push(IndexedEntry {
                name_off,
                name_len,
                parent_id,
                flags: fbuf[0],
                size,
                modified_secs,
            });
        }

        Ok(Self {
            parents,
            parent_lookup,
            name_arena,
            entries,
            last_scan_ms,
        })
    }

    pub fn upsert_path(&mut self, raw_path: &Path) {
        let norm_buf = crate::fs_ops::strip_windows_verbatim(raw_path);
        let path = norm_buf.as_path();
        if should_skip_path(path) {
            return;
        }
        let Ok(meta) = fs::symlink_metadata(path) else {
            return;
        };
        let Some(name_os) = path.file_name() else {
            return;
        };
        let name = name_os.to_string_lossy().to_string();
        let parent_str = path
            .parent()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();
        let parent_id = self.intern_parent(&parent_str);
        let is_dir = meta.is_dir();
        let is_hidden = is_hidden_meta(&name, Some(&meta));
        let mut flags = 0u8;
        if is_dir {
            flags |= FLAG_DIR;
        }
        if is_hidden {
            flags |= FLAG_HIDDEN;
        }
        let size = if is_dir { 0 } else { meta.len() };
        let modified_secs = system_time_to_secs(meta.modified().ok());

        let existing_idx = self.entries.iter().position(|e| {
            let start = e.name_off as usize;
            let end = start.saturating_add(usize::from(e.name_len));
            e.parent_id == parent_id
                && self
                    .name_arena
                    .get(start..end)
                    .and_then(|b| std::str::from_utf8(b).ok())
                    == Some(name.as_str())
        });
        if let Some(idx) = existing_idx {
            self.entries[idx].flags = flags;
            self.entries[idx].size = size;
            self.entries[idx].modified_secs = modified_secs;
        } else {
            self.add_entry(&name, parent_id, flags, size, modified_secs);
        }
    }

    pub fn remove_path(&mut self, raw_path: &Path) {
        let norm_buf = crate::fs_ops::strip_windows_verbatim(raw_path);
        let path = norm_buf.as_path();
        let Some(name) = path.file_name().map(|n| n.to_string_lossy().to_string()) else {
            return;
        };
        let parent_str = path
            .parent()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();
        if let Some(&pid) = self.parent_lookup.get(parent_str.as_str()) {
            let arena = &self.name_arena;
            self.entries.retain(|e| {
                if e.parent_id != pid {
                    return true;
                }
                let start = e.name_off as usize;
                let end = start.saturating_add(usize::from(e.name_len));
                let s = arena
                    .get(start..end)
                    .and_then(|b| std::str::from_utf8(b).ok())
                    .unwrap_or("");
                s != name
            });
        }
        let prefix_str = path.to_string_lossy().to_string();
        if self.parent_lookup.contains_key(prefix_str.as_str()) {
            let child_prefix = if prefix_str.ends_with(std::path::MAIN_SEPARATOR) {
                prefix_str.clone()
            } else {
                format!("{prefix_str}{}", std::path::MAIN_SEPARATOR)
            };
            let child_pids: std::collections::HashSet<u32> = self
                .parent_lookup
                .iter()
                .filter_map(|(p, &id)| {
                    if p.as_ref() == prefix_str || p.starts_with(&child_prefix) {
                        Some(id)
                    } else {
                        None
                    }
                })
                .collect();
            if !child_pids.is_empty() {
                self.entries.retain(|e| !child_pids.contains(&e.parent_id));
            }
        }
    }
}

fn read_u16(r: &mut impl Read) -> Result<u16, String> {
    let mut b = [0u8; 2];
    r.read_exact(&mut b).map_err(|e| e.to_string())?;
    Ok(u16::from_le_bytes(b))
}

fn read_u32(r: &mut impl Read) -> Result<u32, String> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b).map_err(|e| e.to_string())?;
    Ok(u32::from_le_bytes(b))
}

fn read_u64(r: &mut impl Read) -> Result<u64, String> {
    let mut b = [0u8; 8];
    r.read_exact(&mut b).map_err(|e| e.to_string())?;
    Ok(u64::from_le_bytes(b))
}

fn read_i64(r: &mut impl Read) -> Result<i64, String> {
    let mut b = [0u8; 8];
    r.read_exact(&mut b).map_err(|e| e.to_string())?;
    Ok(i64::from_le_bytes(b))
}

/// Skips OS pseudo/virtual/firmlink loop paths while keeping ALL real hidden folders.
pub fn should_skip_path(path: &Path) -> bool {
    let s = path.to_string_lossy();
    #[cfg(target_os = "macos")]
    {
        const SKIP_PREFIXES: &[&str] = &[
            "/dev",
            "/net",
            "/home",
            "/System/Volumes",
            "/.vol",
            "/.Spotlight-V100",
            "/.Trashes",
            "/.MobileBackups",
            "/Volumes/.timemachine",
            "/private/var/vm",
        ];
        for p in SKIP_PREFIXES {
            if s == *p || (s.starts_with(p) && s.as_bytes().get(p.len()) == Some(&b'/')) {
                return true;
            }
        }
    }
    #[cfg(target_os = "linux")]
    {
        const SKIP_PREFIXES: &[&str] = &["/proc", "/sys", "/dev", "/run", "/snap"];
        for p in SKIP_PREFIXES {
            if s == *p || (s.starts_with(p) && s.as_bytes().get(p.len()) == Some(&b'/')) {
                return true;
            }
        }
    }
    #[cfg(target_os = "windows")]
    {
        let lower = s.to_ascii_lowercase();
        if lower.contains("\\$recycle.bin") || lower.contains("\\system volume information") {
            return true;
        }
    }
    let _ = s;
    false
}

/// Manages the live in-memory file index, disk cache, background re-scans, and FS watcher.
#[derive(Debug, Default)]
pub struct DirtyDirBatch {
    pub dirs: HashSet<PathBuf>,
    pub overflow: bool,
}

type WakeCallback = Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>>;

/// Buffers FS watcher events while a rescan rebuilds the index.
///
/// The scan replaces the whole index when it publishes (`*guard = built`),
/// so any watcher update applied to the old index during the scan would be
/// silently discarded, leaving phantom hits and missing files forever.
/// While buffering is active the watcher callback records events here
/// instead; `scan_and_publish` re-applies them after publishing.
#[derive(Debug, Default)]
struct ScanEventBuffer {
    /// (buffering, collected (is_remove, path)) events.
    inner: Mutex<(bool, Vec<(bool, PathBuf)>)>,
}

impl ScanEventBuffer {
    fn begin(&self) {
        if let Ok(mut g) = self.inner.lock() {
            g.0 = true;
        }
    }

    /// Records one event if buffering is active. Returns `true` when the
    /// event was buffered (the caller must then skip the live index);
    /// `false` means "apply it to the index directly".
    fn record(&self, is_remove: bool, path: &Path) -> bool {
        const MAX_BUFFERED: usize = 100_000;
        if let Ok(mut g) = self.inner.lock()
            && g.0
        {
            if g.1.len() < MAX_BUFFERED {
                g.1.push((is_remove, path.to_path_buf()));
            }
            return true;
        }
        false
    }

    /// Atomically stops buffering and returns the collected events, so no
    /// event can be lost between the drain and the flag flip.
    fn drain(&self) -> Vec<(bool, PathBuf)> {
        self.inner
            .lock()
            .map(|mut g| {
                g.0 = false;
                std::mem::take(&mut g.1)
            })
            .unwrap_or_default()
    }
}

#[derive(Clone, Default)]
struct WatcherNotifySink {
    dirty_dirs: Arc<Mutex<DirtyDirBatch>>,
    wake_cb: WakeCallback,
}

impl WatcherNotifySink {
    fn record_paths(&self, paths: &[PathBuf]) {
        const MAX_DIRTY_DIRS: usize = 2048;
        if let Ok(mut batch) = self.dirty_dirs.lock() {
            for raw_p in paths {
                if batch.overflow {
                    break;
                }
                let p = crate::fs_ops::strip_windows_verbatim(raw_p);
                if let Some(parent) = p.parent() {
                    if batch.dirs.len() < MAX_DIRTY_DIRS {
                        batch.dirs.insert(parent.to_path_buf());
                    } else {
                        batch.overflow = true;
                        break;
                    }
                }
                if batch.dirs.len() < MAX_DIRTY_DIRS {
                    batch.dirs.insert(p);
                } else {
                    batch.overflow = true;
                    break;
                }
            }
        }
        let cb = self
            .wake_cb
            .lock()
            .ok()
            .and_then(|guard| guard.as_ref().map(Arc::clone));
        if let Some(wake) = cb {
            wake();
        }
    }
}

pub struct IndexManager {
    pub index: Arc<RwLock<FileIndex>>,
    pub is_loading_cache: Arc<AtomicBool>,
    pub is_scanning: Arc<AtomicBool>,
    pub scanned_count: Arc<AtomicUsize>,
    pub total_count: Arc<AtomicUsize>,
    pub generation: Arc<AtomicU64>,
    scan_epoch: Arc<AtomicU64>,
    pub watcher_warning: Arc<RwLock<Option<String>>>,
    watcher: Arc<RwLock<Option<RecommendedWatcher>>>,
    notify_sink: WatcherNotifySink,
    scan_events: Arc<ScanEventBuffer>,
}

impl IndexManager {
    pub fn new(roots: Vec<PathBuf>) -> Self {
        let mgr = Self {
            index: Arc::new(RwLock::new(FileIndex::default())),
            is_loading_cache: Arc::new(AtomicBool::new(true)),
            is_scanning: Arc::new(AtomicBool::new(false)),
            scanned_count: Arc::new(AtomicUsize::new(0)),
            total_count: Arc::new(AtomicUsize::new(0)),
            generation: Arc::new(AtomicU64::new(0)),
            scan_epoch: Arc::new(AtomicU64::new(0)),
            watcher_warning: Arc::new(RwLock::new(None)),
            watcher: Arc::new(RwLock::new(None)),
            notify_sink: WatcherNotifySink::default(),
            scan_events: Arc::new(ScanEventBuffer::default()),
        };

        let index_arc = Arc::clone(&mgr.index);
        let loading_flag = Arc::clone(&mgr.is_loading_cache);
        let scanning_flag = Arc::clone(&mgr.is_scanning);
        let scanned_counter = Arc::clone(&mgr.scanned_count);
        let total_counter = Arc::clone(&mgr.total_count);
        let gen_counter = Arc::clone(&mgr.generation);
        let epoch_counter = Arc::clone(&mgr.scan_epoch);
        let watcher_arc = Arc::clone(&mgr.watcher);
        let warn_arc = Arc::clone(&mgr.watcher_warning);
        let notify_sink = mgr.notify_sink.clone();
        let scan_events = Arc::clone(&mgr.scan_events);

        std::thread::spawn(move || {
            let start_epoch = epoch_counter.load(Ordering::Acquire);
            let cache = index_cache_path();
            // Catch a panic from cache loading so `loading_flag` is always
            // cleared below; a stuck flag would make the UI think the index is
            // still loading forever and drive a repaint loop.
            let loaded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                FileIndex::load_from_disk(&cache)
            }))
            .ok()
            .and_then(|r| r.ok());
            if let Some(loaded) = loaded {
                if epoch_counter.load(Ordering::Acquire) == start_epoch
                    && !scanning_flag.load(Ordering::Acquire)
                {
                    let count = loaded.entries.len();
                    if let Ok(mut guard) = index_arc.write() {
                        *guard = loaded;
                        // Under the lock: see scan_and_publish.
                        gen_counter.fetch_add(1, Ordering::Relaxed);
                    }
                    total_counter.store(count, Ordering::Relaxed);
                    install_watcher(
                        &watcher_arc,
                        &index_arc,
                        &total_counter,
                        &gen_counter,
                        &warn_arc,
                        &notify_sink,
                        &scan_events,
                        &roots,
                    );
                }
                loading_flag.store(false, Ordering::Release);
                return;
            }
            loading_flag.store(false, Ordering::Release);
            if scanning_flag
                .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
            {
                // Catch a panic inside the scan so `is_scanning` is always
                // cleared; a stuck flag would block rescans and drive a repaint
                // loop. The scan logic itself is unchanged.
                let scanned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    scan_and_publish(
                        &roots,
                        &index_arc,
                        &scanning_flag,
                        &scanned_counter,
                        &total_counter,
                        &gen_counter,
                        &watcher_arc,
                        &warn_arc,
                        &notify_sink,
                        &scan_events,
                    );
                }));
                if scanned.is_err() {
                    scanning_flag.store(false, Ordering::SeqCst);
                    // The scan may have panicked after buffering started but
                    // before draining; reset the buffer so watcher events are
                    // not stuck in it (they would be silently dropped until the
                    // next successful scan).
                    let _ = scan_events.drain();
                }
            }
        });

        mgr
    }

    pub fn set_wake_callback(&self, cb: impl Fn() + Send + Sync + 'static) {
        if let Ok(mut guard) = self.notify_sink.wake_cb.lock() {
            *guard = Some(Arc::new(cb));
        }
    }

    pub fn take_dirty_dirs(&self) -> (HashSet<PathBuf>, bool) {
        let Ok(mut batch) = self.notify_sink.dirty_dirs.lock() else {
            return (HashSet::new(), false);
        };
        let overflow = batch.overflow;
        batch.overflow = false;
        let dirs = std::mem::take(&mut batch.dirs);
        (dirs, overflow)
    }

    pub fn trigger_rescan(&self, roots: Vec<PathBuf>) {
        self.scan_epoch.fetch_add(1, Ordering::SeqCst);
        if self
            .is_scanning
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }

        self.scanned_count.store(0, Ordering::Relaxed);
        let index_arc = Arc::clone(&self.index);
        let scanning_flag = Arc::clone(&self.is_scanning);
        let scanned_counter = Arc::clone(&self.scanned_count);
        let total_counter = Arc::clone(&self.total_count);
        let gen_counter = Arc::clone(&self.generation);
        let watcher_arc = Arc::clone(&self.watcher);
        let warn_arc = Arc::clone(&self.watcher_warning);
        let notify_sink = self.notify_sink.clone();
        let scan_events = Arc::clone(&self.scan_events);

        std::thread::spawn(move || {
            // Catch a panic inside the scan so `is_scanning` is always cleared;
            // a stuck flag would block every future rescan and drive a repaint
            // loop. The scan logic itself is unchanged.
            let scanned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                scan_and_publish(
                    &roots,
                    &index_arc,
                    &scanning_flag,
                    &scanned_counter,
                    &total_counter,
                    &gen_counter,
                    &watcher_arc,
                    &warn_arc,
                    &notify_sink,
                    &scan_events,
                );
            }));
            if scanned.is_err() {
                scanning_flag.store(false, Ordering::SeqCst);
                // See the matching guard in `new`: unstick the event buffer if
                // the scan panicked mid-flight so events aren't dropped.
                let _ = scan_events.drain();
            }
        });
    }

    pub fn start_watcher(&self, roots: &[PathBuf]) {
        install_watcher(
            &self.watcher,
            &self.index,
            &self.total_count,
            &self.generation,
            &self.watcher_warning,
            &self.notify_sink,
            &self.scan_events,
            roots,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn scan_and_publish(
    roots: &[PathBuf],
    index_arc: &Arc<RwLock<FileIndex>>,
    scanning_flag: &Arc<AtomicBool>,
    scanned_counter: &Arc<AtomicUsize>,
    total_counter: &Arc<AtomicUsize>,
    gen_counter: &Arc<AtomicU64>,
    watcher_arc: &Arc<RwLock<Option<RecommendedWatcher>>>,
    warn_arc: &Arc<RwLock<Option<String>>>,
    notify_sink: &WatcherNotifySink,
    scan_buf: &Arc<ScanEventBuffer>,
) {
    // Start buffering watcher events *before* the first directory read: any
    // change that happened earlier is already visible to the scan itself,
    // while anything after must be re-applied on top of the fresh index.
    scan_buf.begin();

    let started = Instant::now();
    let mut built = build_index_parallel(roots, scanned_counter);
    let count = built.entries.len();
    built.last_scan_ms = started.elapsed().as_millis() as u64;

    let _ = built.save_to_disk(&index_cache_path());

    let mut final_count = count;
    if let Ok(mut guard) = index_arc.write() {
        *guard = built;
        final_count = guard.entries.len();
        // Bump the generation *under* the write lock: search threads
        // validate cached candidate indices against it right after taking
        // the read lock, so bumping after the lock is released would leave
        // a window where the index changed but the generation still looks
        // current.
        gen_counter.fetch_add(1, Ordering::Relaxed);
    }

    // Re-apply the events the watcher recorded during the scan. Dropping
    // them (the old behavior) left phantoms of deleted files and hid newly
    // created ones until the next unrelated event touched those exact paths.
    let buffered = scan_buf.drain();
    if !buffered.is_empty()
        && let Ok(mut guard) = index_arc.write()
    {
        for (is_remove, p) in &buffered {
            if *is_remove {
                guard.remove_path(p);
            } else {
                guard.upsert_path(p);
            }
        }
        final_count = guard.entries.len();
        gen_counter.fetch_add(1, Ordering::Relaxed);
    }

    total_counter.store(final_count, Ordering::Relaxed);
    scanning_flag.store(false, Ordering::SeqCst);

    install_watcher(
        watcher_arc,
        index_arc,
        total_counter,
        gen_counter,
        warn_arc,
        notify_sink,
        scan_buf,
        roots,
    );
}

#[allow(clippy::too_many_arguments)]
fn install_watcher(
    watcher_arc: &Arc<RwLock<Option<RecommendedWatcher>>>,
    index_arc: &Arc<RwLock<FileIndex>>,
    total_counter: &Arc<AtomicUsize>,
    gen_counter: &Arc<AtomicU64>,
    warn_arc: &Arc<RwLock<Option<String>>>,
    notify_sink: &WatcherNotifySink,
    scan_buf: &Arc<ScanEventBuffer>,
    roots: &[PathBuf],
) {
    let idx_cb = Arc::clone(index_arc);
    let tot_cb = Arc::clone(total_counter);
    let gen_cb = Arc::clone(gen_counter);
    let sink_cb = notify_sink.clone();
    let buf_cb = Arc::clone(scan_buf);

    let mut w = match notify::recommended_watcher(move |res: Result<Event, notify::Error>| {
        let Ok(ev) = res else {
            return;
        };
        if ev.paths.is_empty() {
            return;
        }
        let Ok(mut guard) = idx_cb.write() else {
            return;
        };
        // While a rescan is rebuilding the index, record events into the
        // buffer instead of applying them to the index that is about to be
        // replaced; scan_and_publish re-applies them after publishing.
        let mut applied_any = false;
        match ev.kind {
            EventKind::Create(_) => {
                for p in &ev.paths {
                    if !buf_cb.record(false, p) {
                        applied_any = true;
                        guard.upsert_path(p);
                    }
                }
            }
            EventKind::Remove(_) => {
                for p in &ev.paths {
                    if !buf_cb.record(true, p) {
                        applied_any = true;
                        guard.remove_path(p);
                    }
                }
            }
            EventKind::Modify(_) => {
                for p in &ev.paths {
                    if fs::symlink_metadata(p).is_ok() {
                        if !buf_cb.record(false, p) {
                            applied_any = true;
                            guard.upsert_path(p);
                        }
                    } else if !buf_cb.record(true, p) {
                        applied_any = true;
                        guard.remove_path(p);
                    }
                }
            }
            _ => return,
        }
        if applied_any {
            tot_cb.store(guard.entries.len(), Ordering::Relaxed);
            gen_cb.fetch_add(1, Ordering::Relaxed);
        }
        drop(guard);
        sink_cb.record_paths(&ev.paths);
    }) {
        Ok(w) => w,
        Err(e) => {
            if let Ok(mut g) = warn_arc.write() {
                *g = Some(format!("Live watcher unavailable: {e}"));
            }
            return;
        }
    };

    let mut warning: Option<String> = None;
    for root in roots {
        if root.exists()
            && let Err(e) = w.watch(root, RecursiveMode::Recursive)
        {
            warning = Some(format!(
                "Live watcher partial on '{}' ({e})",
                root.display()
            ));
        }
    }
    if let Ok(mut g) = warn_arc.write() {
        *g = warning;
    }

    if let Ok(mut guard) = watcher_arc.write() {
        *guard = Some(w);
    }
}

struct DirBatch {
    parent_path: String,
    items: Vec<(String, u8, u64, i64)>,
    subdirs: Vec<PathBuf>,
}

/// Level-by-level parallel BFS directory scanner across all CPU cores.
pub fn build_index_parallel(roots: &[PathBuf], scanned_counter: &AtomicUsize) -> FileIndex {
    let mut index = FileIndex::default();
    let mut frontier: Vec<PathBuf> = roots
        .iter()
        .filter(|p| p.exists() && !should_skip_path(p))
        .cloned()
        .collect();

    // Index the root directories themselves if they have a filename.
    for root in &frontier {
        if let Some(name_os) = root.file_name() {
            let name = name_os.to_string_lossy().to_string();
            let parent_str = root
                .parent()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default();
            let pid = index.intern_parent(&parent_str);
            let meta = fs::symlink_metadata(root).ok();
            let is_hidden = is_hidden_meta(&name, meta.as_ref());
            let mut flags = FLAG_DIR;
            if is_hidden {
                flags |= FLAG_HIDDEN;
            }
            index.add_entry(
                &name,
                pid,
                flags,
                0,
                system_time_to_secs(meta.and_then(|m| m.modified().ok())),
            );
        }
    }

    let mut depth = 0usize;
    while !frontier.is_empty() && depth < 64 {
        depth += 1;
        let batches: Vec<DirBatch> = frontier
            .par_iter()
            .filter_map(|dir| {
                if should_skip_path(dir) {
                    return None;
                }
                let rd = fs::read_dir(dir).ok()?;
                let parent_path = dir.to_string_lossy().to_string();
                let mut items = Vec::new();
                let mut subdirs = Vec::new();

                for entry_res in rd {
                    let Ok(entry) = entry_res else {
                        continue;
                    };
                    let path = entry.path();
                    if should_skip_path(&path) {
                        continue;
                    }
                    let name = entry.file_name().to_string_lossy().to_string();
                    let Ok(ft) = entry.file_type() else {
                        continue;
                    };
                    // Never follow directory symlinks during full-disk indexing to prevent cycles.
                    let is_dir = ft.is_dir();
                    // Avoid 1M+ per-file lstat() calls during bulk scan: dot-prefix detects
                    // Unix hidden items directly; check OS hidden flags (UF_HIDDEN / Windows
                    // attribute) on directories at shallow depths where OS hidden folders live.
                    let is_hidden = if name.starts_with('.') {
                        true
                    } else if is_dir && depth <= 2 {
                        let meta = fs::symlink_metadata(&path).ok();
                        is_hidden_meta(&name, meta.as_ref())
                    } else {
                        false
                    };
                    let mut flags = 0u8;
                    if is_dir {
                        flags |= FLAG_DIR;
                    }
                    if is_hidden {
                        flags |= FLAG_HIDDEN;
                    }

                    items.push((name, flags, 0, 0));
                    if is_dir {
                        subdirs.push(path);
                    }
                }
                scanned_counter.fetch_add(items.len(), Ordering::Relaxed);
                Some(DirBatch {
                    parent_path,
                    items,
                    subdirs,
                })
            })
            .collect();

        let mut next_frontier = Vec::new();
        for batch in batches {
            if !batch.items.is_empty() {
                let pid = index.intern_parent(&batch.parent_path);
                index.entries.reserve(batch.items.len());
                for (name, flags, size, modified_secs) in batch.items {
                    index.add_entry(&name, pid, flags, size, modified_secs);
                }
            }
            next_frontier.extend(batch.subdirs);
        }
        frontier = next_frontier;
    }

    index
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binary_cache_roundtrip_preserves_entries() {
        let mut idx = FileIndex::default();
        let pid1 = idx.intern_parent("/tmp/games");
        let pid2 = idx.intern_parent("/tmp/.hidden_dir");
        idx.add_entry("minecraft", pid1, FLAG_DIR, 0, 1700000000);
        idx.add_entry(".mineconfig", pid2, FLAG_HIDDEN, 4096, 1700000123);
        idx.last_scan_ms = 42;

        let tmp = std::env::temp_dir().join("vektor_test_index.bin");
        idx.save_to_disk(&tmp).expect("save cache");
        let loaded = FileIndex::load_from_disk(&tmp).expect("load cache");
        let _ = fs::remove_file(&tmp);

        assert_eq!(loaded.last_scan_ms, 42);
        assert_eq!(loaded.parents.len(), 2);
        assert_eq!(loaded.entries.len(), 2);
        assert_eq!(loaded.entry_name(&loaded.entries[0]), "minecraft");
        assert!(loaded.entries[0].is_dir());
        assert_eq!(loaded.entry_name(&loaded.entries[1]), ".mineconfig");
        assert!(loaded.entries[1].is_hidden());
    }

    #[test]
    fn corrupt_cache_with_huge_counts_fails_safely() {
        let tmp = std::env::temp_dir().join("vektor_test_corrupt_index.bin");
        let mut data = Vec::new();
        data.extend_from_slice(CACHE_MAGIC);
        data.extend_from_slice(&0u64.to_le_bytes());
        data.extend_from_slice(&u32::MAX.to_le_bytes());
        fs::write(&tmp, &data).unwrap();
        assert!(FileIndex::load_from_disk(&tmp).is_err());

        // Huge arena_len inside a tiny file must fail immediately without OOM.
        let mut arena_boom = Vec::new();
        arena_boom.extend_from_slice(CACHE_MAGIC);
        arena_boom.extend_from_slice(&0u64.to_le_bytes());
        arena_boom.extend_from_slice(&0u32.to_le_bytes());
        arena_boom.extend_from_slice(&(900_000_000u64).to_le_bytes());
        fs::write(&tmp, &arena_boom).unwrap();
        assert!(FileIndex::load_from_disk(&tmp).is_err());
        let _ = fs::remove_file(&tmp);
    }

    #[test]
    fn remove_path_prunes_directory_and_nested_children() {
        let mut idx = FileIndex::default();
        let root_p = idx.intern_parent("/tmp/vektor_rm");
        let sub_p = idx.intern_parent("/tmp/vektor_rm/sub");
        let keep_p = idx.intern_parent("/tmp/vektor_rm_other");
        idx.add_entry("sub", root_p, FLAG_DIR, 0, 0);
        idx.add_entry("nested.txt", sub_p, 0, 12, 0);
        idx.add_entry("keep.txt", keep_p, 0, 12, 0);

        idx.remove_path(Path::new("/tmp/vektor_rm/sub"));
        let names: Vec<&str> = idx
            .entries
            .iter()
            .map(|e| idx.entry_name(e))
            .collect();
        assert_eq!(names, vec!["keep.txt"]);
    }

    struct TempDirGuard(PathBuf);
    impl TempDirGuard {
        fn new(tag: &str) -> Self {
            static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
            let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let p = std::env::temp_dir().join(format!("vektor_idx_{tag}_{}_{n}", std::process::id()));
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
    fn corrupt_cache_rejects_bad_magic_and_parent_count_overflow() {
        let dir = TempDirGuard::new("bad_hdr");
        let tmp = dir.path().join("bad.bin");
        fs::write(&tmp, b"WRONGMAG").unwrap();
        assert!(FileIndex::load_from_disk(&tmp).is_err());

        // Huge parent_count larger than file_len/4 must reject cleanly
        let mut fake = Vec::new();
        fake.extend_from_slice(CACHE_MAGIC);
        fake.extend_from_slice(&0u64.to_le_bytes());
        fake.extend_from_slice(&1000u32.to_le_bytes());
        fs::write(&tmp, &fake).unwrap();
        assert!(FileIndex::load_from_disk(&tmp).is_err());
    }

    #[test]
    fn corrupt_cache_rejects_invalid_parent_id_and_non_utf8_name_slice() {
        let dir = TempDirGuard::new("bad_entry");
        let tmp = dir.path().join("bad_entry.bin");
        let mut data = Vec::new();
        data.extend_from_slice(CACHE_MAGIC);
        data.extend_from_slice(&0u64.to_le_bytes());
        data.extend_from_slice(&1u32.to_le_bytes()); // 1 parent
        data.extend_from_slice(&4u32.to_le_bytes());
        data.extend_from_slice(b"/tmp");
        data.extend_from_slice(&4u64.to_le_bytes()); // arena_len = 4
        data.extend_from_slice(&[0xFF, 0xFE, b'a', b'b']); // invalid UTF-8 in first 2 bytes
        data.extend_from_slice(&1u32.to_le_bytes()); // 1 entry
        data.extend_from_slice(&0u32.to_le_bytes()); // name_off
        data.extend_from_slice(&2u16.to_le_bytes()); // name_len -> invalid utf8!
        data.extend_from_slice(&0u32.to_le_bytes()); // parent_id
        data.push(0u8);
        data.extend_from_slice(&0u64.to_le_bytes());
        data.extend_from_slice(&0i64.to_le_bytes());
        fs::write(&tmp, &data).unwrap();
        assert!(FileIndex::load_from_disk(&tmp).is_err());
    }

    #[test]
    fn upsert_and_remove_maintain_index_consistency() {
        let dir = TempDirGuard::new("mut_idx");
        let file_p = dir.path().join("hello.txt");
        fs::write(&file_p, b"12345").unwrap();
        let mut idx = FileIndex::default();
        idx.upsert_path(&file_p);
        assert_eq!(idx.entries.len(), 1);
        assert_eq!(idx.entries[0].size, 5);

        let renamed_p = dir.path().join("world.txt");
        fs::rename(&file_p, &renamed_p).unwrap();
        idx.remove_path(&file_p);
        idx.upsert_path(&renamed_p);
        assert_eq!(idx.entry_name(&idx.entries[0]), "world.txt");
    }

    #[test]
    fn build_index_parallel_skips_directory_symlink_cycles() {
        let dir = TempDirGuard::new("idx_cycle");
        let sub = dir.path().join("sub");
        fs::create_dir_all(&sub).unwrap();
        fs::write(sub.join("ok.txt"), b"x").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.path(), sub.join("loop_to_root")).unwrap();
        }
        let counter = std::sync::atomic::AtomicUsize::new(0);
        let idx = build_index_parallel(&[dir.path().to_path_buf()], &counter);
        let names: Vec<&str> = idx.entries.iter().map(|e| idx.entry_name(e)).collect();
        assert!(names.contains(&"ok.txt"));
        assert!(idx.entries.len() < 10);
    }

    #[test]
    fn should_skip_path_checks_exact_segment_boundaries() {
        #[cfg(target_os = "macos")]
        {
            assert!(should_skip_path(Path::new("/dev")));
            assert!(should_skip_path(Path::new("/dev/null")));
            assert!(should_skip_path(Path::new("/System/Volumes/Data")));
            assert!(!should_skip_path(Path::new("/developer")));
            assert!(!should_skip_path(Path::new("/Users/test/project")));
        }
        #[cfg(target_os = "linux")]
        {
            assert!(should_skip_path(Path::new("/proc")));
            assert!(should_skip_path(Path::new("/proc/1/fd")));
            assert!(!should_skip_path(Path::new("/process_notes")));
        }
    }

    #[test]
    fn watcher_notify_sink_records_parents_and_invokes_wake_callback() {
        let sink = WatcherNotifySink::default();
        let woken = Arc::new(AtomicUsize::new(0));
        let woken_c = Arc::clone(&woken);
        if let Ok(mut guard) = sink.wake_cb.lock() {
            *guard = Some(Arc::new(move || {
                woken_c.fetch_add(1, Ordering::Relaxed);
            }));
        }

        let file_p = PathBuf::from("/tmp/vektor_watch_test/sub/new_file.txt");
        sink.record_paths(std::slice::from_ref(&file_p));
        assert_eq!(woken.load(Ordering::Relaxed), 1);

        let batch = sink.dirty_dirs.lock().unwrap();
        assert!(!batch.overflow);
        assert!(batch.dirs.contains(&file_p));
        assert!(batch.dirs.contains(&PathBuf::from("/tmp/vektor_watch_test/sub")));
    }

    #[test]
    fn file_index_roundtrip_preserves_parents_flags_and_metadata() {
        let dir = TempDirGuard::new("roundtrip");
        let cache = dir.path().join("idx.bin");

        let mut idx = FileIndex::default();
        let p0 = idx.intern_parent("/tmp/alpha");
        let p1 = idx.intern_parent("/tmp/beta");
        assert_eq!(idx.intern_parent("/tmp/alpha"), p0);
        idx.add_entry("sub", p0, FLAG_DIR | FLAG_HIDDEN, 0, 123);
        idx.add_entry("note.txt", p1, 0, 4096, 456);
        idx.save_to_disk(&cache).unwrap();

        let loaded = FileIndex::load_from_disk(&cache).unwrap();
        assert_eq!(loaded.parents.len(), 2);
        assert_eq!(loaded.entries.len(), 2);
        assert!(loaded.entries[0].is_dir());
        assert!(loaded.entries[0].is_hidden());
        assert_eq!(loaded.entry_name(&loaded.entries[1]), "note.txt");
        assert_eq!(loaded.entries[1].size, 4096);
        assert_eq!(loaded.entries[1].modified_secs, 456);
    }

    #[test]
    fn file_index_upsert_and_remove_update_entries_in_place() {
        let dir = TempDirGuard::new("upsert_rm");
        let f = dir.path().join("live.txt");
        fs::write(&f, b"hello").unwrap();

        let mut idx = FileIndex::default();
        idx.upsert_path(&f);
        assert_eq!(idx.entries.len(), 1);
        assert_eq!(idx.entries[0].size, 5);

        fs::write(&f, b"hello world!").unwrap();
        idx.upsert_path(&f);
        assert_eq!(idx.entries.len(), 1);
        assert_eq!(idx.entries[0].size, 12);

        idx.remove_path(&f);
        assert!(idx.entries.is_empty());
    }

    #[test]
    fn add_entry_truncates_extremely_long_multibyte_name_on_char_boundary() {
        let mut idx = FileIndex::default();
        let p = idx.intern_parent("/tmp/long_name");
        let long_ru = "Ж".repeat(40_000);
        idx.add_entry(&long_ru, p, 0, 1, 0);
        assert_eq!(idx.entries.len(), 1);
        let stored = idx.entry_name(&idx.entries[0]);
        assert!(stored.len() <= u16::MAX as usize);
        assert!(stored.chars().all(|c| c == 'Ж'));
    }

    #[test]
    fn build_index_parallel_indexes_directory_tree() {
        let dir = TempDirGuard::new("par_scan");
        fs::write(dir.path().join("root.rs"), b"fn main(){}").unwrap();
        fs::create_dir_all(dir.path().join("nested")).unwrap();
        fs::write(dir.path().join("nested").join("child.md"), b"# hi").unwrap();

        let counter = AtomicUsize::new(0);
        let idx = build_index_parallel(&[dir.path().to_path_buf()], &counter);
        assert!(counter.load(Ordering::Relaxed) >= 3);
        let names: Vec<&str> = idx.entries.iter().map(|e| idx.entry_name(e)).collect();
        assert!(names.contains(&"root.rs"));
        assert!(names.contains(&"nested"));
        assert!(names.contains(&"child.md"));
    }

    #[test]
    fn dirty_dir_batch_overflows_after_cap() {
        let sink = WatcherNotifySink::default();
        let paths: Vec<PathBuf> = (0..5000)
            .map(|i| PathBuf::from(format!("/tmp/many/f_{i}.txt")))
            .collect();
        sink.record_paths(&paths);
        assert!(sink.dirty_dirs.lock().unwrap().overflow);
    }
}
