use crate::archive;
use crate::fs_ops::{
    self, ClipboardOp, FileClipboard, ItemProperties,
};
use rayon::prelude::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobKind {
    Copy,
    Move,
    Trash,
    Delete,
    Compress,
    Extract,
}

#[derive(Debug, Clone)]
pub struct BackgroundJob {
    pub id: u64,
    pub kind: JobKind,
    pub label: String,
    pub dest_dir: Option<PathBuf>,
    pub bytes_done: Arc<AtomicU64>,
    pub bytes_total: Arc<AtomicU64>,
    pub items_done: Arc<AtomicUsize>,
    pub items_total: Arc<AtomicUsize>,
    pub cancelled: Arc<AtomicBool>,
    pub done: Arc<AtomicBool>,
    pub error: Arc<Mutex<Option<String>>>,
    pub created_paths: Arc<Mutex<Vec<PathBuf>>>,
    pub transferred_pairs: Arc<Mutex<Vec<(PathBuf, PathBuf)>>>,
}

impl BackgroundJob {
    pub fn progress_fraction(&self) -> Option<f32> {
        let bt = self.bytes_total.load(Ordering::Relaxed);
        if bt > 0 {
            let bd = self.bytes_done.load(Ordering::Relaxed);
            return Some((bd as f64 / bt as f64).clamp(0.0, 1.0) as f32);
        }
        let it = self.items_total.load(Ordering::Relaxed);
        if it > 0 {
            let id = self.items_done.load(Ordering::Relaxed);
            return Some((id as f64 / it as f64).clamp(0.0, 1.0) as f32);
        }
        None
    }
}

pub struct JobManager {
    next_id: u64,
    pub jobs: Vec<BackgroundJob>,
}

impl Default for JobManager {
    fn default() -> Self {
        Self::new()
    }
}

impl JobManager {
    pub fn new() -> Self {
        Self {
            next_id: 1,
            jobs: Vec::new(),
        }
    }

    pub fn has_active(&self) -> bool {
        self.jobs.iter().any(|j| !j.done.load(Ordering::Relaxed))
    }

    pub fn spawn_paste(&mut self, clipboard: FileClipboard, dest_dir: PathBuf) -> u64 {
        let id = self.next_id;
        self.next_id += 1;

        let kind = match clipboard.op {
            ClipboardOp::Copy => JobKind::Copy,
            ClipboardOp::Cut => JobKind::Move,
        };
        let label = describe_paths(&clipboard.paths);
        let job = make_job(id, kind, label, Some(dest_dir.clone()));
        let j = job.clone();

        std::thread::spawn(move || {
            // Catch panics so the job's `done` flag is always set; an unwrapped
            // panic would otherwise leave the job stuck in the progress bar and
            // keep the UI in a repaint loop. On panic we record an error so the
            // user sees the operation failed instead of it silently vanishing.
            let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let (items, bytes) =
                    fs_ops::estimate_workload(&clipboard.paths, Some(&j.cancelled));
                j.items_total.store(items, Ordering::Relaxed);
                j.bytes_total.store(bytes, Ordering::Relaxed);

                match fs_ops::paste_items_tracked_with_progress(
                    &clipboard,
                    &dest_dir,
                    Some(&j.bytes_done),
                    Some(&j.items_done),
                    Some(&j.cancelled),
                    Some(&j.transferred_pairs),
                ) {
                    Ok(pairs) => {
                        let created: Vec<PathBuf> =
                            pairs.iter().map(|(_, dst)| dst.clone()).collect();
                        if let Ok(mut guard) = j.created_paths.lock() {
                            *guard = created;
                        }
                    }
                    Err(e) => {
                        if let Ok(mut guard) = j.error.lock() {
                            *guard = Some(e);
                        }
                    }
                }
            }))
            .is_err();
            if panicked
                && let Ok(mut guard) = j.error.lock()
                && guard.is_none()
            {
                *guard = Some(String::from("The operation failed unexpectedly"));
            }
            j.done.store(true, Ordering::Release);
        });

        self.jobs.push(job);
        id
    }

    pub fn spawn_compress(
        &mut self,
        sources: Vec<PathBuf>,
        dest_zip: PathBuf,
        password: Option<String>,
    ) -> u64 {
        let id = self.next_id;
        self.next_id += 1;

        let label = dest_zip
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| describe_paths(&sources));
        let dest_dir = dest_zip.parent().map(Path::to_path_buf);
        let job = make_job(id, JobKind::Compress, label, dest_dir);
        let j = job.clone();

        std::thread::spawn(move || {
            // Catch panics so the job's `done` flag is always set; an unwrapped
            // panic would otherwise leave the job stuck in the progress bar and
            // keep the UI in a repaint loop.
            let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let result = match &password {
                    Some(pw) => archive::compress_to_zip_encrypted_with_progress(
                        &sources,
                        &dest_zip,
                        pw,
                        Some(&j.bytes_done),
                        Some(&j.bytes_total),
                        Some(&j.items_done),
                        Some(&j.items_total),
                        Some(&j.cancelled),
                    ),
                    None => archive::compress_to_zip_with_progress(
                        &sources,
                        &dest_zip,
                        Some(&j.bytes_done),
                        Some(&j.bytes_total),
                        Some(&j.items_done),
                        Some(&j.items_total),
                        Some(&j.cancelled),
                    ),
                };
                match result {
                    Ok(()) => {
                        if let Ok(mut guard) = j.created_paths.lock() {
                            *guard = vec![dest_zip.clone()];
                        }
                    }
                    Err(e) => {
                        if let Ok(mut guard) = j.error.lock() {
                            *guard = Some(e);
                        }
                    }
                }
            }))
            .is_err();
            if panicked
                && let Ok(mut guard) = j.error.lock()
                && guard.is_none()
            {
                *guard = Some(String::from("The operation failed unexpectedly"));
            }
            j.done.store(true, Ordering::Release);
        });

        self.jobs.push(job);
        id
    }

    pub fn spawn_extract(
        &mut self,
        archive_path: PathBuf,
        dest_dir: PathBuf,
        password: Option<String>,
    ) -> u64 {
        let id = self.next_id;
        self.next_id += 1;

        let label = describe_paths(std::slice::from_ref(&archive_path));
        let job = make_job(id, JobKind::Extract, label, Some(dest_dir.clone()));
        let j = job.clone();

        std::thread::spawn(move || {
            // Catch panics so the job's `done` flag is always set; an unwrapped
            // panic would otherwise leave the job stuck in the progress bar and
            // keep the UI in a repaint loop.
            let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let result = match &password {
                    Some(pw) => archive::extract_zip_encrypted_with_progress(
                        &archive_path,
                        &dest_dir,
                        pw,
                        Some(&j.bytes_done),
                        Some(&j.bytes_total),
                        Some(&j.items_done),
                        Some(&j.items_total),
                        Some(&j.cancelled),
                    ),
                    None => archive::extract_archive_with_progress(
                        &archive_path,
                        &dest_dir,
                        Some(&j.bytes_done),
                        Some(&j.bytes_total),
                        Some(&j.items_done),
                        Some(&j.items_total),
                        Some(&j.cancelled),
                    ),
                };
                match result {
                    Ok(created) => {
                        if let Ok(mut guard) = j.created_paths.lock() {
                            *guard = created;
                        }
                    }
                    Err(e) => {
                        if let Ok(mut guard) = j.error.lock() {
                            *guard = Some(e);
                        }
                    }
                }
            }))
            .is_err();
            if panicked
                && let Ok(mut guard) = j.error.lock()
                && guard.is_none()
            {
                *guard = Some(String::from("The operation failed unexpectedly"));
            }
            j.done.store(true, Ordering::Release);
        });

        self.jobs.push(job);
        id
    }

    pub fn spawn_delete(&mut self, paths: Vec<PathBuf>, permanent: bool) -> u64 {
        let id = self.next_id;
        self.next_id += 1;

        let kind = if permanent {
            JobKind::Delete
        } else {
            JobKind::Trash
        };
        let label = describe_paths(&paths);
        let job = make_job(id, kind, label, None);
        let j = job.clone();

        std::thread::spawn(move || {
            // Catch panics so the job's `done` flag is always set; an unwrapped
            // panic would otherwise leave the job stuck in the progress bar and
            // keep the UI in a repaint loop.
            let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                j.items_total.store(paths.len(), Ordering::Relaxed);
                let res = if permanent {
                    let mut err_msg = None;
                    let mut ok = 0usize;
                    for p in &paths {
                        if j.cancelled.load(Ordering::Relaxed) {
                            err_msg = Some(String::from("Cancelled"));
                            break;
                        }
                        match fs_ops::delete_permanently(std::slice::from_ref(p)) {
                            Ok(()) => {
                                ok += 1;
                                j.items_done.fetch_add(1, Ordering::Relaxed);
                            }
                            // Continue past a single failure so the remaining
                            // items are still attempted; the report says how
                            // many succeeded and what failed first.
                            Err(e) => {
                                if err_msg.is_none() {
                                    err_msg = Some(e);
                                }
                            }
                        }
                    }
                    if err_msg.as_deref() == Some("Cancelled") {
                        Err(String::from("Cancelled"))
                    } else if let Some(e) = err_msg {
                        Err(format!(
                            "Deleted {ok} of {} item(s); first error: {e}",
                            paths.len()
                        ))
                    } else {
                        Ok(())
                    }
                } else {
                    let mut err_msg = None;
                    let mut ok = 0usize;
                    for p in &paths {
                        if j.cancelled.load(Ordering::Relaxed) {
                            err_msg = Some(String::from("Cancelled"));
                            break;
                        }
                        match fs_ops::move_to_trash_item(p) {
                            Ok(()) => {
                                ok += 1;
                                j.items_done.fetch_add(1, Ordering::Relaxed);
                            }
                            Err(e) => {
                                if err_msg.is_none() {
                                    err_msg = Some(e);
                                }
                            }
                        }
                    }
                    if err_msg.as_deref() == Some("Cancelled") {
                        Err(String::from("Cancelled"))
                    } else if let Some(e) = err_msg {
                        Err(format!(
                            "Moved {ok} of {} item(s) to trash; first error: {e}",
                            paths.len()
                        ))
                    } else {
                        Ok(())
                    }
                };

                if let Err(e) = res
                    && let Ok(mut guard) = j.error.lock()
                {
                    *guard = Some(e);
                }
            }))
            .is_err();
            if panicked
                && let Ok(mut guard) = j.error.lock()
                && guard.is_none()
            {
                *guard = Some(String::from("The operation failed unexpectedly"));
            }
            j.done.store(true, Ordering::Release);
        });

        self.jobs.push(job);
        id
    }

    /// Drains completed jobs and returns `(finished_jobs)` so the UI can refresh
    /// affected tabs and surface any notices/errors.
    pub fn take_completed(&mut self) -> Vec<BackgroundJob> {
        let mut completed = Vec::new();
        let mut idx = 0;
        while idx < self.jobs.len() {
            if self.jobs[idx].done.load(Ordering::Acquire) {
                completed.push(self.jobs.remove(idx));
            } else {
                idx += 1;
            }
        }
        completed
    }
}

pub type SharedAsyncResult<T> = Arc<Mutex<Option<Result<T, String>>>>;

pub struct PendingProperties {
    pub done: Arc<AtomicBool>,
    pub result: SharedAsyncResult<ItemProperties>,
}

pub fn spawn_inspect_properties(path: PathBuf) -> PendingProperties {
    let done = Arc::new(AtomicBool::new(false));
    let result = Arc::new(Mutex::new(None));
    let done_c = Arc::clone(&done);
    let res_c = Arc::clone(&result);

    std::thread::spawn(move || {
        // Catch panics so `done` is always set: an uncaught panic here would
        // leave the properties request pending forever and keep the UI in a
        // 60fps repaint loop (the pending flag never clears).
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            fs_ops::inspect_properties(&path)
        }))
        .unwrap_or_else(|_| Err(String::from("Failed to read item properties")));
        if let Ok(mut guard) = res_c.lock() {
            *guard = Some(r);
        }
        done_c.store(true, Ordering::Release);
    });

    PendingProperties { done, result }
}

fn make_job(id: u64, kind: JobKind, label: String, dest_dir: Option<PathBuf>) -> BackgroundJob {
    BackgroundJob {
        id,
        kind,
        label,
        dest_dir,
        bytes_done: Arc::new(AtomicU64::new(0)),
        bytes_total: Arc::new(AtomicU64::new(0)),
        items_done: Arc::new(AtomicUsize::new(0)),
        items_total: Arc::new(AtomicUsize::new(0)),
        cancelled: Arc::new(AtomicBool::new(false)),
        done: Arc::new(AtomicBool::new(false)),
        error: Arc::new(Mutex::new(None)),
        created_paths: Arc::new(Mutex::new(Vec::new())),
        transferred_pairs: Arc::new(Mutex::new(Vec::new())),
    }
}

fn describe_paths(paths: &[PathBuf]) -> String {
    if paths.len() == 1 {
        paths[0]
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| paths[0].to_string_lossy().to_string())
    } else {
        format!("{}", paths.len())
    }
}

/// Spawns async directory read so even massive folders (100k+ files) never stall the UI.
pub struct PendingDirRead {
    pub path: PathBuf,
    pub silent: bool,
    pub done: Arc<AtomicBool>,
    pub result: SharedAsyncResult<Vec<fs_ops::FileItem>>,
}

pub fn spawn_read_directory(
    dir: &Path,
    show_hidden: bool,
    sort_by: crate::settings::SortField,
    sort_asc: bool,
    folders_first: bool,
) -> PendingDirRead {
    spawn_read_directory_with_mode(dir, show_hidden, sort_by, sort_asc, folders_first, false)
}

pub fn spawn_read_directory_silent(
    dir: &Path,
    show_hidden: bool,
    sort_by: crate::settings::SortField,
    sort_asc: bool,
    folders_first: bool,
) -> PendingDirRead {
    spawn_read_directory_with_mode(dir, show_hidden, sort_by, sort_asc, folders_first, true)
}

fn spawn_read_directory_with_mode(
    dir: &Path,
    show_hidden: bool,
    sort_by: crate::settings::SortField,
    sort_asc: bool,
    folders_first: bool,
    silent: bool,
) -> PendingDirRead {
    let path = dir.to_path_buf();
    let done = Arc::new(AtomicBool::new(false));
    let result = Arc::new(Mutex::new(None));
    let path_c = path.clone();
    let done_c = Arc::clone(&done);
    let res_c = Arc::clone(&result);

    std::thread::spawn(move || {
        // Catch panics so `done` is always set: an uncaught panic here would
        // leave the folder stuck on "Loading..." forever and keep the UI in a
        // 60fps repaint loop (the pending flag never clears).
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            fs_ops::read_directory(&path_c, show_hidden, sort_by, sort_asc, folders_first)
        }))
        .unwrap_or_else(|_| Err(String::from("Failed to read the folder")));
        if let Ok(mut guard) = res_c.lock() {
            *guard = Some(r);
        }
        done_c.store(true, Ordering::Release);
    });

    PendingDirRead {
        path,
        silent,
        done,
        result,
    }
}

/// Live-updating parallel directory size calculation state (WizTree/DaisyDisk style).
pub struct PendingFolderSizes {
    pub dir: PathBuf,
    pub sizes: Arc<Mutex<HashMap<PathBuf, u64>>>,
    pub total_dirs: usize,
    pub completed_dirs: Arc<AtomicUsize>,
    pub cancel: Arc<AtomicBool>,
    pub done: Arc<AtomicBool>,
}

fn dir_recursive_bytes(root: &Path, cancel: &AtomicBool) -> u64 {
    const MAX_DEPTH: usize = 512;
    #[cfg(unix)]
    const MAX_SEEN_DIRS: usize = 200_000;
    let mut total: u64 = 0;
    let mut stack: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];
    #[cfg(unix)]
    let mut seen_dirs: std::collections::HashSet<(u64, u64)> = std::collections::HashSet::new();
    while let Some((cur, depth)) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            return total;
        }
        if depth > MAX_DEPTH || crate::indexer::should_skip_path(&cur) {
            continue;
        }
        let Ok(rd) = std::fs::read_dir(&cur) else {
            continue;
        };
        for entry in rd.flatten() {
            if cancel.load(Ordering::Relaxed) {
                return total;
            }
            let p = entry.path();
            if crate::indexer::should_skip_path(&p) {
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(&p) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    if seen_dirs.len() < MAX_SEEN_DIRS && !seen_dirs.insert((meta.dev(), meta.ino()))
                    {
                        continue;
                    }
                }
                stack.push((p, depth + 1));
            } else if meta.is_file() {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}

pub fn spawn_calculate_folder_sizes(dir: PathBuf, subdirs: Vec<PathBuf>) -> PendingFolderSizes {
    let total_dirs = subdirs.len();
    let sizes = Arc::new(Mutex::new(HashMap::with_capacity(total_dirs)));
    let completed_dirs = Arc::new(AtomicUsize::new(0));
    let cancel = Arc::new(AtomicBool::new(false));
    let done = Arc::new(AtomicBool::new(false));

    let sizes_c = Arc::clone(&sizes);
    let comp_c = Arc::clone(&completed_dirs);
    let cancel_c = Arc::clone(&cancel);
    let done_c = Arc::clone(&done);

    std::thread::spawn(move || {
        // Catch panics from the parallel size scan so `done` is always set;
        // otherwise a panic would leave folder sizes pending forever and keep
        // the UI in a 60fps repaint loop.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            subdirs.into_par_iter().for_each(|sd| {
                if cancel_c.load(Ordering::Relaxed) {
                    return;
                }
                let bytes = dir_recursive_bytes(&sd, &cancel_c);
                if !cancel_c.load(Ordering::Relaxed)
                    && let Ok(mut map) = sizes_c.lock()
                {
                    map.insert(sd, bytes);
                }
                comp_c.fetch_add(1, Ordering::Relaxed);
            });
        }));
        done_c.store(true, Ordering::Release);
    });

    PendingFolderSizes {
        dir,
        sizes,
        total_dirs,
        completed_dirs,
        cancel,
        done,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn background_copy_completes_without_blocking() {
        let base = std::env::temp_dir().join(format!("vektor_job_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let src_dir = base.join("src");
        let dst_dir = base.join("dst");
        fs::create_dir_all(&src_dir).unwrap();
        fs::create_dir_all(&dst_dir).unwrap();

        let src_file = src_dir.join("big_test.bin");
        fs::write(&src_file, vec![0xABu8; 1024 * 64]).unwrap();

        let mut mgr = JobManager::new();
        mgr.spawn_paste(
            FileClipboard {
                op: ClipboardOp::Copy,
                paths: vec![src_file],
            },
            dst_dir.clone(),
        );

        let start = std::time::Instant::now();
        while mgr.has_active() && start.elapsed() < std::time::Duration::from_secs(5) {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }

        let finished = mgr.take_completed();
        assert_eq!(finished.len(), 1);
        assert!(finished[0].error.lock().unwrap().is_none());
        assert!(dst_dir.join("big_test.bin").exists());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn background_copy_cancel_leaves_no_partial_file() {
        let base = std::env::temp_dir().join(format!("vektor_job_cancel_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let src_dir = base.join("src");
        let dst_dir = base.join("dst");
        fs::create_dir_all(&src_dir).unwrap();
        fs::create_dir_all(&dst_dir).unwrap();

        let src_file = src_dir.join("cancel_me.bin");
        fs::write(&src_file, vec![0xCDu8; 1024 * 128]).unwrap();

        let mut mgr = JobManager::new();
        mgr.spawn_paste(
            FileClipboard {
                op: ClipboardOp::Copy,
                paths: vec![src_file],
            },
            dst_dir.clone(),
        );
        mgr.jobs[0].cancelled.store(true, Ordering::Relaxed);

        let start = std::time::Instant::now();
        while mgr.has_active() && start.elapsed() < std::time::Duration::from_secs(5) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }

        let finished = mgr.take_completed();
        assert_eq!(finished.len(), 1);
        assert_eq!(
            finished[0].error.lock().unwrap().as_deref(),
            Some("Cancelled")
        );
        assert!(!dst_dir.join("cancel_me.bin").exists());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn parallel_folder_size_scanner_computes_nested_totals() {
        let base = std::env::temp_dir().join(format!("vektor_fsize_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let d1 = base.join("folder_a");
        let d2 = base.join("folder_b/nested");
        fs::create_dir_all(&d1).unwrap();
        fs::create_dir_all(&d2).unwrap();
        fs::write(d1.join("one.bin"), vec![1u8; 4096]).unwrap();
        fs::write(d2.join("two.bin"), vec![2u8; 2500]).unwrap();

        let pending = spawn_calculate_folder_sizes(
            base.clone(),
            vec![base.join("folder_a"), base.join("folder_b")],
        );
        let start = std::time::Instant::now();
        while !pending.done.load(Ordering::Acquire) && start.elapsed() < std::time::Duration::from_secs(5) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(pending.done.load(Ordering::Acquire));
        let map = pending.sizes.lock().unwrap();
        assert_eq!(map.get(&base.join("folder_a")).copied(), Some(4096));
        assert_eq!(map.get(&base.join("folder_b")).copied(), Some(2500));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn folder_size_scanner_ignores_symlink_cycles() {
        let base = std::env::temp_dir().join(format!("vektor_fsize_sym_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let d1 = base.join("folder_a");
        fs::create_dir_all(&d1).unwrap();
        fs::write(d1.join("ok.bin"), vec![1u8; 512]).unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&base, d1.join("loop")).unwrap();
        }
        let pending = spawn_calculate_folder_sizes(base.clone(), vec![d1.clone()]);
        let start = std::time::Instant::now();
        while !pending.done.load(Ordering::Acquire) && start.elapsed() < std::time::Duration::from_secs(5) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(pending.done.load(Ordering::Acquire));
        assert_eq!(pending.sizes.lock().unwrap().get(&d1).copied(), Some(512));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn copy_job_reports_error_on_missing_source() {
        let base = std::env::temp_dir().join(format!("vektor_job_err_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let dst = base.join("dst");
        fs::create_dir_all(&dst).unwrap();

        let mut mgr = JobManager::new();
        mgr.spawn_paste(
            FileClipboard {
                op: ClipboardOp::Copy,
                paths: vec![base.join("does_not_exist.bin")],
            },
            dst,
        );
        let start = std::time::Instant::now();
        while mgr.has_active() && start.elapsed() < std::time::Duration::from_secs(5) {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let finished = mgr.take_completed();
        assert_eq!(finished.len(), 1);
        assert!(finished[0].error.lock().unwrap().is_some());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn dir_recursive_bytes_continues_sibling_folders_past_max_depth() {
        let base = std::env::temp_dir().join(format!("vektor_maxdepth_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        // Build deep chain > MAX_DEPTH (512) inside "a_deep", then a sibling "z_sibling" with data
        let mut cur = base.join("a_deep");
        for _ in 0..520 {
            cur = cur.join("x");
        }
        if fs::create_dir_all(&cur).is_ok() {
            let _ = fs::write(cur.join("too_deep.bin"), vec![0u8; 9999]);
        }
        let sib = base.join("z_sibling");
        fs::create_dir_all(&sib).unwrap();
        fs::write(sib.join("keep.bin"), vec![1u8; 1234]).unwrap();

        let cancel = AtomicBool::new(false);
        let bytes = dir_recursive_bytes(&base, &cancel);
        assert_eq!(bytes, 1234);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn dir_recursive_bytes_stops_immediately_when_cancelled() {
        let base = std::env::temp_dir().join(format!("vektor_dir_cancel_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        fs::write(base.join("big.bin"), vec![1u8; 4096]).unwrap();

        let cancel = AtomicBool::new(true);
        assert_eq!(dir_recursive_bytes(&base, &cancel), 0);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn describe_paths_formats_empty_single_and_multi() {
        assert_eq!(describe_paths(&[]), "0");
        assert_eq!(describe_paths(&[PathBuf::from("/tmp/doc.pdf")]), "doc.pdf");
        let two = describe_paths(&[PathBuf::from("/tmp/a.txt"), PathBuf::from("/tmp/b.txt")]);
        assert_eq!(two, "2");
    }
}
