use crate::fs_ops::{
    self, ClipboardOp, FileClipboard, ItemProperties,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobKind {
    Copy,
    Move,
    Trash,
    Delete,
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
            let (items, bytes) = fs_ops::estimate_workload(&clipboard.paths, Some(&j.cancelled));
            j.items_total.store(items, Ordering::Relaxed);
            j.bytes_total.store(bytes, Ordering::Relaxed);

            match fs_ops::paste_items_with_progress(
                &clipboard,
                &dest_dir,
                Some(&j.bytes_done),
                Some(&j.items_done),
                Some(&j.cancelled),
            ) {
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
            j.items_total.store(paths.len(), Ordering::Relaxed);
            let res = if permanent {
                let mut err_msg = None;
                for p in &paths {
                    if j.cancelled.load(Ordering::Relaxed) {
                        err_msg = Some(String::from("Cancelled"));
                        break;
                    }
                    if let Err(e) = fs_ops::delete_permanently(std::slice::from_ref(p)) {
                        err_msg = Some(e);
                        break;
                    }
                    j.items_done.fetch_add(1, Ordering::Relaxed);
                }
                match err_msg {
                    Some(e) => Err(e),
                    None => Ok(()),
                }
            } else {
                let r = fs_ops::move_to_trash(&paths);
                if r.is_ok() {
                    j.items_done.store(paths.len(), Ordering::Relaxed);
                }
                r
            };

            if let Err(e) = res
                && let Ok(mut guard) = j.error.lock()
            {
                *guard = Some(e);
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
        let r = fs_ops::inspect_properties(&path);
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
    let path = dir.to_path_buf();
    let done = Arc::new(AtomicBool::new(false));
    let result = Arc::new(Mutex::new(None));
    let path_c = path.clone();
    let done_c = Arc::clone(&done);
    let res_c = Arc::clone(&result);

    std::thread::spawn(move || {
        let r = fs_ops::read_directory(&path_c, show_hidden, sort_by, sort_asc, folders_first);
        if let Ok(mut guard) = res_c.lock() {
            *guard = Some(r);
        }
        done_c.store(true, Ordering::Release);
    });

    PendingDirRead { path, done, result }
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
}
