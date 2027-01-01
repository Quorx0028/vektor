use crate::archive;
use crate::dnd::{self, AppChoice};
use crate::drives::{self, DriveInfo, StandardFolder, format_bytes_lang, localized_folder_name_lang};
use crate::i18n::{self, Arg};
use crate::fs_ops::{
    self, BatchCaseMode, BatchRenameOptions, ClipboardOp, FileClipboard, FileItem,
    ItemProperties, format_timestamp,
};
use crate::indexer::IndexManager;
use crate::jobs::{
    self, JobKind, JobManager, PendingDirRead, PendingFolderSizes, PendingProperties,
};
use crate::media;
use crate::os_icons::OsIconCache;
use crate::pdf::{PdfBookData, PdfViewMode};
use crate::preview::{PreviewData, PreviewManager, PreviewMeta};
use crate::search::{self, SearchQuery, SearchResponse, SearchTypeFilter};
use crate::settings::{
    AccentPreset, AppSettings, AutoUpdateMode, DEFAULT_GRADIENT_FROM, DEFAULT_GRADIENT_TO,
    Language, RowDensity, SearchScope, SortField, StartView, ThemeMode, ViewMode,
};
use crate::thumbs::ThumbCache;
use crate::ui::icons;
use crate::ui::theme::{
    Palette, apply_theme, paint_accent_alpha_fill, paint_accent_fill, paint_horizontal_gradient,
    resolve_accent_color,
};
use crate::updater::{CURRENT_VERSION, UpdateManager, UpdateStatus};
use egui::{
    Align, Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, Key, Layout,
    RichText, ScrollArea, Sense, Stroke, TextEdit, Vec2,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FullDiskAccessState {
    Granted,
    Denied,
    Unknown,
}

#[cfg(any(target_os = "macos", test))]
fn classify_fda_probe_results<I>(results: I) -> FullDiskAccessState
where
    I: IntoIterator<Item = Result<(), std::io::ErrorKind>>,
{
    let mut saw_denied = false;
    for res in results {
        match res {
            Ok(()) => return FullDiskAccessState::Granted,
            Err(std::io::ErrorKind::PermissionDenied) => saw_denied = true,
            Err(_) => {}
        }
    }
    if saw_denied {
        FullDiskAccessState::Denied
    } else {
        FullDiskAccessState::Unknown
    }
}

/// Checks macOS Full Disk Access without opening protected user folders like Desktop or Documents.
#[cfg(target_os = "macos")]
fn detect_macos_full_disk_access() -> FullDiskAccessState {
    let Some(home) = dirs::home_dir() else {
        return FullDiskAccessState::Unknown;
    };
    let probes = [
        home.join("Library/Application Support/com.apple.TCC/TCC.db"),
        home.join("Library/Messages/chat.db"),
        home.join("Library/Safari/Bookmarks.plist"),
    ];
    classify_fda_probe_results(
        probes
            .iter()
            .map(|p| std::fs::File::open(p).map(|_| ()).map_err(|e| e.kind())),
    )
}

/// Opens macOS System Settings directly to Privacy & Security -> Full Disk Access.
#[cfg(target_os = "macos")]
fn open_macos_full_disk_access_settings() -> Result<(), String> {
    std::process::Command::new("open")
        .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles")
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Location {
    Home,
    Folder(PathBuf),
    Archive { archive: PathBuf, inner: String },
}

fn archive_virtual_key(archive: &Path, inner: &str) -> PathBuf {
    PathBuf::from(format!("vektor-arc://{}#{}", archive.to_string_lossy(), inner))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActivePane {
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    Appearance,
    Files,
    Indexing,
    System,
    #[cfg(target_os = "macos")]
    Permissions,
    Updates,
}

/// Live state of the "default file manager" integration. Linux only — macOS and
/// Windows builds do not compile this type or its field at all, so the System
/// settings tab simply shows an informational note there.
#[cfg(target_os = "linux")]
#[derive(Debug, Clone, PartialEq, Eq)]
enum DefaultFileManager {
    /// Vektor is already the default handler for directories.
    IsDefault,
    /// Some other application is the current default (empty string when the
    /// current default could not be read, e.g. `xdg-mime` missing).
    Other(String),
}

/// Reads the current default handler for directories on Linux.
#[cfg(target_os = "linux")]
fn detect_default_file_manager() -> DefaultFileManager {
    match crate::system::query_default_mime() {
        Some(name) if name == "vektor.desktop" => DefaultFileManager::IsDefault,
        Some(name) => DefaultFileManager::Other(name),
        None => DefaultFileManager::Other(String::new()),
    }
}

struct PaneState {
    location: Location,
    history: Vec<Location>,
    history_idx: usize,
    items: Vec<FileItem>,
    selected: HashSet<PathBuf>,
    selection_anchor: Option<PathBuf>,
    folder_sizes: HashMap<PathBuf, u64>,
    folder_size_max: u64,
    last_dir_error: Option<String>,
    pending_read: Option<PendingDirRead>,
    is_loading: bool,
}

impl PaneState {
    fn new(loc: Location) -> Self {
        Self {
            history: vec![loc.clone()],
            history_idx: 0,
            location: loc,
            items: Vec::new(),
            selected: HashSet::new(),
            selection_anchor: None,
            folder_sizes: HashMap::new(),
            folder_size_max: 0,
            last_dir_error: None,
            pending_read: None,
            is_loading: false,
        }
    }

    fn navigate_to(&mut self, loc: Location, settings: &AppSettings) {
        const MAX_HISTORY: usize = 128;
        if self.location != loc {
            self.history.truncate(self.history_idx + 1);
            self.history.push(loc.clone());
            if self.history.len() > MAX_HISTORY {
                let drop_n = self.history.len() - MAX_HISTORY;
                self.history.drain(0..drop_n);
            }
            self.history_idx = self.history.len() - 1;
            self.location = loc;
            if self.items.capacity() > 4096 {
                self.items = Vec::new();
            } else {
                self.items.clear();
            }
            self.folder_sizes.clear();
            self.folder_size_max = 0;
        }
        self.selected.clear();
        self.selection_anchor = None;
        reload_pane_dir(self, settings);
    }

    fn go_back(&mut self, settings: &AppSettings) -> bool {
        if self.history_idx > 0 {
            self.history_idx -= 1;
            self.location = self.history[self.history_idx].clone();
            if self.items.capacity() > 4096 {
                self.items = Vec::new();
            } else {
                self.items.clear();
            }
            self.folder_sizes.clear();
            self.folder_size_max = 0;
            self.selected.clear();
            self.selection_anchor = None;
            reload_pane_dir(self, settings);
            true
        } else {
            false
        }
    }

    fn go_forward(&mut self, settings: &AppSettings) -> bool {
        if self.history_idx + 1 < self.history.len() {
            self.history_idx += 1;
            self.location = self.history[self.history_idx].clone();
            if self.items.capacity() > 4096 {
                self.items = Vec::new();
            } else {
                self.items.clear();
            }
            self.folder_sizes.clear();
            self.folder_size_max = 0;
            self.selected.clear();
            self.selection_anchor = None;
            reload_pane_dir(self, settings);
            true
        } else {
            false
        }
    }

    fn title(&self, ui_lang: Language) -> String {
        match &self.location {
            Location::Home => String::from(i18n::tr(ui_lang, "common-home")),
            Location::Folder(p) => localized_folder_name_lang(p, ui_lang),
            Location::Archive { archive, inner } => {
                let arc_name = archive
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| archive.to_string_lossy().to_string());
                if inner.is_empty() {
                    arc_name
                } else {
                    let sub = inner.rsplit('/').next().unwrap_or(inner.as_str());
                    format!("{arc_name}/{sub}")
                }
            }
        }
    }

    fn recover_from_unavailable(&mut self, settings: &AppSettings) -> bool {
        if matches!(self.location, Location::Home) {
            return false;
        }
        let fallback = resolve_unavailable_fallback(&self.location);
        self.location = fallback.clone();
        if let Some(slot) = self.history.get_mut(self.history_idx) {
            *slot = fallback;
        }
        self.items.clear();
        self.selected.clear();
        self.selection_anchor = None;
        self.folder_sizes.clear();
        self.folder_size_max = 0;
        self.last_dir_error = None;
        reload_pane_dir(self, settings);
        true
    }
}

type PendingSearchResult = Arc<Mutex<Option<(SearchResponse, Vec<usize>)>>>;

struct PendingSearch {
    generation: u64,
    key: String,
    raw_query: String,
    index_gen: u64,
    base_filter_key: String,
    cancel: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
    result: PendingSearchResult,
}

struct TabState {
    left: PaneState,
    right: Option<PaneState>,
    active_pane: ActivePane,
    search_query: String,
    search_type: SearchTypeFilter,
    search_content_mode: bool,
    search_response: Option<SearchResponse>,
    search_selected: Option<PathBuf>,
    search_multi: HashSet<PathBuf>,
    search_anchor: Option<PathBuf>,
    last_search_key: String,
    last_index_gen: u64,
    search_gen: u64,
    pending_search: Option<PendingSearch>,
    cached_candidates_raw: String,
    cached_candidates_filter_key: String,
    cached_candidates: Arc<Vec<usize>>,
    cached_content_mode: bool,
}

impl TabState {
    fn new(loc: Location) -> Self {
        Self {
            left: PaneState::new(loc),
            right: None,
            active_pane: ActivePane::Left,
            search_query: String::new(),
            search_type: SearchTypeFilter::All,
            search_content_mode: false,
            search_response: None,
            search_selected: None,
            search_multi: HashSet::new(),
            search_anchor: None,
            last_search_key: String::new(),
            last_index_gen: 0,
            search_gen: 0,
            pending_search: None,
            cached_candidates_raw: String::new(),
            cached_candidates_filter_key: String::new(),
            cached_candidates: Arc::new(Vec::new()),
            cached_content_mode: false,
        }
    }

    fn active(&self) -> &PaneState {
        match self.active_pane {
            ActivePane::Left => &self.left,
            ActivePane::Right => self.right.as_ref().unwrap_or(&self.left),
        }
    }

    fn active_mut(&mut self) -> &mut PaneState {
        match self.active_pane {
            ActivePane::Left => &mut self.left,
            ActivePane::Right => self.right.as_mut().unwrap_or(&mut self.left),
        }
    }

    fn pane(&self, side: ActivePane) -> &PaneState {
        match side {
            ActivePane::Left => &self.left,
            ActivePane::Right => self.right.as_ref().unwrap_or(&self.left),
        }
    }

    fn pane_mut(&mut self, side: ActivePane) -> &mut PaneState {
        match side {
            ActivePane::Left => &mut self.left,
            ActivePane::Right => self.right.as_mut().unwrap_or(&mut self.left),
        }
    }

    fn title(&self, ui_lang: Language) -> String {
        self.active().title(ui_lang)
    }
}

#[derive(Debug, Clone)]
struct MarqueeDrag {
    pane: Option<ActivePane>,
    origin: egui::Pos2,
    current: egui::Pos2,
    clip_rect: egui::Rect,
    additive: bool,
    baseline: HashSet<PathBuf>,
}

#[derive(Debug, Clone)]
struct MarqueeCandidate {
    pane: Option<ActivePane>,
    origin: egui::Pos2,
    clip_rect: egui::Rect,
    additive: bool,
    baseline: HashSet<PathBuf>,
}

#[derive(Debug, Clone)]
struct InternalDrag {
    origin_pane: Option<ActivePane>,
    origin_dir: Option<PathBuf>,
    paths: Vec<PathBuf>,
    start_pos: egui::Pos2,
    active: bool,
    from_shelf: bool,
}

#[derive(Debug, Clone)]
enum ItemContextAction {
    Open { path: PathBuf, is_dir: bool },
    OpenSystem(PathBuf),
    OpenWithApp { path: PathBuf, target: String },
    OpenWithPicker(PathBuf),
    OpenNewTab(PathBuf),
    RevealInFolder { parent: PathBuf, item: PathBuf },
    TogglePin(PathBuf),
    SetFolderColor { path: PathBuf, rgb: Option<[u8; 3]> },
    AddToShelf(PathBuf),
    CopyOrCut { op: ClipboardOp, path: PathBuf },
    Duplicate(PathBuf),
    CompressZip(PathBuf),
    CompressZipEncrypted(PathBuf),
    ExtractArchive { archive: PathBuf, to_subdir: bool },
    ExtractArchiveEntry { archive: PathBuf, inner: String },
    CopyPaths(PathBuf),
    Rename { target: PathBuf, name: String },
    BatchRename(PathBuf),
    OpenTerminal(PathBuf),
    Delete { path: PathBuf, permanent: bool },
    Properties(PathBuf),
}

#[derive(Debug, Clone)]
enum PasswordAction {
    Compress { sources: Vec<PathBuf>, dest: PathBuf },
    Extract { archive: PathBuf, dest: PathBuf },
    Open { archive: PathBuf },
}

/// What a background staging worker's result should do when delivered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StagePurpose {
    Preview,
    Open,
}

/// Result channel of a background archive-entry staging worker.
type StageChannel = std::sync::mpsc::Receiver<Result<PathBuf, String>>;

#[derive(Debug, Clone)]
enum ModalState {
    None,
    NewFolder { parent: PathBuf, name: String },
    NewFile { parent: PathBuf, name: String },
    Rename { target: PathBuf, new_name: String },
    BatchRename { targets: Vec<PathBuf>, opts: BatchRenameOptions },
    OpenWith { target: PathBuf, cmd: String },
    ConfirmDelete { paths: Vec<PathBuf>, permanent: bool },
    Properties(ItemProperties),
    DiskProperties(DriveInfo),
    Password { action: PasswordAction, input: String },
    Settings,
}

pub struct VektorApp {
    settings: AppSettings,
    index_mgr: IndexManager,
    job_mgr: JobManager,
    preview: PreviewManager,
    os_icons: OsIconCache,
    thumbs: ThumbCache,
    updater: UpdateManager,
    update_status: UpdateStatus,
    pending_props: Option<PendingProperties>,
    pending_folder_sizes: Option<PendingFolderSizes>,
    rename_undo_stack: Vec<Vec<(PathBuf, PathBuf)>>,
    watcher_warn_shown: bool,
    tabs: Vec<TabState>,
    active_tab: usize,
    drives: Vec<DriveInfo>,
    standard_folders: Vec<StandardFolder>,
    last_drive_refresh: Instant,
    /// Receiver for the result of an in-flight async volume eject. `None` when
    /// no eject is running. Eject shells out to a blocking platform tool, so it
    /// runs on a worker thread and the result is polled here (see
    /// `poll_eject_result`) to keep the UI responsive.
    eject_rx: Option<std::sync::mpsc::Receiver<Result<(), String>>>,
    clipboard: Option<FileClipboard>,
    clipboard_os_snapshot: Vec<PathBuf>,
    os_clipboard_has_files: bool,
    /// OS clipboard paths already consumed by a cut-paste. The platform
    /// clipboard cannot be cleared from here, so a second Cmd+V would
    /// otherwise paste the (stale) paths as a copy and duplicate the
    /// remainder; this list makes that retry a no-op.
    os_clipboard_consumed: Vec<PathBuf>,
    was_window_focused: bool,
    editing_address: bool,
    address_input: String,
    focus_search_next: bool,
    focus_address_next: bool,
    focus_modal_next: bool,
    scroll_to_selected_next: bool,
    modal: ModalState,
    new_root_input: String,
    status_notice: Option<(String, bool, Instant)>,
    fonts_configured: bool,
    cjk_font_rx: Option<std::sync::mpsc::Receiver<FontDefinitions>>,
    marquee: Option<MarqueeDrag>,
    marquee_candidate: Option<MarqueeCandidate>,
    internal_drag: Option<InternalDrag>,
    drop_hover_dir: Option<PathBuf>,
    pane_drop_zones: [Option<(ActivePane, egui::Rect, PathBuf)>; 2],
    pane_hover_rects: [Option<(ActivePane, egui::Rect)>; 2],
    shelf_drop_rect: Option<egui::Rect>,
    open_with_cache: Option<(PathBuf, Vec<AppChoice>)>,
    pending_open_with_picker: Option<PathBuf>,
    archive_temp_dir: PathBuf,
    /// Passwords for archives unlocked during this session (keyed by archive
    /// path). Memory-only; never persisted.
    archive_passwords: HashMap<PathBuf, String>,
    /// Memoized `archive::zip_is_encrypted` results keyed by
    /// (mtime, length), so the preview panel does not re-parse the central
    /// directory on every repaint and a replaced file is re-checked.
    zip_encrypted_cache: HashMap<PathBuf, (u64, u64, bool)>,
    /// In-flight background staging of an archive entry:
    /// (generation, purpose, result receiver). Only the newest generation is
    /// applied; see `spawn_stage_worker`.
    pending_stage: Option<(u64, StagePurpose, StageChannel)>,
    stage_generation: u64,
    pending_dirty_dirs: HashSet<PathBuf>,
    pending_dirty_overflow: bool,
    dirty_debounce_since: Option<Instant>,
    last_dir_auto_refresh: Instant,
    popup_open_on_entry: bool,
    settings_tab: SettingsTab,
    #[cfg(target_os = "linux")]
    default_fm: DefaultFileManager,
    editing_gradient_end: bool,
    #[cfg(target_os = "macos")]
    full_disk_access: FullDiskAccessState,
}

impl VektorApp {
    pub fn new(cc: &eframe::CreationContext<'_>, initial_path: Option<PathBuf>) -> Self {
        let settings = AppSettings::load();
        let need_cjk = settings.language.needs_cjk_fallback();
        configure_fonts(&cc.egui_ctx, need_cjk);
        let cjk_font_rx = if !need_cjk {
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                if let Some(fonts) = build_font_definitions(true) {
                    let _ = tx.send(fonts);
                }
            });
            Some(rx)
        } else {
            None
        };
        apply_theme(&cc.egui_ctx, settings.theme, settings.accent);

        let mut initial_select: Option<PathBuf> = None;
        let start_loc = if let Some(raw_p) = initial_path {
            let p = std::fs::canonicalize(&raw_p)
                .map(|c| fs_ops::strip_windows_verbatim(&c))
                .unwrap_or_else(|_| {
                    let abs = if raw_p.is_absolute() {
                        raw_p
                    } else {
                        std::env::current_dir()
                            .map(|cwd| cwd.join(&raw_p))
                            .unwrap_or(raw_p)
                    };
                    fs_ops::strip_windows_verbatim(&abs)
                });
            if p.is_dir() {
                Location::Folder(p)
            } else if p.exists() {
                if let Some(parent) = p.parent() {
                    initial_select = Some(p.clone());
                    Location::Folder(parent.to_path_buf())
                } else {
                    Location::Home
                }
            } else {
                Location::Home
            }
        } else {
            match &settings.start_view {
                StartView::Home => Location::Home,
                StartView::LastFolder => settings
                    .last_folder
                    .clone()
                    .filter(|p| p.is_dir())
                    .map(Location::Folder)
                    .unwrap_or(Location::Home),
                StartView::Custom(p) => {
                    if p.is_dir() {
                        Location::Folder(p.clone())
                    } else {
                        Location::Home
                    }
                }
            }
        };

        let index_mgr = IndexManager::new(settings.indexed_roots.clone());
        let wake_ctx = cc.egui_ctx.clone();
        index_mgr.set_wake_callback(move || {
            wake_ctx.request_repaint();
        });
        let mut first_tab = TabState::new(start_loc);
        if let Some(sel) = initial_select {
            first_tab.left.selected.insert(sel);
        }
        reload_pane_dir(&mut first_tab.left, &settings);

        let address_input = match &first_tab.left.location {
            Location::Home => String::new(),
            Location::Folder(p) => p.to_string_lossy().to_string(),
            Location::Archive { archive, inner } => {
                if inner.is_empty() {
                    archive.to_string_lossy().to_string()
                } else {
                    format!("{}::{inner}", archive.to_string_lossy())
                }
            }
        };

        let updater = UpdateManager::new();
        updater.maybe_schedule_startup_check(
            settings.auto_update,
            settings.last_update_check_secs,
            settings.include_dev_updates,
        );
        let update_status = updater.status();
        let initial_os_clip = dnd::get_clipboard_files();

        Self {
            settings,
            index_mgr,
            job_mgr: JobManager::new(),
            preview: PreviewManager::new(),
            os_icons: OsIconCache::new(),
            thumbs: ThumbCache::new(),
            updater,
            update_status,
            pending_props: None,
            pending_folder_sizes: None,
            rename_undo_stack: Vec::new(),
            watcher_warn_shown: false,
            tabs: vec![first_tab],
            active_tab: 0,
            drives: drives::list_drives(),
            standard_folders: drives::standard_folders(),
            last_drive_refresh: Instant::now(),
            eject_rx: None,
            clipboard: None,
            clipboard_os_snapshot: Vec::new(),
            os_clipboard_has_files: !initial_os_clip.is_empty(),
            os_clipboard_consumed: Vec::new(),
            was_window_focused: true,
            editing_address: false,
            address_input,
            focus_search_next: false,
            focus_address_next: false,
            focus_modal_next: false,
            scroll_to_selected_next: false,
            modal: ModalState::None,
            new_root_input: String::new(),
            status_notice: None,
            fonts_configured: true,
            cjk_font_rx,
            marquee: None,
            marquee_candidate: None,
            internal_drag: None,
            drop_hover_dir: None,
            pane_drop_zones: [None, None],
            pane_hover_rects: [None, None],
            shelf_drop_rect: None,
            open_with_cache: None,
            pending_open_with_picker: None,
            archive_temp_dir: crate::settings::app_data_dir()
                .join("tmp")
                .join(format!("arc_{}", std::process::id())),
            archive_passwords: HashMap::new(),
            zip_encrypted_cache: HashMap::new(),
            pending_stage: None,
            stage_generation: 0,
            pending_dirty_dirs: HashSet::new(),
            pending_dirty_overflow: false,
            dirty_debounce_since: None,
            last_dir_auto_refresh: Instant::now(),
            popup_open_on_entry: false,
            settings_tab: SettingsTab::Appearance,
            #[cfg(target_os = "linux")]
            default_fm: detect_default_file_manager(),
            editing_gradient_end: false,
            #[cfg(target_os = "macos")]
            full_disk_access: detect_macos_full_disk_access(),
        }
    }

    fn ui_lang(&self) -> Language {
        self.settings.language
    }

    fn tr(&self, key: &str) -> &'static str {
        i18n::tr(self.settings.language, key)
    }

    fn tf(&self, key: &str, args: &[(&str, Arg<'_>)]) -> String {
        i18n::tf(self.settings.language, key, args)
    }

    fn set_notice(&mut self, msg: impl Into<String>, is_error: bool) {
        self.status_notice = Some((msg.into(), is_error, Instant::now()));
    }

    fn trigger_update_restart(&mut self, ctx: &Context) {
        match self.updater.apply_ready_update(true) {
            Ok(true) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Ok(false) => self.set_notice(
                self.tr("notice-update-not-ready"),
                false,
            ),
            Err(err) => {
                self.update_status = UpdateStatus::Error(err.clone());
                self.set_notice(err, true);
            }
        }
    }

    fn save_settings(&mut self) {
        if let Err(e) = self.settings.save() {
            self.set_notice(e, true);
        }
    }

    fn sync_address_from_active(&mut self) {
        self.address_input = match &self.tabs[self.active_tab].active().location {
            Location::Home => String::new(),
            Location::Folder(p) => p.to_string_lossy().to_string(),
            Location::Archive { archive, inner } => {
                if inner.is_empty() {
                    archive.to_string_lossy().to_string()
                } else {
                    format!("{}::{inner}", archive.to_string_lossy())
                }
            }
        };
    }

    fn begin_address_edit(&mut self) {
        self.sync_address_from_active();
        self.editing_address = true;
        self.focus_address_next = true;
    }

    fn navigate_to(&mut self, loc: Location) {
        self.marquee = None;
        self.marquee_candidate = None;
        self.internal_drag = None;
        let idx = self.active_tab;
        let tab = &mut self.tabs[idx];
        tab.active_mut().navigate_to(loc.clone(), &self.settings);
        tab.search_query.clear();
        tab.search_response = None;
        tab.search_selected = None;
        tab.search_multi.clear();
        tab.search_anchor = None;
        tab.last_search_key.clear();
        self.editing_address = false;
        self.sync_address_from_active();
        if let Location::Folder(ref p) = loc {
            self.settings.last_folder = Some(p.clone());
            let _ = self.settings.save();
        }
    }

    fn navigate_and_select(&mut self, dir: PathBuf, select_target: PathBuf) {
        self.navigate_to(Location::Folder(dir));
        let pane = self.tabs[self.active_tab].active_mut();
        pane.selected.clear();
        pane.selected.insert(select_target.clone());
        pane.selection_anchor = Some(select_target.clone());
        if self.preview.open {
            self.preview.request_for(select_target);
        }
    }

    fn go_back(&mut self) {
        if !self.tabs[self.active_tab].search_query.trim().is_empty() {
            let tab = &mut self.tabs[self.active_tab];
            tab.search_query.clear();
            tab.search_response = None;
            tab.search_selected = None;
            tab.search_multi.clear();
            tab.search_anchor = None;
            self.marquee = None;
            self.marquee_candidate = None;
            self.internal_drag = None;
            self.silent_refresh_active_tab();
            return;
        }
        let changed = self.tabs[self.active_tab]
            .active_mut()
            .go_back(&self.settings);
        if changed {
            self.marquee = None;
            self.marquee_candidate = None;
            self.internal_drag = None;
            let tab = &mut self.tabs[self.active_tab];
            tab.search_query.clear();
            tab.search_response = None;
            tab.search_selected = None;
            tab.search_multi.clear();
            tab.search_anchor = None;
            self.sync_address_from_active();
        }
    }

    fn go_forward(&mut self) {
        let changed = self.tabs[self.active_tab]
            .active_mut()
            .go_forward(&self.settings);
        if changed {
            self.marquee = None;
            self.marquee_candidate = None;
            self.internal_drag = None;
            let tab = &mut self.tabs[self.active_tab];
            tab.search_query.clear();
            tab.search_response = None;
            tab.search_selected = None;
            tab.search_multi.clear();
            tab.search_anchor = None;
            self.sync_address_from_active();
        }
    }

    fn go_up(&mut self) {
        let next = match &self.tabs[self.active_tab].active().location {
            Location::Home => None,
            Location::Folder(p) => match p.parent() {
                Some(parent) => Some(Location::Folder(parent.to_path_buf())),
                None => Some(Location::Home),
            },
            Location::Archive { archive, inner } => {
                if let Some((parent_inner, _)) = inner.rsplit_once('/') {
                    Some(Location::Archive {
                        archive: archive.clone(),
                        inner: parent_inner.to_string(),
                    })
                } else if !inner.is_empty() {
                    Some(Location::Archive {
                        archive: archive.clone(),
                        inner: String::new(),
                    })
                } else {
                    match archive.parent() {
                        Some(p) => Some(Location::Folder(p.to_path_buf())),
                        None => Some(Location::Home),
                    }
                }
            }
        };
        if let Some(loc) = next {
            self.navigate_to(loc);
        }
    }

    fn toggle_split_view(&mut self) {
        // Toggling the split can remove the pane a marquee/drag is attached
        // to; that pane would never render again to clear the state, so drop
        // it here (same as open_new_tab/close_tab). Otherwise the marquee
        // stays active forever, blocking auto-refresh and new selections.
        self.marquee = None;
        self.marquee_candidate = None;
        self.internal_drag = None;
        let tab = &mut self.tabs[self.active_tab];
        if tab.right.is_some() {
            if tab.active_pane == ActivePane::Right
                && let Some(right_pane) = tab.right.take()
            {
                tab.left = right_pane;
            } else {
                tab.right = None;
            }
            tab.active_pane = ActivePane::Left;
        } else {
            let mut rp = PaneState::new(tab.left.location.clone());
            reload_pane_dir(&mut rp, &self.settings);
            tab.right = Some(rp);
            tab.active_pane = ActivePane::Right;
        }
        self.editing_address = false;
        self.sync_address_from_active();
    }

    fn open_new_tab(&mut self, loc: Location) {
        self.marquee = None;
        self.marquee_candidate = None;
        self.internal_drag = None;
        let mut tab = TabState::new(loc);
        reload_pane_dir(&mut tab.left, &self.settings);
        self.tabs.push(tab);
        self.active_tab = self.tabs.len() - 1;
        self.editing_address = false;
        self.sync_address_from_active();
    }

    fn close_tab(&mut self, idx: usize) {
        if self.tabs.len() <= 1 {
            return;
        }
        self.marquee = None;
        self.marquee_candidate = None;
        self.internal_drag = None;
        let closed = self.tabs.remove(idx);
        if let Some(ref ps) = closed.pending_search {
            ps.cancel.store(true, Ordering::Relaxed);
        }
        if idx < self.active_tab {
            self.active_tab = self.active_tab.saturating_sub(1);
        } else if self.active_tab >= self.tabs.len() {
            self.active_tab = self.tabs.len() - 1;
        }
        self.sync_address_from_active();
    }

    fn refresh_active_tab(&mut self) {
        self.refresh_drives_and_check_ejected();
        let tab = &mut self.tabs[self.active_tab];
        tab.last_search_key.clear();
        tab.cached_candidates_filter_key.clear();
        tab.cached_candidates = Arc::new(Vec::new());
        reload_pane_dir(&mut tab.left, &self.settings);
        if let Some(ref mut right) = tab.right {
            reload_pane_dir(right, &self.settings);
        }
    }

    /// Kick off a volume eject on a worker thread so the blocking platform tool
    /// call (`diskutil`/`eject`/PowerShell) doesn't freeze the UI frame. The
    /// result is delivered over a channel and picked up by `poll_eject_result`.
    /// A no-op if an eject is already in flight, so rapid clicks can't stack.
    fn spawn_eject(&mut self, mount: PathBuf) {
        if self.eject_rx.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            // catch_unwind so a panic still delivers a result; otherwise the
            // channel would disconnect and the notice would never appear.
            let result =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    drives::eject_volume(&mount)
                }));
            let result = result.unwrap_or_else(|_| {
                Err(String::from("The eject operation failed unexpectedly"))
            });
            let _ = tx.send(result);
        });
        self.eject_rx = Some(rx);
    }

    /// Poll the in-flight eject result. On completion show the notice and
    /// refresh the drive list (which also recovers panes that lived on the
    /// ejected volume).
    fn poll_eject_result(&mut self) {
        let result = {
            let Some(rx) = self.eject_rx.as_ref() else {
                return;
            };
            match rx.try_recv() {
                Ok(result) => Some(result),
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => Some(Err(String::from(
                    "The eject operation failed unexpectedly",
                ))),
            }
        };
        self.eject_rx = None;
        let Some(result) = result else { return };
        match result {
            Ok(()) => self.set_notice(self.tr("notice-ejected"), false),
            Err(e) => self.set_notice(e, true),
        }
        self.refresh_drives_and_check_ejected();
    }

    fn refresh_drives_and_check_ejected(&mut self) {
        let new_drives = drives::list_drives();
        let new_mounts: HashSet<&Path> =
            new_drives.iter().map(|d| d.mount_point.as_path()).collect();
        let vanished: Vec<PathBuf> = self
            .drives
            .iter()
            .filter(|d| {
                d.mount_point != Path::new("/") && !new_mounts.contains(d.mount_point.as_path())
            })
            .map(|d| d.mount_point.clone())
            .collect();
        self.drives = new_drives;
        self.last_drive_refresh = Instant::now();

        if vanished.is_empty() {
            return;
        }
        let mut recovered = false;
        for tab in &mut self.tabs {
            for pane in std::iter::once(&mut tab.left).chain(tab.right.iter_mut()) {
                let on_vanished = match &pane.location {
                    Location::Folder(p) => vanished.iter().any(|m| p.starts_with(m)),
                    Location::Archive { archive, .. } => {
                        vanished.iter().any(|m| archive.starts_with(m))
                    }
                    Location::Home => false,
                };
                if on_vanished && pane.recover_from_unavailable(&self.settings) {
                    recovered = true;
                }
            }
        }
        if recovered {
            self.sync_address_from_active();
            if self.preview.open
                && self
                    .preview
                    .target_path
                    .as_ref()
                    .is_some_and(|p| vanished.iter().any(|m| p.starts_with(m)))
            {
                self.preview.clear_content();
            }
            self.set_notice(self.tr("notice-location-unavailable"), false);
        }
    }

    fn refresh_all_folder_tabs(&mut self) {
        for tab in &mut self.tabs {
            reload_pane_dir(&mut tab.left, &self.settings);
            if let Some(ref mut right) = tab.right {
                reload_pane_dir(right, &self.settings);
            }
        }
    }

    fn silent_refresh_active_tab(&mut self) {
        if self.internal_drag.is_some() || self.marquee.is_some() {
            return;
        }
        let tab = &mut self.tabs[self.active_tab];
        silent_reload_pane_dir(&mut tab.left, &self.settings);
        if let Some(ref mut right) = tab.right {
            silent_reload_pane_dir(right, &self.settings);
        }
        self.last_dir_auto_refresh = Instant::now();
    }

    fn resort_all_folder_tabs(&mut self) {
        for tab in &mut self.tabs {
            fs_ops::sort_items(
                &mut tab.left.items,
                self.settings.sort_by,
                self.settings.sort_asc,
                self.settings.folders_first,
            );
            if let Some(ref mut right) = tab.right {
                fs_ops::sort_items(
                    &mut right.items,
                    self.settings.sort_by,
                    self.settings.sort_asc,
                    self.settings.folders_first,
                );
            }
        }
    }

    fn toggle_sort_column(&mut self, field: SortField) {
        if self.settings.sort_by == field {
            self.settings.sort_asc = !self.settings.sort_asc;
        } else {
            self.settings.sort_by = field;
            self.settings.sort_asc = !matches!(field, SortField::Modified | SortField::Size);
        }
        self.save_settings();
        self.resort_all_folder_tabs();
    }

    fn active_folder_path(&self) -> Option<PathBuf> {
        match &self.tabs[self.active_tab].active().location {
            Location::Folder(p) => Some(p.clone()),
            Location::Home | Location::Archive { .. } => None,
        }
    }

    fn is_in_archive(&self) -> bool {
        matches!(
            self.tabs[self.active_tab].active().location,
            Location::Archive { .. }
        )
    }

    fn has_paste_available(&self) -> bool {
        self.clipboard.is_some() || self.os_clipboard_has_files
    }

    fn refresh_os_clipboard_flag(&mut self) {
        self.os_clipboard_has_files = !dnd::get_clipboard_files().is_empty();
    }

    fn start_folder_size_scan(&mut self) {
        let Some(dir) = self.active_folder_path() else {
            return;
        };
        if let Some(ref prev) = self.pending_folder_sizes {
            prev.cancel.store(true, Ordering::Relaxed);
        }
        let subdirs: Vec<PathBuf> = self.tabs[self.active_tab]
            .active()
            .items
            .iter()
            .filter(|it| it.is_dir)
            .map(|it| it.path.clone())
            .collect();
        if subdirs.is_empty() {
            let max_file = self.tabs[self.active_tab]
                .active()
                .items
                .iter()
                .map(|it| it.size)
                .max()
                .unwrap_or(0);
            self.tabs[self.active_tab].active_mut().folder_size_max = max_file;
            self.pending_folder_sizes = None;
            return;
        }
        self.pending_folder_sizes = Some(jobs::spawn_calculate_folder_sizes(dir, subdirs));
    }

    fn active_selected_paths(&self) -> Vec<PathBuf> {
        let tab = &self.tabs[self.active_tab];
        if !tab.search_query.trim().is_empty() {
            if !tab.search_multi.is_empty() {
                if let Some(ref resp) = tab.search_response {
                    let ordered: Vec<PathBuf> = resp
                        .hits
                        .iter()
                        .filter(|h| tab.search_multi.contains(&h.full_path))
                        .map(|h| h.full_path.clone())
                        .collect();
                    if !ordered.is_empty() {
                        return ordered;
                    }
                }
                return tab.search_multi.iter().cloned().collect();
            }
            return tab.search_selected.iter().cloned().collect();
        }
        let pane = tab.active();
        let ordered: Vec<PathBuf> = pane
            .items
            .iter()
            .filter(|it| pane.selected.contains(&it.path))
            .map(|it| it.path.clone())
            .collect();
        if !ordered.is_empty() {
            return ordered;
        }
        pane.selected.iter().cloned().collect()
    }

    fn current_preview_candidate(&self) -> Option<PathBuf> {
        let sel = self.active_selected_paths();
        if let Some(first) = sel.into_iter().next() {
            return Some(first);
        }
        let tab = &self.tabs[self.active_tab];
        if !tab.search_query.trim().is_empty() {
            return tab
                .search_response
                .as_ref()
                .and_then(|r| r.hits.first())
                .map(|h| h.full_path.clone());
        }
        tab.active().items.first().map(|it| it.path.clone())
    }

    /// Requests a preview for a pane item path. Inside an archive the item
    /// paths are virtual names relative to the archive, so they must be
    /// staged first — exactly like the mouse-click path does — otherwise the
    /// preview tries to read them relative to the process CWD and fails.
    fn request_preview_for_item(&mut self, path: &Path) {
        if !self.preview.open {
            return;
        }
        let archive = if path.is_relative() {
            match &self.tabs[self.active_tab].active().location {
                Location::Archive { archive, .. } => Some(archive.clone()),
                _ => None,
            }
        } else {
            None
        };
        match archive {
            Some(archive) => {
                // Directories are not previewed inside archives, matching
                // the mouse-click path.
                let is_dir = self.tabs[self.active_tab]
                    .active()
                    .items
                    .iter()
                    .any(|it| it.path == *path && it.is_dir);
                if !is_dir {
                    self.preview_archive_entry(&archive, &path.to_string_lossy());
                }
            }
            None => self.preview.request_for(path.to_path_buf()),
        }
    }

    fn toggle_preview(&mut self) {
        if self.preview.open {
            self.preview.close();
            return;
        }
        self.preview.open = true;
        if let Some(path) = self.current_preview_candidate() {
            self.request_preview_for_item(&path);
        }
    }

    fn copy_selected(&mut self, op: ClipboardOp) {
        if self.is_in_archive() && self.tabs[self.active_tab].search_query.trim().is_empty() {
            return;
        }
        let paths = self.active_selected_paths();
        if paths.is_empty() {
            return;
        }
        let count = paths.len();
        if dnd::set_clipboard_files(&paths) {
            self.clipboard_os_snapshot = paths.clone();
            self.os_clipboard_has_files = true;
            // A fresh Vektor copy/cut replaces whatever a previous
            // cut-paste consumed.
            self.os_clipboard_consumed.clear();
        } else {
            self.clipboard_os_snapshot.clear();
        }
        self.clipboard = Some(FileClipboard { op, paths });
        let key = match op {
            ClipboardOp::Copy => "notice-clipboard-copied",
            ClipboardOp::Cut => "notice-clipboard-cut",
        };
        let msg = self.tf(key, &[("count", Arg::Int(count as u64))]);
        self.set_notice(msg, false);
    }

    fn paste_into_active(&mut self) {
        let Some(dest) = self.active_folder_path() else {
            return;
        };
        let os_files = dnd::get_clipboard_files();
        self.os_clipboard_has_files = !os_files.is_empty();

        let clip = if !os_files.is_empty() {
            if let Some(ref internal) = self.clipboard
                && self.clipboard_os_snapshot == os_files
            {
                internal.clone()
            } else if os_files == self.os_clipboard_consumed {
                // These paths were already consumed by a cut-paste; the OS
                // clipboard still lists them but there is nothing left to
                // paste (retrying would duplicate the remainder).
                return;
            } else {
                FileClipboard {
                    op: ClipboardOp::Copy,
                    paths: os_files,
                }
            }
        } else if let Some(internal) = self.clipboard.clone() {
            internal
        } else {
            return;
        };

        let is_cut = clip.op == ClipboardOp::Cut;
        let consumed_paths = clip.paths.clone();
        self.job_mgr.spawn_paste(clip, dest);
        if is_cut {
            self.clipboard = None;
            self.clipboard_os_snapshot.clear();
            // Remember what the cut-paste consumed: the platform clipboard
            // keeps the paths, so this stops a second Cmd+V from pasting the
            // remainder as a copy.
            self.os_clipboard_consumed = consumed_paths;
        }
    }

    fn request_properties(&mut self, path: PathBuf) {
        self.pending_props = Some(jobs::spawn_inspect_properties(path));
    }

    fn apply_relocated_paths(&mut self, pairs: &[(PathBuf, PathBuf)]) {
        if pairs.is_empty() {
            return;
        }
        if self.settings.relocate_paths(pairs) {
            self.save_settings();
        }
    }

    fn undo_last_rename(&mut self) {
        let Some(batch) = self.rename_undo_stack.pop() else {
            return;
        };
        let mut restored_paths = Vec::with_capacity(batch.len());
        let mut undone_reversed = Vec::with_capacity(batch.len());
        if batch.len() == 1 {
            let (current_path, original_path) = batch.into_iter().next().unwrap();
            match fs_ops::undo_rename(&current_path, &original_path) {
                Ok(restored) => {
                    undone_reversed.push((current_path, original_path));
                    restored_paths.push(restored);
                }
                Err(e) => {
                    self.set_notice(e, true);
                    return;
                }
            }
        } else {
            let undo_plan: Vec<fs_ops::BatchRenameRow> = batch
                .iter()
                .map(|(current_path, original_path)| {
                    let old_name = current_path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let new_name = original_path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let changed = old_name != new_name;
                    fs_ops::BatchRenameRow {
                        src: current_path.clone(),
                        old_name,
                        new_name,
                        conflict: None,
                        changed,
                    }
                })
                .collect();
            match fs_ops::execute_batch_rename(&undo_plan) {
                Ok(done) => {
                    for (restored, prev_cur) in done {
                        undone_reversed.push((prev_cur, restored.clone()));
                        restored_paths.push(restored);
                    }
                }
                Err(e) => {
                    self.set_notice(e, true);
                    return;
                }
            }
        }
        self.apply_relocated_paths(&undone_reversed);
        self.refresh_all_folder_tabs();
        if let Some(first) = restored_paths.first().cloned() {
            let pane = self.tabs[self.active_tab].active_mut();
            pane.selected = restored_paths.into_iter().collect();
            pane.selection_anchor = Some(first.clone());
            if self.preview.open {
                self.preview.request_for(first);
            }
        }
        self.set_notice(self.tr("notice-rename-undone"), false);
    }

    fn move_selection_by(&mut self, delta: isize) {
        let tab = &mut self.tabs[self.active_tab];
        let mut newly_selected: Option<PathBuf> = None;

        if !tab.search_query.trim().is_empty() {
            if let Some(ref resp) = tab.search_response
                && !resp.hits.is_empty()
            {
                let mut cur_idx = tab
                    .search_selected
                    .as_ref()
                    .and_then(|p| resp.hits.iter().position(|h| &h.full_path == p));
                // Move from the edge of the multi-selection in the travel
                // direction, so arrows leave the selection instead of
                // landing back inside it.
                if !tab.search_multi.is_empty() {
                    let multi_idx: Vec<usize> = resp
                        .hits
                        .iter()
                        .enumerate()
                        .filter(|(_, h)| tab.search_multi.contains(&h.full_path))
                        .map(|(i, _)| i)
                        .collect();
                    if !multi_idx.is_empty() {
                        cur_idx = Some(if delta >= 0 {
                            multi_idx[multi_idx.len() - 1]
                        } else {
                            multi_idx[0]
                        });
                    }
                }
                let next_idx = match cur_idx {
                    Some(i) => (i as isize + delta).clamp(0, resp.hits.len() as isize - 1) as usize,
                    None => if delta >= 0 { 0 } else { resp.hits.len() - 1 },
                };
                let target = resp.hits[next_idx].full_path.clone();
                tab.search_selected = Some(target.clone());
                tab.search_multi.clear();
                tab.search_multi.insert(target.clone());
                tab.search_anchor = Some(target.clone());
                newly_selected = Some(target);
            }
        } else {
            let pane = tab.active_mut();
            if !pane.items.is_empty() {
                // Move from the edge of the selection in the travel
                // direction, so arrows leave a multi-selection instead of
                // landing back inside it.
                let selected_idx: Vec<usize> = pane
                    .items
                    .iter()
                    .enumerate()
                    .filter(|(_, it)| pane.selected.contains(&it.path))
                    .map(|(i, _)| i)
                    .collect();
                let cur_idx = if delta >= 0 {
                    selected_idx.last().copied()
                } else {
                    selected_idx.first().copied()
                };
                let next_idx = match cur_idx {
                    Some(i) => (i as isize + delta).clamp(0, pane.items.len() as isize - 1) as usize,
                    None => if delta >= 0 { 0 } else { pane.items.len() - 1 },
                };
                let target = pane.items[next_idx].path.clone();
                pane.selected.clear();
                pane.selected.insert(target.clone());
                pane.selection_anchor = Some(target.clone());
                newly_selected = Some(target);
            }
        }

        if let Some(p) = newly_selected {
            self.scroll_to_selected_next = true;
            self.request_preview_for_item(&p);
        }
    }

    fn open_modal(&mut self, modal: ModalState) {
        self.focus_modal_next = matches!(
            modal,
            ModalState::NewFolder { .. }
                | ModalState::NewFile { .. }
                | ModalState::Rename { .. }
                | ModalState::OpenWith { .. }
                | ModalState::Password { .. }
        );
        self.modal = modal;
    }

    fn poll_background_work(&mut self, ctx: &Context) {
        let mut any_pending = false;

        // Deliver a finished in-archive staging worker (see
        // preview_archive_entry / open_archive_entry). Stale generations
        // (the user moved on to another entry) are dropped silently.
        let stage_ready = match self.pending_stage.as_ref() {
            Some((generation, purpose, rx)) => match rx.try_recv() {
                Ok(res) => Some((*generation, *purpose, Some(res))),
                Err(std::sync::mpsc::TryRecvError::Empty) => None,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    Some((*generation, *purpose, None))
                }
            },
            None => None,
        };
        if let Some((generation, purpose, res)) = stage_ready {
            self.pending_stage = None;
            if generation == self.stage_generation {
                match res {
                    Some(Ok(staged)) => match purpose {
                        StagePurpose::Preview => self.preview.request_for(staged),
                        StagePurpose::Open => {
                            if let Err(e) = fs_ops::open_with_system(&staged) {
                                self.set_notice(e, true);
                            }
                        }
                    },
                    Some(Err(e)) => self.set_notice(e, true),
                    None => {}
                }
            }
        }
        if self.pending_stage.is_some() {
            // Keep repainting so a finished worker is delivered promptly
            // even when nothing else triggers a repaint.
            any_pending = true;
        }

        let mut any_changed = false;
        let mut any_unavailable = false;
        for tab in &mut self.tabs {
            let (p_left, ch_left, unavail_left) = poll_pane_read(&mut tab.left);
            any_pending |= p_left;
            any_changed |= ch_left;
            if unavail_left && tab.left.recover_from_unavailable(&self.settings) {
                any_unavailable = true;
            }
            if let Some(ref mut right) = tab.right {
                let (p_right, ch_right, unavail_right) = poll_pane_read(right);
                any_pending |= p_right;
                any_changed |= ch_right;
                if unavail_right && right.recover_from_unavailable(&self.settings) {
                    any_unavailable = true;
                }
            }
            if let Some(ref ps) = tab.pending_search {
                if !ps.done.load(Ordering::Acquire) {
                    any_pending = true;
                } else if let Some(finished) = tab.pending_search.take() {
                    let is_current = finished.generation == tab.search_gen
                        && !finished.cancel.load(Ordering::Relaxed);
                    let outcome = if is_current {
                        match finished.result.lock() {
                            Ok(mut guard) => guard.take(),
                            Err(_) => None,
                        }
                    } else {
                        None
                    };
                    if let Some((resp, new_cands)) = outcome {
                        tab.search_response = Some(resp);
                        tab.last_search_key = finished.key;
                        tab.last_index_gen = finished.index_gen;
                        tab.cached_candidates_raw = finished.raw_query;
                        tab.cached_candidates_filter_key = finished.base_filter_key;
                        tab.cached_candidates = Arc::new(new_cands);
                        tab.cached_content_mode = tab.search_content_mode;
                    } else if is_current {
                        // Finished but produced no result (search panic or a
                        // poisoned index lock). Mark the key as handled so
                        // update_search_if_needed doesn't spawn a fresh thread
                        // every frame; previous results stay on screen instead
                        // of the UI spinning forever.
                        tab.last_search_key = finished.key;
                        tab.last_index_gen = finished.index_gen;
                    }
                }
            }
        }
        if self.index_mgr.is_scanning.load(Ordering::Relaxed)
            || self.index_mgr.is_loading_cache.load(Ordering::Relaxed)
        {
            any_pending = true;
        }

        if self.preview.poll(ctx) {
            any_pending = true;
        }
        if self.os_icons.poll(ctx) {
            any_pending = true;
        }
        if self.settings.show_media_thumbnails
            && (self.thumbs.poll(ctx) || self.thumbs.has_pending())
        {
            any_pending = true;
        }
        let upd_poll = self.updater.poll();
        if let Some(ts) = upd_poll.checked_secs {
            self.settings.last_update_check_secs = ts;
            let _ = self.settings.save();
        }
        self.update_status = upd_poll.status;
        if matches!(
            self.update_status,
            UpdateStatus::Checking | UpdateStatus::Downloading { .. }
        ) {
            any_pending = true;
        }

        if let Some(ref pfs) = self.pending_folder_sizes {
            if let Ok(map) = pfs.sizes.try_lock() {
                let target_dir = pfs.dir.clone();
                let pane = self.tabs[self.active_tab].active_mut();
                if matches!(&pane.location, Location::Folder(d) if d == &target_dir) {
                    let mut changed = false;
                    for (sub, sz) in map.iter() {
                        if pane.folder_sizes.insert(sub.clone(), *sz) != Some(*sz) {
                            changed = true;
                        }
                    }
                    if changed {
                        let mut max_b = 0u64;
                        for it in &mut pane.items {
                            if it.is_dir
                                && let Some(&dsz) = pane.folder_sizes.get(&it.path)
                            {
                                it.size = dsz;
                            }
                            if it.size > max_b {
                                max_b = it.size;
                            }
                        }
                        pane.folder_size_max = max_b;
                    }
                }
            }
            if pfs.done.load(Ordering::Acquire) {
                self.pending_folder_sizes = None;
                if self.settings.sort_by == SortField::Size {
                    self.resort_all_folder_tabs();
                }
            } else {
                any_pending = true;
            }
        }

        let mut finished_props = None;
        if let Some(ref pp) = self.pending_props {
            if pp.done.load(Ordering::Acquire) {
                if let Ok(mut guard) = pp.result.lock() {
                    finished_props = guard.take();
                }
                self.pending_props = None;
            } else {
                any_pending = true;
            }
        }
        if let Some(res) = finished_props {
            match res {
                Ok(props) => self.modal = ModalState::Properties(props),
                Err(e) => self.set_notice(e, true),
            }
        }

        let warn_msg = if !self.watcher_warn_shown {
            self.index_mgr
                .watcher_warning
                .try_read()
                .ok()
                .and_then(|g| g.clone())
        } else {
            None
        };
        if let Some(msg) = warn_msg {
            self.watcher_warn_shown = true;
            self.set_notice(msg, true);
        }

        let completed = self.job_mgr.take_completed();
        if !completed.is_empty() {
            let ui_lang = self.ui_lang();
            self.refresh_all_folder_tabs();
            let mut had_delete_or_move = false;
            for job in completed {
                if matches!(job.kind, JobKind::Delete | JobKind::Trash | JobKind::Move) {
                    had_delete_or_move = true;
                }
                if job.kind == JobKind::Move
                    && let Ok(pairs) = job.transferred_pairs.lock()
                    && !pairs.is_empty()
                {
                    self.apply_relocated_paths(&pairs);
                }
                let err_opt = job.error.lock().ok().and_then(|mut g| g.take());
                if let Some(err) = err_opt {
                    let msg = if err == "Cancelled" {
                        i18n::tf(ui_lang, "notice-cancelled", &[("label", Arg::Str(&job.label))])
                    } else {
                        err
                    };
                    self.set_notice(msg, true);
                } else {
                    if let Some(ref dest) = job.dest_dir
                        && self.active_folder_path().as_ref() == Some(dest)
                        && let Ok(created) = job.created_paths.lock()
                        && !created.is_empty()
                    {
                        self.tabs[self.active_tab].active_mut().selected =
                            created.iter().cloned().collect();
                    }
                    // A move that ended up transferring nothing (every item
                    // was already inside the destination folder and got
                    // skipped there) must not announce success.
                    if job.kind == JobKind::Move
                        && !job
                            .created_paths
                            .lock()
                            .map(|c| !c.is_empty())
                            .unwrap_or(false)
                    {
                        continue;
                    }
                    let verb_key = match job.kind {
                        JobKind::Copy => "job-done-copy",
                        JobKind::Move => "job-done-move",
                        JobKind::Trash => "job-done-trash",
                        JobKind::Delete => "job-done-delete",
                        JobKind::Compress => "job-done-compress",
                        JobKind::Extract => "job-done-extract",
                    };
                    let verb = i18n::tr(ui_lang, verb_key);
                    self.set_notice(format!("{verb}: {}", job.label), false);
                }
            }
            if had_delete_or_move {
                let tab = &mut self.tabs[self.active_tab];
                if tab
                    .search_selected
                    .as_ref()
                    .is_some_and(|p| std::fs::symlink_metadata(p).is_err())
                {
                    tab.search_selected = None;
                }
                tab.search_multi
                    .retain(|p| std::fs::symlink_metadata(p).is_ok());
                if tab
                    .search_anchor
                    .as_ref()
                    .is_some_and(|p| std::fs::symlink_metadata(p).is_err())
                {
                    tab.search_anchor = None;
                }
                if !tab.search_query.trim().is_empty() {
                    tab.last_search_key.clear();
                    tab.cached_candidates_filter_key.clear();
                    tab.cached_candidates = Arc::new(Vec::new());
                }
                if self.preview.open
                    && self
                        .preview
                        .target_path
                        .as_ref()
                        .is_some_and(|p| std::fs::symlink_metadata(p).is_err())
                {
                    if let Some(next_p) = self.current_preview_candidate() {
                        self.request_preview_for_item(&next_p);
                    } else {
                        self.preview.clear_content();
                    }
                }
            }
        }

        if any_changed
            && self.preview.open
            && self
                .preview
                .target_path
                .as_ref()
                .is_some_and(|pt| std::fs::symlink_metadata(pt).is_err())
        {
            if let Some(next_p) = self.current_preview_candidate() {
                self.request_preview_for_item(&next_p);
            } else {
                self.preview.clear_content();
            }
        }

        let (dirty_dirs, dirty_overflow) = self.index_mgr.take_dirty_dirs();
        if !dirty_dirs.is_empty() || dirty_overflow {
            if dirty_overflow {
                self.pending_dirty_overflow = true;
            }
            for d in dirty_dirs {
                if self.pending_dirty_dirs.len() < 2048 {
                    self.pending_dirty_dirs.insert(d);
                } else {
                    self.pending_dirty_overflow = true;
                    break;
                }
            }
            self.dirty_debounce_since.get_or_insert_with(Instant::now);
        }

        let interacting = self.internal_drag.is_some() || self.marquee.is_some();
        if !interacting {
            if let Some(since) = self.dirty_debounce_since
                && since.elapsed() >= Duration::from_millis(180)
            {
                let overflow = self.pending_dirty_overflow;
                let dirty_set = std::mem::take(&mut self.pending_dirty_dirs);
                self.pending_dirty_overflow = false;
                self.dirty_debounce_since = None;

                let tab = &mut self.tabs[self.active_tab];
                if let Location::Folder(ref dir) = tab.left.location.clone()
                    && pane_matches_dirty(dir, &dirty_set, overflow)
                {
                    silent_reload_pane_dir(&mut tab.left, &self.settings);
                }
                if let Some(ref mut right) = tab.right
                    && let Location::Folder(ref dir) = right.location.clone()
                    && pane_matches_dirty(dir, &dirty_set, overflow)
                {
                    silent_reload_pane_dir(right, &self.settings);
                }
                self.last_dir_auto_refresh = Instant::now();
            } else if self.dirty_debounce_since.is_none()
                && self.last_dir_auto_refresh.elapsed() >= Duration::from_secs(2)
            {
                const AUTO_POLL_MAX_ITEMS: usize = 4000;
                let tab = &mut self.tabs[self.active_tab];
                if matches!(tab.left.location, Location::Folder(_))
                    && tab.left.items.len() <= AUTO_POLL_MAX_ITEMS
                {
                    silent_reload_pane_dir(&mut tab.left, &self.settings);
                } else if matches!(tab.left.location, Location::Archive { .. })
                    && is_location_unavailable(&tab.left.location)
                    && tab.left.recover_from_unavailable(&self.settings)
                {
                    any_unavailable = true;
                }
                if let Some(ref mut right) = tab.right {
                    if matches!(right.location, Location::Folder(_))
                        && right.items.len() <= AUTO_POLL_MAX_ITEMS
                    {
                        silent_reload_pane_dir(right, &self.settings);
                    } else if matches!(right.location, Location::Archive { .. })
                        && is_location_unavailable(&right.location)
                        && right.recover_from_unavailable(&self.settings)
                    {
                        any_unavailable = true;
                    }
                }
                self.last_dir_auto_refresh = Instant::now();
            }
        }
        if any_unavailable {
            self.sync_address_from_active();
            self.refresh_drives_and_check_ejected();
            if self.preview.open
                && self
                    .preview
                    .target_path
                    .as_ref()
                    .is_some_and(|pt| std::fs::symlink_metadata(pt).is_err())
            {
                self.preview.clear_content();
            }
            self.set_notice(self.tr("notice-location-unavailable"), false);
        }

        if any_pending || self.job_mgr.has_active() {
            let delay_ms = if self.preview.open && self.preview.media.status.playing {
                33
            } else {
                60
            };
            ctx.request_repaint_after(Duration::from_millis(delay_ms));
        } else if self.dirty_debounce_since.is_some() {
            ctx.request_repaint_after(Duration::from_millis(180));
        } else {
            let tab = &self.tabs[self.active_tab];
            let has_folder = matches!(tab.left.location, Location::Folder(_))
                || tab
                    .right
                    .as_ref()
                    .is_some_and(|r| matches!(r.location, Location::Folder(_)));
            if has_folder {
                ctx.request_repaint_after(Duration::from_secs(2));
            }
        }
    }

    fn toggle_pin(&mut self, path: &Path) {
        if let Some(pos) = self.settings.pinned_folders.iter().position(|p| p == path) {
            self.settings.pinned_folders.remove(pos);
        } else {
            self.settings.pinned_folders.push(path.to_path_buf());
        }
        self.save_settings();
    }

    fn update_search_if_needed(&mut self) {
        let current_gen = self.index_mgr.generation.load(Ordering::Relaxed);
        let tab = &mut self.tabs[self.active_tab];
        let trimmed = tab.search_query.trim();
        if trimmed.is_empty() {
            if let Some(ref ps) = tab.pending_search {
                ps.cancel.store(true, Ordering::Relaxed);
            }
            tab.pending_search = None;
            tab.search_response = None;
            tab.search_selected = None;
            tab.search_multi.clear();
            tab.search_anchor = None;
            tab.last_search_key.clear();
            tab.cached_candidates_raw.clear();
            tab.cached_candidates_filter_key.clear();
            tab.cached_candidates = Arc::new(Vec::new());
            return;
        }

        let scope_dir = match self.settings.search_scope {
            SearchScope::AllIndexed => None,
            SearchScope::CurrentFolder => match &tab.active().location {
                Location::Folder(p) => Some(p.clone()),
                Location::Archive { archive, .. } => archive.parent().map(Path::to_path_buf),
                Location::Home => None,
            },
        };
        let include_hidden = if self.settings.search_include_hidden {
            true
        } else {
            self.settings.show_hidden
        };

        let base_filter_key = format!(
            "{}|{}|{:?}|{:?}|{}",
            include_hidden,
            current_gen,
            tab.search_type,
            scope_dir.as_ref().map(|p| p.to_string_lossy().to_string()),
            tab.search_content_mode,
        );
        let key = format!("{trimmed}|{base_filter_key}");

        if key == tab.last_search_key && tab.last_index_gen == current_gen {
            return;
        }
        if tab.pending_search.as_ref().is_some_and(|p| p.key == key) {
            return;
        }

        if let Some(ref prev) = tab.pending_search {
            prev.cancel.store(true, Ordering::Relaxed);
        }
        tab.search_gen = tab.search_gen.wrapping_add(1);
        let generation = tab.search_gen;

        let can_narrow = base_filter_key == tab.cached_candidates_filter_key
            && !tab.cached_candidates.is_empty()
            && !tab.search_content_mode
            && !tab.cached_content_mode
            && !trimmed.contains(['*', '?', '^', ':'])
            && !tab.cached_candidates_raw.contains(['*', '?', '^', ':'])
            && trimmed
                .to_lowercase()
                .contains(&tab.cached_candidates_raw.to_lowercase());
        let candidates_arc = if can_narrow {
            Some(Arc::clone(&tab.cached_candidates))
        } else {
            None
        };

        let query = SearchQuery {
            raw: trimmed.to_string(),
            include_hidden,
            type_filter: tab.search_type,
            scope_dir,
            max_results: 500,
            content_mode: tab.search_content_mode,
        };

        let cancel = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicBool::new(false));
        let result = Arc::new(Mutex::new(None));

        let idx_arc = Arc::clone(&self.index_mgr.index);
        let gen_arc = Arc::clone(&self.index_mgr.generation);
        let cancel_c = Arc::clone(&cancel);
        let done_c = Arc::clone(&done);
        let res_c = Arc::clone(&result);
        let expected_gen = current_gen;

        std::thread::spawn(move || {
            if let Ok(guard) = idx_arc.read()
                && !cancel_c.load(Ordering::Relaxed)
            {
                // Cached candidate indices are only valid for the index
                // generation they were collected against. A watcher event
                // or a rescan publish between spawn and lock acquisition
                // shifts entry indices, so re-run the full search instead
                // of reading stale candidates against a mutated index.
                let cands: Option<&[usize]> =
                    if gen_arc.load(Ordering::Acquire) == expected_gen {
                        candidates_arc.as_deref().map(|v| v.as_slice())
                    } else {
                        None
                    };
                // Catch panics from the search itself so `done` is always set
                // below; an unwrapped panic would leave the search pending
                // forever and drive a 60fps repaint loop.
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    search::execute_search_with_candidates(&guard, &query, cands, Some(&cancel_c))
                }));
                if !cancel_c.load(Ordering::Relaxed)
                    && let Ok(mut out) = res_c.lock()
                    && let Ok(outcome) = outcome
                {
                    *out = Some(outcome);
                }
            }
            done_c.store(true, Ordering::Release);
        });

        tab.pending_search = Some(PendingSearch {
            generation,
            key,
            raw_query: trimmed.to_string(),
            index_gen: current_gen,
            base_filter_key,
            cancel,
            done,
            result,
        });
    }

    fn handle_shortcuts(&mut self, ctx: &Context) {
        if !matches!(self.modal, ModalState::None) {
            if ctx.input(|i| i.key_pressed(Key::Escape)) {
                self.modal = ModalState::None;
            }
            return;
        }

        let wants_kb = ctx.egui_wants_keyboard_input() || self.editing_address;

        let (
            cmd_f,
            cmd_l,
            cmd_t,
            cmd_w,
            cmd_h,
            cmd_r,
            cmd_split,
            cmd_a,
            cmd_c,
            cmd_x,
            cmd_v,
            cmd_z,
            cmd_shift_n,
            f2,
            f5,
            esc,
            space_preview,
            arrow_down,
            arrow_up,
            enter_open,
            backspace,
            del_shift,
            del_only,
            nav_back,
            nav_fwd,
            pdf_prev,
            pdf_next,
        ) = ctx.input(|i| {
            let cmd = i.modifiers.command;
            let shift = i.modifiers.shift;
            let alt = i.modifiers.alt;
            (
                cmd && i.key_pressed(Key::F),
                cmd && i.key_pressed(Key::L),
                cmd && i.key_pressed(Key::T),
                cmd && i.key_pressed(Key::W),
                cmd && (i.key_pressed(Key::H) || i.key_pressed(Key::Period)),
                cmd && i.key_pressed(Key::R),
                cmd && i.key_pressed(Key::Backslash),
                !wants_kb && cmd && i.key_pressed(Key::A),
                !wants_kb && cmd && i.key_pressed(Key::C),
                !wants_kb && cmd && i.key_pressed(Key::X),
                !wants_kb && cmd && i.key_pressed(Key::V),
                !wants_kb && cmd && !shift && i.key_pressed(Key::Z),
                cmd && shift && i.key_pressed(Key::N),
                !wants_kb && i.key_pressed(Key::F2),
                i.key_pressed(Key::F5) || i.key_pressed(Key::BrowserRefresh),
                i.key_pressed(Key::Escape),
                !wants_kb && i.key_pressed(Key::Space),
                !wants_kb && i.key_pressed(Key::ArrowDown),
                !wants_kb && i.key_pressed(Key::ArrowUp),
                !wants_kb && i.key_pressed(Key::Enter),
                !wants_kb && i.key_pressed(Key::Backspace),
                !wants_kb && shift && i.key_pressed(Key::Delete),
                !wants_kb && !shift && i.key_pressed(Key::Delete),
                i.key_pressed(Key::BrowserBack)
                    || (!wants_kb
                        && ((alt && i.key_pressed(Key::ArrowLeft))
                            || (cmd && i.key_pressed(Key::OpenBracket)))),
                i.key_pressed(Key::BrowserForward)
                    || (!wants_kb
                        && ((alt && i.key_pressed(Key::ArrowRight))
                            || (cmd && i.key_pressed(Key::CloseBracket)))),
                !wants_kb
                    && !alt
                    && !cmd
                    && (i.key_pressed(Key::ArrowLeft) || i.key_pressed(Key::PageUp)),
                !wants_kb
                    && !alt
                    && !cmd
                    && (i.key_pressed(Key::ArrowRight) || i.key_pressed(Key::PageDown)),
            )
        });

        if cmd_f {
            self.focus_search_next = true;
        }
        if cmd_l {
            self.begin_address_edit();
        }
        if cmd_t {
            self.open_new_tab(Location::Home);
        }
        if cmd_w {
            self.close_tab(self.active_tab);
        }
        if cmd_h {
            self.settings.show_hidden = !self.settings.show_hidden;
            self.save_settings();
            self.refresh_all_folder_tabs();
        }
        if cmd_r || f5 {
            self.refresh_active_tab();
        }
        if cmd_split {
            self.toggle_split_view();
        }
        let search_active = !self.tabs[self.active_tab].search_query.trim().is_empty();
        if cmd_a {
            if search_active {
                let tab = &mut self.tabs[self.active_tab];
                if let Some(ref resp) = tab.search_response {
                    tab.search_multi = resp.hits.iter().map(|h| h.full_path.clone()).collect();
                    if tab.search_selected.is_none() {
                        tab.search_selected = resp.hits.first().map(|h| h.full_path.clone());
                    }
                    if tab.search_anchor.is_none() {
                        tab.search_anchor = resp.hits.first().map(|h| h.full_path.clone());
                    }
                }
            } else {
                let pane = self.tabs[self.active_tab].active_mut();
                pane.selected = pane.items.iter().map(|it| it.path.clone()).collect();
                pane.selection_anchor = pane.items.first().map(|it| it.path.clone());
            }
        }
        if cmd_c {
            self.copy_selected(ClipboardOp::Copy);
        }
        if cmd_x {
            self.copy_selected(ClipboardOp::Cut);
        }
        if cmd_v && !search_active {
            self.paste_into_active();
        }
        if cmd_z {
            self.undo_last_rename();
        }
        if cmd_shift_n
            && !search_active
            && let Some(parent) = self.active_folder_path()
        {
            self.open_modal(ModalState::NewFolder {
                parent,
                name: String::from(self.tr("modal-new-folder")),
            });
        }
        if f2 && (!self.is_in_archive() || search_active) {
            let sel = self.active_selected_paths();
            if sel.len() == 1 {
                let target = sel[0].clone();
                let new_name = target
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                self.open_modal(ModalState::Rename { target, new_name });
            } else if sel.len() > 1 {
                self.open_modal(ModalState::BatchRename {
                    targets: sel,
                    opts: BatchRenameOptions::default(),
                });
            }
        }
        if space_preview {
            self.toggle_preview();
        }
        if arrow_down {
            self.move_selection_by(1);
        }
        if arrow_up {
            self.move_selection_by(-1);
        }
        if self.preview.open && matches!(self.preview.data, Some(PreviewData::Pdf(_))) {
            if pdf_prev {
                self.preview.pdf.step_page(-1);
            }
            if pdf_next {
                self.preview.pdf.step_page(1);
            }
        }
        if enter_open {
            let sel = self.active_selected_paths();
            if sel.len() == 1 {
                let target = sel[0].clone();
                if !search_active
                    && let Location::Archive { ref archive, .. } =
                        self.tabs[self.active_tab].active().location
                {
                    let arc = archive.clone();
                    let inner = target.to_string_lossy().to_string();
                    let is_dir = self.tabs[self.active_tab]
                        .active()
                        .items
                        .iter()
                        .any(|it| it.path == target && it.is_dir);
                    if is_dir {
                        self.navigate_to(Location::Archive {
                            archive: arc,
                            inner,
                        });
                    } else {
                        self.open_archive_entry(&arc, &inner);
                    }
                } else if target.is_dir() {
                    self.navigate_to(Location::Folder(target));
                } else if archive::is_browsable_archive(&target) {
                    self.navigate_to_archive_or_unlock(target);
                } else if let Err(e) = fs_ops::open_with_system(&target) {
                    self.set_notice(e, true);
                }
            }
        }
        if esc {
            if self.marquee.is_some()
                || self.marquee_candidate.is_some()
                || self.internal_drag.is_some()
            {
                self.marquee = None;
                self.marquee_candidate = None;
                self.internal_drag = None;
            } else if self.editing_address {
                self.editing_address = false;
            } else if self.preview.open {
                self.preview.close();
            } else if !self.tabs[self.active_tab].search_query.is_empty() {
                self.tabs[self.active_tab].search_query.clear();
                self.tabs[self.active_tab].search_response = None;
                self.tabs[self.active_tab].search_selected = None;
                self.tabs[self.active_tab].search_multi.clear();
                self.tabs[self.active_tab].search_anchor = None;
            }
        }
        if backspace && !search_active {
            self.go_up();
        }
        if nav_back {
            self.go_back();
        }
        if nav_fwd {
            self.go_forward();
        }
        if del_shift && (!self.is_in_archive() || search_active) {
            let sel = self.active_selected_paths();
            if !sel.is_empty() {
                self.modal = ModalState::ConfirmDelete {
                    paths: sel,
                    permanent: true,
                };
            }
        } else if del_only && (!self.is_in_archive() || search_active) {
            let sel = self.active_selected_paths();
            if !sel.is_empty() {
                self.modal = ModalState::ConfirmDelete {
                    paths: sel,
                    permanent: false,
                };
            }
        }
    }
}

impl VektorApp {
    fn handle_mouse_nav_buttons(&mut self, ctx: &Context) {
        if !matches!(self.modal, ModalState::None) {
            return;
        }
        let (back_pressed, fwd_pressed, cursor) = ctx.input(|i| {
            (
                i.pointer.button_pressed(egui::PointerButton::Extra1),
                i.pointer.button_pressed(egui::PointerButton::Extra2),
                i.pointer.hover_pos().or(i.pointer.latest_pos()),
            )
        });
        if !back_pressed && !fwd_pressed {
            return;
        }
        if let Some(pos) = cursor
            && let Some(hovered_pane) = self.pane_hover_rects.iter().flatten().find_map(|(s, r)| {
                if r.contains(pos) { Some(*s) } else { None }
            })
        {
            self.tabs[self.active_tab].active_pane = hovered_pane;
        }
        if self.editing_address {
            self.editing_address = false;
        }
        if back_pressed {
            self.go_back();
        }
        if fwd_pressed {
            self.go_forward();
        }
    }
}

impl eframe::App for VektorApp {
    fn on_exit(&mut self) {
        let _ = self.settings.save();
        let _ = std::fs::remove_dir_all(&self.archive_temp_dir);
        if self.settings.auto_update == AutoUpdateMode::Auto {
            let _ = self.updater.apply_ready_update(false);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.popup_open_on_entry = egui::Popup::is_any_open(&ctx);
        self.handle_mouse_nav_buttons(&ctx);
        self.drop_hover_dir = None;
        self.pane_drop_zones = [None, None];
        self.pane_hover_rects = [None, None];
        self.shelf_drop_rect = None;
        let focused_now = ctx.input(|i| i.focused);
        if focused_now && !self.was_window_focused {
            self.refresh_os_clipboard_flag();
            self.refresh_drives_and_check_ejected();
            self.silent_refresh_active_tab();
            #[cfg(target_os = "macos")]
            {
                self.full_disk_access = detect_macos_full_disk_access();
            }
        }
        self.was_window_focused = focused_now;
        if !self.fonts_configured {
            let need_cjk = self.settings.language.needs_cjk_fallback();
            configure_fonts(&ctx, need_cjk);
            self.fonts_configured = true;
        }
        let mut clear_cjk_rx = false;
        if let Some(ref rx) = self.cjk_font_rx {
            match rx.try_recv() {
                Ok(fonts) => {
                    ctx.set_fonts(fonts);
                    clear_cjk_rx = true;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    clear_cjk_rx = true;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        if clear_cjk_rx {
            self.cjk_font_rx = None;
        }
        let palette = apply_theme(&ctx, self.settings.theme, self.settings.accent);

        if self.last_drive_refresh.elapsed() >= Duration::from_secs(3) {
            self.refresh_drives_and_check_ejected();
        }
        self.poll_eject_result();

        if let Some((_, _, at)) = &self.status_notice
            && at.elapsed() >= Duration::from_secs(4)
        {
            self.status_notice = None;
        }

        self.handle_shortcuts(&ctx);
        self.poll_background_work(&ctx);
        self.update_search_if_needed();

        if self.index_mgr.is_scanning.load(Ordering::Relaxed) {
            ctx.request_repaint_after(Duration::from_millis(120));
        }

        self.render_top_panels(ui, &palette);
        self.render_status_bar(ui, &palette);
        self.render_jobs_bar(ui, &palette);
        self.render_sidebar(ui, &palette);
        self.render_drop_shelf(ui, &palette);
        self.render_preview_panel(ui, &palette);
        self.render_main_content(ui, &palette);
        self.render_modals(&ctx, &palette);
        self.handle_pending_open_with_picker(frame);
        self.process_drag_and_drop(&ctx, frame, &palette);
    }
}

impl VektorApp {
    fn render_top_panels(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let pad_v: i8 = if self.settings.compact_toolbar { 4 } else { 6 };

        // 1. Tab bar
        egui::Panel::top("tab_bar")
            .frame(
                egui::Frame::new()
                    .fill(p.sidebar_bg)
                    .inner_margin(egui::Margin::symmetric(8, pad_v)),
            )
            .show(ui, |ui| {
                let panel_rect = ui.max_rect();
                ui.horizontal(|ui| {
                    let ui_lang = self.ui_lang();
                    let tab_count = self.tabs.len();
                    let mut switch_to = None;
                    let mut close_idx = None;

                    for i in 0..tab_count {
                        let is_active = i == self.active_tab;
                        let title = self.tabs[i].title(ui_lang);
                        let bg = if is_active { p.window_bg } else { Color32::TRANSPARENT };
                        let border_col = if is_active { p.border } else { Color32::TRANSPARENT };

                        egui::Frame::new()
                            .fill(bg)
                            .corner_radius(CornerRadius::same(4))
                            .stroke(Stroke::new(1.0, border_col))
                            .inner_margin(egui::Margin::symmetric(10, 3))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    let lbl = ui.add(
                                        egui::Button::new(
                                            RichText::new(title).size(12.5).color(p.text_primary),
                                        )
                                        .frame(false),
                                    );
                                    if lbl.clicked() {
                                        switch_to = Some(i);
                                    }
                                    if tab_count > 1 {
                                        let x_btn = ui.add(
                                            egui::Button::new(
                                                RichText::new("x")
                                                    .size(11.5)
                                                    .color(p.text_secondary),
                                            )
                                            .frame(false),
                                        );
                                        if x_btn.clicked() {
                                            close_idx = Some(i);
                                        }
                                    }
                                });
                            });
                    }

                    if let Some(i) = switch_to {
                        self.active_tab = i;
                        self.editing_address = false;
                        self.sync_address_from_active();
                        self.silent_refresh_active_tab();
                    }
                    if let Some(i) = close_idx {
                        self.close_tab(i);
                    }

                    if ui
                        .button(RichText::new("+").size(13.5))
                        .on_hover_text(self.tr("nav-new-tab-tip"))
                        .clicked()
                    {
                        self.open_new_tab(Location::Home);
                    }

                    let mut trigger_restart = false;
                    let mut trigger_download = false;
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let settings_lbl = self.tr("nav-settings");
                        if toolbar_chip(
                            ui,
                            p,
                            matches!(self.modal, ModalState::Settings),
                            settings_lbl,
                            icons::draw_gear_icon,
                        )
                        .clicked()
                        {
                            #[cfg(target_os = "macos")]
                            {
                                self.full_disk_access = detect_macos_full_disk_access();
                            }
                            self.modal = ModalState::Settings;
                        }
                        match &self.update_status {
                            UpdateStatus::ReadyToInstall { version } => {
                                let label = format!(
                                    "{} v{version}",
                                    self.tr("update-banner-to")
                                );
                                if ui
                                    .button(RichText::new(label).color(p.accent))
                                    .on_hover_text(self.tr("update-banner-tip"))
                                    .clicked()
                                {
                                    trigger_restart = true;
                                }
                            }
                            UpdateStatus::Available { version, .. } => {
                                let label = format!(
                                    "{} v{version}",
                                    self.tr("settings-download")
                                );
                                if ui.button(RichText::new(label).color(p.accent)).clicked() {
                                    trigger_download = true;
                                }
                            }
                            _ => {}
                        }
                    });
                    if trigger_restart {
                        let top_ctx = ui.ctx().clone();
                        self.trigger_update_restart(&top_ctx);
                    } else if trigger_download {
                        self.updater.download_available();
                    }
                });
                let y = panel_rect.bottom() + f32::from(pad_v);
                ui.painter().hline(
                    panel_rect.left() - 8.0..=panel_rect.right() + 8.0,
                    y,
                    Stroke::new(1.0, p.border),
                );
            });

        // 2. Navigation & Search bar
        egui::Panel::top("nav_bar")
            .frame(
                egui::Frame::new()
                    .fill(p.toolbar_bg)
                    .inner_margin(egui::Margin::symmetric(8, pad_v)),
            )
            .show(ui, |ui| {
                let panel_rect = ui.max_rect();
                ui.horizontal(|ui| {
                    let tab_ref = &self.tabs[self.active_tab];
                    let active_pane = tab_ref.active();
                    let can_back =
                        active_pane.history_idx > 0 || !tab_ref.search_query.trim().is_empty();
                    let can_fwd = active_pane.history_idx + 1 < active_pane.history.len();
                    let can_up = !matches!(active_pane.location, Location::Home);

                    if icon_button(ui, p, can_back, self.tr("nav-back"), icons::draw_arrow_left) {
                        self.go_back();
                    }
                    if icon_button(ui, p, can_fwd, self.tr("nav-forward"), icons::draw_arrow_right) {
                        self.go_forward();
                    }
                    if icon_button(
                        ui,
                        p,
                        can_up,
                        self.tr("nav-up-tip"),
                        icons::draw_arrow_up,
                    ) {
                        self.go_up();
                    }
                    if icon_button(
                        ui,
                        p,
                        true,
                        self.tr("nav-refresh-tip"),
                        icons::draw_refresh_icon,
                    ) {
                        self.refresh_active_tab();
                    }

                    let total_avail = ui.available_width();
                    let search_area_w = (total_avail * 0.44).clamp(360.0, 520.0);
                    let addr_w = (total_avail - search_area_w - 16.0).max(160.0);

                    ui.allocate_ui_with_layout(
                        Vec2::new(addr_w, 24.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            self.render_address_bar(ui, p, addr_w);
                        },
                    );

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let scope_lbl = match self.settings.search_scope {
                            SearchScope::AllIndexed => self.tr("search-scope-all"),
                            SearchScope::CurrentFolder => self.tr("search-scope-folder"),
                        };
                        if ui
                            .button(scope_lbl)
                            .on_hover_text(self.tr("search-scope-tip"))
                            .clicked()
                        {
                            self.settings.search_scope = match self.settings.search_scope {
                                SearchScope::AllIndexed => SearchScope::CurrentFolder,
                                SearchScope::CurrentFolder => SearchScope::AllIndexed,
                            };
                            self.save_settings();
                            self.tabs[self.active_tab].last_search_key.clear();
                        }

                        let content_lbl = self.tr("search-inside-files");
                        if ui
                            .selectable_label(
                                self.tabs[self.active_tab].search_content_mode,
                                content_lbl,
                            )
                            .on_hover_text(self.tr("search-inside-files-tip"))
                            .clicked()
                        {
                            let tab = &mut self.tabs[self.active_tab];
                            tab.search_content_mode = !tab.search_content_mode;
                            tab.last_search_key.clear();
                        }

                        let type_lbl = match self.tabs[self.active_tab].search_type {
                            SearchTypeFilter::All => self.tr("search-type-all"),
                            SearchTypeFilter::FilesOnly => self.tr("search-type-files"),
                            SearchTypeFilter::FoldersOnly => self.tr("search-type-folders"),
                        };
                        if ui
                            .button(type_lbl)
                            .on_hover_text(self.tr("search-type-tip"))
                            .clicked()
                        {
                            let tab = &mut self.tabs[self.active_tab];
                            tab.search_type = match tab.search_type {
                                SearchTypeFilter::All => SearchTypeFilter::FilesOnly,
                                SearchTypeFilter::FilesOnly => SearchTypeFilter::FoldersOnly,
                                SearchTypeFilter::FoldersOnly => SearchTypeFilter::All,
                            };
                            tab.last_search_key.clear();
                        }

                        if !self.tabs[self.active_tab].search_query.is_empty()
                            && ui.button("x").clicked()
                        {
                            let tab = &mut self.tabs[self.active_tab];
                            tab.search_query.clear();
                            tab.search_response = None;
                            tab.search_selected = None;
                            tab.search_multi.clear();
                            tab.search_anchor = None;
                            tab.last_search_key.clear();
                        }

                        let hint = self.tr("search-hint");
                        let tip = self.tr("search-tip");
                        let search_w = ui.available_width().max(130.0);
                        let resp = ui
                            .add_sized(
                                Vec2::new(search_w, 22.0),
                                TextEdit::singleline(&mut self.tabs[self.active_tab].search_query)
                                    .hint_text(hint),
                            )
                            .on_hover_text(tip);
                        if self.focus_search_next {
                            resp.request_focus();
                            self.focus_search_next = false;
                        }
                    });
                });
                let y = panel_rect.bottom() + f32::from(pad_v);
                ui.painter().hline(
                    panel_rect.left() - 8.0..=panel_rect.right() + 8.0,
                    y,
                    Stroke::new(1.0, p.border),
                );
            });

        // 3. View & Actions bar (adaptive 1 or 2 rows, never overlapping)
        egui::Panel::top("action_bar")
            .frame(
                egui::Frame::new()
                    .fill(p.window_bg)
                    .inner_margin(egui::Margin::symmetric(8, pad_v)),
            )
            .show(ui, |ui| {
                let panel_rect = ui.max_rect();
                let ui_lang = self.ui_lang();

                let search_active = !self.tabs[self.active_tab].search_query.trim().is_empty();
                let in_folder = self.active_folder_path().is_some();
                let in_archive = self.is_in_archive();
                let has_sel = !self.active_selected_paths().is_empty();
                let has_clip = self.has_paste_available();
                let has_context_actions =
                    (!search_active && (in_folder || in_archive)) || (has_sel && (!in_archive || search_active)) || (!search_active && in_folder && has_clip);

                let mut need_actions_w = if !search_active && (in_folder || in_archive) {
                    300.0
                } else {
                    12.0
                };
                if (in_folder || search_active || in_archive)
                    && has_sel
                    && (!in_archive || search_active)
                {
                    need_actions_w += 250.0;
                }
                if !search_active && in_folder && has_clip {
                    need_actions_w += 95.0;
                }
                let need_right_w = if in_folder { 495.0 } else { 295.0 };

                let mut actions_inline = false;
                let mut right_inline = false;

                ui.horizontal(|ui| {
                    let mut changed_view_opts = false;

                    if styled_checkbox(
                        ui,
                        p,
                        &mut self.settings.show_hidden,
                        i18n::tr(ui_lang, "view-hidden"),
                    ) {
                        changed_view_opts = true;
                    }
                    if styled_checkbox(
                        ui,
                        p,
                        &mut self.settings.show_extensions,
                        i18n::tr(ui_lang, "view-extensions"),
                    ) {
                        changed_view_opts = true;
                    }
                    if styled_checkbox(
                        ui,
                        p,
                        &mut self.settings.folders_first,
                        i18n::tr(ui_lang, "view-folders-first"),
                    ) {
                        changed_view_opts = true;
                    }

                    if changed_view_opts {
                        self.save_settings();
                        self.refresh_all_folder_tabs();
                    }

                    ui.separator();

                    let is_list = self.settings.view_mode == ViewMode::List;
                    if toolbar_chip(
                        ui,
                        p,
                        is_list,
                        i18n::tr(ui_lang, "view-list"),
                        icons::draw_list_icon,
                    )
                    .clicked()
                    {
                        self.settings.view_mode = ViewMode::List;
                        self.save_settings();
                    }
                    if toolbar_chip(
                        ui,
                        p,
                        !is_list,
                        i18n::tr(ui_lang, "view-tiles"),
                        icons::draw_tiles_icon,
                    )
                    .clicked()
                    {
                        self.settings.view_mode = ViewMode::Tiles;
                        self.save_settings();
                    }

                    ui.separator();

                    let sort_key = |field| match field {
                        SortField::Name => "sort-name",
                        SortField::Size => "sort-size",
                        SortField::Modified => "sort-date",
                        SortField::Kind => "sort-type",
                    };
                    let sort_label = i18n::tr(ui_lang, sort_key(self.settings.sort_by));
                    let dir_mark = if self.settings.sort_asc { "↑" } else { "↓" };
                    egui::ComboBox::from_id_salt("sort_combo")
                        .selected_text(format!("{sort_label} {dir_mark}"))
                        .width(106.0)
                        .show_ui(ui, |ui| {
                            for field in [
                                SortField::Name,
                                SortField::Size,
                                SortField::Modified,
                                SortField::Kind,
                            ] {
                                let label = i18n::tr(ui_lang, sort_key(field));
                                if ui
                                    .selectable_label(self.settings.sort_by == field, label)
                                    .clicked()
                                {
                                    self.toggle_sort_column(field);
                                }
                            }
                        });

                    let avail = ui.available_width();
                    actions_inline = has_context_actions && avail >= need_actions_w + need_right_w;
                    if actions_inline {
                        ui.separator();
                        self.render_action_bar_context_buttons(ui, ui_lang);
                    }

                    right_inline = ui.available_width() >= need_right_w;
                    if right_inline {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            self.render_action_bar_right_toggles(ui, p, ui_lang, true);
                        });
                    }
                });

                if (has_context_actions && !actions_inline) || !right_inline {
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        if has_context_actions && !actions_inline {
                            self.render_action_bar_context_buttons(ui, ui_lang);
                        }
                        if !right_inline {
                            if has_context_actions && !actions_inline {
                                ui.separator();
                            }
                            self.render_action_bar_right_toggles(ui, p, ui_lang, false);
                        }
                    });
                }

                let y = ui.min_rect().bottom() + f32::from(pad_v);
                ui.painter().hline(
                    panel_rect.left() - 8.0..=panel_rect.right() + 8.0,
                    y,
                    Stroke::new(1.0, p.border),
                );
            });
    }

    fn render_action_bar_context_buttons(&mut self, ui: &mut egui::Ui, ui_lang: Language) {
        let search_active = !self.tabs[self.active_tab].search_query.trim().is_empty();
        let in_archive = self.is_in_archive();
        if !(self.active_folder_path().is_some() || search_active || in_archive) {
            return;
        }
        let has_sel = !self.active_selected_paths().is_empty();
        let has_clip = self.has_paste_available();

        if !search_active
            && let Some(cur) = self.active_folder_path()
        {
            if ui
                .button(i18n::tr(ui_lang, "action-new-folder-btn"))
                .clicked()
            {
                self.open_modal(ModalState::NewFolder {
                    parent: cur.clone(),
                    name: String::from(i18n::tr(ui_lang, "modal-new-folder")),
                });
            }
            if ui
                .button(i18n::tr(ui_lang, "action-new-file-btn"))
                .clicked()
            {
                self.open_modal(ModalState::NewFile {
                    parent: cur.clone(),
                    name: String::from("new_file.txt"),
                });
            }
            let scanning_sizes = self
                .pending_folder_sizes
                .as_ref()
                .is_some_and(|pfs| pfs.dir == cur);
            let sizes_lbl = if scanning_sizes {
                i18n::tr(ui_lang, "action-folder-sizes-busy")
            } else {
                i18n::tr(ui_lang, "action-folder-sizes")
            };
            if ui
                .selectable_label(scanning_sizes, sizes_lbl)
                .on_hover_text(i18n::tr(ui_lang, "action-folder-sizes-tip"))
                .clicked()
            {
                self.start_folder_size_scan();
            }
        } else if !search_active
            && let Location::Archive { ref archive, .. } =
                self.tabs[self.active_tab].active().location.clone()
        {
            if ui
                .button(i18n::tr(ui_lang, "action-extract-archive"))
                .clicked()
            {
                let dest = archive::default_extract_subdir(archive);
                if archive::zip_is_encrypted(archive).unwrap_or(false) {
                    if let Some(pw) = self.archive_passwords.get(archive.as_path()).cloned() {
                        self.job_mgr.spawn_extract(archive.clone(), dest, Some(pw));
                    } else {
                        self.open_modal(ModalState::Password {
                            action: PasswordAction::Extract {
                                archive: archive.clone(),
                                dest,
                            },
                            input: String::new(),
                        });
                    }
                } else {
                    self.job_mgr.spawn_extract(archive.clone(), dest, None);
                }
            }
            if ui
                .button(i18n::tr(ui_lang, "action-open-with-os"))
                .clicked()
                && let Err(e) = fs_ops::open_with_system(archive)
            {
                self.set_notice(e, true);
            }
        }
        if has_sel && (!in_archive || search_active) {
            if ui.button(i18n::tr(ui_lang, "common-copy")).clicked() {
                self.copy_selected(ClipboardOp::Copy);
            }
            if ui.button(i18n::tr(ui_lang, "common-cut")).clicked() {
                self.copy_selected(ClipboardOp::Cut);
            }
            if ui.button(i18n::tr(ui_lang, "common-trash")).clicked() {
                let paths = self.active_selected_paths();
                self.open_modal(ModalState::ConfirmDelete {
                    paths,
                    permanent: false,
                });
            }
        }
        if !search_active
            && self.active_folder_path().is_some()
            && has_clip
            && ui.button(i18n::tr(ui_lang, "common-paste")).clicked()
        {
            self.paste_into_active();
        }
    }

    fn render_action_bar_right_toggles(
        &mut self,
        ui: &mut egui::Ui,
        p: &Palette,
        ui_lang: Language,
        rtl_order: bool,
    ) {
        #[derive(Clone, Copy)]
        enum RightToggle {
            Shelf,
            Preview,
            Split,
            Terminal,
            Pin,
        }
        let order: &[RightToggle] = if rtl_order {
            &[
                RightToggle::Shelf,
                RightToggle::Preview,
                RightToggle::Split,
                RightToggle::Terminal,
                RightToggle::Pin,
            ]
        } else {
            &[
                RightToggle::Pin,
                RightToggle::Terminal,
                RightToggle::Split,
                RightToggle::Preview,
                RightToggle::Shelf,
            ]
        };
        let active_dir = self.active_folder_path();
        for &item in order {
            match item {
                RightToggle::Shelf => {
                    let shelf_active = self.settings.shelf_open;
                    let shelf_lbl = if self.settings.shelf_items.is_empty() {
                        String::from(i18n::tr(ui_lang, "action-shelf"))
                    } else {
                        format!(
                            "{} ({})",
                            i18n::tr(ui_lang, "action-shelf"),
                            self.settings.shelf_items.len()
                        )
                    };
                    if toolbar_chip(ui, p, shelf_active, &shelf_lbl, icons::draw_shelf_icon)
                        .on_hover_text(i18n::tr(ui_lang, "action-shelf-tip"))
                        .clicked()
                    {
                        self.settings.shelf_open = !self.settings.shelf_open;
                        self.save_settings();
                    }
                }
                RightToggle::Preview => {
                    let preview_active = self.preview.open;
                    if toolbar_chip(
                        ui,
                        p,
                        preview_active,
                        i18n::tr(ui_lang, "action-preview"),
                        icons::draw_preview_icon,
                    )
                    .on_hover_text(i18n::tr(ui_lang, "action-preview-tip"))
                    .clicked()
                    {
                        self.toggle_preview();
                    }
                }
                RightToggle::Split => {
                    let split_active = self.tabs[self.active_tab].right.is_some();
                    if toolbar_chip(
                        ui,
                        p,
                        split_active,
                        i18n::tr(ui_lang, "action-split"),
                        icons::draw_split_icon,
                    )
                    .on_hover_text(i18n::tr(ui_lang, "action-split-tip"))
                    .clicked()
                    {
                        self.toggle_split_view();
                    }
                }
                RightToggle::Terminal => {
                    if let Some(cur) = active_dir.as_ref()
                        && ui.button(i18n::tr(ui_lang, "action-terminal")).clicked()
                        && let Err(e) = fs_ops::open_in_terminal(cur)
                    {
                        self.set_notice(e, true);
                    }
                }
                RightToggle::Pin => {
                    if let Some(cur) = active_dir.as_ref() {
                        let is_pinned = self.settings.pinned_folders.contains(cur);
                        let pin_lbl = if is_pinned {
                            i18n::tr(ui_lang, "action-pinned")
                        } else {
                            i18n::tr(ui_lang, "action-pin")
                        };
                        let pin_tip = if is_pinned {
                            i18n::tr(ui_lang, "action-unpin-tip")
                        } else {
                            i18n::tr(ui_lang, "action-pin-tip")
                        };
                        if toolbar_chip(ui, p, is_pinned, pin_lbl, |painter, r, col| {
                            icons::draw_star_toggle(painter, r, col, is_pinned);
                        })
                        .on_hover_text(pin_tip)
                        .clicked()
                        {
                            self.toggle_pin(cur);
                        }
                    }
                }
            }
        }
    }

    fn render_address_bar(&mut self, ui: &mut egui::Ui, p: &Palette, width: f32) {
        if self.editing_address {
            let hint = self.tr("nav-enter-path-hint").to_string();
            let resp = ui.add_sized(
                Vec2::new(width, 22.0),
                TextEdit::singleline(&mut self.address_input).hint_text(hint),
            );
            if self.focus_address_next {
                resp.request_focus();
                if let Some(mut state) = TextEdit::load_state(ui.ctx(), resp.id) {
                    let len = self.address_input.chars().count();
                    state.cursor.set_char_range(Some(egui::text::CCursorRange::two(
                        egui::text::CCursor::new(0),
                        egui::text::CCursor::new(len),
                    )));
                    state.store(ui.ctx(), resp.id);
                }
                ui.ctx().request_repaint();
                self.focus_address_next = false;
            }
            let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            if enter {
                let raw = self.address_input.trim();
                if raw.is_empty() {
                    self.editing_address = false;
                    return;
                }
                let target = expand_tilde(raw);
                #[cfg(target_os = "windows")]
                let target = if target.exists()
                    && let Ok(c) = std::fs::canonicalize(&target)
                {
                    fs_ops::strip_windows_verbatim(&c)
                } else {
                    target
                };
                if target.is_dir() {
                    self.navigate_to(Location::Folder(target));
                } else if target.exists() {
                    if let Some(parent) = target.parent() {
                        self.navigate_and_select(parent.to_path_buf(), target);
                    }
                } else {
                    self.set_notice(
                        format!(
                            "{}: {}",
                            self.tr("nav-path-not-found"),
                            target.display()
                        ),
                        true,
                    );
                    self.editing_address = false;
                }
            } else if resp.lost_focus() {
                self.editing_address = false;
            }
            return;
        }

        let drag_active = self.is_dragging_files(ui.ctx());
        let drag_paths: Vec<PathBuf> = self
            .internal_drag
            .as_ref()
            .filter(|d| d.active)
            .map(|d| d.paths.clone())
            .unwrap_or_default();
        let hover_ptr = ui.input(|i| i.pointer.hover_pos());
        let mut bread_drop: Option<PathBuf> = None;

        let mut nav_target: Option<Location> = None;
        let mut start_edit = false;
        egui::Frame::new()
            .fill(p.window_bg)
            .corner_radius(CornerRadius::same(4))
            .stroke(Stroke::new(1.0, p.border))
            .inner_margin(egui::Margin::symmetric(6, 2))
            .show(ui, |ui| {
                ui.set_min_width((width - 14.0).max(80.0));
                ui.set_min_height(18.0);
                let ui_lang = self.ui_lang();
                let loc = self.tabs[self.active_tab].active().location.clone();
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    if let Some(hit) = render_breadcrumbs_tail(
                        ui,
                        p,
                        ui_lang,
                        true,
                        &loc,
                        5,
                        24,
                        if drag_active { Some(&drag_paths) } else { None },
                        hover_ptr,
                        &mut bread_drop,
                    ) {
                        match hit {
                            BreadcrumbClick::Navigate(target) => nav_target = Some(target),
                            BreadcrumbClick::Current => start_edit = true,
                        }
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let edit_tip = i18n::tr(ui_lang, "nav-edit-path-tip");
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(i18n::tr(ui_lang, "nav-edit-path"))
                                        .size(11.0)
                                        .color(p.text_secondary),
                                )
                                .frame(false),
                            )
                            .on_hover_text(edit_tip)
                            .on_hover_cursor(egui::CursorIcon::Text)
                            .clicked()
                        {
                            start_edit = true;
                        }
                        let free_w = ui.available_width().max(0.0);
                        if free_w > 4.0
                            && ui
                                .allocate_response(Vec2::new(free_w, 18.0), Sense::click())
                                .on_hover_text(edit_tip)
                                .on_hover_cursor(egui::CursorIcon::Text)
                                .clicked()
                        {
                            start_edit = true;
                        }
                    });
                });
            });
        if let Some(bd) = bread_drop {
            self.drop_hover_dir = Some(bd);
        }

        if let Some(target) = nav_target {
            self.navigate_to(target);
        } else if start_edit {
            self.begin_address_edit();
        }
    }

    fn render_sidebar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        egui::Panel::left("sidebar")
            .default_size(216.0)
            .min_size(176.0)
            .max_size(300.0)
            .frame(
                egui::Frame::new()
                    .fill(p.sidebar_bg)
                    .inner_margin(egui::Margin::symmetric(8, 12)),
            )
            .show(ui, |ui| {
                let panel_rect = ui.max_rect();
                let ui_lang = self.ui_lang();
                ScrollArea::vertical().show(ui, |ui| {
                    let active_loc = self.tabs[self.active_tab].active().location.clone();
                    let is_home = matches!(active_loc, Location::Home)
                        && self.tabs[self.active_tab].search_query.is_empty();
                    if sidebar_row(
                        ui,
                        p,
                        is_home,
                        false,
                        self.tr("common-home"),
                        |painter, rect| icons::draw_home_icon(painter, rect, p.accent),
                    )
                    .clicked()
                    {
                        self.navigate_to(Location::Home);
                    }

                    #[cfg(target_os = "macos")]
                    {
                        let apps_path = PathBuf::from("/Applications");
                        let apps_active =
                            matches!(&active_loc, Location::Folder(cur) if cur == &apps_path);
                        let apps_label = self.tr("sidebar-applications");
                        if sidebar_row(
                            ui,
                            p,
                            apps_active,
                            false,
                            apps_label,
                            |painter, rect| icons::draw_apps_icon(painter, rect, p.accent),
                        )
                        .clicked()
                        {
                            self.navigate_to(Location::Folder(apps_path));
                        }
                    }

                    let pinned_clone = self.settings.pinned_folders.clone();
                    if !pinned_clone.is_empty() {
                        ui.add_space(12.0);
                        ui.label(
                            RichText::new(self.tr("sidebar-pinned"))
                                .size(11.5)
                                .strong()
                                .color(p.text_secondary),
                        );
                        ui.add_space(4.0);

                        let mut nav_target = None;
                        let mut unpin_target = None;

                        let drag_active = self.is_dragging_files(ui.ctx());
                        let hover_ptr = ui.input(|i| i.pointer.hover_pos());

                        for pf in &pinned_clone {
                            let name = localized_folder_name_lang(pf, ui_lang);
                            let active = matches!(&active_loc, Location::Folder(cur) if cur == pf);

                            let (rect, resp) = ui.allocate_exact_size(
                                Vec2::new(ui.available_width(), 24.0),
                                Sense::click(),
                            );
                            let drop_ok = drag_active
                                && !self.drag_contains_path(pf)
                                && hover_ptr.is_some_and(|hp| rect.contains(hp));
                            if drop_ok {
                                self.drop_hover_dir = Some(pf.clone());
                            }
                            if active || resp.hovered() || drop_ok {
                                ui.painter().rect_filled(
                                    rect,
                                    CornerRadius::same(4),
                                    if active || drop_ok { p.selected_bg } else { p.card_hover },
                                );
                            }
                            if drop_ok {
                                ui.painter().rect_stroke(
                                    rect,
                                    CornerRadius::same(4),
                                    Stroke::new(1.5, p.accent),
                                    egui::StrokeKind::Inside,
                                );
                            }
                            let icon_rect = egui::Rect::from_min_size(
                                rect.min + Vec2::new(6.0, 4.0),
                                Vec2::splat(16.0),
                            );
                            if let Some(rgb) = self.settings.folder_color(pf) {
                                icons::draw_folder_icon_colored(
                                    ui.painter(),
                                    icon_rect,
                                    p,
                                    false,
                                    Some(rgb),
                                );
                            } else {
                                icons::draw_star_icon(ui.painter(), icon_rect, p.accent);
                            }
                            ui.painter().text(
                                rect.min + Vec2::new(28.0, 12.0),
                                egui::Align2::LEFT_CENTER,
                                &name,
                                egui::FontId::proportional(13.0),
                                p.text_primary,
                            );
                            if resp.clicked() {
                                nav_target = Some(pf.clone());
                            }
                            resp.context_menu(|ui| {
                                apply_compact_menu_style(ui, p);
                                if menu_btn(
                                    ui,
                                    p,
                                    self.tr("action-unpin-tip"),
                                    None,
                                    false,
                                ) {
                                    unpin_target = Some(pf.clone());
                                    ui.close();
                                }
                            });
                        }
                        if let Some(t) = nav_target {
                            self.navigate_to(Location::Folder(t));
                        }
                        if let Some(u) = unpin_target {
                            self.toggle_pin(&u);
                        }
                    }

                    ui.add_space(12.0);
                    ui.label(
                        RichText::new(self.tr("sidebar-folders"))
                            .size(11.5)
                            .strong()
                            .color(p.text_secondary),
                    );
                    ui.add_space(4.0);

                    let std_folders = self.standard_folders.clone();
                    let std_drag_active = self.is_dragging_files(ui.ctx());
                    let std_hover_ptr = ui.input(|i| i.pointer.hover_pos());
                    let mut std_drop_candidate = None;
                    for sf in std_folders {
                        let title = localized_folder_name_lang(&sf.path, ui_lang);
                        let active = matches!(&active_loc, Location::Folder(cur) if cur == &sf.path);
                        let expected_rect = egui::Rect::from_min_size(
                            ui.cursor().min,
                            Vec2::new(ui.available_width(), 24.0),
                        );
                        let drop_ok = std_drag_active
                            && !self.drag_contains_path(&sf.path)
                            && std_hover_ptr.is_some_and(|hp| expected_rect.contains(hp));
                        let row_resp = sidebar_row(ui, p, active, drop_ok, &title, |painter, rect| {
                            icons::draw_standard_folder_icon(painter, rect, p, sf.kind);
                        });
                        if std_drag_active
                            && !self.drag_contains_path(&sf.path)
                            && std_hover_ptr.is_some_and(|hp| row_resp.rect.contains(hp))
                        {
                            std_drop_candidate = Some(sf.path.clone());
                        }
                        if row_resp.clicked() {
                            self.navigate_to(Location::Folder(sf.path.clone()));
                        }
                        row_resp.context_menu(|ui| {
                            apply_compact_menu_style(ui, p);
                            let is_pinned = self.settings.pinned_folders.contains(&sf.path);
                            if menu_btn(
                                ui,
                                p,
                                if is_pinned {
                                    self.tr("action-unpin")
                                } else {
                                    self.tr("action-pin")
                                },
                                None,
                                false,
                            ) {
                                self.toggle_pin(&sf.path);
                                ui.close();
                            }
                        });
                    }
                    if let Some(sd) = std_drop_candidate {
                        self.drop_hover_dir = Some(sd);
                    }

                    ui.add_space(12.0);
                    ui.label(
                        RichText::new(self.tr("sidebar-drives"))
                            .size(11.5)
                            .strong()
                            .color(p.text_secondary),
                    );
                    ui.add_space(4.0);

                    let drives_clone = self.drives.clone();
                    for d in drives_clone {
                        let active =
                            matches!(&active_loc, Location::Folder(cur) if cur == &d.mount_point);
                        let frac = d.used_fraction();
                        let (rect, resp) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 32.0),
                            Sense::click(),
                        );
                        if active || resp.hovered() {
                            ui.painter().rect_filled(
                                rect,
                                CornerRadius::same(4),
                                if active { p.selected_bg } else { p.card_hover },
                            );
                        }
                        let icon_rect = egui::Rect::from_min_size(
                            rect.min + Vec2::new(6.0, 5.0),
                            Vec2::splat(16.0),
                        );
                        icons::draw_drive_icon(ui.painter(), icon_rect, p, d.is_removable);
                        let shown_name = truncate_text(&d.name, 24);
                        ui.painter().text(
                            rect.min + Vec2::new(28.0, 10.0),
                            egui::Align2::LEFT_CENTER,
                            &shown_name,
                            egui::FontId::proportional(12.5),
                            p.text_primary,
                        );
                        let bar_bg = egui::Rect::from_min_size(
                            rect.min + Vec2::new(28.0, 22.0),
                            Vec2::new((rect.width() - 36.0).max(40.0), 4.0),
                        );
                        ui.painter()
                            .rect_filled(bar_bg, CornerRadius::same(2), p.drive_bar_bg);
                        let mut bar_fill = bar_bg;
                        bar_fill.set_width(bar_bg.width() * frac);
                        let fill_col = if frac > 0.9 {
                            p.drive_bar_warn
                        } else {
                            p.drive_bar_fill
                        };
                        ui.painter()
                            .rect_filled(bar_fill, CornerRadius::same(2), fill_col);

                        let mount = d.mount_point.clone();
                        let resp = resp.on_hover_text(&d.name);
                        if resp.clicked() {
                            self.navigate_to(Location::Folder(mount.clone()));
                        }
                        resp.context_menu(|ui| {
                            apply_compact_menu_style(ui, p);
                            if menu_btn(ui, p, self.tr("common-properties"), None, false) {
                                self.modal = ModalState::DiskProperties(d.clone());
                                ui.close();
                            }
                            if drives::drive_is_ejectable(&d)
                                && menu_btn(ui, p, self.tr("ctx-eject"), None, false)
                            {
                                self.spawn_eject(mount.clone());
                                ui.close();
                            }
                        });
                    }
                });
                ui.painter().vline(
                    panel_rect.right() + 8.0,
                    panel_rect.top() - 12.0..=panel_rect.bottom() + 12.0,
                    Stroke::new(1.0, p.border),
                );
            });
    }

    fn render_preview_panel(&mut self, ui: &mut egui::Ui, p: &Palette) {
        if !self.preview.open {
            return;
        }
        let ui_lang = self.ui_lang();
        let mut open_path_req: Option<PathBuf> = None;
        let mut copy_path_req: Option<PathBuf> = None;
        let mut sheet_select_req: Option<usize> = None;
        let mut media_actions: Vec<MediaUiAction> = Vec::new();

        egui::Panel::right("preview_panel")
            .default_size(360.0)
            .min_size(250.0)
            .max_size(840.0)
            .frame(
                egui::Frame::new()
                    .fill(p.sidebar_bg)
                    .inner_margin(egui::Margin::symmetric(12, 12)),
            )
            .show(ui, |ui| {
                let panel_rect = ui.max_rect();
                ui.painter().vline(
                    panel_rect.left() - 12.0,
                    panel_rect.top() - 12.0..=panel_rect.bottom() + 12.0,
                    Stroke::new(1.0, p.border),
                );

                ui.horizontal(|ui| {
                    let title = self
                        .preview
                        .target_path
                        .as_ref()
                        .and_then(|pt| pt.file_name())
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| {
                            String::from(i18n::tr(ui_lang, "preview-title"))
                        });
                    ui.label(
                        RichText::new(truncate_text(&title, 30))
                            .size(13.5)
                            .strong()
                            .color(p.text_primary),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("x").clicked() {
                            self.preview.close();
                        }
                    });
                });
                ui.separator();

                if self.preview.is_loading() {
                    ui.add_space(12.0);
                    ui.label(
                        RichText::new(i18n::tr(ui_lang, "common-loading"))
                            .color(p.text_secondary),
                    );
                    return;
                }

                let meta_opt = self.preview.meta.clone();
                // Computed here (before `data` borrows self.preview below):
                // encrypted archives stay listed as "password-protected"
                // until unlocked this session, so spacebar preview cannot be
                // used to peek at entry names without the password. Archive
                // previews are zip-only, so the extension gate keeps the
                // stat/decrypt check away from every other preview kind.
                let archive_locked = meta_opt.as_ref().is_some_and(|m| {
                    m.path
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
                        && self.zip_encrypted_cached(&m.path)
                        && !self.archive_passwords.contains_key(&m.path)
                });
                let syntax_theme = crate::syntax::HighlightTheme::from_palette(
                    p,
                    matches!(self.settings.theme, ThemeMode::Dark),
                );
                let Some(ref data) = self.preview.data else {
                    ui.add_space(12.0);
                    ui.label(
                        RichText::new(i18n::tr(ui_lang, "preview-select-file"))
                        .color(p.text_secondary),
                    );
                    return;
                };

                ScrollArea::vertical()
                    .id_salt((
                        "preview_panel_scroll",
                        meta_opt.as_ref().map(|m| m.path.as_path()),
                    ))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        match data {
                    PreviewData::Image {
                        orig_width,
                        orig_height,
                        ..
                    } => {
                        if let Some(ref tex) = self.preview.texture {
                            let avail = ui.available_size();
                            let max_sz = Vec2::new(
                                (avail.x - 4.0).max(80.0),
                                (avail.y - 165.0).max(80.0),
                            );
                            ui.vertical_centered(|ui| {
                                ui.add(
                                    egui::Image::from_texture(tex)
                                        .max_size(max_sz)
                                        .corner_radius(CornerRadius::same(4)),
                                );
                            });
                        }
                        ui.add_space(10.0);
                        let res_val = format!("{orig_width} x {orig_height} px");
                        let extra = vec![(
                            i18n::tr(ui_lang, "preview-resolution"),
                            res_val,
                        )];
                        if let Some(ref meta) = meta_opt {
                            render_preview_meta_card(
                                ui,
                                p,
                                ui_lang,
                                meta,
                                &extra,
                                &mut open_path_req,
                                &mut copy_path_req,
                            );
                        }
                    }
                    PreviewData::Text {
                        text,
                        truncated,
                        total_bytes,
                        encoding,
                        line_count,
                    } => {
                        let ext_str = meta_opt
                            .as_ref()
                            .map(|m| m.extension.as_str())
                            .unwrap_or("");
                        let name_str = meta_opt
                            .as_ref()
                            .and_then(|m| m.path.file_name())
                            .and_then(|n| n.to_str())
                            .unwrap_or("");
                        let lang = crate::syntax::SyntaxLang::from_meta(ext_str, name_str);

                        let line_lbl = if *truncated {
                            format!("{}+", format_count(*line_count))
                        } else {
                            format_count(*line_count)
                        };
                        let summary = if let Some(ref meta) = meta_opt {
                            format!(
                                "{}  |  {}: {line_lbl}  |  {}  |  {}",
                                encoding,
                                i18n::tr(ui_lang, "preview-lines"),
                                format_bytes_lang(*total_bytes, ui_lang),
                                format_timestamp(meta.modified_secs),
                            )
                        } else {
                            format!(
                                "{}  |  {}: {line_lbl}",
                                encoding,
                                i18n::tr(ui_lang, "preview-lines"),
                            )
                        };
                        ui.label(RichText::new(summary).size(11.0).color(p.text_secondary));
                        if *truncated {
                            let total_sz = format_bytes_lang(*total_bytes, ui_lang);
                            ui.label(
                                RichText::new(i18n::tf(
                                    ui_lang,
                                    "preview-text-capped",
                                    &[("size", Arg::Str(&total_sz))],
                                ))
                                .size(11.0)
                                .color(p.text_secondary),
                            );
                        }
                        if lang.is_markdown() {
                            ui.add_space(3.0);
                            ui.horizontal(|ui| {
                                if ui
                                    .selectable_label(
                                        !self.preview.md_raw_mode,
                                        i18n::tr(ui_lang, "preview-md-rendered"),
                                    )
                                    .clicked()
                                {
                                    self.preview.md_raw_mode = false;
                                    self.preview.find_match_idx = 0;
                                    self.preview.find_scroll_request =
                                        !self.preview.find_query.trim().is_empty();
                                }
                                if ui
                                    .selectable_label(
                                        self.preview.md_raw_mode,
                                        i18n::tr(ui_lang, "preview-md-source"),
                                    )
                                    .clicked()
                                {
                                    self.preview.md_raw_mode = true;
                                    self.preview.find_match_idx = 0;
                                    self.preview.find_scroll_request =
                                        !self.preview.find_query.trim().is_empty();
                                }
                            });
                        }

                        ui.add_space(3.0);
                        let is_rendered_md = lang.is_markdown() && !self.preview.md_raw_mode;
                        let code_matches = if is_rendered_md
                            || self.preview.find_query.trim().is_empty()
                        {
                            Vec::new()
                        } else {
                            crate::syntax::find_case_insensitive_ranges(
                                text,
                                self.preview.find_query.trim(),
                            )
                        };
                        let total_matches = if is_rendered_md {
                            crate::syntax::count_markdown_matches(
                                text,
                                self.preview.find_query.trim(),
                            )
                        } else {
                            code_matches.len()
                        };
                        let active_match = render_preview_find_bar(
                            ui,
                            p,
                            ui_lang,
                            total_matches,
                            &mut self.preview.find_query,
                            &mut self.preview.find_match_idx,
                            &mut self.preview.find_scroll_request,
                        );

                        ui.add_space(4.0);
                        let footer_reserve = if meta_opt.is_some() { 62.0 } else { 8.0 };
                        let text_h = (ui.available_height() - footer_reserve).max(80.0);
                        if is_rendered_md {
                            let scroll_to_active = self.preview.find_scroll_request;
                            self.preview.find_scroll_request = false;
                            ScrollArea::vertical()
                                .id_salt("md_rendered_scroll")
                                .max_height(text_h)
                                .show(ui, |ui| {
                                    crate::syntax::render_markdown_ui(
                                        ui,
                                        p,
                                        &syntax_theme,
                                        text,
                                        &self.preview.find_query,
                                        active_match,
                                        scroll_to_active,
                                    );
                                });
                        } else {
                            let job = crate::syntax::build_highlighted_layout_job(
                                text,
                                lang,
                                &syntax_theme,
                                11.5,
                                true,
                                &code_matches,
                                active_match,
                            );
                            let scroll_frac = if self.preview.find_scroll_request {
                                self.preview.find_scroll_request = false;
                                active_match.and_then(|idx| code_matches.get(idx)).map(|&(off, _)| {
                                    let lines = (*line_count).max(1);
                                    let li = crate::syntax::line_index_for_offset(text, off);
                                    (li as f32 / lines as f32).clamp(0.0, 1.0)
                                })
                            } else {
                                None
                            };
                            ScrollArea::both()
                                .id_salt("code_text_scroll")
                                .max_height(text_h)
                                .show(ui, |ui| {
                                    let resp = ui.add(
                                        egui::Label::new(job)
                                            .selectable(true)
                                            .wrap_mode(egui::TextWrapMode::Extend),
                                    );
                                    if let Some(frac) = scroll_frac {
                                        scroll_to_label_fraction(ui, resp.rect, frac);
                                    }
                                });
                        }
                        if let Some(ref meta) = meta_opt {
                            ui.add_space(6.0);
                            render_preview_path_footer(
                                ui,
                                p,
                                ui_lang,
                                &meta.path,
                                &mut open_path_req,
                                &mut copy_path_req,
                            );
                        }
                    }
                    PreviewData::Document(doc) => {
                        let mut info_parts = vec![doc.format_label.clone()];
                        if let Some(pages) = doc.page_count {
                            let lbl = if doc.format_label.contains("PowerPoint") {
                                i18n::tr(ui_lang, "preview-slides")
                            } else if doc.format_label.contains("Word") {
                                i18n::tr(ui_lang, "preview-paragraphs")
                            } else {
                                i18n::tr(ui_lang, "preview-pages-short")
                            };
                            info_parts.push(format!("{lbl}: {pages}"));
                        }
                        if doc.word_count > 0 {
                            info_parts.push(format!(
                                "{}: {}",
                                i18n::tr(ui_lang, "preview-words"),
                                format_count(doc.word_count)
                            ));
                        }
                        ui.label(
                            RichText::new(info_parts.join(", "))
                                .size(11.0)
                                .color(p.text_secondary),
                        );
                        if let Some(ref doc_title) = doc.title {
                            ui.label(
                                RichText::new(doc_title)
                                    .size(12.0)
                                    .strong()
                                    .color(p.text_primary),
                            );
                        }

                        if let Some(ref tex) = self.preview.texture {
                            ui.add_space(4.0);
                            let avail = ui.available_size();
                            let img_max_h = if doc.text.is_empty() {
                                (avail.y - 80.0).max(120.0)
                            } else {
                                (avail.y * 0.42).clamp(110.0, 240.0)
                            };
                            ui.vertical_centered(|ui| {
                                ui.add(
                                    egui::Image::from_texture(tex)
                                        .max_size(Vec2::new((avail.x - 4.0).max(80.0), img_max_h))
                                        .corner_radius(CornerRadius::same(4)),
                                );
                            });
                        }

                        if !doc.text.is_empty() {
                            ui.add_space(4.0);
                            let doc_matches = if self.preview.find_query.trim().is_empty() {
                                Vec::new()
                            } else {
                                crate::syntax::find_case_insensitive_ranges(
                                    &doc.text,
                                    self.preview.find_query.trim(),
                                )
                            };
                            let active_match = render_preview_find_bar(
                                ui,
                                p,
                                ui_lang,
                                doc_matches.len(),
                                &mut self.preview.find_query,
                                &mut self.preview.find_match_idx,
                                &mut self.preview.find_scroll_request,
                            );
                            let scroll_frac = if self.preview.find_scroll_request {
                                self.preview.find_scroll_request = false;
                                active_match.and_then(|idx| doc_matches.get(idx)).map(|&(off, _)| {
                                    (off as f32 / doc.text.len().max(1) as f32).clamp(0.0, 1.0)
                                })
                            } else {
                                None
                            };
                            let job = crate::syntax::build_highlighted_layout_job(
                                &doc.text,
                                crate::syntax::SyntaxLang::Plain,
                                &syntax_theme,
                                12.0,
                                false,
                                &doc_matches,
                                active_match,
                            );
                            ui.add_space(4.0);
                            let footer_reserve = if meta_opt.is_some() { 62.0 } else { 8.0 };
                            let text_h = (ui.available_height() - footer_reserve).max(90.0);
                            ScrollArea::vertical()
                                .id_salt("doc_text_scroll")
                                .max_height(text_h)
                                .show(ui, |ui| {
                                    let resp = ui.add(
                                        egui::Label::new(job)
                                            .selectable(true)
                                            .wrap(),
                                    );
                                    if let Some(frac) = scroll_frac {
                                        scroll_to_label_fraction(ui, resp.rect, frac);
                                    }
                                    if doc.truncated {
                                        ui.add_space(4.0);
                                        ui.label(
                                            RichText::new(i18n::tr(ui_lang, "preview-doc-capped"))
                                            .size(11.0)
                                            .color(p.text_secondary),
                                        );
                                    }
                                });
                        } else if self.preview.texture.is_none() {
                            ui.add_space(8.0);
                            ui.label(
                                RichText::new(i18n::tr(ui_lang, "preview-no-text-layer"))
                                .size(11.5)
                                .color(p.text_secondary),
                            );
                        }

                        if let Some(ref meta) = meta_opt {
                            ui.add_space(6.0);
                            render_preview_path_footer(
                                ui,
                                p,
                                ui_lang,
                                &meta.path,
                                &mut open_path_req,
                                &mut copy_path_req,
                            );
                        }
                    }
                    PreviewData::Pdf(book) => {
                        render_pdf_book_preview(
                            ui,
                            p,
                            ui_lang,
                            book,
                            &mut self.preview.pdf,
                        );
                        if let Some(ref meta) = meta_opt {
                            ui.add_space(6.0);
                            render_preview_path_footer(
                                ui,
                                p,
                                ui_lang,
                                &meta.path,
                                &mut open_path_req,
                                &mut copy_path_req,
                            );
                        }
                    }
                    PreviewData::Spreadsheet(sp) => {
                        ui.label(
                            RichText::new(format!(
                                "{}  |  {}: {}",
                                sp.format_label,
                                i18n::tr(ui_lang, "preview-sheets"),
                                sp.sheets.len()
                            ))
                            .size(11.0)
                            .color(p.text_secondary),
                        );

                        if sp.sheets.is_empty() {
                            if let Some(ref tex) = self.preview.texture {
                                ui.add_space(6.0);
                                let avail = ui.available_size();
                                ui.vertical_centered(|ui| {
                                    ui.add(
                                        egui::Image::from_texture(tex)
                                            .max_size(Vec2::new(
                                                (avail.x - 4.0).max(80.0),
                                                (avail.y - 80.0).max(100.0),
                                            ))
                                            .corner_radius(CornerRadius::same(4)),
                                    );
                                });
                            }
                        } else {
                            if sp.sheets.len() > 1 {
                                ui.add_space(4.0);
                                ScrollArea::horizontal()
                                    .id_salt("sheet_tabs_scroll")
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            for (idx, s) in sp.sheets.iter().enumerate() {
                                                let sel = idx == self.preview.active_sheet;
                                                if ui
                                                    .selectable_label(sel, truncate_text(&s.name, 16))
                                                    .clicked()
                                                {
                                                    sheet_select_req = Some(idx);
                                                }
                                            }
                                        });
                                    });
                            }
                            let cur_idx = self.preview.active_sheet.min(sp.sheets.len() - 1);
                            let sheet = &sp.sheets[cur_idx];
                            ui.label(
                                RichText::new(format!(
                                    "{}: {}  |  {}: {}{}",
                                    i18n::tr(ui_lang, "preview-rows"),
                                    format_count(sheet.total_rows),
                                    i18n::tr(ui_lang, "preview-cols"),
                                    sheet.total_cols,
                                    if sheet.truncated {
                                        i18n::tr(ui_lang, "preview-sheet-capped")
                                    } else {
                                        ""
                                    }
                                ))
                                .size(11.0)
                                .color(p.text_secondary),
                            );
                            ui.add_space(4.0);
                            let grid_h = (ui.available_height() - 62.0).max(100.0);
                            ScrollArea::both()
                                .id_salt(("sheet_grid_scroll", cur_idx))
                                .max_height(grid_h)
                                .show(ui, |ui| {
                                    egui::Grid::new(("sheet_grid", cur_idx))
                                        .striped(true)
                                        .spacing(Vec2::new(8.0, 4.0))
                                        .show(ui, |ui| {
                                            for (r_idx, row) in sheet.rows.iter().enumerate() {
                                                for cell in row {
                                                    let disp = truncate_text(cell, 36);
                                                    let mut rt = RichText::new(if disp.is_empty() {
                                                        " "
                                                    } else {
                                                        &disp
                                                    })
                                                    .size(11.5);
                                                    if r_idx == 0 {
                                                        rt = rt.strong().color(p.text_primary);
                                                    } else {
                                                        rt = rt.color(p.text_primary);
                                                    }
                                                    ui.label(rt);
                                                }
                                                ui.end_row();
                                            }
                                        });
                                });
                        }

                        if let Some(ref meta) = meta_opt {
                            ui.add_space(6.0);
                            render_preview_path_footer(
                                ui,
                                p,
                                ui_lang,
                                &meta.path,
                                &mut open_path_req,
                                &mut copy_path_req,
                            );
                        }
                    }
                    PreviewData::Archive(arch) => {
                        if archive_locked {
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(i18n::tr(ui_lang, "preview-archive-locked"))
                                    .size(11.5)
                                    .color(p.text_secondary),
                            );
                        } else {
                        ui.label(
                            RichText::new(format!(
                                "{}: {}  |  {}: {}  |  {}",
                                i18n::tr(ui_lang, "preview-files"),
                                format_count(arch.total_files),
                                i18n::tr(ui_lang, "preview-dirs"),
                                format_count(arch.total_dirs),
                                format_bytes_lang(arch.total_uncompressed, ui_lang),
                            ))
                            .size(11.0)
                            .color(p.text_secondary),
                        );
                        if arch.truncated {
                            ui.label(
                                RichText::new(i18n::tr(ui_lang, "preview-arch-capped"))
                                .size(11.0)
                                .color(p.text_secondary),
                            );
                        }
                        ui.add_space(4.0);
                        let list_h = (ui.available_height() - 62.0).max(90.0);
                        ScrollArea::vertical()
                            .id_salt("zip_entries_scroll")
                            .max_height(list_h)
                            .show(ui, |ui| {
                                for e in &arch.entries {
                                    ui.horizontal(|ui| {
                                        // Leading icon: a folder glyph for directories,
                                        // the native file-type icon (generic fallback
                                        // while it loads) for files — same icon source
                                        // as the list view, so a zip preview matches.
                                        let icon_sz = Vec2::new(15.0, 15.0);
                                        if e.is_dir {
                                            let (rect, _) = ui.allocate_exact_size(
                                                icon_sz,
                                                egui::Sense::hover(),
                                            );
                                            icons::draw_folder_icon_colored(
                                                ui.painter(), rect, p, false, None,
                                            );
                                        } else {
                                            let (kind_label, ext) =
                                                crate::fs_ops::classify_kind(&e.name, false);
                                            let (rect, _) = ui.allocate_exact_size(
                                                icon_sz,
                                                egui::Sense::hover(),
                                            );
                                            paint_file_icon_cached(
                                                &mut self.os_icons,
                                                ui.painter(),
                                                rect,
                                                p,
                                                &kind_label,
                                                &ext,
                                                false,
                                            );
                                        }
                                        ui.add_space(5.0);
                                        let col = if e.is_dir {
                                            p.accent
                                        } else {
                                            p.text_primary
                                        };
                                        ui.label(
                                            RichText::new(truncate_text(&e.name, 30))
                                                .size(11.5)
                                                .color(col),
                                        );
                                        if !e.is_dir {
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    ui.label(
                                                        RichText::new(format_bytes_lang(
                                                            e.uncompressed_size,
                                                            ui_lang,
                                                        ))
                                                        .size(11.0)
                                                        .color(p.text_secondary),
                                                    );
                                                },
                                            );
                                        }
                                    });
                                }
                            });
                        }
                        if let Some(ref meta) = meta_opt {
                            ui.add_space(6.0);
                            render_preview_path_footer(
                                ui,
                                p,
                                ui_lang,
                                &meta.path,
                                &mut open_path_req,
                                &mut copy_path_req,
                            );
                        }
                    }
                    PreviewData::Audio { kind_label } => {
                        render_media_preview_card(
                            ui,
                            p,
                            ui_lang,
                            false,
                            kind_label,
                            &self.preview.media,
                            None,
                            &mut media_actions,
                        );
                        ui.add_space(10.0);
                        if let Some(ref meta) = meta_opt {
                            render_preview_meta_card(
                                ui,
                                p,
                                ui_lang,
                                meta,
                                &[],
                                &mut open_path_req,
                                &mut copy_path_req,
                            );
                        }
                    }
                    PreviewData::Video { kind_label, .. } => {
                        let tex_ref = self
                            .preview
                            .media_texture
                            .as_ref()
                            .or(self.preview.texture.as_ref());
                        render_media_preview_card(
                            ui,
                            p,
                            ui_lang,
                            true,
                            kind_label,
                            &self.preview.media,
                            tex_ref,
                            &mut media_actions,
                        );
                        ui.add_space(10.0);
                        let mut extra = Vec::new();
                        if let Some((w, h)) = self.preview.media.status.natural_size {
                            extra.push((
                                i18n::tr(ui_lang, "preview-resolution"),
                                format!("{w} x {h} px"),
                            ));
                        }
                        if let Some(ref meta) = meta_opt {
                            render_preview_meta_card(
                                ui,
                                p,
                                ui_lang,
                                meta,
                                &extra,
                                &mut open_path_req,
                                &mut copy_path_req,
                            );
                        }
                    }
                    PreviewData::Directory {
                        direct_items,
                        size_bytes,
                        capped,
                        entries,
                    } => {
                        ui.add_space(10.0);
                        let (icon_rect, _) =
                            ui.allocate_exact_size(Vec2::splat(48.0), Sense::hover());
                        let folder_col = self
                            .preview
                            .target_path
                            .as_deref()
                            .and_then(|pt| self.settings.folder_color(pt));
                        icons::draw_folder_icon_colored(
                            ui.painter(),
                            icon_rect,
                            p,
                            false,
                            folder_col,
                        );
                        ui.add_space(10.0);
                        let suffix = if *capped { "+" } else { "" };
                        let extra = vec![
                            (
                                i18n::tr(ui_lang, "preview-dir-inside"),
                                format_count(*direct_items),
                            ),
                            (
                                i18n::tr(ui_lang, "preview-dir-volume"),
                                format!("{}{suffix}", format_bytes_lang(*size_bytes, ui_lang)),
                            ),
                        ];
                        if let Some(ref meta) = meta_opt {
                            render_preview_meta_card(
                                ui,
                                p,
                                ui_lang,
                                meta,
                                &extra,
                                &mut open_path_req,
                                &mut copy_path_req,
                            );
                        }
                        ui.add_space(8.0);
                        if !entries.is_empty() {
                            ui.label(
                                RichText::new(i18n::tr(ui_lang, "preview-contents"))
                                    .size(12.0)
                                    .strong()
                                    .color(p.text_primary),
                            );
                            ui.add_space(4.0);
                            let list_h = (ui.available_height() - 90.0).max(120.0);
                            ScrollArea::vertical()
                                .id_salt("preview_dir_contents")
                                .max_height(list_h)
                                .show(ui, |ui| {
                                    ui.spacing_mut().item_spacing = Vec2::splat(2.0);
                                    let base_dir = self.preview.target_path.as_deref();
                                    for e in entries {
                                        let item_path =
                                            base_dir.map(|d| d.join(&e.name));
                                        let mut row_rect = None;
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing =
                                                Vec2::new(6.0, 2.0);
                                            let (icon_rect, _) =
                                                ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                                            if e.is_dir {
                                                let col = item_path
                                                    .as_deref()
                                                    .and_then(|pt| self.settings.folder_color(pt));
                                                icons::draw_folder_icon_colored(
                                                    ui.painter(),
                                                    icon_rect,
                                                    p,
                                                    false,
                                                    col,
                                                );
                                            } else {
                                                let ext = e
                                                    .name
                                                    .rsplit('.')
                                                    .next()
                                                    .unwrap_or("")
                                                    .to_ascii_lowercase();
                                                paint_file_icon_cached(
                                                    &mut self.os_icons,
                                                    ui.painter(),
                                                    icon_rect,
                                                    p,
                                                    "",
                                                    &ext,
                                                    false,
                                                );
                                            }
                                            ui.add_space(6.0);
                                            let name_resp = ui.label(
                                                RichText::new(truncate_text(&e.name, 40))
                                                    .size(11.5)
                                                    .color(p.text_primary),
                                            );
                                            row_rect = Some(name_resp.rect);
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    ui.label(
                                                        RichText::new(
                                                            format_bytes_lang(
                                                                e.size_bytes,
                                                                ui_lang,
                                                            ),
                                                        )
                                                        .size(10.5)
                                                        .color(p.text_secondary),
                                                    );
                                                },
                                            );
                                        });
                                        if let Some(rect) = row_rect {
                                            ui.painter().hline(
                                                rect.x_range(),
                                                rect.bottom() + 1.0,
                                                Stroke::new(0.5, p.border),
                                            );
                                        }
                                    }
                                    if *capped {
                                        ui.add_space(4.0);
                                        ui.label(
                                            RichText::new(
                                                i18n::tr(ui_lang, "preview-dir-capped"),
                                            )
                                            .size(11.0)
                                            .color(p.text_secondary),
                                        );
                                    }
                                });
                        }
                    }
                    PreviewData::Binary {
                        size_bytes,
                        kind_label,
                        head_bytes,
                    } => {
                        if !head_bytes.is_empty() {
                            let summary = if let Some(ref meta) = meta_opt {
                                format!(
                                    "Hex ({} / {})  |  {}",
                                    format_bytes_lang(head_bytes.len() as u64, ui_lang),
                                    format_bytes_lang(*size_bytes, ui_lang),
                                    format_timestamp(meta.modified_secs),
                                )
                            } else {
                                format!(
                                    "{kind_label}  |  Hex ({} / {})",
                                    format_bytes_lang(head_bytes.len() as u64, ui_lang),
                                    format_bytes_lang(*size_bytes, ui_lang),
                                )
                            };
                            ui.label(RichText::new(summary).size(11.0).color(p.text_secondary));
                            ui.add_space(3.0);

                            let dump = crate::syntax::format_hex_dump(head_bytes);
                            let hex_matches = if self.preview.find_query.trim().is_empty() {
                                Vec::new()
                            } else {
                                crate::syntax::find_case_insensitive_ranges(
                                    &dump,
                                    self.preview.find_query.trim(),
                                )
                            };
                            let active_match = render_preview_find_bar(
                                ui,
                                p,
                                ui_lang,
                                hex_matches.len(),
                                &mut self.preview.find_query,
                                &mut self.preview.find_match_idx,
                                &mut self.preview.find_scroll_request,
                            );
                            let scroll_frac = if self.preview.find_scroll_request {
                                self.preview.find_scroll_request = false;
                                active_match.and_then(|idx| hex_matches.get(idx)).map(|&(off, _)| {
                                    let lines = dump.lines().count().max(1);
                                    let li = crate::syntax::line_index_for_offset(&dump, off);
                                    (li as f32 / lines as f32).clamp(0.0, 1.0)
                                })
                            } else {
                                None
                            };
                            let job = crate::syntax::build_hex_layout_job(
                                &dump,
                                &syntax_theme,
                                11.2,
                                &hex_matches,
                                active_match,
                            );
                            ui.add_space(4.0);
                            let footer_reserve = if meta_opt.is_some() { 62.0 } else { 8.0 };
                            let text_h = (ui.available_height() - footer_reserve).max(90.0);
                            ScrollArea::both()
                                .id_salt("binary_hex_scroll")
                                .max_height(text_h)
                                .show(ui, |ui| {
                                    let resp = ui.add(
                                        egui::Label::new(job)
                                            .selectable(true)
                                            .wrap_mode(egui::TextWrapMode::Extend),
                                    );
                                    if let Some(frac) = scroll_frac {
                                        scroll_to_label_fraction(ui, resp.rect, frac);
                                    }
                                });
                            if let Some(ref meta) = meta_opt {
                                ui.add_space(6.0);
                                render_preview_path_footer(
                                    ui,
                                    p,
                                    ui_lang,
                                    &meta.path,
                                    &mut open_path_req,
                                    &mut copy_path_req,
                                );
                            }
                        } else {
                            ui.add_space(10.0);
                            let (icon_rect, _) =
                                ui.allocate_exact_size(Vec2::splat(46.0), Sense::hover());
                            let ext = meta_opt
                                .as_ref()
                                .map(|m| m.extension.as_str())
                                .unwrap_or("");
                            paint_file_icon_cached(
                                &mut self.os_icons,
                                ui.painter(),
                                icon_rect,
                                p,
                                kind_label,
                                ext,
                                false,
                            );
                            ui.add_space(8.0);
                            ui.label(
                                RichText::new(i18n::tr(ui_lang, "preview-unavailable"))
                                .size(11.5)
                                .color(p.text_secondary),
                            );
                            ui.add_space(8.0);
                            if let Some(ref meta) = meta_opt {
                                render_preview_meta_card(
                                    ui,
                                    p,
                                    ui_lang,
                                    meta,
                                    &[],
                                    &mut open_path_req,
                                    &mut copy_path_req,
                                );
                            } else {
                                ui.label(
                                    RichText::new(format!(
                                        "{}: {kind_label} ({})",
                                        i18n::tr(ui_lang, "preview-kind"),
                                        format_bytes_lang(*size_bytes, ui_lang)
                                    ))
                                    .size(12.0)
                                    .color(p.text_secondary),
                                );
                            }
                        }
                    }
                    PreviewData::Error(err) => {
                        ui.add_space(12.0);
                        ui.label(RichText::new(err).color(p.danger).size(12.5));
                    }
                        }
                    });
            });

        if let Some(idx) = sheet_select_req {
            self.preview.active_sheet = idx;
        }
        for act in media_actions {
            match act {
                MediaUiAction::TogglePlay => self.preview.media.toggle_play(),
                MediaUiAction::Seek(sec) => self.preview.media.seek(sec),
                MediaUiAction::SetVolume(v) => self.preview.media.set_volume(v),
                MediaUiAction::ToggleMute => self.preview.media.toggle_mute(),
            }
        }
        if let Some(path) = open_path_req
            && let Err(e) = fs_ops::open_with_system(&path)
        {
            self.set_notice(e, true);
        }
        if let Some(path) = copy_path_req {
            ui.ctx().copy_text(path.to_string_lossy().to_string());
            self.set_notice(self.tr("notice-path-copied"), false);
        }
    }

    fn render_status_bar(&self, ui: &mut egui::Ui, p: &Palette) {
        egui::Panel::bottom("status_bar")
            .frame(
                egui::Frame::new()
                    .fill(p.sidebar_bg)
                    .inner_margin(egui::Margin::symmetric(12, 4)),
            )
            .show(ui, |ui| {
                let panel_rect = ui.max_rect();
                ui.painter().hline(
                    panel_rect.left() - 12.0..=panel_rect.right() + 12.0,
                    panel_rect.top() - 4.0,
                    Stroke::new(1.0, p.border),
                );
                ui.horizontal(|ui| {
                    let ui_lang = self.ui_lang();
                    let tab = &self.tabs[self.active_tab];
                    let active_pane = tab.active();
                    let left_text = if let Some(ref resp) = tab.search_response {
                        let cnt = format_count(resp.total_matches);
                        i18n::tf(ui_lang, "status-found", &[("count", Arg::Str(&cnt))])
                    } else if matches!(active_pane.location, Location::Home) {
                        i18n::tf(
                            ui_lang,
                            "status-drives",
                            &[("count", Arg::Int(self.drives.len() as u64))],
                        )
                    } else {
                        let sel_count = active_pane.selected.len();
                        let items_cnt = format_count(active_pane.items.len());
                        if sel_count > 0 {
                            let sel_bytes: u64 = active_pane
                                .items
                                .iter()
                                .filter(|it| active_pane.selected.contains(&it.path) && !it.is_dir)
                                .map(|it| it.size)
                                .sum();
                            let sel_s = format_count(sel_count);
                            let sz_s = format_bytes_lang(sel_bytes, ui_lang);
                            i18n::tf(
                                ui_lang,
                                "status-items-selected",
                                &[
                                    ("count", Arg::Str(&items_cnt)),
                                    ("selected", Arg::Str(&sel_s)),
                                    ("size", Arg::Str(&sz_s)),
                                ],
                            )
                        } else {
                            i18n::tf(ui_lang, "status-items", &[("count", Arg::Str(&items_cnt))])
                        }
                    };
                    ui.label(RichText::new(left_text).size(11.5).color(p.text_secondary));

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let scanning = self.index_mgr.is_scanning.load(Ordering::Relaxed);
                        let index_txt = if scanning {
                            let cnt = format_count(self.index_mgr.scanned_count.load(Ordering::Relaxed));
                            i18n::tf(ui_lang, "status-scanning", &[("count", Arg::Str(&cnt))])
                        } else {
                            let cnt = format_count(self.index_mgr.total_count.load(Ordering::Relaxed));
                            i18n::tf(ui_lang, "status-index", &[("count", Arg::Str(&cnt))])
                        };
                        ui.label(RichText::new(index_txt).size(11.5).color(p.text_secondary));
                    });
                });
            });
    }

    fn render_jobs_bar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        if self.job_mgr.jobs.is_empty() {
            return;
        }
        let ui_lang = self.ui_lang();
        egui::Panel::bottom("jobs_bar")
            .frame(
                egui::Frame::new()
                    .fill(p.toolbar_bg)
                    .inner_margin(egui::Margin::symmetric(12, 6)),
            )
            .show(ui, |ui| {
                let panel_rect = ui.max_rect();
                ui.painter().hline(
                    panel_rect.left() - 12.0..=panel_rect.right() + 12.0,
                    panel_rect.top() - 6.0,
                    Stroke::new(1.0, p.border),
                );
                for job in &self.job_mgr.jobs {
                    ui.horizontal(|ui| {
                        let verb = i18n::tr(
                            ui_lang,
                            match job.kind {
                                JobKind::Copy => "job-running-copy",
                                JobKind::Move => "job-running-move",
                                JobKind::Trash => "job-running-trash",
                                JobKind::Delete => "job-running-delete",
                                JobKind::Compress => "job-running-compress",
                                JobKind::Extract => "job-running-extract",
                            },
                        );
                        let bt = job.bytes_total.load(Ordering::Relaxed);
                        let bd = job.bytes_done.load(Ordering::Relaxed);
                        let info = if bt > 0 {
                            format!(
                                "{verb}: {} ({} / {})",
                                job.label,
                                format_bytes_lang(bd, ui_lang),
                                format_bytes_lang(bt, ui_lang)
                            )
                        } else {
                            let id = job.items_done.load(Ordering::Relaxed);
                            let it = job.items_total.load(Ordering::Relaxed);
                            if it > 0 {
                                format!("{verb}: {} ({id}/{it})", job.label)
                            } else {
                                format!("{verb}: {}...", job.label)
                            }
                        };
                        ui.label(RichText::new(info).size(12.0).color(p.text_primary));

                        let frac = job.progress_fraction().unwrap_or(0.0);
                        let (bar_rect, _) =
                            ui.allocate_exact_size(Vec2::new(140.0, 6.0), Sense::hover());
                        ui.painter()
                            .rect_filled(bar_rect, CornerRadius::same(3), p.drive_bar_bg);
                        let mut fill = bar_rect;
                        fill.set_width(bar_rect.width() * frac);
                        ui.painter()
                            .rect_filled(fill, CornerRadius::same(3), p.drive_bar_fill);

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let cancelling = job.cancelled.load(Ordering::Relaxed);
                            let btn_lbl = if cancelling {
                                i18n::tr(ui_lang, "common-cancelling")
                            } else {
                                i18n::tr(ui_lang, "common-cancel")
                            };
                            if ui.add_enabled(!cancelling, egui::Button::new(btn_lbl)).clicked() {
                                job.cancelled.store(true, Ordering::Relaxed);
                            }
                        });
                    });
                }
            });
    }

    fn add_paths_to_shelf(&mut self, incoming: &[PathBuf]) {
        let was_open = self.settings.shelf_open;
        let added = merge_shelf_paths(&mut self.settings.shelf_items, incoming);
        if added > 0 {
            self.settings.shelf_open = true;
            self.save_settings();
            let msg = self.tf("notice-shelf-added", &[("count", Arg::Int(added as u64))]);
            self.set_notice(msg, false);
        } else if !incoming.is_empty() && !was_open {
            self.settings.shelf_open = true;
            self.save_settings();
        }
    }

    fn render_drop_shelf(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let drag_from_shelf = self.internal_drag.as_ref().is_some_and(|d| d.from_shelf);
        let has_dropped_files = ui.ctx().input(|i| !i.raw.dropped_files.is_empty());
        let dragging_into_shelf = self.is_dragging_files(ui.ctx()) && !drag_from_shelf;
        if !self.settings.shelf_open && !dragging_into_shelf && !has_dropped_files {
            return;
        }

        let ui_lang = self.ui_lang();
        let cursor = ui.input(|i| i.pointer.hover_pos().or_else(|| i.pointer.latest_pos()));

        if !self.settings.shelf_open {
            // Keep the peek target floating so dragging files between split panes never shrinks columns.
            let screen_rect = ui.ctx().content_rect();
            let peek_w = 120.0_f32;
            let peek_h = 132.0_f32;
            let anchor_pos = egui::Pos2::new(
                (screen_rect.right() - peek_w - 14.0).max(screen_rect.left() + 8.0),
                (screen_rect.center().y - peek_h * 0.5).max(screen_rect.top() + 84.0),
            );
            let tentative_rect = egui::Rect::from_min_size(anchor_pos, Vec2::new(peek_w, peek_h));
            let hovered_drop =
                dragging_into_shelf && cursor.is_some_and(|pos| tentative_rect.contains(pos));

            let area_resp = egui::Area::new(
                egui::Id::from(ui.ctx().viewport_id()).with("drop_shelf_peek_overlay"),
            )
                .order(egui::Order::Foreground)
                .fixed_pos(anchor_pos)
                .interactable(false)
                .show(ui.ctx(), |ui| {
                    let frame_fill = if hovered_drop {
                        Color32::from_rgba_unmultiplied(
                            p.selected_bg.r(),
                            p.selected_bg.g(),
                            p.selected_bg.b(),
                            242,
                        )
                    } else {
                        Color32::from_rgba_unmultiplied(
                            p.sidebar_bg.r(),
                            p.sidebar_bg.g(),
                            p.sidebar_bg.b(),
                            232,
                        )
                    };
                    egui::Frame::new()
                        .fill(frame_fill)
                        .corner_radius(CornerRadius::same(8))
                        .stroke(Stroke::new(
                            if hovered_drop { 2.0 } else { 1.0 },
                            if hovered_drop { p.accent } else { p.border },
                        ))
                        .inner_margin(egui::Margin::symmetric(10, 12))
                        .show(ui, |ui| {
                            ui.set_min_size(Vec2::new(peek_w - 20.0, peek_h - 24.0));
                            ui.set_max_width(peek_w - 20.0);
                            ui.vertical_centered(|ui| {
                                ui.add_space(10.0);
                                let (icon_r, _) =
                                    ui.allocate_exact_size(Vec2::splat(26.0), Sense::hover());
                                icons::draw_shelf_icon(
                                    ui.painter(),
                                    icon_r,
                                    if hovered_drop { p.accent } else { p.text_primary },
                                );
                                ui.add_space(8.0);
                                ui.label(
                                    RichText::new(i18n::tr(ui_lang, "shelf-drop-peek"))
                                        .size(11.5)
                                        .strong()
                                        .color(if hovered_drop { p.accent } else { p.text_primary }),
                                );
                            });
                        });
                });
            self.shelf_drop_rect = Some(area_resp.response.rect);
            return;
        }

        egui::Panel::right("drop_shelf_panel")
            .default_size(230.0)
            .min_size(190.0)
            .max_size(340.0)
            .frame(
                egui::Frame::new()
                    .fill(p.sidebar_bg)
                    .inner_margin(egui::Margin::symmetric(10, 10)),
            )
            .show(ui, |ui| {
                let full_rect = ui.max_rect().expand2(Vec2::new(10.0, 10.0));
                self.shelf_drop_rect = Some(full_rect);
                let hovered_drop =
                    dragging_into_shelf && cursor.is_some_and(|pos| full_rect.contains(pos));

                ui.painter().vline(
                    full_rect.left(),
                    full_rect.top()..=full_rect.bottom(),
                    Stroke::new(
                        if hovered_drop { 2.0 } else { 1.0 },
                        if hovered_drop { p.accent } else { p.border },
                    ),
                );
                if hovered_drop {
                    ui.painter().rect_filled(
                        full_rect.shrink(1.0),
                        CornerRadius::ZERO,
                        Color32::from_rgba_unmultiplied(
                            p.selected_bg.r(),
                            p.selected_bg.g(),
                            p.selected_bg.b(),
                            110,
                        ),
                    );
                }

                let active_dir = self.active_folder_path();
                let in_archive = self.is_in_archive();
                let search_active = !self.tabs[self.active_tab].search_query.trim().is_empty();
                let selected_now = if !in_archive || search_active {
                    self.active_selected_paths()
                } else {
                    Vec::new()
                };

                let mut close_shelf = false;
                let mut clear_shelf = false;
                let mut start_shelf_drag: Option<(Vec<PathBuf>, egui::Pos2)> = None;
                let mut do_copy_here = false;
                let mut do_move_here = false;
                let mut do_pack_zip = false;
                let mut add_selected = false;

                ui.horizontal(|ui| {
                    let count = self.settings.shelf_items.len();
                    let header = if count == 0 {
                        String::from(i18n::tr(ui_lang, "shelf-title"))
                    } else {
                        format!("{} ({count})", i18n::tr(ui_lang, "shelf-title"))
                    };
                    ui.label(
                        RichText::new(truncate_text(&header, 22))
                            .size(12.5)
                            .strong()
                            .color(p.text_primary),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("x").clicked() {
                            close_shelf = true;
                        }
                        if count > 0
                            && ui
                                .button(RichText::new(i18n::tr(ui_lang, "shelf-clear")).size(11.0))
                                .clicked()
                        {
                            clear_shelf = true;
                        }
                    });
                });

                ui.separator();

                let count = self.settings.shelf_items.len();
                if count > 0 {
                    let drag_lbl = i18n::tf(
                        ui_lang,
                        "shelf-drag-all",
                        &[("count", Arg::Int(count as u64))],
                    );
                    let drag_chip = ui.add_sized(
                        Vec2::new(ui.available_width(), 26.0),
                        egui::Button::new(RichText::new(drag_lbl).size(12.0).strong().color(p.accent))
                            .fill(p.selected_bg)
                            .stroke(Stroke::new(1.0, p.accent))
                            .sense(Sense::click_and_drag()),
                    );
                    if drag_chip.drag_started_by(egui::PointerButton::Primary) {
                        let pos = drag_chip
                            .interact_pointer_pos()
                            .or(cursor)
                            .unwrap_or(drag_chip.rect.center());
                        start_shelf_drag = Some((self.settings.shelf_items.clone(), pos));
                    }

                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::splat(4.0);
                        if active_dir.is_some() {
                            if ui
                                .button(
                                    RichText::new(i18n::tr(ui_lang, "shelf-copy-here")).size(11.5),
                                )
                                .clicked()
                            {
                                do_copy_here = true;
                            }
                            if ui
                                .button(
                                    RichText::new(i18n::tr(ui_lang, "shelf-move-here")).size(11.5),
                                )
                                .clicked()
                            {
                                do_move_here = true;
                            }
                        }
                        if ui
                            .button(RichText::new(i18n::tr(ui_lang, "shelf-pack-zip")).size(11.5))
                            .clicked()
                        {
                            do_pack_zip = true;
                        }
                        if !selected_now.is_empty()
                            && ui
                                .button(
                                    RichText::new(i18n::tr(ui_lang, "shelf-add-selected"))
                                        .size(11.5),
                                )
                                .clicked()
                        {
                            add_selected = true;
                        }
                    });
                    ui.separator();
                } else if !selected_now.is_empty() {
                    if ui
                        .button(RichText::new(i18n::tr(ui_lang, "shelf-add-selected")).size(11.5))
                        .clicked()
                    {
                        add_selected = true;
                    }
                    ui.add_space(4.0);
                }

                let mut remove_idx: Option<usize> = None;
                let mut reveal_item: Option<PathBuf> = None;
                if self.settings.shelf_items.is_empty() {
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(i18n::tr(ui_lang, "shelf-empty-hint"))
                            .size(11.5)
                            .color(if hovered_drop { p.accent } else { p.text_secondary }),
                    );
                } else {
                    ScrollArea::vertical()
                        .id_salt("drop_shelf_items")
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 5.0;
                            for idx in 0..self.settings.shelf_items.len() {
                                let item_path = self.settings.shelf_items[idx].clone();
                                let is_dir = item_path.is_dir();
                                let fname = item_path
                                    .file_name()
                                    .map(|n| n.to_string_lossy().to_string())
                                    .unwrap_or_else(|| item_path.to_string_lossy().to_string());
                                let parent_name = item_path
                                    .parent()
                                    .and_then(|par| par.file_name())
                                    .map(|n| n.to_string_lossy().to_string())
                                    .unwrap_or_default();
                                let ext = item_path
                                    .extension()
                                    .and_then(|e| e.to_str())
                                    .unwrap_or("");
                                let folder_col = if is_dir {
                                    self.settings.folder_color(&item_path)
                                } else {
                                    None
                                };

                                let card_id = ui.scope_id().with(("shelf_card_hover", idx, &item_path));
                                let prev_hovered =
                                    ui.data(|d| d.get_temp::<bool>(card_id)).unwrap_or(false);
                                let mut x_btn_rect = egui::Rect::NOTHING;

                                let card_frame = egui::Frame::new()
                                    .fill(if prev_hovered { p.card_hover } else { p.card_bg })
                                    .corner_radius(CornerRadius::same(4))
                                    .stroke(Stroke::new(
                                        1.0,
                                        if prev_hovered { p.accent } else { p.border },
                                    ))
                                    .inner_margin(egui::Margin::symmetric(6, 5))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 6.0;
                                            let (icon_rect, _) = ui.allocate_exact_size(
                                                Vec2::splat(16.0),
                                                Sense::hover(),
                                            );
                                            if is_dir {
                                                icons::draw_folder_icon_colored(
                                                    ui.painter(),
                                                    icon_rect,
                                                    p,
                                                    false,
                                                    folder_col,
                                                );
                                            } else {
                                                paint_file_icon_cached(
                                                    &mut self.os_icons,
                                                    ui.painter(),
                                                    icon_rect,
                                                    p,
                                                    "",
                                                    ext,
                                                    false,
                                                );
                                            }

                                            ui.vertical(|ui| {
                                                ui.spacing_mut().item_spacing.y = 1.0;
                                                let max_name_w =
                                                    (ui.available_width() - 22.0).max(40.0);
                                                ui.add_sized(
                                                    Vec2::new(max_name_w, 16.0),
                                                    egui::Label::new(
                                                        RichText::new(truncate_text(&fname, 20))
                                                            .size(11.5)
                                                            .color(p.text_primary),
                                                    ),
                                                );
                                                if !parent_name.is_empty() {
                                                    ui.label(
                                                        RichText::new(truncate_text(
                                                            &parent_name,
                                                            22,
                                                        ))
                                                        .size(10.0)
                                                        .color(p.text_secondary),
                                                    );
                                                }
                                            });

                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    let x_resp = ui.add(
                                                        egui::Button::new(
                                                            RichText::new("x")
                                                                .size(10.5)
                                                                .color(p.text_secondary),
                                                        )
                                                        .frame(false),
                                                    );
                                                    x_btn_rect = x_resp.rect;
                                                    if x_resp.clicked() {
                                                        remove_idx = Some(idx);
                                                    }
                                                },
                                            );
                                        });
                                    });

                                let card_rect = card_frame.response.rect;
                                let drag_right = if x_btn_rect != egui::Rect::NOTHING {
                                    (x_btn_rect.left() - 2.0).max(card_rect.min.x + 24.0)
                                } else {
                                    card_rect.max.x
                                };
                                let drag_rect = egui::Rect::from_min_max(
                                    card_rect.min,
                                    egui::Pos2::new(drag_right, card_rect.max.y),
                                );
                                let item_resp = ui
                                    .interact(
                                        drag_rect,
                                        ui.scope_id().with(("shelf_card_drag", idx, &item_path)),
                                        Sense::click_and_drag(),
                                    )
                                    .on_hover_text(item_path.to_string_lossy());
                                ui.data_mut(|d| d.insert_temp(card_id, item_resp.hovered()));

                                if item_resp.drag_started_by(egui::PointerButton::Primary) {
                                    let pos = item_resp
                                        .interact_pointer_pos()
                                        .or(cursor)
                                        .unwrap_or(drag_rect.center());
                                    start_shelf_drag = Some((vec![item_path.clone()], pos));
                                } else if item_resp.double_clicked() {
                                    reveal_item = Some(item_path.clone());
                                }
                            }
                        });
                }

                if let Some((drag_paths, pos)) = start_shelf_drag
                    && !drag_paths.is_empty()
                {
                    self.internal_drag = Some(InternalDrag {
                        origin_pane: None,
                        origin_dir: None,
                        paths: drag_paths,
                        start_pos: pos,
                        active: true,
                        from_shelf: true,
                    });
                }
                let mut shelf_changed = false;
                if let Some(idx) = remove_idx
                    && idx < self.settings.shelf_items.len()
                {
                    self.settings.shelf_items.remove(idx);
                    shelf_changed = true;
                }
                if let Some(item_path) = reveal_item
                    && let Some(parent) = item_path.parent()
                {
                    if parent.is_dir() {
                        self.navigate_and_select(parent.to_path_buf(), item_path);
                    } else {
                        let fallback =
                            resolve_unavailable_fallback(&Location::Folder(parent.to_path_buf()));
                        self.navigate_to(fallback);
                        self.set_notice(self.tr("notice-location-unavailable"), false);
                    }
                }
                if add_selected {
                    self.add_paths_to_shelf(&selected_now);
                }
                if do_copy_here && let Some(dest) = active_dir.as_ref() {
                    let prev_len = self.settings.shelf_items.len();
                    self.settings
                        .shelf_items
                        .retain(|src| std::fs::symlink_metadata(src).is_ok());
                    if self.settings.shelf_items.len() != prev_len {
                        shelf_changed = true;
                    }
                    let valid: Vec<PathBuf> = self
                        .settings
                        .shelf_items
                        .iter()
                        .filter(|src| !dest.starts_with(src.as_path()))
                        .cloned()
                        .collect();
                    if !valid.is_empty() {
                        self.job_mgr.spawn_paste(
                            FileClipboard {
                                op: ClipboardOp::Copy,
                                paths: valid,
                            },
                            dest.clone(),
                        );
                    }
                }
                if do_move_here && let Some(dest) = active_dir.as_ref() {
                    let prev_len = self.settings.shelf_items.len();
                    self.settings
                        .shelf_items
                        .retain(|src| std::fs::symlink_metadata(src).is_ok());
                    let valid: Vec<PathBuf> = self
                        .settings
                        .shelf_items
                        .iter()
                        .filter(|src| {
                            src.as_path() != dest.as_path()
                                && !dest.starts_with(src.as_path())
                                && src.parent() != Some(dest.as_path())
                        })
                        .cloned()
                        .collect();
                    if !valid.is_empty() {
                        // NOTE: We don't remove moved items from the shelf here because
                        // spawn_paste is asynchronous. Removing them before the move
                        // completes could lose data if the move fails. Items that no
                        // exist on disk are pruned by the retain() call above instead.
                        self.job_mgr.spawn_paste(
                            FileClipboard {
                                op: ClipboardOp::Cut,
                                paths: valid,
                            },
                            dest.clone(),
                        );
                    }
                    if self.settings.shelf_items.len() != prev_len {
                        shelf_changed = true;
                    }
                }
                if do_pack_zip {
                    let prev_len = self.settings.shelf_items.len();
                    self.settings
                        .shelf_items
                        .retain(|p| std::fs::symlink_metadata(p).is_ok());
                    if self.settings.shelf_items.len() != prev_len {
                        shelf_changed = true;
                    }
                    let existing = self.settings.shelf_items.clone();
                    if !existing.is_empty()
                        && let Some(dest_zip) = shelf_zip_target(active_dir.as_deref(), &existing)
                    {
                        self.job_mgr.spawn_compress(existing, dest_zip, None);
                    }
                }
                if clear_shelf && !self.settings.shelf_items.is_empty() {
                    self.settings.shelf_items.clear();
                    shelf_changed = true;
                }
                if close_shelf && self.settings.shelf_open {
                    self.settings.shelf_open = false;
                    shelf_changed = true;
                }
                if shelf_changed {
                    self.save_settings();
                }
            });
    }

    fn render_main_content(&mut self, ui: &mut egui::Ui, p: &Palette) {
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(p.window_bg)
                    .inner_margin(egui::Margin::symmetric(12, 12)),
            )
            .show(ui, |ui| {
                if let Some((msg, is_err, _)) = self.status_notice.clone() {
                    let bg = if is_err {
                        Color32::from_rgba_unmultiplied(p.danger.r(), p.danger.g(), p.danger.b(), 28)
                    } else {
                        p.selected_bg
                    };
                    let fg = if is_err { p.danger } else { p.text_primary };
                    egui::Frame::new()
                        .fill(bg)
                        .corner_radius(CornerRadius::same(4))
                        .stroke(Stroke::new(1.0, fg))
                        .inner_margin(egui::Margin::symmetric(10, 5))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(msg).color(fg).size(12.5));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui.button("x").clicked() {
                                        self.status_notice = None;
                                    }
                                });
                            });
                        });
                    ui.add_space(8.0);
                }

                let has_search = !self.tabs[self.active_tab].search_query.trim().is_empty();
                if has_search {
                    self.render_search_results(ui, p);
                    return;
                }

                let has_split = self.tabs[self.active_tab].right.is_some();
                if !has_split {
                    self.render_pane_root(ui, p, ActivePane::Left, false);
                } else {
                    let avail = ui.available_size();
                    let pane_w = ((avail.x - 13.0) * 0.5).max(160.0);
                    let pane_h = avail.y.max(120.0);
                    ui.horizontal(|ui| {
                        ui.allocate_ui_with_layout(
                            Vec2::new(pane_w, pane_h),
                            Layout::top_down(Align::Min),
                            |ui| {
                                self.render_pane_root(ui, p, ActivePane::Left, true);
                            },
                        );
                        let (sep_rect, _) =
                            ui.allocate_exact_size(Vec2::new(1.0, pane_h), Sense::hover());
                        ui.painter().vline(
                            sep_rect.center().x,
                            sep_rect.top()..=sep_rect.bottom(),
                            Stroke::new(1.0, p.border),
                        );
                        ui.allocate_ui_with_layout(
                            Vec2::new(pane_w, pane_h),
                            Layout::top_down(Align::Min),
                            |ui| {
                                self.render_pane_root(ui, p, ActivePane::Right, true);
                            },
                        );
                    });
                }
            });
    }

    fn render_pane_root(
        &mut self,
        ui: &mut egui::Ui,
        p: &Palette,
        side: ActivePane,
        in_split: bool,
    ) {
        let is_active = self.tabs[self.active_tab].active_pane == side;
        let ui_lang = self.ui_lang();
        let mut loc = self.tabs[self.active_tab].pane(side).location.clone();

        if in_split {
            let mut switch_and_nav: Option<Location> = None;
            let mut activate_only = false;
            let bar_col = if is_active { p.accent } else { p.border };
            let bg_col = if is_active { p.card_hover } else { p.card_bg };

            let drag_active = self.is_dragging_files(ui.ctx());
            let drag_paths: Vec<PathBuf> = self
                .internal_drag
                .as_ref()
                .filter(|d| d.active)
                .map(|d| d.paths.clone())
                .unwrap_or_default();
            let hover_ptr = ui.input(|i| i.pointer.hover_pos());
            let mut bread_drop: Option<PathBuf> = None;

            let frame_resp = egui::Frame::new()
                .fill(bg_col)
                .corner_radius(CornerRadius::same(3))
                .inner_margin(egui::Margin::symmetric(6, 4))
                .show(ui, |ui| {
                    ui.set_min_width((ui.available_width() - 12.0).max(80.0));
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 3.0;
                        if let Some(BreadcrumbClick::Navigate(target)) = render_breadcrumbs_tail(
                            ui,
                            p,
                            ui_lang,
                            is_active,
                            &loc,
                            3,
                            18,
                            if drag_active { Some(&drag_paths) } else { None },
                            hover_ptr,
                            &mut bread_drop,
                        ) {
                            switch_and_nav = Some(target);
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let can_up = !matches!(loc, Location::Home);
                            if can_up
                                && icon_button(
                                    ui,
                                    p,
                                    true,
                                    i18n::tr(ui_lang, "nav-up"),
                                    icons::draw_arrow_up,
                                )
                            {
                                let next_loc = match &loc {
                                    Location::Folder(path) => match path.parent() {
                                        Some(parent) => Location::Folder(parent.to_path_buf()),
                                        None => Location::Home,
                                    },
                                    Location::Archive { archive, inner } => {
                                        if let Some((parent_inner, _)) = inner.rsplit_once('/') {
                                            Location::Archive {
                                                archive: archive.clone(),
                                                inner: parent_inner.to_string(),
                                            }
                                        } else if !inner.is_empty() {
                                            Location::Archive {
                                                archive: archive.clone(),
                                                inner: String::new(),
                                            }
                                        } else {
                                            match archive.parent() {
                                                Some(parent) => {
                                                    Location::Folder(parent.to_path_buf())
                                                }
                                                None => Location::Home,
                                            }
                                        }
                                    }
                                    Location::Home => Location::Home,
                                };
                                switch_and_nav = Some(next_loc);
                            }
                        });
                    });
                });

            if let Some(bd) = bread_drop {
                self.drop_hover_dir = Some(bd);
            }
            let hdr_rect = frame_resp.response.rect;
            let top_strip = egui::Rect::from_min_size(
                hdr_rect.min,
                Vec2::new(hdr_rect.width(), if is_active { 2.0 } else { 1.0 }),
            );
            if is_active {
                paint_accent_fill(ui.painter(), top_strip, CornerRadius::ZERO, p);
            } else {
                ui.painter()
                    .rect_filled(top_strip, CornerRadius::ZERO, bar_col);
            }
            if frame_resp.response.interact(Sense::click()).clicked() {
                activate_only = true;
            }
            if let Some(target_loc) = switch_and_nav {
                self.tabs[self.active_tab].active_pane = side;
                self.navigate_to(target_loc);
                loc = self.tabs[self.active_tab].pane(side).location.clone();
            } else if activate_only {
                self.tabs[self.active_tab].active_pane = side;
                self.sync_address_from_active();
            }
            ui.add_space(4.0);
        }

        let pane_top = ui.cursor().top();
        let pane_bounds = egui::Rect::from_min_max(
            egui::Pos2::new(ui.max_rect().left(), pane_top),
            ui.max_rect().max,
        );
        let slot = match side {
            ActivePane::Left => 0,
            ActivePane::Right => 1,
        };
        self.pane_hover_rects[slot] = Some((side, pane_bounds));
        if let Location::Folder(ref path) = loc {
            self.pane_drop_zones[slot] = Some((side, pane_bounds, path.clone()));
        }

        ui.push_id(
            match side {
                ActivePane::Left => "pane_left",
                ActivePane::Right => "pane_right",
            },
            |ui| match loc {
                Location::Home => self.render_home_view(ui, p, side),
                Location::Folder(path) => self.render_folder_view(ui, p, side, &path, None),
                Location::Archive { archive, inner } => {
                    self.render_folder_view(ui, p, side, &archive, Some(&inner))
                }
            },
        );
    }

    fn render_home_view(&mut self, ui: &mut egui::Ui, p: &Palette, side: ActivePane) {
        let ui_lang = self.ui_lang();
        ScrollArea::vertical().show(ui, |ui| {
            ui.label(
                RichText::new(i18n::tr(ui_lang, "sidebar-drives"))
                    .size(14.5)
                    .strong()
                    .color(p.text_primary),
            );
            ui.add_space(12.0);

            let drives_list = self.drives.clone();
            let mut open_folder = None;
            let mut open_tab_folder = None;
            let mut unpin_folder = None;
            let mut eject_drive = None;
            let mut disk_props = None;

            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::splat(12.0);
                for d in &drives_list {
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(288.0, 76.0), Sense::click());
                    let bg = if resp.hovered() { p.card_hover } else { p.card_bg };
                    let border_col = if resp.hovered() { p.accent } else { p.border };
                    ui.painter().rect_filled(rect, CornerRadius::same(6), bg);
                    ui.painter().rect_stroke(
                        rect,
                        CornerRadius::same(6),
                        Stroke::new(1.0, border_col),
                        egui::StrokeKind::Inside,
                    );

                    let icon_rect = egui::Rect::from_min_size(
                        rect.min + Vec2::new(16.0, 16.0),
                        Vec2::splat(36.0),
                    );
                    icons::draw_drive_icon(ui.painter(), icon_rect, p, d.is_removable);

                    let title = if d.mount_point.to_string_lossy() == "/" {
                        d.name.clone()
                    } else {
                        format!("{} ({})", d.name, d.mount_point.display())
                    };
                    ui.painter().text(
                        rect.min + Vec2::new(64.0, 22.0),
                        egui::Align2::LEFT_CENTER,
                        truncate_text(&title, 25),
                        egui::FontId::proportional(13.0),
                        p.text_primary,
                    );

                    let bar_rect = egui::Rect::from_min_size(
                        rect.min + Vec2::new(64.0, 36.0),
                        Vec2::new(186.0, 6.0),
                    );
                    ui.painter()
                        .rect_filled(bar_rect, CornerRadius::same(3), p.drive_bar_bg);
                    let mut fill = bar_rect;
                    fill.set_width(bar_rect.width() * d.used_fraction());
                    if d.used_fraction() > 0.9 {
                        ui.painter()
                            .rect_filled(fill, CornerRadius::same(3), p.drive_bar_warn);
                    } else {
                        paint_accent_fill(ui.painter(), fill, CornerRadius::same(3), p);
                    }

                    let avail_s = format_bytes_lang(d.available_bytes, ui_lang);
                    let total_s = format_bytes_lang(d.total_bytes, ui_lang);
                    let free_txt = i18n::tf(
                        ui_lang,
                        "home-drive-free",
                        &[("avail", Arg::Str(&avail_s)), ("total", Arg::Str(&total_s))],
                    );
                    ui.painter().text(
                        rect.min + Vec2::new(64.0, 56.0),
                        egui::Align2::LEFT_CENTER,
                        free_txt,
                        egui::FontId::proportional(11.5),
                        p.text_secondary,
                    );
                    let chev_rect = egui::Rect::from_center_size(
                        egui::Pos2::new(rect.right() - 18.0, rect.center().y),
                        Vec2::splat(13.0),
                    );
                    icons::draw_chevron_right(
                        ui.painter(),
                        chev_rect,
                        if resp.hovered() { p.accent } else { p.text_secondary },
                    );

                    if resp.clicked() {
                        open_folder = Some(d.mount_point.clone());
                    }
                    resp.context_menu(|ui| {
                        apply_compact_menu_style(ui, p);
                        if menu_btn(
                            ui,
                            p,
                            i18n::tr(ui_lang, "home-open-new-tab"),
                            None,
                            false,
                        ) {
                            open_tab_folder = Some(d.mount_point.clone());
                            ui.close();
                        }
                        if drives::drive_is_ejectable(d)
                            && menu_btn(ui, p, i18n::tr(ui_lang, "ctx-eject"), None, false)
                        {
                            eject_drive = Some(d.mount_point.clone());
                            ui.close();
                        }
                        if menu_btn(ui, p, i18n::tr(ui_lang, "common-properties"), None, false) {
                            disk_props = Some(d.clone());
                            ui.close();
                        }
                    });
                }
            });

            ui.add_space(24.0);
            ui.label(
                RichText::new(i18n::tr(ui_lang, "home-pinned-folders"))
                .size(14.5)
                .strong()
                .color(p.text_primary),
            );
            ui.add_space(12.0);

            let pinned = self.settings.pinned_folders.clone();
            if pinned.is_empty() {
                ui.label(
                    RichText::new(i18n::tr(ui_lang, "home-pinned-empty"))
                    .size(12.5)
                    .color(p.text_secondary),
                );
            } else {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::splat(12.0);
                    for pf in &pinned {
                        let name = localized_folder_name_lang(pf, ui_lang);
                        let (rect, resp) =
                            ui.allocate_exact_size(Vec2::new(152.0, 80.0), Sense::click());
                        let bg = if resp.hovered() { p.card_hover } else { p.card_bg };
                        let border_col = if resp.hovered() { p.accent } else { p.border };
                        ui.painter().rect_filled(rect, CornerRadius::same(6), bg);
                        ui.painter().rect_stroke(
                            rect,
                            CornerRadius::same(6),
                            Stroke::new(1.0, border_col),
                            egui::StrokeKind::Inside,
                        );
                        let icon_rect = egui::Rect::from_min_size(
                            rect.min + Vec2::new(16.0, 12.0),
                            Vec2::splat(32.0),
                        );
                        icons::draw_folder_icon_colored(
                            ui.painter(),
                            icon_rect,
                            p,
                            false,
                            self.settings.folder_color(pf),
                        );
                        ui.painter().text(
                            rect.min + Vec2::new(16.0, 60.0),
                            egui::Align2::LEFT_CENTER,
                            truncate_text(&name, 14),
                            egui::FontId::proportional(13.0),
                            p.text_primary,
                        );
                        let chev_rect = egui::Rect::from_center_size(
                            egui::Pos2::new(rect.right() - 16.0, rect.min.y + 60.0),
                            Vec2::splat(12.0),
                        );
                        icons::draw_chevron_right(
                            ui.painter(),
                            chev_rect,
                            if resp.hovered() { p.accent } else { p.text_secondary },
                        );
                        if resp.clicked() {
                            open_folder = Some(pf.clone());
                        }
                        resp.context_menu(|ui| {
                            apply_compact_menu_style(ui, p);
                            if menu_btn(
                                ui,
                                p,
                                i18n::tr(ui_lang, "home-open-new-tab"),
                                None,
                                false,
                            ) {
                                open_tab_folder = Some(pf.clone());
                                ui.close();
                            }
                            if menu_btn(
                                ui,
                                p,
                                i18n::tr(ui_lang, "action-unpin"),
                                None,
                                false,
                            ) {
                                unpin_folder = Some(pf.clone());
                                ui.close();
                            }
                        });
                    }
                });
            }

            if let Some(target) = open_folder {
                self.tabs[self.active_tab].active_pane = side;
                self.navigate_to(Location::Folder(target));
            }
            if let Some(target) = open_tab_folder {
                self.open_new_tab(Location::Folder(target));
            }
            if let Some(target) = unpin_folder {
                self.toggle_pin(&target);
            }
            if let Some(target) = eject_drive {
                self.spawn_eject(target);
            }
            if let Some(info) = disk_props {
                self.modal = ModalState::DiskProperties(info);
            }
        });
    }

    fn render_folder_view(
        &mut self,
        ui: &mut egui::Ui,
        p: &Palette,
        side: ActivePane,
        dir: &Path,
        archive_inner: Option<&str>,
    ) {
        let in_archive = archive_inner.is_some();
        let pane = self.tabs[self.active_tab].pane(side);
        let ui_lang = self.ui_lang();
        if let Some(err) = pane.last_dir_error.clone() {
            ui.add_space(16.0);
            egui::Frame::new()
                .fill(p.card_bg)
                .corner_radius(CornerRadius::same(8))
                .stroke(Stroke::new(1.0, p.border))
                .inner_margin(egui::Margin::symmetric(16, 14))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(i18n::tr(ui_lang, "error-folder-open-title"))
                            .size(14.5)
                            .strong()
                            .color(p.text_primary),
                    );
                    ui.add_space(4.0);
                    ui.label(RichText::new(err).color(p.text_secondary).size(12.5));
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui
                            .button(RichText::new(i18n::tr(ui_lang, "common-home")).size(12.5))
                            .clicked()
                        {
                            self.navigate_to(Location::Home);
                        }
                        if ui
                            .button(RichText::new(i18n::tr(ui_lang, "common-refresh")).size(12.5))
                            .clicked()
                        {
                            self.refresh_active_tab();
                        }
                    });
                });
            return;
        }

        let items = pane.items.clone();
        let is_loading = pane.is_loading;
        let selected_set = pane.selected.clone();
        let pane_folder_sizes = pane.folder_sizes.clone();
        let folder_size_max = if pane.folder_size_max > 0 {
            pane.folder_size_max
        } else if in_archive {
            items.iter().map(|it| it.size).max().unwrap_or(0)
        } else {
            0
        };

        if is_loading && items.is_empty() {
            ui.label(
                RichText::new(self.tr("common-loading"))
                    .size(13.5)
                    .color(p.text_secondary),
            );
            return;
        }

        let ui_lang = self.ui_lang();
        let ordered_paths: Vec<PathBuf> = items.iter().map(|it| it.path.clone()).collect();
        let mut open_dir: Option<PathBuf> = None;
        let mut open_file: Option<PathBuf> = None;
        let mut click_select: Option<(PathBuf, bool, bool)> = None;
        let mut right_select: Option<PathBuf> = None;
        let mut context_action: Option<ItemContextAction> = None;
        let mut modal_req: Option<ModalState> = None;
        let mut term_req: Option<PathBuf> = None;
        let mut sort_req: Option<SortField> = None;

        let mut rendered_rects: Vec<(PathBuf, egui::Rect)> = Vec::new();
        let mut list_clip_rect: Option<egui::Rect> = None;
        let drag_active = self.is_dragging_files(ui.ctx());
        let (primary_pressed, press_origin, hover_ptr, mods) = ui.ctx().input(|i| {
            (
                i.pointer.primary_pressed(),
                i.pointer.press_origin(),
                i.pointer.hover_pos(),
                i.modifiers,
            )
        });
        let mod_cmd = mods.command || mods.ctrl;
        let mod_shift = mods.shift;
        let mut any_item_hovered_on_press = false;

        // Empty-space background. This is registered BEFORE the file list /
        // ScrollArea below, so the items are added later and stay "on top": egui's
        // hit-test gives a click to the top-most (last-added) widget under the
        // pointer. The ScrollArea itself only senses drag, so in empty areas
        // (below the list, between tiles, or an empty folder) this background is
        // the click target — which is what makes right-click → "New Folder / New
        // File" work there. (Allocating it after the ScrollArea, as before, placed
        // it off-screen: the ScrollArea consumes all the remaining vertical space.)
        let empty_bg_resp = ui.interact(
            ui.available_rect_before_wrap(),
            ui.make_persistent_id("folder_empty_space_bg"),
            Sense::click_and_drag(),
        );

        if items.is_empty() {
            // `selectable(false)`: egui's default style makes labels sense
            // clicks (text selection), which would make this label swallow
            // right-clicks meant for the empty-space background behind it —
            // the "New Folder / New File" menu must open there too.
            ui.add(
                egui::Label::new(
                    RichText::new(i18n::tr(ui_lang, "folder-empty"))
                        .size(13.5)
                        .color(p.text_secondary),
                )
                .selectable(false),
            );
        } else {
            match self.settings.view_mode {
                ViewMode::List => {
                    let avail_w = ui.available_width();
                    let name_w = (avail_w * 0.46).max(160.0);
                    let size_w = 88.0;
                    let date_w = 130.0;
                    let cur_sort = self.settings.sort_by;
                    let cur_asc = self.settings.sort_asc;
                    let gutter = if avail_w > 260.0 { 28.0 } else { 0.0 };

                    ui.horizontal(|ui| {
                        ui.add_space(32.0);
                        if render_sort_header(
                            ui,
                            p,
                            (name_w - 32.0).max(60.0),
                            i18n::tr(ui_lang, "sort-name"),
                            cur_sort == SortField::Name,
                            cur_asc,
                        ) {
                            sort_req = Some(SortField::Name);
                        }
                        if render_sort_header(
                            ui,
                            p,
                            size_w,
                            i18n::tr(ui_lang, "sort-size"),
                            cur_sort == SortField::Size,
                            cur_asc,
                        ) {
                            sort_req = Some(SortField::Size);
                        }
                        if avail_w > 460.0
                            && render_sort_header(
                                ui,
                                p,
                                date_w,
                                i18n::tr(ui_lang, "sort-modified"),
                                cur_sort == SortField::Modified,
                                cur_asc,
                            )
                        {
                            sort_req = Some(SortField::Modified);
                        }
                        if avail_w > 560.0 {
                            let kind_w = ui.available_width().max(52.0);
                            if render_sort_header(
                                ui,
                                p,
                                kind_w,
                                i18n::tr(ui_lang, "sort-type"),
                                cur_sort == SortField::Kind,
                                cur_asc,
                            ) {
                                sort_req = Some(SortField::Kind);
                            }
                        }
                    });
                    ui.separator();

                    let row_h = self.settings.row_density.row_height();
                    let total_rows = items.len();
                    let show_ext = self.settings.show_extensions;
                    let want_scroll = self.tabs[self.active_tab].active_pane == side
                        && self.scroll_to_selected_next;
                    let sel_row_idx = if want_scroll {
                        self.scroll_to_selected_next = false;
                        items.iter().position(|it| selected_set.contains(&it.path))
                    } else {
                        None
                    };

                    let sa_out = list_scroll_area(ui, "folder_list_scroll", sel_row_idx, row_h)
                        .show_rows(ui, row_h, total_rows, |ui, row_range| {
                        for idx in row_range {
                            let it = &items[idx];
                            let is_sel = selected_set.contains(&it.path);
                            let (rect, resp) = ui.allocate_exact_size(
                                Vec2::new(ui.available_width(), row_h),
                                Sense::click_and_drag(),
                            );
                            let hit_rect = egui::Rect::from_min_max(
                                rect.min,
                                egui::Pos2::new(
                                    (rect.max.x - gutter).max(rect.min.x + 64.0),
                                    rect.max.y,
                                ),
                            );
                            rendered_rects.push((it.path.clone(), hit_rect));

                            let drop_target_ok = !in_archive
                                && it.is_dir
                                && drag_active
                                && !self.drag_contains_path(&it.path)
                                && hover_ptr.is_some_and(|hp| rect.contains(hp));
                            if drop_target_ok {
                                self.drop_hover_dir = Some(it.path.clone());
                            }

                            let bg = if is_sel {
                                p.selected_bg
                            } else if drop_target_ok || resp.hovered() {
                                p.card_hover
                            } else if idx % 2 == 1 {
                                p.row_alt
                            } else {
                                p.window_bg
                            };
                            ui.painter().rect_filled(rect, CornerRadius::same(3), bg);
                            if drop_target_ok {
                                ui.painter().rect_stroke(
                                    rect,
                                    CornerRadius::same(3),
                                    Stroke::new(2.0, p.accent),
                                    egui::StrokeKind::Inside,
                                );
                            }

                            let icon_sz = (row_h - 8.0).clamp(14.0, 22.0);
                            let icon_rect = egui::Rect::from_min_size(
                                Pos2_add(rect.min, Vec2::new(6.0, (row_h - icon_sz) * 0.5)),
                                Vec2::splat(icon_sz),
                            );
                            if it.is_dir {
                                #[cfg(target_os = "macos")]
                                let app_drawn = !in_archive
                                    && paint_app_icon(
                                        &mut self.os_icons,
                                        ui.painter(),
                                        icon_rect,
                                        p,
                                        &it.path,
                                        it.is_hidden,
                                    );
                                #[cfg(not(target_os = "macos"))]
                                let app_drawn = false;
                                if !app_drawn {
                                    icons::draw_folder_icon_colored(
                                        ui.painter(),
                                        icon_rect,
                                        p,
                                        it.is_hidden,
                                        if in_archive {
                                            None
                                        } else {
                                            self.settings.folder_color(&it.path)
                                        },
                                    );
                                }
                            } else {
                                let thumb_box = if self.settings.show_media_thumbnails && !in_archive
                                {
                                    Some(icon_rect)
                                } else {
                                    None
                                };
                                paint_item_thumb_or_icon(
                                    &mut self.os_icons,
                                    &mut self.thumbs,
                                    ui.painter(),
                                    p,
                                    ThumbItemMeta {
                                        path: &it.path,
                                        modified_secs: it.modified_secs,
                                        size_bytes: it.size,
                                        kind_label: &it.kind_label,
                                        ext: &it.extension,
                                        is_hidden: it.is_hidden,
                                    },
                                    thumb_box,
                                    icon_rect,
                                );
                            }

                            let disp = fs_ops::display_name(&it.name, it.is_dir, show_ext);
                            let name_col = if it.is_hidden {
                                p.text_secondary
                            } else {
                                p.text_primary
                            };
                            let has_badge = it.is_hidden && name_w > 130.0;
                            let name_right = if has_badge {
                                rect.min.x + name_w - 56.0
                            } else {
                                rect.min.x + name_w - 6.0
                            };
                            let name_clip = egui::Rect::from_min_max(
                                egui::Pos2::new(rect.min.x + 30.0, rect.min.y),
                                egui::Pos2::new(name_right.max(rect.min.x + 34.0), rect.max.y),
                            );
                            ui.painter().with_clip_rect(name_clip).text(
                                Pos2_add(rect.min, Vec2::new(32.0, row_h * 0.5)),
                                egui::Align2::LEFT_CENTER,
                                &disp,
                                egui::FontId::proportional(13.0),
                                name_col,
                            );

                            if has_badge {
                                let badge_rect = egui::Rect::from_min_size(
                                    Pos2_add(
                                        rect.min,
                                        Vec2::new(name_w - 52.0, row_h * 0.5 - 8.0),
                                    ),
                                    Vec2::new(44.0, 16.0),
                                );
                                ui.painter().rect_filled(
                                    badge_rect,
                                    CornerRadius::same(3),
                                    p.hidden_badge_bg,
                                );
                                ui.painter().text(
                                    badge_rect.center(),
                                    egui::Align2::CENTER_CENTER,
                                    i18n::tr(ui_lang, "common-hidden-badge"),
                                    egui::FontId::proportional(10.0),
                                    p.hidden_badge_fg,
                                );
                            }

                            let eff_size = if it.is_dir {
                                if let Some(&computed) = pane_folder_sizes.get(&it.path) {
                                    Some(computed)
                                } else if in_archive && it.size > 0 {
                                    Some(it.size)
                                } else {
                                    None
                                }
                            } else {
                                Some(it.size)
                            };
                            let size_str = match eff_size {
                                Some(sz) => format_bytes_lang(sz, ui_lang),
                                None => String::from("-"),
                            };
                            let size_clip = egui::Rect::from_min_max(
                                egui::Pos2::new(rect.min.x + name_w, rect.min.y),
                                egui::Pos2::new(
                                    (rect.min.x + name_w + size_w - 4.0).min(rect.max.x),
                                    rect.max.y,
                                ),
                            );
                            if size_clip.width() > 6.0 {
                                if folder_size_max > 0
                                    && let Some(sz) = eff_size
                                    && sz > 0
                                {
                                    let frac = (sz as f64 / folder_size_max as f64).clamp(0.03, 1.0) as f32;
                                    let bar_w = (size_clip.width() - 6.0).max(2.0) * frac;
                                    let bar_rect = egui::Rect::from_min_size(
                                        egui::Pos2::new(size_clip.left() + 2.0, size_clip.top() + 3.0),
                                        Vec2::new(bar_w, (row_h - 6.0).max(4.0)),
                                    );
                                    let bar_col = Color32::from_rgba_unmultiplied(
                                        p.accent.r(),
                                        p.accent.g(),
                                        p.accent.b(),
                                        if it.is_dir { 52 } else { 32 },
                                    );
                                    ui.painter().rect_filled(bar_rect, CornerRadius::same(2), bar_col);
                                }
                                ui.painter().with_clip_rect(size_clip).text(
                                    Pos2_add(rect.min, Vec2::new(name_w + 4.0, row_h * 0.5)),
                                    egui::Align2::LEFT_CENTER,
                                    size_str,
                                    egui::FontId::proportional(12.0),
                                    p.text_secondary,
                                );
                            }

                            if avail_w > 460.0 {
                                let date_clip = egui::Rect::from_min_max(
                                    egui::Pos2::new(rect.min.x + name_w + size_w, rect.min.y),
                                    egui::Pos2::new(
                                        (rect.min.x + name_w + size_w + date_w - 4.0)
                                            .min(rect.max.x),
                                        rect.max.y,
                                    ),
                                );
                                ui.painter().with_clip_rect(date_clip).text(
                                    Pos2_add(
                                        rect.min,
                                        Vec2::new(name_w + size_w + 4.0, row_h * 0.5),
                                    ),
                                    egui::Align2::LEFT_CENTER,
                                    format_timestamp(it.modified_secs),
                                    egui::FontId::proportional(12.0),
                                    p.text_secondary,
                                );
                            }

                            if avail_w > 560.0 {
                                let kind_clip = egui::Rect::from_min_max(
                                    egui::Pos2::new(
                                        rect.min.x + name_w + size_w + date_w,
                                        rect.min.y,
                                    ),
                                    rect.max,
                                );
                                ui.painter().with_clip_rect(kind_clip).text(
                                    Pos2_add(
                                        rect.min,
                                        Vec2::new(name_w + size_w + date_w + 4.0, row_h * 0.5),
                                    ),
                                    egui::Align2::LEFT_CENTER,
                                    &it.kind_label,
                                    egui::FontId::proportional(12.0),
                                    p.text_secondary,
                                );
                            }

                            let in_hit = resp
                                .interact_pointer_pos()
                                .or(press_origin)
                                .is_none_or(|pt| hit_rect.contains(pt));
                            if primary_pressed && hover_ptr.is_some_and(|hp| hit_rect.contains(hp)) {
                                any_item_hovered_on_press = true;
                            }

                            if resp.clicked() {
                                if in_hit {
                                    click_select = Some((it.path.clone(), mod_cmd, mod_shift));
                                } else if should_clear_background_click(
                                    true,
                                    false,
                                    true,
                                    matches!(self.modal, ModalState::None),
                                    self.popup_open_on_entry,
                                    egui::Popup::is_any_open(ui.ctx()),
                                    context_action.is_some(),
                                    self.marquee.is_some() || self.marquee_candidate.is_some(),
                                    self.internal_drag.is_some(),
                                    mod_cmd || mod_shift,
                                ) {
                                    self.tabs[self.active_tab].active_pane = side;
                                    let pane = self.tabs[self.active_tab].pane_mut(side);
                                    pane.selected.clear();
                                    pane.selection_anchor = None;
                                    self.sync_address_from_active();
                                }
                            }
                            if resp.double_clicked() && in_hit {
                                if it.is_dir {
                                    open_dir = Some(it.path.clone());
                                } else {
                                    open_file = Some(it.path.clone());
                                }
                            }
                            if resp.drag_started_by(egui::PointerButton::Primary)
                                && !in_archive
                                && in_hit
                                && !mod_shift
                                && self.marquee.is_none()
                                && self.marquee_candidate.is_none()
                            {
                                let drag_paths = if selected_set.contains(&it.path) {
                                    items
                                        .iter()
                                        .filter(|entry| selected_set.contains(&entry.path))
                                        .map(|entry| entry.path.clone())
                                        .collect()
                                } else {
                                    click_select = Some((it.path.clone(), false, false));
                                    vec![it.path.clone()]
                                };
                                self.internal_drag = Some(InternalDrag {
                                    origin_pane: Some(side),
                                    origin_dir: Some(dir.to_path_buf()),
                                    paths: drag_paths,
                                    start_pos: press_origin.or(hover_ptr).unwrap_or(rect.center()),
                                    active: false,
                                    from_shelf: false,
                                });
                            }

                            let right_just_clicked = resp.secondary_clicked();
                            if right_just_clicked {
                                if !selected_set.contains(&it.path) {
                                    right_select = Some(it.path.clone());
                                }
                                if !in_archive && !it.is_dir {
                                    let _ = self.cached_open_with_apps(&it.path);
                                }
                            }
                            let eff_sel_count = if selected_set.contains(&it.path) {
                                selected_set.len().max(1)
                            } else {
                                1
                            };
                            let is_pinned = !in_archive
                                && it.is_dir
                                && self.settings.pinned_folders.iter().any(|pf| pf == &it.path);
                            let cached_apps = if !in_archive && !it.is_dir {
                                self.open_with_cache
                                    .as_ref()
                                    .filter(|(cp, _)| cp == &it.path)
                                    .map(|(_, a)| a.clone())
                                    .unwrap_or_default()
                            } else {
                                Vec::new()
                            };
                            let folder_color = if !in_archive && it.is_dir {
                                self.settings.folder_color(&it.path)
                            } else {
                                None
                            };
                            resp.context_menu(|ui| {
                                if let Some(act) = render_item_context_menu(
                                    ui,
                                    p,
                                    ui_lang,
                                    &it.path,
                                    &it.name,
                                    it.is_dir,
                                    eff_sel_count,
                                    false,
                                    is_pinned,
                                    folder_color,
                                    &cached_apps,
                                    if in_archive { Some(dir) } else { None },
                                ) {
                                    context_action = Some(act);
                                }
                            });
                        }
                    });
                    list_clip_rect = Some(sa_out.inner_rect);
                }
                ViewMode::Tiles => {
                    let show_ext = self.settings.show_extensions;
                    let tm = compute_tile_metrics(
                        self.settings.tile_icon_size,
                        self.settings.tile_name_chars,
                    );
                    let mut tile_interacted = false;
                    let sa_out = ScrollArea::vertical().show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            for it in &items {
                                let is_sel = selected_set.contains(&it.path);
                                let (rect, resp) = ui.allocate_exact_size(
                                    tm.card_size,
                                    Sense::click_and_drag(),
                                );
                                rendered_rects.push((it.path.clone(), rect));

                                let drop_target_ok = !in_archive
                                    && it.is_dir
                                    && drag_active
                                    && !self.drag_contains_path(&it.path)
                                    && hover_ptr.is_some_and(|hp| rect.contains(hp));
                                if drop_target_ok {
                                    self.drop_hover_dir = Some(it.path.clone());
                                }

                                let bg = if is_sel {
                                    p.selected_bg
                                } else if drop_target_ok || resp.hovered() {
                                    p.card_hover
                                } else {
                                    p.card_bg
                                };
                                ui.painter().rect_filled(rect, CornerRadius::same(6), bg);
                                ui.painter().rect_stroke(
                                    rect,
                                    CornerRadius::same(6),
                                    Stroke::new(
                                        if drop_target_ok { 2.0 } else { 1.0 },
                                        if is_sel || drop_target_ok { p.accent } else { p.border },
                                    ),
                                    egui::StrokeKind::Inside,
                                );

                                let icon_rect = egui::Rect::from_center_size(
                                    Pos2_add(rect.min, Vec2::new(rect.width() * 0.5, tm.icon_center_y)),
                                    Vec2::splat(tm.icon_size),
                                );
                                if it.is_dir {
                                    #[cfg(target_os = "macos")]
                                    let app_drawn = !in_archive
                                        && paint_app_icon(
                                            &mut self.os_icons,
                                            ui.painter(),
                                            icon_rect,
                                            p,
                                            &it.path,
                                            it.is_hidden,
                                        );
                                    #[cfg(not(target_os = "macos"))]
                                    let app_drawn = false;
                                    if !app_drawn {
                                        icons::draw_folder_icon_colored(
                                            ui.painter(),
                                            icon_rect,
                                            p,
                                            it.is_hidden,
                                            if in_archive {
                                                None
                                            } else {
                                                self.settings.folder_color(&it.path)
                                            },
                                        );
                                    }
                                } else {
                                    let thumb_box = if self.settings.show_media_thumbnails
                                        && !in_archive
                                        && ui.is_rect_visible(rect)
                                    {
                                        Some(egui::Rect::from_center_size(
                                            Pos2_add(
                                                rect.min,
                                                Vec2::new(rect.width() * 0.5, tm.icon_center_y),
                                            ),
                                            tm.thumb_size,
                                        ))
                                    } else {
                                        None
                                    };
                                    paint_item_thumb_or_icon(
                                        &mut self.os_icons,
                                        &mut self.thumbs,
                                        ui.painter(),
                                        p,
                                        ThumbItemMeta {
                                            path: &it.path,
                                            modified_secs: it.modified_secs,
                                            size_bytes: it.size,
                                            kind_label: &it.kind_label,
                                            ext: &it.extension,
                                            is_hidden: it.is_hidden,
                                        },
                                        thumb_box,
                                        icon_rect,
                                    );
                                }

                                let disp = fs_ops::display_name(&it.name, it.is_dir, show_ext);
                                let name_col = if it.is_hidden {
                                    p.text_secondary
                                } else {
                                    p.text_primary
                                };
                                let wrap_w = (rect.width() - 12.0).max(40.0);
                                let mut name_job = egui::text::LayoutJob::simple(
                                    truncate_text(&disp, tm.name_max_chars),
                                    egui::FontId::proportional(12.0),
                                    name_col,
                                    wrap_w,
                                );
                                name_job.halign = Align::Center;
                                name_job.wrap = egui::text::TextWrapping {
                                    max_width: wrap_w,
                                    max_rows: tm.name_max_lines,
                                    break_anywhere: true,
                                    overflow_character: Some('…'),
                                };
                                let name_galley = ui.painter().layout_job(name_job);
                                ui.painter()
                                    .with_clip_rect(rect.shrink2(Vec2::new(4.0, 2.0)))
                                    .galley(
                                        egui::Pos2::new(rect.center().x, rect.top() + tm.name_top_y),
                                        name_galley,
                                        name_col,
                                    );

                                let sub = if it.is_dir {
                                    if it.is_hidden {
                                        i18n::tr(ui_lang, "tile-dir-hidden").to_string()
                                    } else {
                                        i18n::tr(ui_lang, "tile-dir").to_string()
                                    }
                                } else {
                                    format_bytes_lang(it.size, ui_lang)
                                };
                                ui.painter().text(
                                    Pos2_add(rect.min, Vec2::new(rect.width() * 0.5, tm.sub_center_y)),
                                    egui::Align2::CENTER_CENTER,
                                    sub,
                                    egui::FontId::proportional(10.5),
                                    p.text_secondary,
                                );

                                if primary_pressed && hover_ptr.is_some_and(|hp| rect.contains(hp)) {
                                    any_item_hovered_on_press = true;
                                }
                                if resp.clicked() {
                                    tile_interacted = true;
                                    click_select = Some((it.path.clone(), mod_cmd, mod_shift));
                                }
                                if resp.double_clicked() {
                                    tile_interacted = true;
                                    if it.is_dir {
                                        open_dir = Some(it.path.clone());
                                    } else {
                                        open_file = Some(it.path.clone());
                                    }
                                }
                                if resp.drag_started_by(egui::PointerButton::Primary)
                                    && !in_archive
                                    && !mod_shift
                                    && self.marquee.is_none()
                                    && self.marquee_candidate.is_none()
                                {
                                    tile_interacted = true;
                                    let drag_paths = if selected_set.contains(&it.path) {
                                        items
                                            .iter()
                                            .filter(|entry| selected_set.contains(&entry.path))
                                            .map(|entry| entry.path.clone())
                                            .collect()
                                    } else {
                                        click_select = Some((it.path.clone(), false, false));
                                        vec![it.path.clone()]
                                    };
                                    self.internal_drag = Some(InternalDrag {
                                        origin_pane: Some(side),
                                        origin_dir: Some(dir.to_path_buf()),
                                        paths: drag_paths,
                                        start_pos: press_origin.or(hover_ptr).unwrap_or(rect.center()),
                                        active: false,
                                        from_shelf: false,
                                    });
                                }

                                if resp.secondary_clicked() {
                                    if !selected_set.contains(&it.path) {
                                        right_select = Some(it.path.clone());
                                    }
                                    if !in_archive && !it.is_dir {
                                        let _ = self.cached_open_with_apps(&it.path);
                                    }
                                }
                                let eff_sel_count = if selected_set.contains(&it.path) {
                                    selected_set.len().max(1)
                                } else {
                                    1
                                };
                                let is_pinned = !in_archive
                                    && it.is_dir
                                    && self.settings.pinned_folders.iter().any(|pf| pf == &it.path);
                                let cached_apps = if !in_archive && !it.is_dir {
                                    self.open_with_cache
                                        .as_ref()
                                        .filter(|(cp, _)| cp == &it.path)
                                        .map(|(_, a)| a.clone())
                                        .unwrap_or_default()
                                } else {
                                    Vec::new()
                                };
                                let folder_color = if !in_archive && it.is_dir {
                                    self.settings.folder_color(&it.path)
                                } else {
                                    None
                                };
                                resp.context_menu(|ui| {
                                    if let Some(act) = render_item_context_menu(
                                        ui,
                                        p,
                                        ui_lang,
                                        &it.path,
                                        &it.name,
                                        it.is_dir,
                                        eff_sel_count,
                                        false,
                                        is_pinned,
                                        folder_color,
                                        &cached_apps,
                                        if in_archive { Some(dir) } else { None },
                                    ) {
                                        context_action = Some(act);
                                    }
                                });
                            }
                        });
                    });
                    list_clip_rect = Some(sa_out.inner_rect);
                    let in_tile_bg_bounds = hover_ptr.is_some_and(|hp| {
                        sa_out.inner_rect.contains(hp) && hp.x < sa_out.inner_rect.max.x - 14.0
                    });
                    if should_clear_background_click(
                        ui.ctx().input(|i| i.pointer.primary_clicked()),
                        tile_interacted,
                        in_tile_bg_bounds,
                        matches!(self.modal, ModalState::None),
                        self.popup_open_on_entry,
                        egui::Popup::is_any_open(ui.ctx()),
                        context_action.is_some(),
                        self.marquee.is_some() || self.marquee_candidate.is_some(),
                        self.internal_drag.is_some(),
                        mod_cmd || mod_shift,
                    ) {
                        self.tabs[self.active_tab].active_pane = side;
                        let pane = self.tabs[self.active_tab].pane_mut(side);
                        pane.selected.clear();
                        pane.selection_anchor = None;
                        self.sync_address_from_active();
                    }
                }
            }
        }

        // Consume the empty-space background registered before the file list (see
        // the comment there). It sits behind the items, so a click that doesn't land
        // on a file reaches it. Use it to deselect on empty clicks and to show the
        // right-click context menu (New Folder / New File / ...) in empty areas.
        // NOTE: we must NOT gate on `ui.available_size()` here — the ScrollArea above
        // has already consumed all remaining space, so available_size can be ~0 and the
        // menu would never be attached. Gate on the background rect instead.
        if empty_bg_resp.rect.is_positive() {
            let empty_resp = empty_bg_resp;
            let union_clip = list_clip_rect
                .map(|c| c.union(empty_resp.rect))
                .unwrap_or(empty_resp.rect);
            list_clip_rect = Some(union_clip);

            if should_clear_background_click(
                empty_resp.clicked(),
                false,
                true,
                matches!(self.modal, ModalState::None),
                self.popup_open_on_entry,
                egui::Popup::is_any_open(ui.ctx()),
                context_action.is_some(),
                self.marquee.is_some() || self.marquee_candidate.is_some(),
                self.internal_drag.is_some(),
                mod_cmd || mod_shift,
            ) {
                self.tabs[self.active_tab].active_pane = side;
                self.tabs[self.active_tab].pane_mut(side).selected.clear();
                self.tabs[self.active_tab].pane_mut(side).selection_anchor = None;
                self.sync_address_from_active();
            }
            if !in_archive {
                if empty_resp.secondary_clicked() {
                    self.refresh_os_clipboard_flag();
                }
                let has_clip = self.has_paste_available();
                let mut paste_req = false;
                let mut refresh_req = false;
                empty_resp.context_menu(|ui| {
                    apply_compact_menu_style(ui, p);
                    self.tabs[self.active_tab].active_pane = side;
                    let mod_new = if cfg!(target_os = "macos") {
                        "Cmd+Shift+N"
                    } else {
                        "Ctrl+Shift+N"
                    };
                    let mod_paste = if cfg!(target_os = "macos") {
                        "Cmd+V"
                    } else {
                        "Ctrl+V"
                    };
                    let mod_refresh = if cfg!(target_os = "macos") {
                        "Cmd+R"
                    } else {
                        "Ctrl+R"
                    };
                    if menu_btn(
                        ui,
                        p,
                        i18n::tr(ui_lang, "ctx-new-folder"),
                        Some(mod_new),
                        false,
                    ) {
                        modal_req = Some(ModalState::NewFolder {
                            parent: dir.to_path_buf(),
                            name: String::from(i18n::tr(ui_lang, "modal-new-folder")),
                        });
                        ui.close();
                    }
                    if menu_btn(
                        ui,
                        p,
                        i18n::tr(ui_lang, "ctx-new-file"),
                        None,
                        false,
                    ) {
                        modal_req = Some(ModalState::NewFile {
                            parent: dir.to_path_buf(),
                            name: String::from("new_file.txt"),
                        });
                        ui.close();
                    }
                    if has_clip
                        && menu_btn(
                            ui,
                            p,
                            i18n::tr(ui_lang, "common-paste"),
                            Some(mod_paste),
                            false,
                        )
                    {
                        paste_req = true;
                        ui.close();
                    }
                    menu_sep(ui, p);
                    if menu_btn(
                        ui,
                        p,
                        i18n::tr(ui_lang, "ctx-open-in-terminal"),
                        None,
                        false,
                    ) {
                        term_req = Some(dir.to_path_buf());
                        ui.close();
                    }
                    if menu_btn(
                        ui,
                        p,
                        i18n::tr(ui_lang, "common-refresh"),
                        Some(mod_refresh),
                        false,
                    ) {
                        refresh_req = true;
                        ui.close();
                    }
                });
                if paste_req {
                    self.tabs[self.active_tab].active_pane = side;
                    self.paste_into_active();
                }
                if refresh_req {
                    self.refresh_active_tab();
                }
            }
        }

        if let Some(clip) = list_clip_rect {
            if primary_pressed
                && matches!(self.modal, ModalState::None)
                && !self.popup_open_on_entry
                && !egui::Popup::is_any_open(ui.ctx())
                && context_action.is_none()
                && self.marquee.is_none()
                && self.marquee_candidate.is_none()
                && self.internal_drag.is_none()
                && let Some(pos) = hover_ptr
                && clip.contains(pos)
                && pos.x < clip.max.x - 14.0
                && (!any_item_hovered_on_press || mod_shift)
            {
                self.marquee_candidate = Some(MarqueeCandidate {
                    pane: Some(side),
                    origin: pos,
                    clip_rect: clip,
                    additive: mod_cmd || mod_shift,
                    baseline: selected_set.clone(),
                });
            }
            let ctx = ui.ctx().clone();
            self.update_marquee_selection(&ctx, p, Some(side), clip, &rendered_rects);
        }

        if let Some(field) = sort_req {
            self.toggle_sort_column(field);
        }
        if let Some(rs) = right_select {
            self.tabs[self.active_tab].active_pane = side;
            let pane = self.tabs[self.active_tab].pane_mut(side);
            pane.selected.clear();
            pane.selected.insert(rs.clone());
            pane.selection_anchor = Some(rs);
            self.sync_address_from_active();
        }
        if let Some((path, multi_cmd, shift)) = click_select {
            self.tabs[self.active_tab].active_pane = side;
            let pane = self.tabs[self.active_tab].pane_mut(side);
            apply_click_selection(
                &ordered_paths,
                &mut pane.selected,
                &mut pane.selection_anchor,
                &path,
                multi_cmd,
                shift,
            );
            let is_dir_clicked = pane
                .items
                .iter()
                .any(|it| it.path == path && it.is_dir);
            self.sync_address_from_active();
            if self.preview.open {
                if in_archive {
                    if !is_dir_clicked {
                        self.preview_archive_entry(dir, &path.to_string_lossy());
                    }
                } else {
                    self.preview.request_for(path);
                }
            }
        }
        if let Some(d) = open_dir {
            self.tabs[self.active_tab].active_pane = side;
            if in_archive {
                self.navigate_to(Location::Archive {
                    archive: dir.to_path_buf(),
                    inner: d.to_string_lossy().to_string(),
                });
            } else {
                self.navigate_to(Location::Folder(d));
            }
        }
        if let Some(f) = open_file {
            if in_archive {
                self.open_archive_entry(dir, &f.to_string_lossy());
            } else if archive::is_browsable_archive(&f) {
                self.tabs[self.active_tab].active_pane = side;
                self.navigate_to_archive_or_unlock(f);
            } else if let Err(e) = fs_ops::open_with_system(&f) {
                self.set_notice(e, true);
            }
        }
        if let Some(act) = context_action {
            let ctx = ui.ctx().clone();
            self.execute_item_context_action(&ctx, Some(side), act);
        }
        if let Some(t) = term_req
            && let Err(e) = fs_ops::open_in_terminal(&t)
        {
            self.set_notice(e, true);
        }
        if let Some(m) = modal_req {
            self.open_modal(m);
        }
    }

    fn render_search_results(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let Some(resp) = self.tabs[self.active_tab].search_response.clone() else {
            ui.label(
                RichText::new(self.tr("search-searching"))
                    .color(p.text_secondary),
            );
            return;
        };

        let ui_lang = self.ui_lang();
        ui.horizontal(|ui| {
            let total_s = format_count(resp.total_matches);
            let header = if resp.total_matches > resp.hits.len() {
                let shown_s = format_count(resp.hits.len());
                i18n::tf(
                    ui_lang,
                    "search-found-truncated",
                    &[("total", Arg::Str(&total_s)), ("shown", Arg::Str(&shown_s))],
                )
            } else {
                i18n::tf(ui_lang, "search-found", &[("count", Arg::Str(&total_s))])
            };
            ui.label(RichText::new(header).size(13.0).strong().color(p.text_primary));
        });
        ui.add_space(4.0);
        ui.separator();

        if resp.hits.is_empty() {
            ui.add_space(12.0);
            ui.label(
                RichText::new(self.tr("search-empty"))
                .size(14.0)
                .color(p.text_secondary),
            );
            return;
        }

        let avail_w = ui.available_width();
        let name_w = (avail_w * 0.28).max(160.0);
        let path_w = (avail_w * 0.44).max(200.0);
        let size_w = 90.0;

        ui.horizontal(|ui| {
            ui.add_space(32.0);
            ui.add_sized(
                Vec2::new(name_w - 32.0, 20.0),
                egui::Label::new(
                    RichText::new(i18n::tr(ui_lang, "sort-name"))
                        .size(12.0)
                        .strong()
                        .color(p.text_secondary),
                ),
            );
            ui.add_sized(
                Vec2::new(path_w, 20.0),
                egui::Label::new(
                    RichText::new(i18n::tr(ui_lang, "col-location"))
                        .size(12.0)
                        .strong()
                        .color(p.text_secondary),
                ),
            );
            ui.add_sized(
                Vec2::new(size_w, 20.0),
                egui::Label::new(
                    RichText::new(i18n::tr(ui_lang, "sort-size"))
                        .size(12.0)
                        .strong()
                        .color(p.text_secondary),
                ),
            );
            ui.label(
                RichText::new(i18n::tr(ui_lang, "sort-type"))
                    .size(12.0)
                    .strong()
                    .color(p.text_secondary),
            );
        });
        ui.separator();

        let row_h = self.settings.row_density.row_height();
        let total = resp.hits.len();
        let selected_hit = self.tabs[self.active_tab].search_selected.clone();
        let selected_multi = self.tabs[self.active_tab].search_multi.clone();
        let ordered_paths: Vec<PathBuf> = resp.hits.iter().map(|h| h.full_path.clone()).collect();
        let want_scroll = self.scroll_to_selected_next;
        let sel_row_idx = if want_scroll {
            self.scroll_to_selected_next = false;
            selected_hit
                .as_ref()
                .and_then(|sel| resp.hits.iter().position(|h| &h.full_path == sel))
        } else {
            None
        };

        let mut open_dir = None;
        let mut open_file = None;
        let mut click_select: Option<(PathBuf, bool, bool)> = None;
        let mut right_select: Option<PathBuf> = None;
        let mut context_action: Option<ItemContextAction> = None;
        let mut rendered_rects: Vec<(PathBuf, egui::Rect)> = Vec::new();
        let gutter = if avail_w > 260.0 { 28.0 } else { 0.0 };
        let (primary_pressed, press_origin, hover_ptr, mods) = ui.ctx().input(|i| {
            (
                i.pointer.primary_pressed(),
                i.pointer.press_origin(),
                i.pointer.hover_pos(),
                i.modifiers,
            )
        });
        let mod_cmd = mods.command || mods.ctrl;
        let mod_shift = mods.shift;
        let mut any_item_hovered_on_press = false;

        let sa_out = list_scroll_area(ui, "search_list_scroll", sel_row_idx, row_h)
            .show_rows(ui, row_h, total, |ui, range| {
            for idx in range {
                let hit = &resp.hits[idx];
                let is_sel = selected_multi.contains(&hit.full_path)
                    || (selected_multi.is_empty() && selected_hit.as_ref() == Some(&hit.full_path));
                let (rect, item_resp) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), row_h),
                    Sense::click_and_drag(),
                );
                let hit_rect = egui::Rect::from_min_max(
                    rect.min,
                    egui::Pos2::new(
                        (rect.max.x - gutter).max(rect.min.x + 64.0),
                        rect.max.y,
                    ),
                );
                rendered_rects.push((hit.full_path.clone(), hit_rect));

                let bg = if is_sel {
                    p.selected_bg
                } else if item_resp.hovered() {
                    p.card_hover
                } else if idx % 2 == 1 {
                    p.row_alt
                } else {
                    p.window_bg
                };
                ui.painter().rect_filled(rect, CornerRadius::same(3), bg);

                let icon_sz = (row_h - 8.0).clamp(14.0, 22.0);
                let icon_rect = egui::Rect::from_min_size(
                    Pos2_add(rect.min, Vec2::new(6.0, (row_h - icon_sz) * 0.5)),
                    Vec2::splat(icon_sz),
                );
                if hit.is_dir {
                    icons::draw_folder_icon_colored(
                        ui.painter(),
                        icon_rect,
                        p,
                        hit.is_hidden,
                        self.settings.folder_color(&hit.full_path),
                    );
                } else {
                    let hit_ext = Path::new(&hit.name)
                        .extension()
                        .and_then(|e| e.to_str())
                        .unwrap_or("");
                    let thumb_box = if self.settings.show_media_thumbnails {
                        Some(icon_rect)
                    } else {
                        None
                    };
                    paint_item_thumb_or_icon(
                        &mut self.os_icons,
                        &mut self.thumbs,
                        ui.painter(),
                        p,
                        ThumbItemMeta {
                            path: &hit.full_path,
                            modified_secs: hit.modified_secs,
                            size_bytes: hit.size,
                            kind_label: &hit.kind_label,
                            ext: hit_ext,
                            is_hidden: hit.is_hidden,
                        },
                        thumb_box,
                        icon_rect,
                    );
                }

                let has_badge = hit.is_hidden && name_w > 130.0;
                let name_right = if has_badge {
                    rect.min.x + name_w - 54.0
                } else {
                    rect.min.x + name_w - 6.0
                };
                let name_clip = egui::Rect::from_min_max(
                    egui::Pos2::new(rect.min.x + 30.0, rect.min.y),
                    egui::Pos2::new(name_right.max(rect.min.x + 34.0), rect.max.y),
                );
                ui.painter().with_clip_rect(name_clip).text(
                    Pos2_add(rect.min, Vec2::new(32.0, row_h * 0.5)),
                    egui::Align2::LEFT_CENTER,
                    &hit.name,
                    egui::FontId::proportional(13.0),
                    if hit.is_hidden { p.text_secondary } else { p.text_primary },
                );

                if has_badge {
                    let badge_rect = egui::Rect::from_min_size(
                        Pos2_add(rect.min, Vec2::new(name_w - 50.0, row_h * 0.5 - 8.0)),
                        Vec2::new(42.0, 16.0),
                    );
                    ui.painter()
                        .rect_filled(badge_rect, CornerRadius::same(3), p.hidden_badge_bg);
                    ui.painter().text(
                        badge_rect.center(),
                        egui::Align2::CENTER_CENTER,
                        i18n::tr(ui_lang, "common-hidden-badge"),
                        egui::FontId::proportional(10.0),
                        p.hidden_badge_fg,
                    );
                }

                let path_clip = egui::Rect::from_min_max(
                    egui::Pos2::new(rect.min.x + name_w, rect.min.y),
                    egui::Pos2::new((rect.min.x + name_w + path_w - 6.0).min(rect.max.x), rect.max.y),
                );
                let loc_or_snippet = if let Some(ref snip) = hit.snippet {
                    format!("{snip}  [{}]", hit.parent_path)
                } else {
                    hit.parent_path.clone()
                };
                ui.painter().with_clip_rect(path_clip).text(
                    Pos2_add(rect.min, Vec2::new(name_w + 4.0, row_h * 0.5)),
                    egui::Align2::LEFT_CENTER,
                    &loc_or_snippet,
                    egui::FontId::proportional(12.0),
                    if hit.snippet.is_some() { p.accent } else { p.text_secondary },
                );

                let size_str = if hit.is_dir {
                    String::from("-")
                } else {
                    format_bytes_lang(hit.size, ui_lang)
                };
                let size_clip = egui::Rect::from_min_max(
                    egui::Pos2::new(rect.min.x + name_w + path_w, rect.min.y),
                    egui::Pos2::new(
                        (rect.min.x + name_w + path_w + size_w - 4.0).min(rect.max.x),
                        rect.max.y,
                    ),
                );
                ui.painter().with_clip_rect(size_clip).text(
                    Pos2_add(rect.min, Vec2::new(name_w + path_w + 4.0, row_h * 0.5)),
                    egui::Align2::LEFT_CENTER,
                    size_str,
                    egui::FontId::proportional(12.0),
                    p.text_secondary,
                );

                let kind_clip = egui::Rect::from_min_max(
                    egui::Pos2::new(rect.min.x + name_w + path_w + size_w, rect.min.y),
                    rect.max,
                );
                ui.painter().with_clip_rect(kind_clip).text(
                    Pos2_add(
                        rect.min,
                        Vec2::new(name_w + path_w + size_w + 4.0, row_h * 0.5),
                    ),
                    egui::Align2::LEFT_CENTER,
                    &hit.kind_label,
                    egui::FontId::proportional(12.0),
                    p.text_secondary,
                );

                let in_hit = item_resp
                    .interact_pointer_pos()
                    .or(press_origin)
                    .is_none_or(|pt| hit_rect.contains(pt));
                if primary_pressed && hover_ptr.is_some_and(|hp| hit_rect.contains(hp)) {
                    any_item_hovered_on_press = true;
                }

                if item_resp.clicked() && in_hit {
                    click_select = Some((hit.full_path.clone(), mod_cmd, mod_shift));
                }
                if item_resp.double_clicked() && in_hit {
                    if hit.is_dir {
                        open_dir = Some(hit.full_path.clone());
                    } else {
                        open_file = Some(hit.full_path.clone());
                    }
                }
                if item_resp.drag_started_by(egui::PointerButton::Primary)
                    && in_hit
                    && !mod_shift
                    && self.marquee.is_none()
                    && self.marquee_candidate.is_none()
                {
                    let drag_paths = if selected_multi.contains(&hit.full_path) {
                        resp.hits
                            .iter()
                            .filter(|h| selected_multi.contains(&h.full_path))
                            .map(|h| h.full_path.clone())
                            .collect()
                    } else {
                        click_select = Some((hit.full_path.clone(), false, false));
                        vec![hit.full_path.clone()]
                    };
                    self.internal_drag = Some(InternalDrag {
                        origin_pane: None,
                        origin_dir: None,
                        paths: drag_paths,
                        start_pos: press_origin.or(hover_ptr).unwrap_or(rect.center()),
                        active: false,
                        from_shelf: false,
                    });
                }

                if item_resp.secondary_clicked() {
                    if !selected_multi.contains(&hit.full_path) {
                        right_select = Some(hit.full_path.clone());
                    }
                    if !hit.is_dir {
                        let _ = self.cached_open_with_apps(&hit.full_path);
                    }
                }
                let eff_sel_count = if selected_multi.contains(&hit.full_path) {
                    selected_multi.len().max(1)
                } else {
                    1
                };
                let is_pinned = hit.is_dir
                    && self
                        .settings
                        .pinned_folders
                        .iter()
                        .any(|pf| pf == &hit.full_path);
                let cached_apps = if !hit.is_dir {
                    self.open_with_cache
                        .as_ref()
                        .filter(|(cp, _)| cp == &hit.full_path)
                        .map(|(_, a)| a.clone())
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };
                let folder_color = if hit.is_dir {
                    self.settings.folder_color(&hit.full_path)
                } else {
                    None
                };
                item_resp.context_menu(|ui| {
                    if let Some(act) = render_item_context_menu(
                        ui,
                        p,
                        ui_lang,
                        &hit.full_path,
                        &hit.name,
                        hit.is_dir,
                        eff_sel_count,
                        true,
                        is_pinned,
                        folder_color,
                        &cached_apps,
                        None,
                    ) {
                        context_action = Some(act);
                    }
                });
            }
        });

        let mut clip_rect = sa_out.inner_rect;
        let avail = ui.available_size();
        if avail.x > 10.0 && avail.y > 10.0 {
            let empty_resp = ui.allocate_response(Vec2::new(avail.x, avail.y.max(40.0)), Sense::click_and_drag());
            clip_rect = clip_rect.union(empty_resp.rect);
            if should_clear_background_click(
                empty_resp.clicked(),
                false,
                true,
                matches!(self.modal, ModalState::None),
                self.popup_open_on_entry,
                egui::Popup::is_any_open(ui.ctx()),
                context_action.is_some(),
                self.marquee.is_some() || self.marquee_candidate.is_some(),
                self.internal_drag.is_some(),
                mod_cmd || mod_shift,
            ) {
                let tab = &mut self.tabs[self.active_tab];
                tab.search_multi.clear();
                tab.search_selected = None;
                tab.search_anchor = None;
            }
        }
        if primary_pressed
            && matches!(self.modal, ModalState::None)
            && !self.popup_open_on_entry
            && !egui::Popup::is_any_open(ui.ctx())
            && context_action.is_none()
            && self.marquee.is_none()
            && self.marquee_candidate.is_none()
            && self.internal_drag.is_none()
            && let Some(pos) = hover_ptr
            && clip_rect.contains(pos)
            && pos.x < clip_rect.max.x - 14.0
            && (!any_item_hovered_on_press || mod_shift)
        {
            self.marquee_candidate = Some(MarqueeCandidate {
                pane: None,
                origin: pos,
                clip_rect,
                additive: mod_cmd || mod_shift,
                baseline: selected_multi.clone(),
            });
        }
        let ctx = ui.ctx().clone();
        self.update_marquee_selection(&ctx, p, None, clip_rect, &rendered_rects);

        if let Some(rs) = right_select {
            let tab = &mut self.tabs[self.active_tab];
            tab.search_selected = Some(rs.clone());
            tab.search_multi.clear();
            tab.search_multi.insert(rs.clone());
            tab.search_anchor = Some(rs);
        }
        if let Some((p_sel, multi_cmd, shift)) = click_select {
            let tab = &mut self.tabs[self.active_tab];
            apply_click_selection(
                &ordered_paths,
                &mut tab.search_multi,
                &mut tab.search_anchor,
                &p_sel,
                multi_cmd,
                shift,
            );
            if tab.search_multi.contains(&p_sel) {
                tab.search_selected = Some(p_sel.clone());
            } else {
                tab.search_selected = tab.search_multi.iter().next().cloned();
            }
            if self.preview.open
                && let Some(prev_p) = tab.search_selected.clone()
            {
                self.preview.request_for(prev_p);
            }
        }
        if let Some(d) = open_dir {
            self.navigate_to(Location::Folder(d));
        }
        if let Some(f) = open_file {
            if archive::is_browsable_archive(&f) {
                self.navigate_to_archive_or_unlock(f);
            } else if let Err(e) = fs_ops::open_with_system(&f) {
                self.set_notice(e, true);
            }
        }
        if let Some(act) = context_action {
            let ctx = ui.ctx().clone();
            self.execute_item_context_action(&ctx, None, act);
        }
    }

    fn render_modals(&mut self, ctx: &Context, p: &Palette) {
        let mut next_modal: Option<ModalState> = None;
        let ui_lang = self.ui_lang();

        match self.modal.clone() {
            ModalState::None => {}
            ModalState::NewFolder { parent, mut name } => {
                egui::Window::new(i18n::tr(ui_lang, "modal-new-folder"))
                    .collapsible(false)
                    .resizable(false)
                    .pivot(egui::Align2::CENTER_CENTER)
                    .default_pos(ctx.viewport_rect().center())
                    .show(ctx, |ui| {
                        ui.label(format!(
                            "{}: {}",
                            i18n::tr(ui_lang, "modal-parent"),
                            parent.display()
                        ));
                        let resp = ui.text_edit_singleline(&mut name);
                        if self.focus_modal_next || ui.memory(|m| m.focused()).is_none() {
                            resp.request_focus();
                            self.focus_modal_next = false;
                        }
                        let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                        ui.horizontal(|ui| {
                            if ui.button(i18n::tr(ui_lang, "common-create")).clicked() || enter {
                                match fs_ops::create_folder(&parent, &name) {
                                    Ok(created) => {
                                        self.refresh_active_tab();
                                        let pane = self.tabs[self.active_tab].active_mut();
                                        pane.selected.clear();
                                        pane.selected.insert(created);
                                        next_modal = Some(ModalState::None);
                                    }
                                    Err(e) => {
                                        self.set_notice(e, true);
                                        next_modal = Some(ModalState::None);
                                    }
                                }
                            } else if ui.button(i18n::tr(ui_lang, "common-cancel")).clicked() {
                                next_modal = Some(ModalState::None);
                            } else {
                                next_modal = Some(ModalState::NewFolder { parent, name });
                            }
                        });
                    });
            }
            ModalState::NewFile { parent, mut name } => {
                egui::Window::new(i18n::tr(ui_lang, "modal-new-file"))
                    .collapsible(false)
                    .resizable(false)
                    .pivot(egui::Align2::CENTER_CENTER)
                    .default_pos(ctx.viewport_rect().center())
                    .show(ctx, |ui| {
                        let resp = ui.text_edit_singleline(&mut name);
                        if self.focus_modal_next || ui.memory(|m| m.focused()).is_none() {
                            resp.request_focus();
                            self.focus_modal_next = false;
                        }
                        let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                        ui.horizontal(|ui| {
                            if ui.button(i18n::tr(ui_lang, "common-create")).clicked() || enter {
                                match fs_ops::create_empty_file(&parent, &name) {
                                    Ok(created) => {
                                        self.refresh_active_tab();
                                        let pane = self.tabs[self.active_tab].active_mut();
                                        pane.selected.clear();
                                        pane.selected.insert(created);
                                    }
                                    Err(e) => self.set_notice(e, true),
                                }
                                next_modal = Some(ModalState::None);
                            } else if ui.button(i18n::tr(ui_lang, "common-cancel")).clicked() {
                                next_modal = Some(ModalState::None);
                            } else {
                                next_modal = Some(ModalState::NewFile { parent, name });
                            }
                        });
                    });
            }
            ModalState::Rename {
                target,
                mut new_name,
            } => {
                egui::Window::new(i18n::tr(ui_lang, "common-rename"))
                    .collapsible(false)
                    .resizable(false)
                    .pivot(egui::Align2::CENTER_CENTER)
                    .default_pos(ctx.viewport_rect().center())
                    .show(ctx, |ui| {
                        let resp = ui.text_edit_singleline(&mut new_name);
                        if self.focus_modal_next || ui.memory(|m| m.focused()).is_none() {
                            resp.request_focus();
                            self.focus_modal_next = false;
                        }
                        let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                        ui.horizontal(|ui| {
                            if ui.button("OK").clicked() || enter {
                                match fs_ops::rename_item(&target, &new_name) {
                                    Ok(renamed) => {
                                        if renamed != target {
                                            const MAX_RENAME_UNDO: usize = 128;
                                            if self.rename_undo_stack.len() >= MAX_RENAME_UNDO {
                                                self.rename_undo_stack.remove(0);
                                            }
                                            self.rename_undo_stack
                                                .push(vec![(renamed.clone(), target.clone())]);
                                            self.apply_relocated_paths(&[(
                                                target.clone(),
                                                renamed.clone(),
                                            )]);
                                        }
                                        self.refresh_all_folder_tabs();
                                        let tab = &mut self.tabs[self.active_tab];
                                        if tab.search_multi.remove(&target) {
                                            tab.search_multi.insert(renamed.clone());
                                        }
                                        if tab.search_selected.as_ref() == Some(&target) {
                                            tab.search_selected = Some(renamed.clone());
                                        }
                                        if tab.search_anchor.as_ref() == Some(&target) {
                                            tab.search_anchor = Some(renamed.clone());
                                        }
                                        if !tab.search_query.trim().is_empty() {
                                            tab.last_search_key.clear();
                                            tab.cached_candidates_filter_key.clear();
                                            tab.cached_candidates = Arc::new(Vec::new());
                                        }
                                        let pane = tab.active_mut();
                                        pane.selected.clear();
                                        pane.selected.insert(renamed.clone());
                                        pane.selection_anchor = Some(renamed.clone());
                                        if self.preview.open {
                                            self.preview.request_for(renamed);
                                        }
                                    }
                                    Err(e) => self.set_notice(e, true),
                                }
                                next_modal = Some(ModalState::None);
                            } else if ui.button(i18n::tr(ui_lang, "common-cancel")).clicked() {
                                next_modal = Some(ModalState::None);
                            } else {
                                next_modal = Some(ModalState::Rename { target, new_name });
                            }
                        });
                    });
            }
            ModalState::BatchRename { targets, mut opts } => {
                egui::Window::new(i18n::tr(ui_lang, "modal-batch-rename"))
                .collapsible(false)
                .default_width(560.0)
                .pivot(egui::Align2::CENTER_CENTER)
                    .default_pos(ctx.viewport_rect().center())
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(i18n::tr(ui_lang, "modal-find"));
                        let r = ui.text_edit_singleline(&mut opts.find);
                        if self.focus_modal_next {
                            r.request_focus();
                            self.focus_modal_next = false;
                        }
                        ui.label(i18n::tr(ui_lang, "modal-replace"));
                        ui.text_edit_singleline(&mut opts.replace);
                    });
                    ui.horizontal(|ui| {
                        styled_checkbox(
                            ui,
                            p,
                            &mut opts.case_sensitive,
                            i18n::tr(ui_lang, "modal-match-case"),
                        );
                        styled_checkbox(
                            ui,
                            p,
                            &mut opts.include_ext,
                            i18n::tr(ui_lang, "modal-include-ext"),
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.label(i18n::tr(ui_lang, "modal-template"));
                        ui.add(
                            TextEdit::singleline(&mut opts.template)
                                .desired_width(180.0)
                                .hint_text("{name}_{n}"),
                        );
                        ui.label(i18n::tr(ui_lang, "modal-start"));
                        ui.add(egui::DragValue::new(&mut opts.start_num).range(0..=999_999));
                        ui.label(i18n::tr(ui_lang, "modal-digits"));
                        ui.add(egui::DragValue::new(&mut opts.pad_digits).range(1..=8));
                    });
                    ui.horizontal(|ui| {
                        ui.label(i18n::tr(ui_lang, "modal-case"));
                        for (mode, k) in [
                            (BatchCaseMode::Unchanged, "modal-case-keep"),
                            (BatchCaseMode::Lowercase, "modal-case-lower"),
                            (BatchCaseMode::Uppercase, "modal-case-upper"),
                            (BatchCaseMode::TitleCase, "modal-case-title"),
                        ] {
                            ui.selectable_value(
                                &mut opts.case_mode,
                                mode,
                                i18n::tr(ui_lang, k),
                            );
                        }
                    });

                    ui.separator();
                    let plan = fs_ops::compute_batch_rename_plan(&targets, &opts);
                    let has_conflict = plan.iter().any(|r| r.changed && r.conflict.is_some());
                    let changed_count = plan.iter().filter(|r| r.changed).count();

                    ScrollArea::vertical().max_height(210.0).show(ui, |ui| {
                        egui::Grid::new("batch_rename_grid")
                            .num_columns(3)
                            .spacing(Vec2::new(10.0, 4.0))
                            .show(ui, |ui| {
                                for row in &plan {
                                    ui.label(
                                        RichText::new(truncate_text(&row.old_name, 28))
                                            .size(11.5)
                                            .color(p.text_secondary),
                                    );
                                    ui.label(RichText::new("->").size(11.5).color(p.text_secondary));
                                    let right_col = if row.conflict.is_some() {
                                        p.danger
                                    } else if row.changed {
                                        p.accent
                                    } else {
                                        p.text_secondary
                                    };
                                    let right_txt = if let Some(ref err) = row.conflict {
                                        format!("{} ({err})", truncate_text(&row.new_name, 26))
                                    } else {
                                        truncate_text(&row.new_name, 32)
                                    };
                                    ui.label(RichText::new(right_txt).size(11.5).color(right_col));
                                    ui.end_row();
                                }
                            });
                    });

                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        let can_apply = !has_conflict && changed_count > 0;
                        let apply_lbl = i18n::tf(
                            ui_lang,
                            "modal-rename-count",
                            &[("count", Arg::Int(changed_count as u64))],
                        );
                        if ui
                            .add_enabled(can_apply, egui::Button::new(apply_lbl))
                            .clicked()
                        {
                            match fs_ops::execute_batch_rename(&plan) {
                                Ok(done_pairs) => {
                                    if !done_pairs.is_empty() {
                                        const MAX_RENAME_UNDO: usize = 128;
                                        if self.rename_undo_stack.len() >= MAX_RENAME_UNDO {
                                            self.rename_undo_stack.remove(0);
                                        }
                                        self.rename_undo_stack.push(done_pairs.clone());
                                        let reloc_pairs: Vec<(PathBuf, PathBuf)> = done_pairs
                                            .iter()
                                            .map(|(new_p, old_p)| (old_p.clone(), new_p.clone()))
                                            .collect();
                                        self.apply_relocated_paths(&reloc_pairs);
                                        self.refresh_all_folder_tabs();
                                        let tab = &mut self.tabs[self.active_tab];
                                        for (new_p, old_p) in &done_pairs {
                                            if tab.search_multi.remove(old_p) {
                                                tab.search_multi.insert(new_p.clone());
                                            }
                                            if tab.search_selected.as_ref() == Some(old_p) {
                                                tab.search_selected = Some(new_p.clone());
                                            }
                                        }
                                        if !tab.search_query.trim().is_empty() {
                                            tab.last_search_key.clear();
                                            tab.cached_candidates_filter_key.clear();
                                            tab.cached_candidates = Arc::new(Vec::new());
                                        }
                                        let pane = tab.active_mut();
                                        pane.selected =
                                            done_pairs.iter().map(|(n, _)| n.clone()).collect();
                                        pane.selection_anchor =
                                            done_pairs.first().map(|(n, _)| n.clone());
                                    }
                                    let n = done_pairs.len() as u64;
                                    let msg = i18n::tf(
                                        ui_lang,
                                        "notice-renamed-items",
                                        &[("count", Arg::Int(n))],
                                    );
                                    self.set_notice(msg, false);
                                }
                                Err(e) => self.set_notice(e, true),
                            }
                            next_modal = Some(ModalState::None);
                        } else if ui.button(i18n::tr(ui_lang, "common-cancel")).clicked() {
                            next_modal = Some(ModalState::None);
                        } else {
                            next_modal = Some(ModalState::BatchRename { targets, opts });
                        }
                    });
                });
            }
            ModalState::OpenWith { target, mut cmd } => {
                egui::Window::new(i18n::tr(ui_lang, "modal-open-with"))
                    .collapsible(false)
                    .resizable(false)
                    .pivot(egui::Align2::CENTER_CENTER)
                    .default_pos(ctx.viewport_rect().center())
                    .show(ctx, |ui| {
                        let name = target
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_else(|| target.to_string_lossy().to_string());
                        ui.label(name);
                        ui.label(
                            RichText::new(i18n::tr(ui_lang, "modal-open-with-prompt"))
                            .size(11.5)
                            .color(p.text_secondary),
                        );
                        let resp = ui.text_edit_singleline(&mut cmd);
                        if self.focus_modal_next || ui.memory(|m| m.focused()).is_none() {
                            resp.request_focus();
                            self.focus_modal_next = false;
                        }
                        let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                        ui.horizontal(|ui| {
                            let valid = !cmd.trim().is_empty();
                            if ui
                                .add_enabled(
                                    valid,
                                    egui::Button::new(i18n::tr(ui_lang, "common-open")),
                                )
                                .clicked()
                                || (enter && valid)
                            {
                                if let Err(e) = dnd::open_with_app(&target, cmd.trim()) {
                                    self.set_notice(e, true);
                                }
                                next_modal = Some(ModalState::None);
                            } else if ui.button(i18n::tr(ui_lang, "common-cancel")).clicked() {
                                next_modal = Some(ModalState::None);
                            } else {
                                next_modal = Some(ModalState::OpenWith { target, cmd });
                            }
                        });
                    });
            }
            ModalState::ConfirmDelete { paths, permanent } => {
                let title = if permanent {
                    i18n::tr(ui_lang, "modal-confirm-delete-perm")
                } else {
                    i18n::tr(ui_lang, "modal-confirm-delete-trash")
                };
                egui::Window::new(title)
                    .collapsible(false)
                    .resizable(false)
                    .pivot(egui::Align2::CENTER_CENTER)
                    .default_pos(ctx.viewport_rect().center())
                    .show(ctx, |ui| {
                        ui.label(format!(
                            "{}: {}",
                            i18n::tr(ui_lang, "modal-items-label"),
                            paths.len()
                        ));
                        for path in paths.iter().take(5) {
                            ui.label(
                                RichText::new(path.to_string_lossy().to_string())
                                    .size(11.5)
                                    .color(p.text_secondary),
                            );
                        }
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            let btn_lbl = if permanent {
                                i18n::tr(ui_lang, "common-delete")
                            } else {
                                i18n::tr(ui_lang, "common-trash")
                            };
                            if ui
                                .button(RichText::new(btn_lbl).color(p.danger))
                                .clicked()
                            {
                                self.job_mgr.spawn_delete(paths, permanent);
                                next_modal = Some(ModalState::None);
                            } else if ui.button(i18n::tr(ui_lang, "common-cancel")).clicked() {
                                next_modal = Some(ModalState::None);
                            }
                        });
                    });
            }
            ModalState::Properties(props) => {
                let mut copy_req: Option<String> = None;
                egui::Window::new(i18n::tr(ui_lang, "common-properties"))
                    .collapsible(false)
                    .resizable(false)
                    .pivot(egui::Align2::CENTER_CENTER)
                    .default_pos(ctx.viewport_rect().center())
                    .show(ctx, |ui| {
                        egui::Grid::new("props_grid")
                            .num_columns(2)
                            .spacing([14.0, 6.0])
                            .show(ui, |ui| {
                                ui.label(i18n::tr(ui_lang, "modal-prop-name"));
                                ui.label(&props.name);
                                ui.end_row();

                                ui.label(i18n::tr(ui_lang, "modal-prop-path"));
                                // Copy button sits right next to the path so the
                                // affordance is obvious without extra explanation.
                                ui.horizontal(|ui| {
                                    ui.label(&props.full_path);
                                    if ui
                                        .button(i18n::tr(ui_lang, "common-copy"))
                                        .on_hover_text(i18n::tr(ui_lang, "ctx-copy-path"))
                                        .clicked()
                                    {
                                        copy_req = Some(props.full_path.clone());
                                    }
                                });
                                ui.end_row();

                                ui.label(i18n::tr(ui_lang, "modal-prop-kind"));
                                ui.label(&props.kind);
                                ui.end_row();

                                ui.label(i18n::tr(ui_lang, "modal-prop-size"));
                                ui.label(format!(
                                    "{} ({} B)",
                                    format_bytes_lang(props.size_bytes, ui_lang),
                                    props.size_bytes
                                ));
                                ui.end_row();

                                ui.label(i18n::tr(ui_lang, "modal-prop-modified"));
                                ui.label(&props.modified_text);
                                ui.end_row();

                                ui.label(i18n::tr(ui_lang, "modal-prop-created"));
                                ui.label(&props.created_text);
                                ui.end_row();

                                ui.label(i18n::tr(ui_lang, "modal-prop-hidden"));
                                ui.label(if props.is_hidden {
                                    i18n::tr(ui_lang, "common-yes")
                                } else {
                                    i18n::tr(ui_lang, "common-no")
                                });
                                ui.end_row();

                                ui.label(i18n::tr(ui_lang, "modal-prop-permissions"));
                                ui.label(&props.permissions_text);
                                ui.end_row();
                            });
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui.button(i18n::tr(ui_lang, "common-close")).clicked() {
                                next_modal = Some(ModalState::None);
                            }
                        });
                    });
                if let Some(p) = copy_req {
                    ctx.copy_text(p);
                    self.set_notice(self.tr("notice-path-copied"), false);
                }
            }
            ModalState::DiskProperties(info) => {
                let mount = info.mount_point.to_string_lossy().into_owned();
                let mut copy_req: Option<String> = None;
                egui::Window::new(i18n::tr(ui_lang, "common-properties"))
                    .collapsible(false)
                    .resizable(false)
                    .pivot(egui::Align2::CENTER_CENTER)
                    .default_pos(ctx.viewport_rect().center())
                    .show(ctx, |ui| {
                        egui::Grid::new("disk_props_grid")
                            .num_columns(2)
                            .spacing([14.0, 6.0])
                            .show(ui, |ui| {
                                ui.label(i18n::tr(ui_lang, "modal-prop-name"));
                                ui.label(&info.name);
                                ui.end_row();

                                ui.label(i18n::tr(ui_lang, "modal-prop-path"));
                                // Copy button sits right next to the path so the
                                // affordance is obvious without extra explanation.
                                ui.horizontal(|ui| {
                                    ui.label(&mount);
                                    if ui
                                        .button(i18n::tr(ui_lang, "common-copy"))
                                        .on_hover_text(i18n::tr(ui_lang, "ctx-copy-path"))
                                        .clicked()
                                    {
                                        copy_req = Some(mount.clone());
                                    }
                                });
                                ui.end_row();

                                ui.label(i18n::tr(ui_lang, "modal-prop-filesystem"));
                                ui.label(&info.fs_type);
                                ui.end_row();

                                ui.label(i18n::tr(ui_lang, "modal-prop-capacity"));
                                ui.label(format_bytes_lang(info.total_bytes, ui_lang));
                                ui.end_row();

                                ui.label(i18n::tr(ui_lang, "modal-prop-used"));
                                ui.label(format_bytes_lang(info.used_bytes(), ui_lang));
                                ui.end_row();

                                ui.label(i18n::tr(ui_lang, "modal-prop-free"));
                                ui.label(format_bytes_lang(info.available_bytes, ui_lang));
                                ui.end_row();

                                ui.label(i18n::tr(ui_lang, "modal-prop-used-percent"));
                                ui.label(format!(
                                    "{}%",
                                    (info.used_fraction() * 100.0).round() as u32
                                ));
                                ui.end_row();

                                ui.label(i18n::tr(ui_lang, "modal-prop-removable"));
                                ui.label(if info.is_removable {
                                    i18n::tr(ui_lang, "common-yes")
                                } else {
                                    i18n::tr(ui_lang, "common-no")
                                });
                                ui.end_row();
                            });
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui.button(i18n::tr(ui_lang, "common-close")).clicked() {
                                next_modal = Some(ModalState::None);
                            }
                        });
                    });
                if let Some(p) = copy_req {
                    ctx.copy_text(p);
                    self.set_notice(self.tr("notice-path-copied"), false);
                }
            }
            ModalState::Password { action, mut input } => {
                let (title, hint, confirm_lbl) = match &action {
                    PasswordAction::Compress { .. } => (
                        i18n::tr(ui_lang, "modal-password-compress"),
                        i18n::tr(ui_lang, "modal-password-compress-hint"),
                        i18n::tr(ui_lang, "common-create"),
                    ),
                    PasswordAction::Extract { .. } => (
                        i18n::tr(ui_lang, "modal-password-extract"),
                        i18n::tr(ui_lang, "modal-password-extract-hint"),
                        i18n::tr(ui_lang, "common-open"),
                    ),
                    PasswordAction::Open { .. } => (
                        i18n::tr(ui_lang, "modal-password-open"),
                        i18n::tr(ui_lang, "modal-password-extract-hint"),
                        i18n::tr(ui_lang, "common-open"),
                    ),
                };
                egui::Window::new(title)
                    .collapsible(false)
                    .resizable(false)
                    .pivot(egui::Align2::CENTER_CENTER)
                    .default_pos(ctx.viewport_rect().center())
                    .show(ctx, |ui| {
                        ui.label(hint);
                        let resp = ui.add(TextEdit::singleline(&mut input).password(true));
                        if self.focus_modal_next || ui.memory(|m| m.focused()).is_none() {
                            resp.request_focus();
                            self.focus_modal_next = false;
                        }
                        let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                        ui.horizontal(|ui| {
                            if ui.button(confirm_lbl).clicked() || enter {
                                if input.is_empty() {
                                    self.set_notice(
                                        i18n::tr(ui_lang, "modal-password-empty"),
                                        true,
                                    );
                                    next_modal = Some(ModalState::Password { action, input });
                                } else {
                                    match action {
                                        PasswordAction::Compress { sources, dest } => {
                                            self.job_mgr
                                                .spawn_compress(sources, dest, Some(input));
                                            next_modal = Some(ModalState::None);
                                        }
                                        PasswordAction::Extract { archive, dest } => {
                                            // Verify before spawning the job so a
                                            // wrong password gets immediate feedback
                                            // and a correct one is cached for later
                                            // in-archive operations.
                                            match archive::verify_zip_password(
                                                &archive, &input,
                                            ) {
                                                Ok(()) => {
                                                    self.archive_passwords
                                                        .insert(archive.clone(), input.clone());
                                                    self.job_mgr.spawn_extract(
                                                        archive, dest, Some(input),
                                                    );
                                                    next_modal = Some(ModalState::None);
                                                }
                                                Err(e) => {
                                                    self.set_notice(e, true);
                                                    next_modal = Some(ModalState::Password {
                                                        action: PasswordAction::Extract {
                                                            archive,
                                                            dest,
                                                        },
                                                        input,
                                                    });
                                                }
                                            }
                                        }
                                        PasswordAction::Open { archive } => {
                                            match archive::verify_zip_password(
                                                &archive, &input,
                                            ) {
                                                Ok(()) => {
                                                    self.archive_passwords
                                                        .insert(archive.clone(), input.clone());
                                                    self.navigate_to(Location::Archive {
                                                        archive,
                                                        inner: String::new(),
                                                    });
                                                    next_modal = Some(ModalState::None);
                                                }
                                                Err(e) => {
                                                    self.set_notice(e, true);
                                                    next_modal = Some(ModalState::Password {
                                                        action: PasswordAction::Open { archive },
                                                        input,
                                                    });
                                                }
                                            }
                                        }
                                    }
                                }
                            } else if ui.button(i18n::tr(ui_lang, "common-cancel")).clicked() {
                                next_modal = Some(ModalState::None);
                            } else {
                                next_modal = Some(ModalState::Password { action, input });
                            }
                        });
                    });
            }
            ModalState::Settings => {
                let mut open = true;
                let mut close_requested = ctx.input(|i| i.key_pressed(Key::Escape))
                    && !egui::Popup::is_any_open(ctx);
                egui::Window::new(i18n::tr(ui_lang, "settings-title"))
                    .open(&mut open)
                    .collapsible(false)
                    .resizable(false)
                    .fixed_size(Vec2::new(680.0, 520.0))
                    .pivot(egui::Align2::CENTER_CENTER)
                    .default_pos(ctx.viewport_rect().center())
                    .show(ctx, |ui| {
                        let mut changed = false;
                        let footer_h = 38.0;
                        let body_h = (ui.available_height() - footer_h).max(260.0);

                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 12.0;

                            // Left navigation sidebar
                            egui::Frame::new()
                                .fill(p.sidebar_bg)
                                .corner_radius(CornerRadius::same(6))
                                .stroke(Stroke::new(1.0, p.border))
                                .inner_margin(egui::Margin::same(8))
                                .show(ui, |ui| {
                                    ui.set_min_size(Vec2::new(178.0, body_h - 16.0));
                                    ui.set_max_width(178.0);
                                    ui.vertical(|ui| {
                                        ui.spacing_mut().item_spacing.y = 4.0;

                                        if settings_nav_item(
                                            ui,
                                            p,
                                            self.settings_tab == SettingsTab::Appearance,
                                            i18n::tr(ui_lang, "settings-appearance"),
                                            None,
                                            |painter, r, col| {
                                                icons::draw_tiles_icon(painter, r, col);
                                            },
                                        ) {
                                            self.settings_tab = SettingsTab::Appearance;
                                        }
                                        if settings_nav_item(
                                            ui,
                                            p,
                                            self.settings_tab == SettingsTab::Files,
                                            i18n::tr(ui_lang, "settings-files-search"),
                                            None,
                                            |painter, r, col| {
                                                icons::draw_search_icon(painter, r, col);
                                            },
                                        ) {
                                            self.settings_tab = SettingsTab::Files;
                                        }
                                        if settings_nav_item(
                                            ui,
                                            p,
                                            self.settings_tab == SettingsTab::Indexing,
                                            i18n::tr(ui_lang, "settings-indexed-roots"),
                                            None,
                                            |painter, r, col| {
                                                icons::draw_drive_icon(painter, r, p, false);
                                                let _ = col;
                                            },
                                        ) {
                                            self.settings_tab = SettingsTab::Indexing;
                                        }
                                        if settings_nav_item(
                                            ui,
                                            p,
                                            self.settings_tab == SettingsTab::System,
                                            i18n::tr(ui_lang, "settings-system"),
                                            None,
                                            |painter, r, col| {
                                                icons::draw_system_icon(painter, r, col);
                                            },
                                        ) {
                                            #[cfg(target_os = "linux")]
                                            {
                                                self.default_fm = detect_default_file_manager();
                                            }
                                            self.settings_tab = SettingsTab::System;
                                        }
                                        #[cfg(target_os = "macos")]
                                        {
                                            let perm_dot = match self.full_disk_access {
                                                FullDiskAccessState::Granted => {
                                                    Some(Color32::from_rgb(46, 160, 67))
                                                }
                                                FullDiskAccessState::Denied => {
                                                    Some(p.drive_bar_warn)
                                                }
                                                FullDiskAccessState::Unknown => None,
                                            };
                                            if settings_nav_item(
                                                ui,
                                                p,
                                                self.settings_tab == SettingsTab::Permissions,
                                                i18n::tr(ui_lang, "settings-macos-permissions"),
                                                perm_dot,
                                                |painter, r, col| {
                                                    icons::draw_gear_icon(painter, r, col);
                                                },
                                            ) {
                                                self.full_disk_access =
                                                    detect_macos_full_disk_access();
                                                self.settings_tab = SettingsTab::Permissions;
                                            }
                                        }
                                        let update_dot = matches!(
                                            self.update_status,
                                            UpdateStatus::Available { .. }
                                                | UpdateStatus::ReadyToInstall { .. }
                                        )
                                        .then_some(p.accent);
                                        if settings_nav_item(
                                            ui,
                                            p,
                                            self.settings_tab == SettingsTab::Updates,
                                            i18n::tr(ui_lang, "settings-updates"),
                                            update_dot,
                                            |painter, r, col| {
                                                icons::draw_refresh_icon(painter, r, col);
                                            },
                                        ) {
                                            self.settings_tab = SettingsTab::Updates;
                                        }
                                    });
                                });

                            // Right tab content
                            ui.allocate_ui_with_layout(
                                Vec2::new(ui.available_width(), body_h),
                                Layout::top_down(Align::Min),
                                |ui| {
                                    ScrollArea::vertical()
                                        .id_salt("settings_tab_scroll")
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            ui.spacing_mut().item_spacing.y = 10.0;

                                            match self.settings_tab {
                                                SettingsTab::Appearance => {
                                                    ui.label(
                                                        RichText::new(i18n::tr(
                                                            ui_lang,
                                                            "settings-appearance",
                                                        ))
                                                        .size(16.0)
                                                        .strong()
                                                        .color(p.text_primary),
                                                    );

                                                    settings_card(ui, p, None, |ui| {
                                                        settings_kv_row(
                                                            ui,
                                                            i18n::tr(ui_lang, "settings-language"),
                                                            |ui| {
                                                                let cur_label = format!(
                                                                    "{} ({})",
                                                                    self.settings
                                                                        .language
                                                                        .native_name(),
                                                                    self.settings.language.code()
                                                                );
                                                                egui::ComboBox::from_id_salt(
                                                                    "settings_language_combo",
                                                                )
                                                                .selected_text(cur_label)
                                                                .width(210.0)
                                                                .show_ui(ui, |ui| {
                                                                    for &lang in &Language::ALL {
                                                                        let label = format!(
                                                                            "{} ({})",
                                                                            lang.native_name(),
                                                                            lang.code()
                                                                        );
                                                                        if ui
                                                                            .selectable_value(
                                                                                &mut self
                                                                                    .settings
                                                                                    .language,
                                                                                lang,
                                                                                label,
                                                                            )
                                                                            .changed()
                                                                        {
                                                                            changed = true;
                                                                        }
                                                                    }
                                                                });
                                                            },
                                                        );

                                                        ui.separator();

                                                        settings_kv_row(
                                                            ui,
                                                            i18n::tr(ui_lang, "settings-theme"),
                                                            |ui| {
                                                                ui.horizontal(|ui| {
                                                                    ui.spacing_mut().item_spacing.x =
                                                                        6.0;
                                                                    if settings_segment_btn(
                                                                        ui,
                                                                        p,
                                                                        self.settings.theme
                                                                            == ThemeMode::Dark,
                                                                        i18n::tr(
                                                                            ui_lang,
                                                                            "settings-theme-dark",
                                                                        ),
                                                                    )
                                                                    .clicked()
                                                                    {
                                                                        self.settings.theme =
                                                                            ThemeMode::Dark;
                                                                        changed = true;
                                                                    }
                                                                    if settings_segment_btn(
                                                                        ui,
                                                                        p,
                                                                        self.settings.theme
                                                                            == ThemeMode::Light,
                                                                        i18n::tr(
                                                                            ui_lang,
                                                                            "settings-theme-light",
                                                                        ),
                                                                    )
                                                                    .clicked()
                                                                    {
                                                                        self.settings.theme =
                                                                            ThemeMode::Light;
                                                                        changed = true;
                                                                    }
                                                                });
                                                            },
                                                        );
                                                    });

                                                    settings_card(
                                                        ui,
                                                        p,
                                                        Some(i18n::tr(ui_lang, "settings-accent")),
                                                        |ui| {
                                                            let mut custom_rgb = match self
                                                                .settings
                                                                .accent
                                                            {
                                                                AccentPreset::Custom(rgb) => rgb,
                                                                other => {
                                                                    let c = resolve_accent_color(
                                                                        self.settings.theme,
                                                                        other,
                                                                    );
                                                                    [c.r(), c.g(), c.b()]
                                                                }
                                                            };
                                                            let (grad_from, grad_to) = match self
                                                                .settings
                                                                .accent
                                                            {
                                                                AccentPreset::Gradient {
                                                                    from,
                                                                    to,
                                                                } => (from, to),
                                                                _ => (
                                                                    DEFAULT_GRADIENT_FROM,
                                                                    DEFAULT_GRADIENT_TO,
                                                                ),
                                                            };
                                                            ui.horizontal_wrapped(|ui| {
                                                                ui.spacing_mut().item_spacing =
                                                                    Vec2::new(6.0, 6.0);
                                                                for (preset, k) in [
                                                                    (
                                                                        AccentPreset::Blue,
                                                                        "settings-accent-blue",
                                                                    ),
                                                                    (
                                                                        AccentPreset::Lime,
                                                                        "settings-accent-lime",
                                                                    ),
                                                                    (
                                                                        AccentPreset::Violet,
                                                                        "settings-accent-violet",
                                                                    ),
                                                                    (
                                                                        AccentPreset::Amber,
                                                                        "settings-accent-amber",
                                                                    ),
                                                                ] {
                                                                    let swatch =
                                                                        resolve_accent_color(
                                                                            self.settings.theme,
                                                                            preset,
                                                                        );
                                                                    if settings_accent_btn(
                                                                        ui,
                                                                        p,
                                                                        self.settings.accent
                                                                            == preset,
                                                                        swatch,
                                                                        i18n::tr(ui_lang, k),
                                                                    )
                                                                    .clicked()
                                                                    {
                                                                        self.settings.accent =
                                                                            preset;
                                                                        changed = true;
                                                                    }
                                                                }

                                                                let is_custom_btn = matches!(
                                                                    self.settings.accent,
                                                                    AccentPreset::Custom(_)
                                                                );
                                                                let custom_col = Color32::from_rgb(
                                                                    custom_rgb[0],
                                                                    custom_rgb[1],
                                                                    custom_rgb[2],
                                                                );
                                                                if settings_accent_btn(
                                                                    ui,
                                                                    p,
                                                                    is_custom_btn,
                                                                    custom_col,
                                                                    i18n::tr(
                                                                        ui_lang,
                                                                        "settings-accent-custom",
                                                                    ),
                                                                )
                                                                .clicked()
                                                                {
                                                                    self.settings.accent =
                                                                        AccentPreset::Custom(
                                                                            custom_rgb,
                                                                        );
                                                                    changed = true;
                                                                }

                                                                if settings_accent_btn_with_swatch(
                                                                    ui,
                                                                    p,
                                                                    self.settings.accent
                                                                        == AccentPreset::Rgb,
                                                                    i18n::tr(
                                                                        ui_lang,
                                                                        "settings-accent-rgb",
                                                                    ),
                                                                    |painter, sr| {
                                                                        let cols = [
                                                                            Color32::from_rgb(244, 63, 94),
                                                                            Color32::from_rgb(245, 158, 11),
                                                                            Color32::from_rgb(34, 197, 94),
                                                                            Color32::from_rgb(56, 189, 248),
                                                                            Color32::from_rgb(99, 102, 241),
                                                                            Color32::from_rgb(217, 70, 239),
                                                                        ];
                                                                        let c = sr.center();
                                                                        let r = 6.2_f32;
                                                                        for (i, &col) in cols.iter().enumerate() {
                                                                            let a0 = (i as f32) * std::f32::consts::TAU / 6.0;
                                                                            let a1 = ((i + 1) as f32) * std::f32::consts::TAU / 6.0;
                                                                            painter.add(egui::Shape::convex_polygon(
                                                                                vec![
                                                                                    c,
                                                                                    egui::Pos2::new(c.x + r * a0.cos(), c.y + r * a0.sin()),
                                                                                    egui::Pos2::new(c.x + r * a1.cos(), c.y + r * a1.sin()),
                                                                                ],
                                                                                col,
                                                                                Stroke::NONE,
                                                                            ));
                                                                        }
                                                                    },
                                                                )
                                                                .clicked()
                                                                {
                                                                    self.settings.accent =
                                                                        AccentPreset::Rgb;
                                                                    changed = true;
                                                                }

                                                                let is_gradient = matches!(
                                                                    self.settings.accent,
                                                                    AccentPreset::Gradient { .. }
                                                                );
                                                                if settings_accent_btn_with_swatch(
                                                                    ui,
                                                                    p,
                                                                    is_gradient,
                                                                    i18n::tr(
                                                                        ui_lang,
                                                                        "settings-accent-gradient",
                                                                    ),
                                                                    |painter, sr| {
                                                                        let sw_r = egui::Rect::from_center_size(
                                                                            sr.center(),
                                                                            Vec2::new(13.0, 10.0),
                                                                        );
                                                                        paint_horizontal_gradient(
                                                                            painter,
                                                                            sw_r,
                                                                            Color32::from_rgb(
                                                                                grad_from[0],
                                                                                grad_from[1],
                                                                                grad_from[2],
                                                                            ),
                                                                            Color32::from_rgb(
                                                                                grad_to[0],
                                                                                grad_to[1],
                                                                                grad_to[2],
                                                                            ),
                                                                        );
                                                                        painter.rect_stroke(
                                                                            sw_r,
                                                                            CornerRadius::same(2),
                                                                            Stroke::new(0.8, p.border),
                                                                            egui::StrokeKind::Inside,
                                                                        );
                                                                    },
                                                                )
                                                                .clicked()
                                                                {
                                                                    self.settings.accent =
                                                                        AccentPreset::Gradient {
                                                                            from: grad_from,
                                                                            to: grad_to,
                                                                        };
                                                                    changed = true;
                                                                }
                                                            });

                                                            if matches!(
                                                                self.settings.accent,
                                                                AccentPreset::Custom(_)
                                                            ) {
                                                                ui.separator();
                                                                let (pick_changed, pick_committed) =
                                                                    render_color_picker_panel(
                                                                        ui,
                                                                        p,
                                                                        "settings_accent_picker",
                                                                        &mut custom_rgb,
                                                                        Vec2::new(192.0, 92.0),
                                                                        true,
                                                                    );
                                                                if pick_changed || pick_committed {
                                                                    self.settings.accent =
                                                                        AccentPreset::Custom(
                                                                            custom_rgb,
                                                                        );
                                                                }
                                                                if pick_committed {
                                                                    changed = true;
                                                                }
                                                            } else if let AccentPreset::Gradient {
                                                                mut from,
                                                                mut to,
                                                            } = self.settings.accent
                                                            {
                                                                ui.separator();
                                                                let prev_w = ui.available_width();
                                                                let (prev_rect, _) = ui.allocate_exact_size(
                                                                    Vec2::new(prev_w, 12.0),
                                                                    Sense::hover(),
                                                                );
                                                                paint_horizontal_gradient(
                                                                    ui.painter(),
                                                                    prev_rect,
                                                                    Color32::from_rgb(from[0], from[1], from[2]),
                                                                    Color32::from_rgb(to[0], to[1], to[2]),
                                                                );
                                                                ui.painter().rect_stroke(
                                                                    prev_rect,
                                                                    CornerRadius::same(4),
                                                                    Stroke::new(1.0, p.border),
                                                                    egui::StrokeKind::Inside,
                                                                );

                                                                const GRADIENT_PRESETS: [([u8; 3], [u8; 3]); 4] = [
                                                                    ([56, 189, 248], [168, 85, 247]),
                                                                    ([34, 197, 94], [20, 184, 166]),
                                                                    ([244, 63, 94], [245, 158, 11]),
                                                                    ([168, 85, 247], [236, 72, 153]),
                                                                ];
                                                                ui.horizontal_wrapped(|ui| {
                                                                    ui.spacing_mut().item_spacing.x = 6.0;
                                                                    if settings_accent_btn(
                                                                        ui,
                                                                        p,
                                                                        !self.editing_gradient_end,
                                                                        Color32::from_rgb(from[0], from[1], from[2]),
                                                                        i18n::tr(
                                                                            ui_lang,
                                                                            "settings-gradient-start",
                                                                        ),
                                                                    )
                                                                    .clicked()
                                                                    {
                                                                        self.editing_gradient_end = false;
                                                                    }
                                                                    if ui.button("<->").clicked() {
                                                                        std::mem::swap(&mut from, &mut to);
                                                                        self.settings.accent = AccentPreset::Gradient { from, to };
                                                                        changed = true;
                                                                    }
                                                                    if settings_accent_btn(
                                                                        ui,
                                                                        p,
                                                                        self.editing_gradient_end,
                                                                        Color32::from_rgb(to[0], to[1], to[2]),
                                                                        i18n::tr(
                                                                            ui_lang,
                                                                            "settings-gradient-end",
                                                                        ),
                                                                    )
                                                                    .clicked()
                                                                    {
                                                                        self.editing_gradient_end = true;
                                                                    }

                                                                    ui.separator();
                                                                    for (gf, gt) in GRADIENT_PRESETS {
                                                                        let (gr, gresp) = ui.allocate_exact_size(
                                                                            Vec2::new(26.0, 18.0),
                                                                            Sense::click(),
                                                                        );
                                                                        paint_horizontal_gradient(
                                                                            ui.painter(),
                                                                            gr,
                                                                            Color32::from_rgb(gf[0], gf[1], gf[2]),
                                                                            Color32::from_rgb(gt[0], gt[1], gt[2]),
                                                                        );
                                                                        let is_cur = from == gf && to == gt;
                                                                        ui.painter().rect_stroke(
                                                                            gr,
                                                                            CornerRadius::same(4),
                                                                            Stroke::new(
                                                                                if is_cur || gresp.hovered() { 1.5 } else { 1.0 },
                                                                                if is_cur { p.text_primary } else { p.border },
                                                                            ),
                                                                            egui::StrokeKind::Inside,
                                                                        );
                                                                        if gresp.clicked() {
                                                                            from = gf;
                                                                            to = gt;
                                                                            self.settings.accent = AccentPreset::Gradient { from, to };
                                                                            changed = true;
                                                                        }
                                                                    }
                                                                });

                                                                let (target_rgb, salt) = if self.editing_gradient_end {
                                                                    (&mut to, "settings_gradient_picker_1")
                                                                } else {
                                                                    (&mut from, "settings_gradient_picker_0")
                                                                };
                                                                let (pick_changed, pick_committed) =
                                                                    render_color_picker_panel(
                                                                        ui,
                                                                        p,
                                                                        salt,
                                                                        target_rgb,
                                                                        Vec2::new(192.0, 86.0),
                                                                        true,
                                                                    );
                                                                if pick_changed || pick_committed {
                                                                    self.settings.accent =
                                                                        AccentPreset::Gradient { from, to };
                                                                }
                                                                if pick_committed {
                                                                    changed = true;
                                                                }
                                                            }
                                                        },
                                                    );

                                                    settings_card(ui, p, None, |ui| {
                                                        settings_kv_row(
                                                            ui,
                                                            i18n::tr(
                                                                ui_lang,
                                                                "settings-row-density",
                                                            ),
                                                            |ui| {
                                                                ui.horizontal(|ui| {
                                                                    ui.spacing_mut().item_spacing.x =
                                                                        6.0;
                                                                    for (dens, k) in [
                                                                        (
                                                                            RowDensity::Compact,
                                                                            "settings-density-compact",
                                                                        ),
                                                                        (
                                                                            RowDensity::Normal,
                                                                            "settings-density-normal",
                                                                        ),
                                                                        (
                                                                            RowDensity::Comfortable,
                                                                            "settings-density-comfortable",
                                                                        ),
                                                                    ] {
                                                                        if settings_segment_btn(
                                                                            ui,
                                                                            p,
                                                                            self.settings.row_density
                                                                                == dens,
                                                                            i18n::tr(ui_lang, k),
                                                                        )
                                                                        .clicked()
                                                                        {
                                                                            self.settings
                                                                                .row_density = dens;
                                                                            changed = true;
                                                                        }
                                                                    }
                                                                });
                                                            },
                                                        );

                                                        ui.separator();

                                                        settings_kv_row(
                                                            ui,
                                                            i18n::tr(
                                                                ui_lang,
                                                                "settings-tile-icon-size",
                                                            ),
                                                            |ui| {
                                                                let s_resp = ui.add(
                                                                    egui::Slider::new(
                                                                        &mut self
                                                                            .settings
                                                                            .tile_icon_size,
                                                                        24..=72,
                                                                    )
                                                                    .step_by(2.0)
                                                                    .suffix(" px"),
                                                                );
                                                                if s_resp.drag_stopped()
                                                                    || (s_resp.changed()
                                                                        && !ui.ctx().input(|i| {
                                                                            i.pointer.primary_down()
                                                                        }))
                                                                {
                                                                    changed = true;
                                                                }
                                                            },
                                                        );

                                                        settings_kv_row(
                                                            ui,
                                                            i18n::tr(
                                                                ui_lang,
                                                                "settings-tile-name-chars",
                                                            ),
                                                            |ui| {
                                                                let s_resp = ui.add(
                                                                    egui::Slider::new(
                                                                        &mut self
                                                                            .settings
                                                                            .tile_name_chars,
                                                                        12..=64,
                                                                    )
                                                                    .step_by(2.0),
                                                                );
                                                                if s_resp.drag_stopped()
                                                                    || (s_resp.changed()
                                                                        && !ui.ctx().input(|i| {
                                                                            i.pointer.primary_down()
                                                                        }))
                                                                {
                                                                    changed = true;
                                                                }
                                                            },
                                                        );

                                                        ui.separator();

                                                        if settings_toggle_row(
                                                            ui,
                                                            p,
                                                            i18n::tr(
                                                                ui_lang,
                                                                "settings-compact-toolbar",
                                                            ),
                                                            &mut self.settings.compact_toolbar,
                                                        ) {
                                                            changed = true;
                                                        }
                                                    });
                                                }
                                                SettingsTab::Files => {
                                                    ui.label(
                                                        RichText::new(i18n::tr(
                                                            ui_lang,
                                                            "settings-files-search",
                                                        ))
                                                        .size(16.0)
                                                        .strong()
                                                        .color(p.text_primary),
                                                    );

                                                    settings_card(ui, p, None, |ui| {
                                                        if settings_toggle_row(
                                                            ui,
                                                            p,
                                                            i18n::tr(
                                                                ui_lang,
                                                                "settings-show-hidden",
                                                            ),
                                                            &mut self.settings.show_hidden,
                                                        ) {
                                                            changed = true;
                                                            self.refresh_all_folder_tabs();
                                                        }
                                                        ui.separator();
                                                        if settings_toggle_row(
                                                            ui,
                                                            p,
                                                            i18n::tr(
                                                                ui_lang,
                                                                "settings-search-hidden",
                                                            ),
                                                            &mut self
                                                                .settings
                                                                .search_include_hidden,
                                                        ) {
                                                            changed = true;
                                                        }
                                                        ui.separator();
                                                        if settings_toggle_row(
                                                            ui,
                                                            p,
                                                            i18n::tr(
                                                                ui_lang,
                                                                "settings-show-extensions",
                                                            ),
                                                            &mut self.settings.show_extensions,
                                                        ) {
                                                            changed = true;
                                                        }
                                                        ui.separator();
                                                        if settings_toggle_row(
                                                            ui,
                                                            p,
                                                            i18n::tr(
                                                                ui_lang,
                                                                "settings-show-thumbnails",
                                                            ),
                                                            &mut self
                                                                .settings
                                                                .show_media_thumbnails,
                                                        ) {
                                                            changed = true;
                                                            if !self.settings.show_media_thumbnails
                                                            {
                                                                self.thumbs.clear();
                                                            }
                                                        }
                                                        ui.separator();
                                                        if settings_toggle_row(
                                                            ui,
                                                            p,
                                                            i18n::tr(
                                                                ui_lang,
                                                                "settings-folders-first",
                                                            ),
                                                            &mut self.settings.folders_first,
                                                        ) {
                                                            changed = true;
                                                            self.resort_all_folder_tabs();
                                                        }
                                                    });

                                                    settings_card(ui, p, None, |ui| {
                                                        settings_kv_row(
                                                            ui,
                                                            i18n::tr(
                                                                ui_lang,
                                                                "settings-on-startup",
                                                            ),
                                                            |ui| {
                                                                ui.horizontal(|ui| {
                                                                    ui.spacing_mut().item_spacing.x =
                                                                        6.0;
                                                                    if settings_segment_btn(
                                                                        ui,
                                                                        p,
                                                                        matches!(
                                                                            self.settings.start_view,
                                                                            StartView::Home
                                                                        ),
                                                                        i18n::tr(
                                                                            ui_lang,
                                                                            "common-home",
                                                                        ),
                                                                    )
                                                                    .clicked()
                                                                    {
                                                                        self.settings.start_view =
                                                                            StartView::Home;
                                                                        changed = true;
                                                                    }
                                                                    if settings_segment_btn(
                                                                        ui,
                                                                        p,
                                                                        matches!(
                                                                            self.settings.start_view,
                                                                            StartView::LastFolder
                                                                        ),
                                                                        i18n::tr(
                                                                            ui_lang,
                                                                            "settings-start-last",
                                                                        ),
                                                                    )
                                                                    .clicked()
                                                                    {
                                                                        self.settings.start_view =
                                                                            StartView::LastFolder;
                                                                        changed = true;
                                                                    }
                                                                });
                                                            },
                                                        );
                                                    });
                                                }
                                                SettingsTab::Indexing => {
                                                    ui.label(
                                                        RichText::new(i18n::tr(
                                                            ui_lang,
                                                            "settings-indexed-roots",
                                                        ))
                                                        .size(16.0)
                                                        .strong()
                                                        .color(p.text_primary),
                                                    );

                                                    settings_card(ui, p, None, |ui| {
                                                        let mut remove_idx = None;
                                                        for (i, root) in self
                                                            .settings
                                                            .indexed_roots
                                                            .iter()
                                                            .enumerate()
                                                        {
                                                            egui::Frame::new()
                                                                .fill(p.window_bg)
                                                                .corner_radius(CornerRadius::same(5))
                                                                .stroke(Stroke::new(1.0, p.border))
                                                                .inner_margin(
                                                                    egui::Margin::symmetric(10, 6),
                                                                )
                                                                .show(ui, |ui| {
                                                                    ui.set_width(
                                                                        ui.available_width(),
                                                                    );
                                                                    ui.horizontal(|ui| {
                                                                        let (ir, _) =
                                                                            ui.allocate_exact_size(
                                                                                Vec2::splat(16.0),
                                                                                Sense::hover(),
                                                                            );
                                                                        icons::draw_folder_icon(
                                                                            ui.painter(),
                                                                            ir,
                                                                            p,
                                                                            false,
                                                                        );
                                                                        ui.label(
                                                                            RichText::new(
                                                                                root.to_string_lossy()
                                                                                    .to_string(),
                                                                            )
                                                                            .size(12.5)
                                                                            .color(p.text_primary),
                                                                        );
                                                                        ui.with_layout(
                                                                            Layout::right_to_left(
                                                                                Align::Center,
                                                                            ),
                                                                            |ui| {
                                                                                if ui
                                                                                    .add(
                                                                                        egui::Button::new(
                                                                                            RichText::new("x")
                                                                                                .size(11.5)
                                                                                                .color(p.text_secondary),
                                                                                        )
                                                                                        .frame(false),
                                                                                    )
                                                                                    .clicked()
                                                                                {
                                                                                    remove_idx =
                                                                                        Some(i);
                                                                                }
                                                                            },
                                                                        );
                                                                    });
                                                                });
                                                        }
                                                        if let Some(i) = remove_idx {
                                                            self.settings.indexed_roots.remove(i);
                                                            changed = true;
                                                        }

                                                        ui.add_space(4.0);
                                                        let hint = if cfg!(target_os = "windows") {
                                                            "D:\\ ..."
                                                        } else if cfg!(target_os = "macos") {
                                                            "/Volumes/SSD ..."
                                                        } else {
                                                            "/mnt/data ..."
                                                        };
                                                        let mut submit_add = false;
                                                        ui.horizontal(|ui| {
                                                            let add_w = 88.0;
                                                            let edit_w = (ui.available_width()
                                                                - add_w
                                                                - 8.0)
                                                                .max(120.0);
                                                            let resp = ui.add_sized(
                                                                Vec2::new(edit_w, 26.0),
                                                                TextEdit::singleline(
                                                                    &mut self.new_root_input,
                                                                )
                                                                .hint_text(hint),
                                                            );
                                                            if resp.lost_focus()
                                                                && ui.input(|i| {
                                                                    i.key_pressed(Key::Enter)
                                                                })
                                                            {
                                                                submit_add = true;
                                                            }
                                                            if ui
                                                                .add_sized(
                                                                    Vec2::new(add_w, 26.0),
                                                                    egui::Button::new(i18n::tr(
                                                                        ui_lang,
                                                                        "common-add",
                                                                    )),
                                                                )
                                                                .clicked()
                                                            {
                                                                submit_add = true;
                                                            }
                                                        });
                                                        if submit_add {
                                                            let raw = self.new_root_input.trim();
                                                            if !raw.is_empty() {
                                                                let root_path = expand_tilde(raw);
                                                                if !root_path.exists() {
                                                                    self.set_notice(
                                                                        format!(
                                                                            "{}: {}",
                                                                            i18n::tr(
                                                                                ui_lang,
                                                                                "nav-path-not-found"
                                                                            ),
                                                                            root_path.display()
                                                                        ),
                                                                        true,
                                                                    );
                                                                } else if self
                                                                    .settings
                                                                    .indexed_roots
                                                                    .contains(&root_path)
                                                                {
                                                                    self.set_notice(
                                                                        i18n::tr(
                                                                            ui_lang,
                                                                            "notice-root-exists",
                                                                        ),
                                                                        false,
                                                                    );
                                                                } else {
                                                                    self.settings
                                                                        .indexed_roots
                                                                        .push(root_path);
                                                                    self.new_root_input.clear();
                                                                    changed = true;
                                                                }
                                                            }
                                                        }
                                                    });

                                                    settings_card(ui, p, None, |ui| {
                                                        ui.horizontal(|ui| {
                                                            if ui
                                                                .button(i18n::tr(
                                                                    ui_lang,
                                                                    "settings-rebuild-index",
                                                                ))
                                                                .clicked()
                                                            {
                                                                self.watcher_warn_shown = false;
                                                                self.index_mgr.trigger_rescan(
                                                                    self.settings
                                                                        .indexed_roots
                                                                        .clone(),
                                                                );
                                                            }
                                                            if self
                                                                .index_mgr
                                                                .is_scanning
                                                                .load(Ordering::Relaxed)
                                                            {
                                                                ui.label(
                                                                    RichText::new(i18n::tr(
                                                                        ui_lang,
                                                                        "search-searching",
                                                                    ))
                                                                    .size(12.0)
                                                                    .color(p.accent),
                                                                );
                                                            }
                                                        });

                                                        if let Ok(guard) = self
                                                            .index_mgr
                                                            .watcher_warning
                                                            .try_read()
                                                            && let Some(ref warn) = *guard
                                                        {
                                                            ui.add_space(6.0);
                                                            ui.label(
                                                                RichText::new(warn)
                                                                    .size(11.5)
                                                                    .color(p.danger),
                                                            );
                                                        }
                                                    });
                                                }
                                                SettingsTab::System => {
                                                    ui.label(
                                                        RichText::new(i18n::tr(
                                                            ui_lang,
                                                            "settings-system",
                                                        ))
                                                        .size(16.0)
                                                        .strong()
                                                        .color(p.text_primary),
                                                    );

                                                    settings_card(ui, p, None, |ui| {
                                                        ui.label(
                                                            RichText::new(i18n::tr(
                                                                ui_lang,
                                                                "settings-default-fm-title",
                                                            ))
                                                            .size(12.5)
                                                            .strong()
                                                            .color(p.text_primary),
                                                        );

                                                        #[cfg(target_os = "linux")]
                                                        {
                                                            ui.label(
                                                                RichText::new(i18n::tr(
                                                                    ui_lang,
                                                                    "settings-default-fm-hint",
                                                                ))
                                                                .size(12.0)
                                                                .color(p.text_secondary),
                                                            );

                                                            let (status_key, status_color) = match &self.default_fm {
                                                                DefaultFileManager::IsDefault => (
                                                                    "settings-default-fm-is-default",
                                                                    Color32::from_rgb(46, 160, 67),
                                                                ),
                                                                DefaultFileManager::Other(_) => (
                                                                    "settings-default-fm-not-default",
                                                                    p.text_secondary,
                                                                ),
                                                            };
                                                            ui.horizontal(|ui| {
                                                                let (dot_r, _) =
                                                                    ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
                                                                ui.painter().circle_filled(dot_r.center(), 4.5, status_color);
                                                                ui.label(
                                                                    RichText::new(i18n::tr(ui_lang, status_key))
                                                                        .size(13.5)
                                                                        .color(status_color)
                                                                        .strong(),
                                                                );
                                                            });

                                                            ui.add_space(4.0);
                                                            if ui
                                                                .button(i18n::tr(ui_lang, "settings-default-fm-set"))
                                                                .clicked()
                                                            {
                                                                match crate::system::set_default_file_manager() {
                                                                    Ok(()) => {
                                                                        self.default_fm = detect_default_file_manager();
                                                                        self.set_notice(
                                                                            i18n::tr(ui_lang, "settings-default-fm-done"),
                                                                            false,
                                                                        );
                                                                    }
                                                                    Err(err) => {
                                                                        self.set_notice(
                                                                            format!(
                                                                                "{}: {err}",
                                                                                i18n::tr(ui_lang, "settings-default-fm-failed")
                                                                            ),
                                                                            true,
                                                                        );
                                                                    }
                                                                }
                                                            }
                                                        }

                                                        #[cfg(not(target_os = "linux"))]
                                                        {
                                                            ui.label(
                                                                RichText::new(i18n::tr(
                                                                    ui_lang,
                                                                    "settings-default-fm-unsupported",
                                                                ))
                                                                .size(12.0)
                                                                .color(p.text_secondary),
                                                            );
                                                        }
                                                    });
                                                }
                                                #[cfg(target_os = "macos")]
                                                SettingsTab::Permissions => {
                                                    ui.label(
                                                        RichText::new(i18n::tr(
                                                            ui_lang,
                                                            "settings-macos-permissions",
                                                        ))
                                                        .size(16.0)
                                                        .strong()
                                                        .color(p.text_primary),
                                                    );

                                                    settings_card(ui, p, None, |ui| {
                                                        let (status_key, status_color) =
                                                            match self.full_disk_access {
                                                                FullDiskAccessState::Granted => (
                                                                    "settings-fda-granted",
                                                                    Color32::from_rgb(46, 160, 67),
                                                                ),
                                                                FullDiskAccessState::Denied => (
                                                                    "settings-fda-denied",
                                                                    p.drive_bar_warn,
                                                                ),
                                                                FullDiskAccessState::Unknown => (
                                                                    "settings-fda-unknown",
                                                                    p.text_secondary,
                                                                ),
                                                            };

                                                        ui.horizontal(|ui| {
                                                            let (dot_r, _) =
                                                                ui.allocate_exact_size(
                                                                    Vec2::splat(10.0),
                                                                    Sense::hover(),
                                                                );
                                                            ui.painter().circle_filled(
                                                                dot_r.center(),
                                                                4.5,
                                                                status_color,
                                                            );
                                                            ui.label(
                                                                RichText::new(i18n::tr(
                                                                    ui_lang,
                                                                    status_key,
                                                                ))
                                                                .size(13.5)
                                                                .color(status_color)
                                                                .strong(),
                                                            );
                                                        });

                                                        ui.label(
                                                            RichText::new(i18n::tr(
                                                                ui_lang,
                                                                "settings-fda-hint",
                                                            ))
                                                            .size(12.0)
                                                            .color(p.text_secondary),
                                                        );

                                                        ui.add_space(4.0);
                                                        ui.horizontal_wrapped(|ui| {
                                                            ui.spacing_mut().item_spacing.x = 8.0;
                                                            let emphasize = matches!(
                                                                self.full_disk_access,
                                                                FullDiskAccessState::Denied
                                                            );
                                                            let open_btn = if emphasize {
                                                                egui::Button::new(
                                                                    RichText::new(i18n::tr(
                                                                        ui_lang,
                                                                        "settings-fda-open",
                                                                    ))
                                                                    .strong()
                                                                    .color(p.text_primary),
                                                                )
                                                                .fill(p.selected_bg)
                                                                .stroke(Stroke::new(1.5, p.accent))
                                                            } else {
                                                                egui::Button::new(i18n::tr(
                                                                    ui_lang,
                                                                    "settings-fda-open",
                                                                ))
                                                            };
                                                            if ui.add(open_btn).clicked()
                                                                && let Err(err) =
                                                                    open_macos_full_disk_access_settings()
                                                            {
                                                                self.set_notice(err, true);
                                                            }
                                                            if ui
                                                                .button(i18n::tr(
                                                                    ui_lang,
                                                                    "settings-fda-recheck",
                                                                ))
                                                                .clicked()
                                                            {
                                                                self.full_disk_access =
                                                                    detect_macos_full_disk_access();
                                                            }
                                                        });
                                                    });
                                                }
                                                SettingsTab::Updates => {
                                                    ui.label(
                                                        RichText::new(i18n::tr(
                                                            ui_lang,
                                                            "settings-updates",
                                                        ))
                                                        .size(16.0)
                                                        .strong()
                                                        .color(p.text_primary),
                                                    );

                                                    settings_card(ui, p, None, |ui| {
                                                        ui.label(
                                                            RichText::new(format!(
                                                                "{} v{CURRENT_VERSION}",
                                                                i18n::tr(
                                                                    ui_lang,
                                                                    "settings-current-version"
                                                                )
                                                            ))
                                                            .size(13.0)
                                                            .strong()
                                                            .color(p.text_primary),
                                                        );

                                                        ui.add_space(4.0);
                                                        ui.horizontal_wrapped(|ui| {
                                                            ui.spacing_mut().item_spacing.x = 8.0;
                                                            let busy = matches!(
                                                                self.update_status,
                                                                UpdateStatus::Checking
                                                                    | UpdateStatus::Downloading { .. }
                                                            );
                                                            if ui
                                                                .add_enabled(
                                                                    !busy,
                                                                    egui::Button::new(i18n::tr(
                                                                        ui_lang,
                                                                        "settings-check-now",
                                                                    )),
                                                                )
                                                                .clicked()
                                                            {
                                                                self.updater.check_now(
                                                                    self.settings.auto_update
                                                                        == AutoUpdateMode::Auto,
                                                                    self.settings
                                                                        .include_dev_updates,
                                                                );
                                                            }

                                                            match self.update_status.clone() {
                                                                UpdateStatus::Idle => {}
                                                                UpdateStatus::Checking => {
                                                                    ui.label(
                                                                        RichText::new(i18n::tr(
                                                                            ui_lang,
                                                                            "settings-checking",
                                                                        ))
                                                                        .size(12.0)
                                                                        .color(p.text_secondary),
                                                                    );
                                                                }
                                                                UpdateStatus::Downloading {
                                                                    version,
                                                                } => {
                                                                    ui.label(
                                                                        RichText::new(format!(
                                                                            "{} v{version}...",
                                                                            i18n::tr(
                                                                                ui_lang,
                                                                                "settings-downloading"
                                                                            )
                                                                        ))
                                                                        .size(12.0)
                                                                        .color(p.accent),
                                                                    );
                                                                }
                                                                UpdateStatus::Available {
                                                                    version,
                                                                    ..
                                                                } => {
                                                                    ui.label(
                                                                        RichText::new(format!(
                                                                            "{} v{version}",
                                                                            i18n::tr(
                                                                                ui_lang,
                                                                                "settings-available"
                                                                            )
                                                                        ))
                                                                        .size(12.0)
                                                                        .color(p.accent),
                                                                    );
                                                                    if ui
                                                                        .button(i18n::tr(
                                                                            ui_lang,
                                                                            "settings-download",
                                                                        ))
                                                                        .clicked()
                                                                    {
                                                                        self.updater
                                                                            .download_available();
                                                                    }
                                                                }
                                                                UpdateStatus::ReadyToInstall {
                                                                    version,
                                                                } => {
                                                                    ui.label(
                                                                        RichText::new(format!(
                                                                            "v{version} {}",
                                                                            i18n::tr(
                                                                                ui_lang,
                                                                                "settings-ready-to-install"
                                                                            )
                                                                        ))
                                                                        .size(12.0)
                                                                        .color(p.accent),
                                                                    );
                                                                    if ui
                                                                        .button(i18n::tr(
                                                                            ui_lang,
                                                                            "settings-restart-update",
                                                                        ))
                                                                        .clicked()
                                                                    {
                                                                        self.trigger_update_restart(
                                                                            ctx,
                                                                        );
                                                                    }
                                                                }
                                                                UpdateStatus::UpToDate { .. } => {
                                                                    ui.label(
                                                                        RichText::new(i18n::tr(
                                                                            ui_lang,
                                                                            "settings-up-to-date",
                                                                        ))
                                                                        .size(12.0)
                                                                        .color(Color32::from_rgb(
                                                                            46, 160, 67,
                                                                        )),
                                                                    );
                                                                }
                                                                UpdateStatus::Error(err) => {
                                                                    ui.label(
                                                                        RichText::new(err)
                                                                            .size(12.0)
                                                                            .color(p.danger),
                                                                    );
                                                                }
                                                            }
                                                        });
                                                    });

                                                    settings_card(
                                                        ui,
                                                        p,
                                                        Some(i18n::tr(ui_lang, "settings-mode")),
                                                        |ui| {
                                                            ui.vertical(|ui| {
                                                                ui.spacing_mut().item_spacing.y =
                                                                    6.0;
                                                                for (mode, k) in [
                                                                    (
                                                                        AutoUpdateMode::Auto,
                                                                        "settings-update-auto",
                                                                    ),
                                                                    (
                                                                        AutoUpdateMode::NotifyOnly,
                                                                        "settings-update-notify",
                                                                    ),
                                                                    (
                                                                        AutoUpdateMode::Disabled,
                                                                        "settings-update-off",
                                                                    ),
                                                                ] {
                                                                    if settings_segment_btn(
                                                                        ui,
                                                                        p,
                                                                        self.settings.auto_update
                                                                            == mode,
                                                                        i18n::tr(ui_lang, k),
                                                                    )
                                                                    .clicked()
                                                                    {
                                                                        self.settings.auto_update =
                                                                            mode;
                                                                        changed = true;
                                                                        if mode
                                                                            == AutoUpdateMode::Auto
                                                                            && matches!(
                                                                                self.update_status,
                                                                                UpdateStatus::Available { .. }
                                                                            )
                                                                        {
                                                                            self.updater
                                                                                .download_available();
                                                                        }
                                                                    }
                                                                }
                                                            });
                                                        },
                                                    );

                                                    settings_card(ui, p, None, |ui| {
                                                        if settings_toggle_row(
                                                            ui,
                                                            p,
                                                            i18n::tr(
                                                                ui_lang,
                                                                "settings-update-dev-channel",
                                                            ),
                                                            &mut self.settings.include_dev_updates,
                                                        ) {
                                                            changed = true;
                                                            self.updater.check_now(
                                                                self.settings.auto_update
                                                                    == AutoUpdateMode::Auto,
                                                                self.settings.include_dev_updates,
                                                            );
                                                        }

                                                        let warn_bg = if self
                                                            .settings
                                                            .include_dev_updates
                                                        {
                                                            Color32::from_rgba_unmultiplied(
                                                                p.drive_bar_warn.r(),
                                                                p.drive_bar_warn.g(),
                                                                p.drive_bar_warn.b(),
                                                                28,
                                                            )
                                                        } else {
                                                            p.window_bg
                                                        };
                                                        let warn_stroke = if self
                                                            .settings
                                                            .include_dev_updates
                                                        {
                                                            Stroke::new(1.0, p.drive_bar_warn)
                                                        } else {
                                                            Stroke::new(1.0, p.border)
                                                        };
                                                        egui::Frame::new()
                                                            .fill(warn_bg)
                                                            .corner_radius(CornerRadius::same(5))
                                                            .stroke(warn_stroke)
                                                            .inner_margin(egui::Margin::symmetric(
                                                                10, 7,
                                                            ))
                                                            .show(ui, |ui| {
                                                                ui.set_width(ui.available_width());
                                                                ui.label(
                                                                    RichText::new(i18n::tr(
                                                                        ui_lang,
                                                                        "settings-update-dev-warning",
                                                                    ))
                                                                    .size(11.5)
                                                                    .color(p.drive_bar_warn),
                                                                );
                                                            });
                                                    });
                                                }
                                            }
                                        });
                                },
                            );
                        });

                        ui.add_space(4.0);
                        ui.separator();
                        ui.horizontal(|ui| {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui
                                    .add_sized(
                                        Vec2::new(96.0, 26.0),
                                        egui::Button::new(i18n::tr(ui_lang, "common-close")),
                                    )
                                    .clicked()
                                {
                                    close_requested = true;
                                }
                            });
                        });

                        if changed {
                            self.save_settings();
                        }
                    });
                if !open || close_requested {
                    next_modal = Some(ModalState::None);
                }
            }
        }

        if let Some(m) = next_modal {
            self.modal = m;
        }
    }
}

impl VektorApp {
    /// `archive::zip_is_encrypted` with a stat-keyed memo: the central
    /// directory is re-parsed when the file's mtime or size changes, and
    /// errors are never memoized — a transient read failure must not
    /// permanently disable the password gate.
    fn zip_encrypted_cached(&mut self, path: &Path) -> bool {
        let Ok(meta) = std::fs::metadata(path) else {
            return false;
        };
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        let len = meta.len();
        if let Some(&(m, l, enc)) = self.zip_encrypted_cache.get(path)
            && m == mtime
            && l == len
        {
            return enc;
        }
        let Ok(enc) = archive::zip_is_encrypted(path) else {
            return false;
        };
        self.zip_encrypted_cache.insert(path.to_path_buf(), (mtime, len, enc));
        enc
    }

    /// Navigates into an archive, asking for the password first when the ZIP
    /// is encrypted and not yet unlocked during this session.
    fn navigate_to_archive_or_unlock(&mut self, archive: PathBuf) {
        if self.archive_passwords.contains_key(&archive) {
            // Re-verify before trusting the cache: the file at this path may
            // have been replaced since it was unlocked, and a stale password
            // must not slip past the gate.
            let stale = self
                .archive_passwords
                .get(&archive)
                .map(|pw| archive::verify_zip_password(&archive, pw).is_err())
                .unwrap_or(false);
            if !stale {
                self.navigate_to(Location::Archive {
                    archive,
                    inner: String::new(),
                });
                return;
            }
            self.archive_passwords.remove(&archive);
        }
        if self.zip_encrypted_cached(&archive) {
            self.open_modal(ModalState::Password {
                action: PasswordAction::Open { archive },
                input: String::new(),
            });
        } else {
            self.navigate_to(Location::Archive {
                archive,
                inner: String::new(),
            });
        }
    }

    /// Stages a single archive entry into `temp_dir` (decrypting encrypted
    /// ZIP entries with `password` when needed). Free of any `self` state so
    /// the preview path can run it on a worker thread.
    fn stage_entry_worker(
        temp_dir: &Path,
        arc: &Path,
        inner: &str,
        password: Option<String>,
    ) -> Result<PathBuf, String> {
        let clean = archive::sanitize_rel_path(inner)
            .ok_or_else(|| String::from("Invalid archive entry path"))?;
        let _ = crate::settings::ensure_private_dir(temp_dir);
        // Hash the archive path together with the entry path: the same inner
        // name in two different archives must not share one staged file
        // (cross-archive mix-ups and write races).
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in arc.to_string_lossy().as_bytes() {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        for b in clean.as_bytes() {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        let fname = clean.rsplit('/').next().unwrap_or("entry");
        let staged = temp_dir.join(format!("{h:016x}_{fname}"));
        if archive::zip_is_encrypted(arc).unwrap_or(false) {
            let pw = password
                .ok_or_else(|| String::from("Archive is password-protected; unlock it first"))?;
            archive::extract_single_to_path_encrypted(arc, &clean, &staged, &pw)?;
        } else {
            archive::extract_single_to_path(arc, &clean, &staged)?;
        }
        Ok(staged)
    }

    fn open_archive_entry(&mut self, arc: &Path, inner: &str) {
        // Async like preview: quick-opening a tar entry must not freeze the
        // UI while the archive is walked.
        self.spawn_stage_worker(arc, inner, StagePurpose::Open);
    }

    fn preview_archive_entry(&mut self, arc: &Path, inner: &str) {
        self.spawn_stage_worker(arc, inner, StagePurpose::Preview);
    }

    /// Stages an archive entry on a worker thread and delivers the result
    /// from `poll_background_work`. Staging a tar/tar.gz entry walks the
    /// archive from byte 0, which would freeze the UI for seconds on big
    /// archives. Each new request supersedes the previous one via the
    /// generation stamp.
    fn spawn_stage_worker(&mut self, arc: &Path, inner: &str, purpose: StagePurpose) {
        let arc = arc.to_path_buf();
        let inner = inner.to_string();
        let temp_dir = self.archive_temp_dir.clone();
        let password = self.archive_passwords.get(&arc).cloned();
        self.stage_generation += 1;
        let generation = self.stage_generation;
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let result = Self::stage_entry_worker(&temp_dir, &arc, &inner, password);
            let _ = tx.send(result);
        });
        self.pending_stage = Some((generation, purpose, rx));
    }

    fn is_dragging_files(&self, ctx: &Context) -> bool {
        self.internal_drag.as_ref().is_some_and(|d| d.active)
            || ctx.input(|i| !i.raw.hovered_files.is_empty())
    }

    fn drag_contains_path(&self, dir: &Path) -> bool {
        self.internal_drag.as_ref().is_some_and(|d| {
            d.paths
                .iter()
                .any(|src| dir == src.as_path() || dir.starts_with(src))
        })
    }

    fn cached_open_with_apps(&mut self, path: &Path) -> Vec<AppChoice> {
        if let Some((ref cached_path, ref apps)) = self.open_with_cache
            && cached_path == path
        {
            return apps.clone();
        }
        let apps = dnd::list_open_with_apps(path);
        self.open_with_cache = Some((path.to_path_buf(), apps.clone()));
        apps
    }

    fn handle_pending_open_with_picker(&mut self, frame: &eframe::Frame) {
        let Some(target) = self.pending_open_with_picker.take() else {
            return;
        };
        match dnd::open_with_os_picker(Some(frame), &target) {
            Ok(true) => {}
            Ok(false) => {
                self.open_modal(ModalState::OpenWith {
                    target,
                    cmd: String::new(),
                });
            }
            Err(e) => self.set_notice(e, true),
        }
    }

    fn execute_item_context_action(
        &mut self,
        ctx: &Context,
        side: Option<ActivePane>,
        action: ItemContextAction,
    ) {
        match action {
            ItemContextAction::Open { path, is_dir } => {
                if let Some(s) = side {
                    self.tabs[self.active_tab].active_pane = s;
                }
                let in_arc_archive = side.and_then(|s| {
                    match &self.tabs[self.active_tab].pane(s).location {
                        Location::Archive { archive, .. } => Some(archive.clone()),
                        _ => None,
                    }
                });
                if let Some(arc) = in_arc_archive {
                    let inner = path.to_string_lossy().to_string();
                    if is_dir {
                        self.navigate_to(Location::Archive {
                            archive: arc,
                            inner,
                        });
                    } else {
                        self.open_archive_entry(&arc, &inner);
                    }
                } else if is_dir {
                    self.navigate_to(Location::Folder(path));
                } else if archive::is_browsable_archive(&path) {
                    self.navigate_to_archive_or_unlock(path);
                } else if let Err(e) = fs_ops::open_with_system(&path) {
                    self.set_notice(e, true);
                }
            }
            ItemContextAction::OpenSystem(path) => {
                if let Err(e) = fs_ops::open_with_system(&path) {
                    self.set_notice(e, true);
                }
            }
            ItemContextAction::OpenWithApp { path, target } => {
                if let Err(e) = dnd::open_with_app(&path, &target) {
                    self.set_notice(e, true);
                }
            }
            ItemContextAction::OpenWithPicker(path) => {
                self.pending_open_with_picker = Some(path);
            }
            ItemContextAction::OpenNewTab(dir) => {
                self.open_new_tab(Location::Folder(dir));
            }
            ItemContextAction::RevealInFolder { parent, item } => {
                self.navigate_and_select(parent, item);
            }
            ItemContextAction::TogglePin(dir) => {
                self.toggle_pin(&dir);
            }
            ItemContextAction::SetFolderColor { path, rgb } => {
                let selected = self.selected_paths_for_target(side, &path);
                let dirs: Vec<PathBuf> = selected
                    .into_iter()
                    .filter(|target| target == &path || target.is_dir())
                    .collect();
                self.settings.set_folder_colors(&dirs, rgb);
                self.save_settings();
            }
            ItemContextAction::AddToShelf(path) => {
                let paths = self.selected_paths_for_target(side, &path);
                self.add_paths_to_shelf(&paths);
            }
            ItemContextAction::CopyOrCut { op, path } => {
                let paths = self.selected_paths_for_target(side, &path);
                let count = paths.len();
                if dnd::set_clipboard_files(&paths) {
                    self.clipboard_os_snapshot = paths.clone();
                    self.os_clipboard_has_files = true;
                    // A fresh Vektor copy/cut replaces whatever a previous
                    // cut-paste consumed.
                    self.os_clipboard_consumed.clear();
                } else {
                    self.clipboard_os_snapshot.clear();
                }
                self.clipboard = Some(FileClipboard { op, paths });
                let clip_key = match op {
                    ClipboardOp::Copy => "notice-clipboard-copied",
                    ClipboardOp::Cut => "notice-clipboard-cut",
                };
                let msg = self.tf(clip_key, &[("count", Arg::Int(count as u64))]);
                self.set_notice(msg, false);
            }
            ItemContextAction::CompressZip(path) => {
                let paths = self.selected_paths_for_target(side, &path);
                if let Some(dest_zip) = archive::default_zip_target(&paths) {
                    self.job_mgr.spawn_compress(paths, dest_zip, None);
                }
            }
            ItemContextAction::CompressZipEncrypted(path) => {
                let paths = self.selected_paths_for_target(side, &path);
                if let Some(dest_zip) = archive::default_zip_target(&paths) {
                    self.open_modal(ModalState::Password {
                        action: PasswordAction::Compress {
                            sources: paths,
                            dest: dest_zip,
                        },
                        input: String::new(),
                    });
                }
            }
            ItemContextAction::ExtractArchive { archive, to_subdir } => {
                let dest_dir = if to_subdir {
                    archive::default_extract_subdir(&archive)
                } else {
                    archive
                        .parent()
                        .map(Path::to_path_buf)
                        .unwrap_or_else(|| archive::default_extract_subdir(&archive))
                };
                if archive::zip_is_encrypted(&archive).unwrap_or(false) {
                    if let Some(pw) = self.archive_passwords.get(&archive).cloned() {
                        self.job_mgr.spawn_extract(archive, dest_dir, Some(pw));
                    } else {
                        self.open_modal(ModalState::Password {
                            action: PasswordAction::Extract {
                                archive,
                                dest: dest_dir,
                            },
                            input: String::new(),
                        });
                    }
                } else {
                    self.job_mgr.spawn_extract(archive, dest_dir, None);
                }
            }
            ItemContextAction::ExtractArchiveEntry { archive, inner } => {
                let Some(clean_inner) = archive::sanitize_rel_path(&inner) else {
                    self.set_notice("Invalid archive entry path", true);
                    return;
                };
                let dest_dir = archive
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| self.archive_temp_dir.clone());
                let file_name = clean_inner
                    .rsplit('/')
                    .next()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("extracted");
                let mut target = dest_dir.join(file_name);
                if std::fs::symlink_metadata(&target).is_ok() {
                    target = fs_ops::unique_target_path(&dest_dir, file_name);
                }
                let extract_res = if archive::zip_is_encrypted(&archive).unwrap_or(false) {
                    match self.archive_passwords.get(&archive) {
                        Some(pw) => archive::extract_single_to_path_encrypted(
                            &archive,
                            &clean_inner,
                            &target,
                            pw,
                        ),
                        None => Err(String::from(
                            "Archive is password-protected; unlock it first",
                        )),
                    }
                } else {
                    archive::extract_single_to_path(&archive, &clean_inner, &target)
                };
                match extract_res {
                    Ok(()) => {
                        self.refresh_all_folder_tabs();
                        let arc_name = target.file_name().unwrap_or_default().to_string_lossy();
                        let msg = self.tf("notice-extracted", &[("name", Arg::Str(&arc_name))]);
                        self.set_notice(msg, false);
                    }
                    Err(e) => self.set_notice(e, true),
                }
            }
            ItemContextAction::BatchRename(path) => {
                let paths = self.selected_paths_for_target(side, &path);
                if paths.len() > 1 {
                    self.open_modal(ModalState::BatchRename {
                        targets: paths,
                        opts: BatchRenameOptions::default(),
                    });
                }
            }
            ItemContextAction::Duplicate(path) => {
                let paths = self.selected_paths_for_target(side, &path);
                let mut by_parent: Vec<(PathBuf, Vec<PathBuf>)> = Vec::new();
                for p in paths {
                    let Some(parent) = p.parent().map(Path::to_path_buf) else {
                        continue;
                    };
                    if let Some((_, list)) = by_parent.iter_mut().find(|(dir, _)| *dir == parent) {
                        list.push(p);
                    } else {
                        by_parent.push((parent, vec![p]));
                    }
                }
                for (parent, group) in by_parent {
                    self.job_mgr.spawn_paste(
                        FileClipboard {
                            op: ClipboardOp::Copy,
                            paths: group,
                        },
                        parent,
                    );
                }
            }
            ItemContextAction::CopyPaths(path) => {
                let paths = self.selected_paths_for_target(side, &path);
                let joined = paths
                    .iter()
                    .map(|p| p.to_string_lossy().to_string())
                    .collect::<Vec<_>>()
                    .join("\n");
                let count = paths.len();
                ctx.copy_text(joined);
                let msg = if count > 1 {
                    self.tf("notice-copied-paths", &[("count", Arg::Int(count as u64))])
                } else {
                    String::from(self.tr("notice-path-copied"))
                };
                self.set_notice(msg, false);
            }
            ItemContextAction::Rename { target, name } => {
                self.open_modal(ModalState::Rename {
                    target,
                    new_name: name,
                });
            }
            ItemContextAction::OpenTerminal(path) => {
                if let Err(e) = fs_ops::open_in_terminal(&path) {
                    self.set_notice(e, true);
                }
            }
            ItemContextAction::Delete { path, permanent } => {
                let paths = self.selected_paths_for_target(side, &path);
                self.open_modal(ModalState::ConfirmDelete { paths, permanent });
            }
            ItemContextAction::Properties(path) => {
                self.request_properties(path);
            }
        }
    }

    fn selected_paths_for_target(&mut self, side: Option<ActivePane>, clicked: &Path) -> Vec<PathBuf> {
        let tab = &mut self.tabs[self.active_tab];
        if let Some(s) = side {
            tab.active_pane = s;
            let pane = tab.pane_mut(s);
            if pane.selected.contains(clicked) && !pane.selected.is_empty() {
                let ordered: Vec<PathBuf> = pane
                    .items
                    .iter()
                    .filter(|it| pane.selected.contains(&it.path))
                    .map(|it| it.path.clone())
                    .collect();
                if !ordered.is_empty() {
                    return ordered;
                }
                return pane.selected.iter().cloned().collect();
            }
            pane.selected.clear();
            pane.selected.insert(clicked.to_path_buf());
            pane.selection_anchor = Some(clicked.to_path_buf());
            return vec![clicked.to_path_buf()];
        }

        if tab.search_multi.contains(clicked) && !tab.search_multi.is_empty() {
            if let Some(ref resp) = tab.search_response {
                let ordered: Vec<PathBuf> = resp
                    .hits
                    .iter()
                    .filter(|h| tab.search_multi.contains(&h.full_path))
                    .map(|h| h.full_path.clone())
                    .collect();
                if !ordered.is_empty() {
                    return ordered;
                }
            }
            return tab.search_multi.iter().cloned().collect();
        }
        tab.search_selected = Some(clicked.to_path_buf());
        tab.search_multi.clear();
        tab.search_multi.insert(clicked.to_path_buf());
        tab.search_anchor = Some(clicked.to_path_buf());
        vec![clicked.to_path_buf()]
    }

    fn update_marquee_selection(
        &mut self,
        ctx: &Context,
        p: &Palette,
        pane_side: Option<ActivePane>,
        clip_rect: egui::Rect,
        rendered_rects: &[(PathBuf, egui::Rect)],
    ) {
        let (primary_down, cur_pos) = ctx.input(|i| {
            (
                i.pointer.primary_down(),
                i.pointer.interact_pos().or_else(|| i.pointer.latest_pos()),
            )
        });

        if !primary_down {
            if self
                .marquee_candidate
                .as_ref()
                .is_some_and(|c| c.pane == pane_side)
            {
                self.marquee_candidate = None;
            }
            if self.marquee.as_ref().is_some_and(|m| m.pane == pane_side) {
                self.marquee = None;
            }
            return;
        }

        if let Some(cand) = self.marquee_candidate.clone()
            && cand.pane == pane_side
            && let Some(cur) = cur_pos
            && cur.distance(cand.origin) >= 5.0
        {
            self.marquee_candidate = None;
            self.marquee = Some(MarqueeDrag {
                pane: cand.pane,
                origin: cand.origin,
                current: cur,
                clip_rect: cand.clip_rect,
                additive: cand.additive,
                baseline: cand.baseline,
            });
        }

        let Some(ref mut mq) = self.marquee else {
            return;
        };
        if mq.pane != pane_side {
            return;
        }
        if let Some(cur) = cur_pos {
            mq.current = cur;
        }
        mq.clip_rect = clip_rect;

        let sel_rect = egui::Rect::from_two_pos(mq.origin, mq.current).intersect(clip_rect);
        let fill = Color32::from_rgba_unmultiplied(p.accent.r(), p.accent.g(), p.accent.b(), 42);
        let overlay = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::from(ctx.viewport_id()).with("marquee_overlay"),
        ));
        overlay
            .with_clip_rect(clip_rect)
            .rect_filled(sel_rect, CornerRadius::same(2), fill);
        overlay.with_clip_rect(clip_rect).rect_stroke(
            sel_rect,
            CornerRadius::same(2),
            Stroke::new(1.5, p.accent),
            egui::StrokeKind::Inside,
        );

        let additive = mq.additive;
        let baseline = mq.baseline.clone();

        if let Some(side) = pane_side {
            self.tabs[self.active_tab].active_pane = side;
            let pane = self.tabs[self.active_tab].pane_mut(side);
            pane.selected = if additive { baseline } else { HashSet::new() };
            let mut first_hit: Option<PathBuf> = None;
            for (path, rect) in rendered_rects {
                if rect.intersects(sel_rect) {
                    if first_hit.is_none() {
                        first_hit = Some(path.clone());
                    }
                    pane.selected.insert(path.clone());
                }
            }
            if pane.selection_anchor.is_none() {
                pane.selection_anchor = first_hit;
            }
        } else {
            let tab = &mut self.tabs[self.active_tab];
            tab.search_multi = if additive { baseline } else { HashSet::new() };
            let mut first_hit: Option<PathBuf> = None;
            for (path, rect) in rendered_rects {
                if rect.intersects(sel_rect) {
                    if first_hit.is_none() {
                        first_hit = Some(path.clone());
                    }
                    tab.search_multi.insert(path.clone());
                }
            }
            if let Some(fh) = first_hit {
                if tab.search_selected.is_none() || !tab.search_multi.contains(tab.search_selected.as_ref().unwrap_or(&fh)) {
                    tab.search_selected = Some(fh.clone());
                }
                if tab.search_anchor.is_none() {
                    tab.search_anchor = Some(fh);
                }
            } else if !additive {
                tab.search_selected = None;
            }
        }
    }

    fn process_drag_and_drop(&mut self, ctx: &Context, frame: &eframe::Frame, p: &Palette) {
        let ui_lang = self.ui_lang();
        let (dropped, hovered_os, primary_down, modifiers, hover_pos, latest_pos) = ctx.input(|i| {
            (
                i.raw.dropped_files.clone(),
                !i.raw.hovered_files.is_empty(),
                i.pointer.primary_down(),
                i.modifiers,
                i.pointer.hover_pos(),
                i.pointer.latest_pos(),
            )
        });
        let cursor = hover_pos.or(latest_pos);

        if !dropped.is_empty() {
            let paths: Vec<PathBuf> = dropped
                .into_iter()
                .map(|df| df.path().to_path_buf())
                .filter(|p| !p.as_os_str().is_empty())
                .collect();
            if !paths.is_empty()
                && cursor.is_some_and(|pos| self.shelf_drop_rect.is_some_and(|r| r.contains(pos)))
            {
                self.add_paths_to_shelf(&paths);
                self.internal_drag = None;
                return;
            }
            let dest = self
                .drop_hover_dir
                .clone()
                .or_else(|| cursor.and_then(|pos| self.pane_dir_at(pos)))
                .or_else(|| self.active_folder_path());
            if !paths.is_empty()
                && let Some(dest_dir) = dest
            {
                let op = if modifiers.shift {
                    ClipboardOp::Cut
                } else {
                    ClipboardOp::Copy
                };
                self.job_mgr
                    .spawn_paste(FileClipboard { op, paths }, dest_dir);
            }
            self.internal_drag = None;
            return;
        }

        if hovered_os {
            if cursor.is_some_and(|pos| self.shelf_drop_rect.is_some_and(|r| r.contains(pos))) {
                self.paint_drag_badge(ctx, p, cursor, i18n::tr(ui_lang, "shelf-title"));
                let _ = self.internal_drag.take();
                return;
            }
            let target_dir = self
                .drop_hover_dir
                .clone()
                .or_else(|| cursor.and_then(|pos| self.pane_dir_at(pos)))
                .or_else(|| self.active_folder_path());
            if self.drop_hover_dir.is_none()
                && let Some(pos) = cursor
                && let Some((_, pane_rect, _)) = self.pane_zone_at(pos)
            {
                let overlay = ctx.layer_painter(egui::LayerId::new(
                    egui::Order::Foreground,
                    egui::Id::from(ctx.viewport_id()).with("os_drop_overlay"),
                ));
                overlay.rect_stroke(
                    pane_rect.shrink(3.0),
                    CornerRadius::same(6),
                    Stroke::new(2.0, p.accent),
                    egui::StrokeKind::Inside,
                );
            }
            if let Some(dest) = target_dir {
                let folder_name = localized_folder_name_lang(&dest, ui_lang);
                let verb = if modifiers.shift {
                    i18n::tr(ui_lang, "drag-move-to")
                } else {
                    i18n::tr(ui_lang, "drag-copy-into")
                };
                self.paint_drag_badge(ctx, p, cursor, &format!("{verb}: {folder_name}"));
            }
        }

        let Some(mut drag) = self.internal_drag.take() else {
            return;
        };

        if !primary_down {
            if drag.active {
                if !drag.from_shelf
                    && cursor.is_some_and(|pos| self.shelf_drop_rect.is_some_and(|r| r.contains(pos)))
                {
                    self.add_paths_to_shelf(&drag.paths);
                    return;
                }
                let target_zone = cursor.and_then(|pos| self.pane_zone_at(pos));
                    let same_origin_bg = self.drop_hover_dir.is_none()
                        && target_zone.as_ref().is_some_and(|(tp, _, pd)| {
                            drag.origin_pane == Some(*tp)
                                && drag.origin_dir.as_deref() == Some(pd.as_path())
                        });
                    if !same_origin_bg
                        && let Some(dest) = self
                            .drop_hover_dir
                            .clone()
                            .or_else(|| target_zone.map(|(_, _, d)| d))
                    {
                    let copy_mod = if cfg!(target_os = "macos") {
                        modifiers.alt
                    } else {
                        modifiers.ctrl
                    };
                    let op = if copy_mod {
                        ClipboardOp::Copy
                    } else {
                        ClipboardOp::Cut
                    };
                    let via_pane_bg = self.drop_hover_dir.is_none();
                    let valid_paths: Vec<PathBuf> = drag
                        .paths
                        .into_iter()
                        .filter(|src| {
                            if src == &dest || dest.starts_with(src) {
                                return false;
                            }
                            if via_pane_bg && drag.origin_dir.as_deref() == Some(dest.as_path()) {
                                return false;
                            }
                            if op == ClipboardOp::Cut && src.parent() == Some(dest.as_path()) {
                                return false;
                            }
                            true
                        })
                        .collect();
                    if !valid_paths.is_empty() {
                        self.job_mgr.spawn_paste(
                            FileClipboard {
                                op,
                                paths: valid_paths.clone(),
                            },
                            dest,
                        );
                        if drag.from_shelf && op == ClipboardOp::Cut {
                            // NOTE: spawn_paste is asynchronous. Removing moved items from
                            // the shelf before the move completes could lose data if the
                            // move fails. Items that no longer exist on disk are pruned by
                            // the retain() call at the top of do_move_here/do_copy_here
                            // instead, so the shelf stays consistent without risking data loss.
                        }
                    }
                } else if !dnd::supports_external_drag_out()
                    && hover_pos.is_none()
                {
                    self.set_notice(
                        self.tr("notice-drag-unsupported"),
                        false,
                    );
                }
            }
            return;
        }

        if !drag.active
            && let Some(cur) = cursor
            && cur.distance(drag.start_pos) >= 6.0
        {
            drag.active = true;
        }

        if drag.active {
            let outside_window = hover_pos.is_none()
                || latest_pos.is_some_and(|lp| !ctx.content_rect().shrink(2.0).contains(lp));
            if outside_window && !drag.paths.is_empty() && dnd::start_external_file_drag(Some(frame), &drag.paths) {
                return;
            }

            let over_shelf = !drag.from_shelf
                && cursor.is_some_and(|pos| self.shelf_drop_rect.is_some_and(|r| r.contains(pos)));

            if !over_shelf
                && self.drop_hover_dir.is_none()
                && let Some(pos) = cursor
                && let Some((target_pane, pane_rect, pane_dir)) = self.pane_zone_at(pos)
                && !(drag.origin_pane == Some(target_pane)
                    && drag.origin_dir.as_deref() == Some(pane_dir.as_path()))
            {
                let overlay = ctx.layer_painter(egui::LayerId::new(
                    egui::Order::Foreground,
                    egui::Id::from(ctx.viewport_id()).with("internal_drop_overlay"),
                ));
                overlay.rect_stroke(
                    pane_rect.shrink(3.0),
                    CornerRadius::same(6),
                    Stroke::new(2.0, p.accent),
                    egui::StrokeKind::Inside,
                );
            }

            let count = drag.paths.len();
            let copy_mod = if cfg!(target_os = "macos") {
                modifiers.alt
            } else {
                modifiers.ctrl
            };
            let target_dir = if over_shelf {
                None
            } else {
                self.drop_hover_dir.clone().or_else(|| {
                    cursor.and_then(|pos| {
                        self.pane_zone_at(pos)
                            .filter(|(tp, _, pd)| {
                                !(drag.origin_pane == Some(*tp)
                                    && drag.origin_dir.as_deref() == Some(pd.as_path()))
                            })
                            .map(|(_, _, pd)| pd)
                    })
                })
            };
            let mut label = if count == 1 {
                drag.paths[0]
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| drag.paths[0].to_string_lossy().to_string())
            } else {
                i18n::tf(ui_lang, "drag-items", &[("count", Arg::Int(count as u64))])
            };
            if over_shelf {
                label = format!("{label} -> {}", i18n::tr(ui_lang, "shelf-title"));
            } else if let Some(ref td) = target_dir {
                let verb = if copy_mod {
                    i18n::tr(ui_lang, "drag-copy-to")
                } else {
                    i18n::tr(ui_lang, "drag-move-to")
                };
                label = format!("{label} -> {verb}: {}", localized_folder_name_lang(td, ui_lang));
            }
            self.paint_drag_badge(ctx, p, cursor, &label);
            ctx.request_repaint();
        }

        self.internal_drag = Some(drag);
    }

    fn pane_zone_at(&self, pos: egui::Pos2) -> Option<(ActivePane, egui::Rect, PathBuf)> {
        self.pane_drop_zones
            .iter()
            .flatten()
            .find(|(_, rect, _)| rect.contains(pos))
            .cloned()
    }

    fn pane_dir_at(&self, pos: egui::Pos2) -> Option<PathBuf> {
        self.pane_zone_at(pos).map(|(_, _, dir)| dir)
    }

    fn paint_drag_badge(
        &self,
        ctx: &Context,
        p: &Palette,
        cursor: Option<egui::Pos2>,
        text: &str,
    ) {
        let Some(pos) = cursor else {
            return;
        };
        let overlay = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Tooltip,
            egui::Id::from(ctx.viewport_id()).with("dnd_drag_badge"),
        ));
        let galley = overlay.layout_no_wrap(
            truncate_text(text, 48),
            egui::FontId::proportional(12.0),
            p.text_primary,
        );
        let box_pos = egui::Pos2::new(pos.x + 14.0, pos.y + 14.0);
        let bg_rect = egui::Rect::from_min_size(
            box_pos,
            Vec2::new(galley.size().x + 16.0, galley.size().y + 10.0),
        );
        overlay.rect_filled(bg_rect, CornerRadius::same(6), p.sidebar_bg);
        overlay.rect_stroke(
            bg_rect,
            CornerRadius::same(6),
            Stroke::new(1.5, p.accent),
            egui::StrokeKind::Inside,
        );
        overlay.galley(box_pos + Vec2::new(8.0, 5.0), galley, p.text_primary);
    }
}

#[cfg(target_os = "windows")]
fn paths_eq_ignore_case(a: &Path, b: &Path) -> bool {
    let mut ca = a.components();
    let mut cb = b.components();
    loop {
        match (ca.next(), cb.next()) {
            (Some(pa), Some(pb)) => {
                if !pa
                    .as_os_str()
                    .to_string_lossy()
                    .eq_ignore_ascii_case(&pb.as_os_str().to_string_lossy())
                {
                    return false;
                }
            }
            (None, None) => return true,
            _ => return false,
        }
    }
}

fn pane_matches_dirty(dir: &Path, dirty_set: &HashSet<PathBuf>, overflow: bool) -> bool {
    if overflow || dirty_set.contains(dir) {
        return true;
    }
    let clean_dir = fs_ops::strip_windows_verbatim(dir);
    if dirty_set.contains(&clean_dir) {
        return true;
    }
    let canon = std::fs::canonicalize(dir)
        .ok()
        .map(|c| fs_ops::strip_windows_verbatim(&c));
    if let Some(ref c) = canon
        && dirty_set.contains(c)
    {
        return true;
    }
    #[cfg(target_os = "windows")]
    {
        if dirty_set.iter().any(|d| {
            let clean_d = fs_ops::strip_windows_verbatim(d);
            paths_eq_ignore_case(&clean_d, &clean_dir)
                || canon
                    .as_ref()
                    .is_some_and(|c| paths_eq_ignore_case(&clean_d, c))
        }) {
            return true;
        }
    }
    false
}

fn dir_items_match(a: &[FileItem], b: &[FileItem]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b.iter()).all(|(x, y)| {
            x.path == y.path
                && x.is_dir == y.is_dir
                && x.is_hidden == y.is_hidden
                && x.size == y.size
                && x.modified_secs == y.modified_secs
                && x.kind_label == y.kind_label
        })
}

fn is_mount_container_dir(path: &Path) -> bool {
    #[cfg(target_os = "macos")]
    {
        path == Path::new("/Volumes")
            || path == Path::new("/System/Volumes")
            || path == Path::new("/System/Volumes/Data/Volumes")
    }
    #[cfg(target_os = "linux")]
    {
        if path == Path::new("/media")
            || path == Path::new("/run/media")
            || path == Path::new("/mnt")
        {
            return true;
        }
        path.parent()
            .is_some_and(|parent| parent == Path::new("/media") || parent == Path::new("/run/media"))
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = path;
        false
    }
}

fn external_volume_root(path: &Path) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        for base in ["/Volumes", "/System/Volumes/Data/Volumes"] {
            if let Ok(rel) = path.strip_prefix(base)
                && let Some(std::path::Component::Normal(vol)) = rel.components().next()
            {
                return Some(Path::new(base).join(vol));
            }
        }
    }
    #[cfg(target_os = "linux")]
    {
        if let Ok(rel) = path.strip_prefix("/run/media") {
            let mut comps = rel.components();
            if let (
                Some(std::path::Component::Normal(user)),
                Some(std::path::Component::Normal(vol)),
            ) = (comps.next(), comps.next())
            {
                return Some(Path::new("/run/media").join(user).join(vol));
            }
        }
        if let Ok(rel) = path.strip_prefix("/media")
            && let Some(std::path::Component::Normal(first)) = rel.components().next()
        {
            return Some(Path::new("/media").join(first));
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = path;
    }
    None
}

fn is_location_unavailable(loc: &Location) -> bool {
    match loc {
        Location::Home => false,
        Location::Folder(p) => !p.exists(),
        Location::Archive { archive, .. } => !archive.exists(),
    }
}

fn resolve_unavailable_fallback(loc: &Location) -> Location {
    let start = match loc {
        Location::Home => return Location::Home,
        Location::Folder(p) => p.as_path(),
        Location::Archive { archive, .. } => archive.as_path(),
    };
    if let Some(vol_root) = external_volume_root(start)
        && !vol_root.exists()
    {
        return Location::Home;
    }
    let mut cur = start.parent();
    while let Some(dir) = cur {
        if dir.is_dir() && !is_mount_container_dir(dir) {
            return Location::Folder(dir.to_path_buf());
        }
        cur = dir.parent();
    }
    Location::Home
}

fn poll_pane_read(pane: &mut PaneState) -> (bool, bool, bool) {
    let Some(ref pr) = pane.pending_read else {
        return (false, false, false);
    };
    if !pr.done.load(Ordering::Acquire) {
        return (true, false, false);
    }
    let silent = pr.silent;
    let mut changed = false;
    let mut became_unavailable = false;
    let still_same_dir = match &pane.location {
        Location::Folder(cur) => *cur == pr.path,
        Location::Archive { archive, inner } => archive_virtual_key(archive, inner) == pr.path,
        Location::Home => false,
    };
    if still_same_dir
        && let Ok(mut guard) = pr.result.lock()
        && let Some(res) = guard.take()
    {
        match res {
            Ok(items) => {
                if !silent || !dir_items_match(&pane.items, &items) || pane.last_dir_error.is_some()
                {
                    pane.selected
                        .retain(|sel| items.iter().any(|it| &it.path == sel));
                    if pane
                        .selection_anchor
                        .as_ref()
                        .is_some_and(|a| !items.iter().any(|it| &it.path == a))
                    {
                        pane.selection_anchor = None;
                    }
                    pane.folder_sizes
                        .retain(|dir_p, _| items.iter().any(|it| it.is_dir && &it.path == dir_p));
                    pane.items = items;
                    pane.last_dir_error = None;
                    changed = true;
                }
            }
            Err(e) => {
                let unavailable = is_location_unavailable(&pane.location);
                if !silent || unavailable {
                    pane.selected.clear();
                    pane.selection_anchor = None;
                    pane.items.clear();
                    if unavailable {
                        pane.last_dir_error = None;
                        became_unavailable = true;
                    } else {
                        pane.last_dir_error = Some(e);
                    }
                    changed = true;
                }
            }
        }
    }
    pane.pending_read = None;
    pane.is_loading = false;
    (false, changed, became_unavailable)
}

fn silent_reload_pane_dir(pane: &mut PaneState, settings: &AppSettings) {
    if pane.is_loading || pane.pending_read.is_some() {
        return;
    }
    let Location::Folder(ref path) = pane.location else {
        return;
    };
    pane.pending_read = Some(jobs::spawn_read_directory_silent(
        path,
        settings.show_hidden,
        settings.sort_by,
        settings.sort_asc,
        settings.folders_first,
    ));
}

fn reload_pane_dir(pane: &mut PaneState, settings: &AppSettings) {
    match &pane.location {
        Location::Home => {
            pane.items.clear();
            pane.last_dir_error = None;
            pane.pending_read = None;
            pane.is_loading = false;
        }
        Location::Folder(path) => {
            if pane
                .pending_read
                .as_ref()
                .is_some_and(|p| p.path != *path)
            {
                pane.items.clear();
            }
            pane.last_dir_error = None;
            pane.is_loading = true;
            pane.pending_read = Some(jobs::spawn_read_directory(
                path,
                settings.show_hidden,
                settings.sort_by,
                settings.sort_asc,
                settings.folders_first,
            ));
        }
        Location::Archive { archive, inner } => {
            let vkey = archive_virtual_key(archive, inner);
            if pane
                .pending_read
                .as_ref()
                .is_some_and(|p| p.path != vkey)
            {
                pane.items.clear();
            }
            pane.last_dir_error = None;
            pane.is_loading = true;

            let done = Arc::new(AtomicBool::new(false));
            let result = Arc::new(Mutex::new(None));
            let arc_c = archive.clone();
            let inner_c = inner.clone();
            let sort_by = settings.sort_by;
            let sort_asc = settings.sort_asc;
            let folders_first = settings.folders_first;
            let done_c = Arc::clone(&done);
            let res_c = Arc::clone(&result);
            std::thread::spawn(move || {
                // Catch panics so `done` is always set: an uncaught panic in the
                // archive parser would leave the pane stuck on "Loading..." and
                // keep the UI in a 60fps repaint loop (same guard as folder reads).
                let mapped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    archive::list_archive_dir(
                        &arc_c, &inner_c, sort_by, sort_asc, folders_first,
                    )
                    .map(|list| {
                        list.into_iter()
                            .map(|it| FileItem {
                                name: it.name,
                                path: PathBuf::from(&it.inner_path),
                                is_dir: it.is_dir,
                                is_hidden: false,
                                is_symlink: false,
                                size: it.size,
                                modified_secs: it.modified_secs,
                                kind_label: it.kind_label,
                                extension: it.extension,
                            })
                            .collect()
                    })
                }))
                .unwrap_or_else(|_| Err(String::from("Failed to read the archive")));
                if let Ok(mut g) = res_c.lock() {
                    *g = Some(mapped);
                }
                done_c.store(true, Ordering::Release);
            });
            pane.pending_read = Some(PendingDirRead {
                path: vkey,
                silent: false,
                done,
                result,
            });
        }
    }
}

fn icon_button(
    ui: &mut egui::Ui,
    p: &Palette,
    enabled: bool,
    tooltip: &str,
    draw_fn: impl FnOnce(&egui::Painter, egui::Rect, Color32),
) -> bool {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(24.0), sense);
    if enabled && resp.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(4), p.card_hover);
    }
    let col = if enabled {
        p.text_primary
    } else {
        Color32::from_rgba_unmultiplied(
            p.text_secondary.r(),
            p.text_secondary.g(),
            p.text_secondary.b(),
            100,
        )
    };
    draw_fn(ui.painter(), rect.shrink(3.0), col);
    let clicked = enabled && resp.clicked();
    resp.on_hover_text(tooltip);
    clicked
}

fn format_count(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (idx, ch) in s.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            out.push(' ');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

fn sidebar_row(
    ui: &mut egui::Ui,
    p: &Palette,
    active: bool,
    drop_highlight: bool,
    label: &str,
    draw_icon: impl FnOnce(&egui::Painter, egui::Rect),
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 24.0), Sense::click());
    if active || resp.hovered() || drop_highlight {
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(4),
            if active || drop_highlight { p.selected_bg } else { p.card_hover },
        );
    }
    if drop_highlight {
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(4),
            Stroke::new(1.5, p.accent),
            egui::StrokeKind::Inside,
        );
    }
    let icon_rect = egui::Rect::from_min_size(rect.min + Vec2::new(6.0, 4.0), Vec2::splat(16.0));
    draw_icon(ui.painter(), icon_rect);
    ui.painter().text(
        rect.min + Vec2::new(28.0, 12.0),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(13.0),
        p.text_primary,
    );
    resp
}

fn expand_tilde(raw: &str) -> PathBuf {
    if raw == "~"
        && let Some(home) = dirs::home_dir()
    {
        return home;
    }
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix(r"~\"))
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    PathBuf::from(raw)
}

fn truncate_text(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars || max_chars < 4 {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max_chars - 3).collect();
    out.push_str("...");
    out
}

#[allow(non_snake_case)]
#[inline]
fn Pos2_add(p: egui::Pos2, v: Vec2) -> egui::Pos2 {
    p + v
}

fn render_sort_header(
    ui: &mut egui::Ui,
    p: &Palette,
    width: f32,
    label: &str,
    active: bool,
    ascending: bool,
) -> bool {
    let w = width.max(44.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 20.0), Sense::click());
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(3), p.card_hover);
    }
    let text_col = if active || resp.hovered() {
        p.text_primary
    } else {
        p.text_secondary
    };
    let galley = ui.painter().layout_no_wrap(
        label.to_string(),
        egui::FontId::proportional(12.0),
        text_col,
    );
    let text_w = galley.size().x;
    let text_pos = egui::Pos2::new(rect.left() + 4.0, rect.center().y - galley.size().y * 0.5);
    ui.painter().galley(text_pos, galley, text_col);
    if active {
        let arrow_x = (rect.left() + 4.0 + text_w + 8.0).min(rect.right() - 6.0);
        icons::draw_sort_arrow(
            ui.painter(),
            egui::Pos2::new(arrow_x, rect.center().y),
            ascending,
            p.accent,
        );
    }
    resp.clicked()
}

fn list_scroll_area(
    ui: &egui::Ui,
    id_salt: &str,
    sel_row_idx: Option<usize>,
    row_h: f32,
) -> ScrollArea {
    let mut sa = ScrollArea::vertical().id_salt(id_salt);
    if let Some(row_idx) = sel_row_idx {
        let scroll_id = ui.make_persistent_id(id_salt);
        if let Some(state) = egui::scroll_area::State::load(ui.ctx(), scroll_id) {
            let cur_y = state.clamped_offset().y;
            let view_h = ui.available_height();
            let row_top = row_idx as f32 * row_h;
            let row_bot = row_top + row_h;
            if row_top < cur_y {
                sa = sa.vertical_scroll_offset(row_top);
            } else if view_h > 0.0 && row_bot > cur_y + view_h {
                sa = sa.vertical_scroll_offset((row_bot - view_h).max(0.0));
            }
        }
    }
    sa
}

enum BreadcrumbClick {
    Navigate(Location),
    Current,
}

#[allow(clippy::too_many_arguments)]
fn render_breadcrumbs_tail(
    ui: &mut egui::Ui,
    p: &Palette,
    ui_lang: Language,
    is_active: bool,
    loc: &Location,
    max_tail_crumbs: usize,
    max_label_chars: usize,
    drag_paths: Option<&[PathBuf]>,
    hover_ptr: Option<egui::Pos2>,
    drop_hover_dir: &mut Option<PathBuf>,
) -> Option<BreadcrumbClick> {
    let mut clicked: Option<BreadcrumbClick> = None;
    let text_col = if is_active {
        p.text_primary
    } else {
        p.text_secondary
    };
    match loc {
        Location::Home => {
            if ui
                .add(
                    egui::Button::new(
                        RichText::new(i18n::tr(ui_lang, "common-home"))
                            .size(12.0)
                            .color(text_col),
                    )
                    .frame(false),
                )
                .clicked()
            {
                clicked = Some(BreadcrumbClick::Current);
            }
        }
        Location::Folder(path) => {
            let mut accum = PathBuf::new();
            let comps: Vec<_> = path.components().collect();
            let mut crumbs: Vec<(String, PathBuf)> = Vec::new();
            for (idx, comp) in comps.iter().enumerate() {
                accum.push(comp.as_os_str());
                if matches!(comp, std::path::Component::Prefix(_))
                    && comps
                        .get(idx + 1)
                        .is_some_and(|c| matches!(c, std::path::Component::RootDir))
                {
                    continue;
                }
                let label = match comp {
                    std::path::Component::RootDir => {
                        let s = accum.to_string_lossy().to_string();
                        if s.is_empty() { String::from("/") } else { s }
                    }
                    _ => comp.as_os_str().to_string_lossy().to_string(),
                };
                crumbs.push((label, accum.clone()));
            }

            let start_idx = crumbs.len().saturating_sub(max_tail_crumbs);
            if start_idx > 0 {
                if ui
                    .add(
                        egui::Button::new(RichText::new("...").size(11.5).color(p.text_secondary))
                            .frame(false),
                    )
                    .on_hover_text(path.to_string_lossy().to_string())
                    .clicked()
                    && let Some((_, target)) = crumbs.get(start_idx - 1)
                {
                    clicked = Some(BreadcrumbClick::Navigate(Location::Folder(target.clone())));
                }
                ui.label(RichText::new(">").size(10.5).color(p.text_secondary));
            }

            let tail = &crumbs[start_idx..];
            for (offset, (label, target)) in tail.iter().enumerate() {
                if offset > 0 {
                    ui.label(RichText::new(">").size(10.5).color(p.text_secondary));
                }
                let is_last = offset + 1 == tail.len();
                let mut rt = RichText::new(truncate_text(label, max_label_chars))
                    .size(12.0)
                    .color(if is_last { text_col } else { p.text_secondary });
                if is_last && is_active {
                    rt = rt.strong();
                }
                let btn = ui.add(egui::Button::new(rt).frame(false));
                if let Some(dp) = drag_paths
                    && !dp.iter().any(|src| src == target || target.starts_with(src))
                    && hover_ptr.is_some_and(|hp| btn.rect.expand(2.0).contains(hp))
                {
                    ui.painter().rect_stroke(
                        btn.rect.expand(2.0),
                        CornerRadius::same(4),
                        Stroke::new(1.5, p.accent),
                        egui::StrokeKind::Inside,
                    );
                    *drop_hover_dir = Some(target.clone());
                }
                if btn.clicked() {
                    clicked = Some(if is_last {
                        BreadcrumbClick::Current
                    } else {
                        BreadcrumbClick::Navigate(Location::Folder(target.clone()))
                    });
                }
            }
        }
        Location::Archive { archive, inner } => {
            if let Some(parent) = archive.parent() {
                let parent_lbl = localized_folder_name_lang(parent, ui_lang);
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new(truncate_text(&parent_lbl, max_label_chars))
                                .size(12.0)
                                .color(p.text_secondary),
                        )
                        .frame(false),
                    )
                    .clicked()
                {
                    clicked = Some(BreadcrumbClick::Navigate(Location::Folder(
                        parent.to_path_buf(),
                    )));
                }
                ui.label(RichText::new(">").size(10.5).color(p.text_secondary));
            }
            let arc_name = archive
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| archive.to_string_lossy().to_string());
            let mut arc_rt = RichText::new(truncate_text(&arc_name, max_label_chars))
                .size(12.0)
                .color(if inner.is_empty() { text_col } else { p.text_secondary });
            if inner.is_empty() && is_active {
                arc_rt = arc_rt.strong();
            }
            if ui.add(egui::Button::new(arc_rt).frame(false)).clicked() {
                clicked = Some(if inner.is_empty() {
                    BreadcrumbClick::Current
                } else {
                    BreadcrumbClick::Navigate(Location::Archive {
                        archive: archive.clone(),
                        inner: String::new(),
                    })
                });
            }
            if !inner.is_empty() {
                let mut accum = String::new();
                let segs: Vec<&str> = inner.split('/').filter(|s| !s.is_empty()).collect();
                for (i, seg) in segs.iter().enumerate() {
                    ui.label(RichText::new(">").size(10.5).color(p.text_secondary));
                    if !accum.is_empty() {
                        accum.push('/');
                    }
                    accum.push_str(seg);
                    let is_last = i + 1 == segs.len();
                    let mut seg_rt = RichText::new(truncate_text(seg, max_label_chars))
                        .size(12.0)
                        .color(if is_last { text_col } else { p.text_secondary });
                    if is_last && is_active {
                        seg_rt = seg_rt.strong();
                    }
                    let target_inner = accum.clone();
                    if ui.add(egui::Button::new(seg_rt).frame(false)).clicked() {
                        clicked = Some(if is_last {
                            BreadcrumbClick::Current
                        } else {
                            BreadcrumbClick::Navigate(Location::Archive {
                                archive: archive.clone(),
                                inner: target_inner,
                            })
                        });
                    }
                }
            }
        }
    }
    clicked
}

fn render_preview_meta_card(
    ui: &mut egui::Ui,
    p: &Palette,
    ui_lang: Language,
    meta: &PreviewMeta,
    extra: &[(&str, String)],
    open_path_req: &mut Option<PathBuf>,
    copy_path_req: &mut Option<PathBuf>,
) {
    egui::Frame::new()
        .fill(p.card_bg)
        .corner_radius(CornerRadius::same(6))
        .stroke(Stroke::new(1.0, p.border))
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_min_width((ui.available_width() - 8.0).max(120.0));
            egui::Grid::new("preview_meta_grid")
                .num_columns(2)
                .spacing(Vec2::new(10.0, 4.0))
                .show(ui, |ui| {
                    for (k, v) in extra {
                        ui.label(RichText::new(*k).size(11.5).color(p.text_secondary));
                        ui.label(RichText::new(v).size(11.5).color(p.text_primary));
                        ui.end_row();
                    }
                    ui.label(
                        RichText::new(i18n::tr(ui_lang, "preview-kind"))
                            .size(11.5)
                            .color(p.text_secondary),
                    );
                    ui.label(RichText::new(&meta.kind_label).size(11.5).color(p.text_primary));
                    ui.end_row();

                    ui.label(
                        RichText::new(i18n::tr(ui_lang, "sort-size"))
                            .size(11.5)
                            .color(p.text_secondary),
                    );
                    ui.label(
                        RichText::new(format_bytes_lang(meta.size_bytes, ui_lang))
                            .size(11.5)
                            .color(p.text_primary),
                    );
                    ui.end_row();

                    ui.label(
                        RichText::new(i18n::tr(ui_lang, "sort-modified"))
                            .size(11.5)
                            .color(p.text_secondary),
                    );
                    ui.label(
                        RichText::new(format_timestamp(meta.modified_secs))
                            .size(11.5)
                            .color(p.text_primary),
                    );
                    ui.end_row();
                });

            ui.add_space(6.0);
            ui.label(
                RichText::new(i18n::tr(ui_lang, "preview-path"))
                    .size(11.0)
                    .color(p.text_secondary),
            );
            ui.add(
                egui::Label::new(
                    RichText::new(meta.path.to_string_lossy().as_ref())
                        .monospace()
                        .size(10.5)
                        .color(p.text_secondary),
                )
                .wrap(),
            );
            ui.add_space(6.0);
            render_preview_actions(ui, ui_lang, &meta.path, open_path_req, copy_path_req);
        });
}

fn render_preview_find_bar(
    ui: &mut egui::Ui,
    p: &Palette,
    ui_lang: Language,
    total_matches: usize,
    find_query: &mut String,
    find_match_idx: &mut usize,
    find_scroll_request: &mut bool,
) -> Option<usize> {
    if total_matches > 0 && *find_match_idx >= total_matches {
        *find_match_idx = total_matches - 1;
    } else if total_matches == 0 {
        *find_match_idx = 0;
    }

    ui.horizontal(|ui| {
        let input_w = (ui.available_width() - 124.0).max(90.0);
        let hint = i18n::tr(ui_lang, "preview-find-hint");
        let resp = ui.add(
            egui::TextEdit::singleline(find_query)
                .desired_width(input_w)
                .hint_text(hint),
        );
        if resp.changed() {
            *find_match_idx = 0;
            *find_scroll_request = !find_query.trim().is_empty();
        }
        if resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            if total_matches > 0 {
                let shift = ui.input(|i| i.modifiers.shift);
                *find_match_idx = if shift {
                    (*find_match_idx + total_matches - 1) % total_matches
                } else {
                    (*find_match_idx + 1) % total_matches
                };
                *find_scroll_request = true;
            }
            resp.request_focus();
        }

        let has_query = !find_query.trim().is_empty();
        let count_lbl = if !has_query {
            String::new()
        } else if total_matches > 0 {
            format!("{}/{}", *find_match_idx + 1, total_matches)
        } else {
            String::from("0")
        };
        if !count_lbl.is_empty() {
            ui.label(RichText::new(count_lbl).size(10.5).color(p.text_secondary));
        }

        if ui
            .add_enabled(total_matches > 0, egui::Button::new("<").small())
            .clicked()
        {
            *find_match_idx = (*find_match_idx + total_matches - 1) % total_matches;
            *find_scroll_request = true;
        }
        if ui
            .add_enabled(total_matches > 0, egui::Button::new(">").small())
            .clicked()
        {
            *find_match_idx = (*find_match_idx + 1) % total_matches;
            *find_scroll_request = true;
        }
        if !find_query.is_empty() && ui.add(egui::Button::new("x").small()).clicked() {
            find_query.clear();
            *find_match_idx = 0;
            *find_scroll_request = false;
        }
    });

    if !find_query.trim().is_empty() && total_matches > 0 {
        Some((*find_match_idx).min(total_matches - 1))
    } else {
        None
    }
}

fn scroll_to_label_fraction(ui: &mut egui::Ui, label_rect: egui::Rect, frac: f32) {
    let target_y = label_rect.top() + label_rect.height() * frac.clamp(0.0, 1.0);
    let target_rect = egui::Rect::from_center_size(
        egui::pos2(label_rect.left() + 20.0, target_y),
        Vec2::new(20.0, 24.0),
    );
    ui.scroll_to_rect(target_rect, Some(egui::Align::Center));
}

fn render_preview_path_footer(
    ui: &mut egui::Ui,
    p: &Palette,
    ui_lang: Language,
    path: &Path,
    open_path_req: &mut Option<PathBuf>,
    copy_path_req: &mut Option<PathBuf>,
) {
    ui.separator();
    ui.add(
        egui::Label::new(
            RichText::new(path.to_string_lossy().as_ref())
                .monospace()
                .size(10.5)
                .color(p.text_secondary),
        )
        .truncate(),
    )
    .on_hover_text(path.to_string_lossy().as_ref());
    ui.add_space(4.0);
    render_preview_actions(ui, ui_lang, path, open_path_req, copy_path_req);
}

fn render_preview_actions(
    ui: &mut egui::Ui,
    ui_lang: Language,
    path: &Path,
    open_path_req: &mut Option<PathBuf>,
    copy_path_req: &mut Option<PathBuf>,
) {
    ui.horizontal(|ui| {
        if ui.button(i18n::tr(ui_lang, "common-open")).clicked() {
            *open_path_req = Some(path.to_path_buf());
        }
        if ui
            .button(i18n::tr(ui_lang, "ctx-copy-path"))
            .clicked()
        {
            *copy_path_req = Some(path.to_path_buf());
        }
    });
}

enum MediaUiAction {
    TogglePlay,
    Seek(f64),
    SetVolume(f32),
    ToggleMute,
}

#[allow(clippy::too_many_arguments)]
fn render_media_preview_card(
    ui: &mut egui::Ui,
    p: &Palette,
    ui_lang: Language,
    is_video: bool,
    kind_label: &str,
    ctrl: &media::MediaController,
    video_tex: Option<&egui::TextureHandle>,
    actions: &mut Vec<MediaUiAction>,
) {
    let st = &ctrl.status;
    let max_img_w = (ui.available_width() - 10.0).max(120.0);

    if is_video {
        let stage_h = 185.0;
        let stage_rect = egui::Frame::new()
            .fill(Color32::from_rgb(14, 16, 20))
            .corner_radius(CornerRadius::same(6))
            .stroke(Stroke::new(1.0, p.border))
            .show(ui, |ui| {
                if let Some(tex) = video_tex {
                    let max_sz = Vec2::new(max_img_w, 220.0);
                    ui.vertical_centered(|ui| {
                        let resp = ui.add(
                            egui::Image::from_texture(tex)
                                .max_size(max_sz)
                                .sense(Sense::click())
                                .corner_radius(CornerRadius::same(4)),
                        );
                        if resp.clicked() {
                            actions.push(MediaUiAction::TogglePlay);
                        }
                    });
                } else {
                    let (rect, resp) = ui.allocate_exact_size(
                        Vec2::new((ui.available_width() - 2.0).max(120.0), stage_h),
                        Sense::click(),
                    );
                    let icon_rect =
                        egui::Rect::from_center_size(rect.center(), Vec2::splat(38.0));
                    if st.playing {
                        icons::draw_pause_icon(ui.painter(), icon_rect, p.accent);
                    } else {
                        icons::draw_play_icon(ui.painter(), icon_rect, p.accent);
                    }
                    if resp.clicked() {
                        actions.push(MediaUiAction::TogglePlay);
                    }
                }
            });
        let _ = stage_rect;
    } else {
        egui::Frame::new()
            .fill(p.card_bg)
            .corner_radius(CornerRadius::same(6))
            .stroke(Stroke::new(1.0, p.border))
            .inner_margin(egui::Margin::symmetric(12, 12))
            .show(ui, |ui| {
                // Inside Frame::show, available_width() already excludes inner_margin + stroke.
                // Subtracting 2px keeps min_width strictly inside the panel so SidePanel never auto-grows.
                ui.set_min_width((ui.available_width() - 2.0).max(120.0));
                ui.horizontal(|ui| {
                    let (bars_rect, _) =
                        ui.allocate_exact_size(Vec2::new(64.0, 36.0), Sense::hover());
                    let bar_col = Color32::from_rgb(232, 114, 58);
                    let t = ui.ctx().input(|i| i.time) as f32;
                    let base_heights = [0.42f32, 0.85, 0.58, 0.95, 0.50, 0.72, 0.38];
                    for (idx, &bh) in base_heights.iter().enumerate() {
                        let anim = if st.playing {
                            0.55 + 0.45 * ((t * 5.2 + idx as f32 * 0.9).sin() * 0.5 + 0.5)
                        } else {
                            bh
                        };
                        let bw = 5.0;
                        let x = bars_rect.left() + idx as f32 * 9.0;
                        let h = (bars_rect.height() * anim).max(4.0);
                        let r = egui::Rect::from_min_max(
                            egui::Pos2::new(x, bars_rect.bottom() - h),
                            egui::Pos2::new(x + bw, bars_rect.bottom()),
                        );
                        ui.painter().rect_filled(r, CornerRadius::same(2), bar_col);
                    }
                    ui.add_space(10.0);
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new(kind_label)
                                .size(12.5)
                                .strong()
                                .color(p.text_primary),
                        );
                        let state_lbl = if st.playing {
                            i18n::tr(ui_lang, "preview-playing")
                        } else {
                            i18n::tr(ui_lang, "preview-paused")
                        };
                        ui.label(
                            RichText::new(state_lbl)
                                .size(11.0)
                                .color(if st.playing { p.accent } else { p.text_secondary }),
                        );
                    });
                });
            });
    }

    ui.add_space(8.0);
    egui::Frame::new()
        .fill(p.card_bg)
        .corner_radius(CornerRadius::same(6))
        .stroke(Stroke::new(1.0, p.border))
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_min_width((ui.available_width() - 6.0).max(120.0));

            if let Some(ref note) = st.backend_note {
                ui.label(RichText::new(note).size(11.0).color(p.text_secondary));
                ui.add_space(4.0);
            }

            // Playback + Timeline Seek row
            ui.horizontal(|ui| {
                let (play_rect, play_resp) =
                    ui.allocate_exact_size(Vec2::new(32.0, 26.0), Sense::click());
                ui.painter().rect_filled(
                    play_rect,
                    CornerRadius::same(5),
                    if st.playing || play_resp.hovered() {
                        p.selected_bg
                    } else {
                        p.toolbar_bg
                    },
                );
                ui.painter().rect_stroke(
                    play_rect,
                    CornerRadius::same(5),
                    Stroke::new(1.0, if st.playing { p.accent } else { p.border }),
                    egui::StrokeKind::Inside,
                );
                let icon_rect = play_rect.shrink(6.0);
                if st.playing {
                    icons::draw_pause_icon(ui.painter(), icon_rect, p.accent);
                } else {
                    icons::draw_play_icon(ui.painter(), icon_rect, p.text_primary);
                }
                if play_resp
                    .on_hover_text(if st.playing {
                        i18n::tr(ui_lang, "preview-pause")
                    } else {
                        i18n::tr(ui_lang, "preview-play")
                    })
                    .clicked()
                {
                    actions.push(MediaUiAction::TogglePlay);
                }

                if ui
                    .button(i18n::tr(ui_lang, "preview-back10"))
                    .on_hover_text(i18n::tr(ui_lang, "preview-back10-tip"))
                    .clicked()
                {
                    actions.push(MediaUiAction::Seek((st.position_secs - 10.0).max(0.0)));
                }
                if ui
                    .button(i18n::tr(ui_lang, "preview-fwd10"))
                    .on_hover_text(i18n::tr(ui_lang, "preview-fwd10-tip"))
                    .clicked()
                {
                    let next = if st.duration_secs > 0.0 {
                        (st.position_secs + 10.0).min(st.duration_secs)
                    } else {
                        st.position_secs + 10.0
                    };
                    actions.push(MediaUiAction::Seek(next));
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let time_txt = format!(
                        "{} / {}",
                        media::format_duration(st.position_secs),
                        media::format_duration(st.duration_secs)
                    );
                    ui.label(
                        RichText::new(time_txt)
                            .monospace()
                            .size(11.0)
                            .color(p.text_secondary),
                    );
                });
            });

            ui.add_space(4.0);
            let max_dur = st.duration_secs.max(0.1);
            let mut scrub = st.position_secs.clamp(0.0, max_dur);
            let slider_w = (ui.available_width() - 4.0).max(80.0);
            ui.spacing_mut().slider_width = slider_w;
            if ui
                .add_enabled(
                    st.duration_secs > 0.0,
                    egui::Slider::new(&mut scrub, 0.0..=max_dur).show_value(false),
                )
                .changed()
            {
                actions.push(MediaUiAction::Seek(scrub));
            }

            ui.add_space(6.0);
            // Mute + Volume slider row
            ui.horizontal(|ui| {
                let (mute_rect, mute_resp) =
                    ui.allocate_exact_size(Vec2::new(24.0, 22.0), Sense::click());
                if mute_resp.hovered() {
                    ui.painter()
                        .rect_filled(mute_rect, CornerRadius::same(4), p.card_hover);
                }
                let icon_col = if ctrl.muted() {
                    p.text_secondary
                } else {
                    p.text_primary
                };
                icons::draw_volume_icon(
                    ui.painter(),
                    mute_rect.shrink(3.0),
                    icon_col,
                    ctrl.muted() || ctrl.volume() <= 0.001,
                );
                if mute_resp
                    .on_hover_text(if ctrl.muted() {
                        i18n::tr(ui_lang, "preview-unmute")
                    } else {
                        i18n::tr(ui_lang, "preview-mute")
                    })
                    .clicked()
                {
                    actions.push(MediaUiAction::ToggleMute);
                }

                let mut vol_pct = if ctrl.muted() {
                    0.0
                } else {
                    (ctrl.volume() * 100.0).round()
                };
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!("{}%", vol_pct.round() as u32))
                            .monospace()
                            .size(11.0)
                            .color(p.text_secondary),
                    );
                    let vol_w = (ui.available_width() - 6.0).max(40.0);
                    ui.spacing_mut().slider_width = vol_w;
                    if ui
                        .add(egui::Slider::new(&mut vol_pct, 0.0..=100.0).show_value(false))
                        .changed()
                    {
                        actions.push(MediaUiAction::SetVolume(vol_pct / 100.0));
                    }
                });
            });
        });
}

fn render_pdf_book_preview(
    ui: &mut egui::Ui,
    p: &Palette,
    ui_lang: Language,
    book: &PdfBookData,
    pdf: &mut crate::pdf::PdfBookController,
) {
    let mut info_parts = vec![String::from(i18n::tr(ui_lang, "pdf-book-title"))];
    if book.total_pages > 0 {
        info_parts.push(format!(
            "{}: {}",
            i18n::tr(ui_lang, "preview-pages-short"),
            book.total_pages
        ));
    }
    if book.word_count > 0 {
        info_parts.push(format!(
            "{}: {}",
            i18n::tr(ui_lang, "preview-words"),
            format_count(book.word_count)
        ));
    }
    ui.label(
        RichText::new(info_parts.join(", "))
            .size(11.0)
            .color(p.text_secondary),
    );
    if let Some(ref doc_title) = book.title {
        ui.label(
            RichText::new(doc_title)
                .size(12.0)
                .strong()
                .color(p.text_primary),
        );
    }
    if book.encrypted_locked {
        ui.label(
            RichText::new(i18n::tr(ui_lang, "pdf-encrypted"))
            .size(11.0)
            .color(p.text_secondary),
        );
    }

    ui.add_space(4.0);
    // Toolbar row 1: Mode switcher + Zoom
    ui.horizontal(|ui| {
        if pdf.can_render_pages && book.total_pages > 0 {
            let book_lbl = i18n::tr(ui_lang, "pdf-mode-book");
            let scroll_lbl = i18n::tr(ui_lang, "pdf-mode-scroll");
            if ui
                .selectable_label(pdf.view_mode == PdfViewMode::Book, book_lbl)
                .on_hover_text(i18n::tr(ui_lang, "pdf-mode-book-tip"))
                .clicked()
            {
                pdf.view_mode = PdfViewMode::Book;
                pdf.reset_page_scroll = true;
                pdf.request_with_neighbors(pdf.current_page);
            }
            if ui
                .selectable_label(pdf.view_mode == PdfViewMode::Scroll, scroll_lbl)
                .on_hover_text(i18n::tr(ui_lang, "pdf-mode-scroll-tip"))
                .clicked()
            {
                pdf.view_mode = PdfViewMode::Scroll;
                pdf.pending_scroll_to_page = Some(pdf.current_page);
                pdf.request_with_neighbors(pdf.current_page);
            }
        }
        let text_lbl = i18n::tr(ui_lang, "pdf-mode-text");
        if ui
            .selectable_label(pdf.view_mode == PdfViewMode::Text, text_lbl)
            .clicked()
        {
            pdf.view_mode = PdfViewMode::Text;
        }

        if pdf.view_mode != PdfViewMode::Text && pdf.can_render_pages && book.total_pages > 0 {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.small_button("+").clicked() {
                    pdf.set_zoom(pdf.zoom + 0.15);
                }
                let pct = format!("{}%", (pdf.zoom * 100.0).round() as u32);
                if ui
                    .small_button(pct)
                    .on_hover_text(i18n::tr(ui_lang, "pdf-reset-zoom-tip"))
                    .clicked()
                {
                    pdf.set_zoom(1.0);
                }
                if ui.small_button("-").clicked() {
                    pdf.set_zoom(pdf.zoom - 0.15);
                }
            });
        }
    });

    // Toolbar row 2: Page navigation (Back / Page jump / Forward + slider)
    let view_pages = pdf.total_pages;
    if pdf.view_mode != PdfViewMode::Text && pdf.can_render_pages && view_pages > 0 {
        ui.add_space(3.0);
        ui.horizontal(|ui| {
            let cur = pdf.current_page.min(view_pages - 1);
            let total = view_pages;
            let prev_btn = ui.add_enabled(cur > 0, egui::Button::new("<").small());
            if prev_btn
                .on_hover_text(i18n::tr(ui_lang, "pdf-prev-page-tip"))
                .clicked()
            {
                pdf.step_page(-1);
            }

            let edit = ui.add(
                TextEdit::singleline(&mut pdf.page_jump_input)
                    .desired_width(34.0)
                    .align(egui::Align2::CENTER_CENTER),
            );
            if edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                pdf.commit_page_jump();
            }
            ui.label(
                RichText::new(format!("/ {total}"))
                    .size(11.5)
                    .monospace()
                    .color(p.text_secondary),
            );

            let next_btn = ui.add_enabled(cur + 1 < total, egui::Button::new(">").small());
            if next_btn
                .on_hover_text(i18n::tr(ui_lang, "pdf-next-page-tip"))
                .clicked()
            {
                pdf.step_page(1);
            }

            if total > 1 && ui.available_width() >= 76.0 {
                let mut page_1 = cur + 1;
                ui.spacing_mut().slider_width = (ui.available_width() - 6.0).max(40.0);
                if ui
                    .add(egui::Slider::new(&mut page_1, 1..=total).show_value(false))
                    .changed()
                {
                    pdf.go_to_page(page_1 - 1);
                }
            }
        });
    }

    ui.add_space(4.0);
    let viewer_h = (ui.available_height() - 62.0).max(150.0);

    if pdf.view_mode == PdfViewMode::Text || !pdf.can_render_pages || book.total_pages == 0 {
        if book.text.is_empty() {
            ui.allocate_ui_with_layout(
                Vec2::new(ui.available_width(), viewer_h),
                Layout::top_down(Align::LEFT),
                |ui| {
                    ui.add_space(12.0);
                    ui.label(
                        RichText::new(i18n::tr(ui_lang, "pdf-no-text"))
                        .size(11.5)
                        .color(p.text_secondary),
                    );
                },
            );
        } else {
            ScrollArea::vertical()
                .id_salt("pdf_book_text_scroll")
                .max_height(viewer_h)
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(&book.text)
                                .size(12.0)
                                .color(p.text_primary),
                        )
                        .wrap_mode(egui::TextWrapMode::Wrap),
                    );
                    if book.truncated {
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(i18n::tr(ui_lang, "pdf-text-capped"))
                            .size(11.0)
                            .color(p.text_secondary),
                        );
                    }
                });
        }
        return;
    }

    // Book surface container
    let desk_bg = Color32::from_rgb(16, 20, 26);
    egui::Frame::new()
        .fill(desk_bg)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(egui::Margin::symmetric(6, 6))
        .show(ui, |ui| {
            let inner_h = (viewer_h - 14.0).max(120.0);
            let outer_rect = ui.available_rect_before_wrap();
            let hovered_desk = ui.ctx().input(|i| {
                i.pointer
                    .hover_pos()
                    .is_some_and(|pos| outer_rect.contains(pos) && pos.y <= outer_rect.top() + inner_h)
            });
            if hovered_desk {
                let zoom_delta = ui.ctx().input(|i| {
                    if i.modifiers.command && i.smooth_scroll_delta.y.abs() > 0.2 {
                        Some(i.smooth_scroll_delta.y * 0.004)
                    } else {
                        None
                    }
                });
                if let Some(dz) = zoom_delta {
                    pdf.set_zoom(pdf.zoom + dz);
                }
            }

            match pdf.view_mode {
                PdfViewMode::Book => {
                    let view_pages = pdf.total_pages.max(1);
                    let cur = pdf.current_page.min(view_pages - 1);
                    pdf.request_with_neighbors(cur);

                    let mut sa = ScrollArea::both()
                        .id_salt("pdf_book_page_scroll")
                        .max_height(inner_h)
                        .auto_shrink([false, false]);
                    if pdf.reset_page_scroll {
                        sa = sa.vertical_scroll_offset(0.0).horizontal_scroll_offset(0.0);
                        pdf.reset_page_scroll = false;
                    }

                    sa.show(ui, |ui| {
                        let avail_w = (ui.available_width() - 10.0).max(180.0);
                        let page_w = (avail_w * pdf.zoom).max(160.0);
                        let aspect = book.page_aspects.get(cur).copied().unwrap_or(0.707);
                        let page_h = (page_w / aspect).max(120.0);
                        let centered = page_w <= ui.available_width();

                        let draw_book_page = |ui: &mut egui::Ui| {
                            let (page_rect, _) =
                                ui.allocate_exact_size(Vec2::new(page_w, page_h), Sense::hover());
                            paint_pdf_page_sheet(
                                ui,
                                page_rect,
                                cur,
                                ui_lang,
                                pdf.get_texture(cur),
                                pdf.is_page_failed(cur),
                            );
                        };
                        if centered {
                            ui.vertical_centered(draw_book_page);
                        } else {
                            draw_book_page(ui);
                        }

                        ui.add_space(8.0);
                        ui.vertical_centered(|ui| {
                            ui.horizontal(|ui| {
                                let prev_lbl = i18n::tr(ui_lang, "pdf-prev-btn");
                                if ui
                                    .add_enabled(cur > 0, egui::Button::new(prev_lbl).small())
                                    .clicked()
                                {
                                    pdf.step_page(-1);
                                }
                                ui.label(
                                    RichText::new(format!(
                                        "{} {} / {}",
                                        i18n::tr(ui_lang, "pdf-page"),
                                        cur + 1,
                                        view_pages
                                    ))
                                    .size(11.0)
                                    .color(p.text_secondary),
                                );
                                let next_lbl = i18n::tr(ui_lang, "pdf-next-btn");
                                if ui
                                    .add_enabled(
                                        cur + 1 < view_pages,
                                        egui::Button::new(next_lbl).small(),
                                    )
                                    .clicked()
                                {
                                    pdf.step_page(1);
                                }
                            });
                            ui.add_space(4.0);
                        });
                    });
                }
                PdfViewMode::Scroll => {
                    let view_pages = pdf.total_pages;
                    ScrollArea::both()
                        .id_salt("pdf_book_continuous_scroll")
                        .max_height(inner_h)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            let clip = ui.clip_rect();
                            let avail_w = (ui.available_width() - 12.0).max(180.0);
                            let page_w = (avail_w * pdf.zoom).max(160.0);
                            let mid_y = clip.center().y;
                            let mut best_page = pdf.current_page.min(view_pages.saturating_sub(1));
                            let mut best_dist = f32::MAX;
                            let mut jumped_this_frame = false;

                            for idx in 0..view_pages {
                                let aspect = book.page_aspects.get(idx).copied().unwrap_or(0.707);
                                let page_h = (page_w / aspect).max(120.0);
                                let centered = page_w <= ui.available_width();

                                let draw_slot = |ui: &mut egui::Ui| {
                                    let resp = ui.allocate_exact_size(
                                        Vec2::new(page_w, page_h),
                                        Sense::hover(),
                                    );
                                    ui.add_space(3.0);
                                    ui.label(
                                        RichText::new(format!("{} / {}", idx + 1, view_pages))
                                            .size(10.5)
                                            .color(p.text_secondary),
                                    );
                                    ui.add_space(8.0);
                                    resp
                                };
                                let (page_rect, _) = if centered {
                                    ui.vertical_centered(draw_slot).inner
                                } else {
                                    draw_slot(ui)
                                };

                                if pdf.pending_scroll_to_page == Some(idx) {
                                    ui.scroll_to_rect(
                                        page_rect.expand2(Vec2::new(0.0, 4.0)),
                                        Some(Align::TOP),
                                    );
                                    pdf.pending_scroll_to_page = None;
                                    jumped_this_frame = true;
                                }

                                let dist = if mid_y < page_rect.top() {
                                    page_rect.top() - mid_y
                                } else if mid_y > page_rect.bottom() {
                                    mid_y - page_rect.bottom()
                                } else {
                                    0.0
                                };
                                if dist < best_dist {
                                    best_dist = dist;
                                    best_page = idx;
                                }

                                if clip.expand(450.0).intersects(page_rect) {
                                    pdf.ensure_page_requested(idx);
                                }
                                if clip.expand(40.0).intersects(page_rect) {
                                    paint_pdf_page_sheet(
                                        ui,
                                        page_rect,
                                        idx,
                                        ui_lang,
                                        pdf.get_texture(idx),
                                        pdf.is_page_failed(idx),
                                    );
                                }
                            }

                            if !jumped_this_frame && pdf.pending_scroll_to_page.is_none() {
                                pdf.sync_scroll_page(best_page);
                            }
                        });
                }
                PdfViewMode::Text => {}
            }
        });
}

fn paint_pdf_page_sheet(
    ui: &mut egui::Ui,
    page_rect: egui::Rect,
    page_idx: usize,
    ui_lang: Language,
    tex: Option<&egui::TextureHandle>,
    failed: bool,
) {
    ui.painter()
        .rect_filled(page_rect, CornerRadius::same(4), Color32::WHITE);
    ui.painter().rect_stroke(
        page_rect,
        CornerRadius::same(4),
        Stroke::new(1.0, Color32::from_rgb(52, 58, 68)),
        egui::StrokeKind::Outside,
    );
    if let Some(handle) = tex {
        ui.put(
            page_rect,
            egui::Image::from_texture(handle)
                .fit_to_exact_size(page_rect.size())
                .corner_radius(CornerRadius::same(3)),
        );
    } else {
        let lbl = i18n::tf(
            ui_lang,
            if failed {
                "pdf-render-failed"
            } else {
                "pdf-render-loading"
            },
            &[("page", Arg::Int((page_idx + 1) as u64))],
        );
        ui.painter().text(
            page_rect.center(),
            egui::Align2::CENTER_CENTER,
            lbl,
            egui::FontId::proportional(13.0),
            Color32::from_rgb(120, 126, 138),
        );
    }
}

struct ThumbItemMeta<'a> {
    path: &'a Path,
    modified_secs: i64,
    size_bytes: u64,
    kind_label: &'a str,
    ext: &'a str,
    is_hidden: bool,
}

fn paint_item_thumb_or_icon(
    os_icons: &mut OsIconCache,
    thumbs: &mut ThumbCache,
    painter: &egui::Painter,
    p: &Palette,
    meta: ThumbItemMeta<'_>,
    thumb_box: Option<egui::Rect>,
    icon_rect: egui::Rect,
) {
    if let Some(box_rect) = thumb_box
        && let Some(tex) =
            thumbs.get_or_request(meta.path, meta.modified_secs, meta.size_bytes, meta.ext)
    {
        let [tw, th] = tex.resolution();
        let tw = tw.max(1) as f32;
        let th = th.max(1) as f32;
        let scale = (box_rect.width() / tw).min(box_rect.height() / th);
        let draw_size = Vec2::new((tw * scale).max(6.0), (th * scale).max(6.0));
        let draw_rect = egui::Rect::from_center_size(box_rect.center(), draw_size);
        let tint = if meta.is_hidden {
            Color32::from_rgba_unmultiplied(255, 255, 255, 130)
        } else {
            Color32::WHITE
        };
        painter.rect_filled(draw_rect, CornerRadius::ZERO, p.toolbar_bg);
        painter.image(
            tex.id(),
            draw_rect,
            egui::Rect::from_min_max(egui::Pos2::ZERO, egui::Pos2::new(1.0, 1.0)),
            tint,
        );
        painter.rect_stroke(
            draw_rect,
            CornerRadius::ZERO,
            Stroke::new(1.0, p.border),
            egui::StrokeKind::Inside,
        );
        if media::is_video_ext(&crate::thumbs::normalize_ext(meta.ext))
            && draw_rect.width() >= 28.0
            && draw_rect.height() >= 20.0
        {
            let c = draw_rect.center();
            painter.circle_filled(c, 8.5, Color32::from_black_alpha(155));
            painter.add(egui::Shape::convex_polygon(
                vec![
                    egui::Pos2::new(c.x - 2.4, c.y - 4.0),
                    egui::Pos2::new(c.x + 4.4, c.y),
                    egui::Pos2::new(c.x - 2.4, c.y + 4.0),
                ],
                Color32::WHITE,
                Stroke::NONE,
            ));
        }
        return;
    }
    paint_file_icon_cached(
        os_icons,
        painter,
        icon_rect,
        p,
        meta.kind_label,
        meta.ext,
        meta.is_hidden,
    );
}

fn paint_file_icon_cached(
    os_icons: &mut OsIconCache,
    painter: &egui::Painter,
    rect: egui::Rect,
    p: &Palette,
    kind_label: &str,
    ext: &str,
    is_hidden: bool,
) {
    if let Some(tex) = os_icons.get_or_request(ext) {
        let tint = if is_hidden {
            Color32::from_rgba_unmultiplied(255, 255, 255, 130)
        } else {
            Color32::WHITE
        };
        painter.image(
            tex.id(),
            rect,
            egui::Rect::from_min_max(egui::Pos2::ZERO, egui::Pos2::new(1.0, 1.0)),
            tint,
        );
    } else {
        icons::draw_file_icon(painter, rect, p, kind_label, ext, is_hidden);
    }
}

/// Draws the real application icon for a `.app` bundle (macOS), fetched by path
/// so each app shows its own artwork instead of a folder icon. Returns `true`
/// when `path` is an `.app` bundle (its icon was drawn or requested), so the
/// caller can skip the generic folder icon.
#[cfg(target_os = "macos")]
fn paint_app_icon(
    os_icons: &mut OsIconCache,
    painter: &egui::Painter,
    rect: egui::Rect,
    p: &Palette,
    path: &Path,
    is_hidden: bool,
) -> bool {
    if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("app")) {
        return false;
    }
    let key = path.to_string_lossy().to_string();
    if let Some(tex) = os_icons.get_or_request_path(&key) {
        let tint = if is_hidden {
            Color32::from_rgba_unmultiplied(255, 255, 255, 130)
        } else {
            Color32::WHITE
        };
        painter.image(
            tex.id(),
            rect,
            egui::Rect::from_min_max(egui::Pos2::ZERO, egui::Pos2::new(1.0, 1.0)),
            tint,
        );
    } else {
        // Still loading: a generic app glyph so it never looks like a folder.
        icons::draw_apps_icon(painter, rect, p.accent);
    }
    true
}

fn configure_fonts(ctx: &Context, include_cjk: bool) {
    if let Some(fonts) = build_font_definitions(include_cjk) {
        ctx.set_fonts(fonts);
    }
}

fn build_font_definitions(include_cjk: bool) -> Option<FontDefinitions> {
    let candidates: &[&str] = &[
        "/System/Library/Fonts/SFNS.ttf",
        "/System/Library/Fonts/Supplemental/Arial.ttf",
        "C:\\Windows\\Fonts\\segoeui.ttf",
        "C:\\Windows\\Fonts\\arial.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/TTF/DejaVuSans.ttf",
        "/usr/share/fonts/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
        "/usr/share/fonts/liberation/LiberationSans-Regular.ttf",
    ];

    let mut fonts = FontDefinitions::default();
    let mut loaded_primary = false;
    for path in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            fonts.font_data.insert(
                "system_sans".to_owned(),
                FontData::from_owned(bytes).into(),
            );
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .insert(0, "system_sans".to_owned());
            loaded_primary = true;
            break;
        }
    }

    let mut loaded_cjk = false;
    if include_cjk {
        let cjk_candidates: &[&str] = &[
            "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
            "/System/Library/Fonts/Hiragino Sans GB.ttc",
            "/System/Library/Fonts/AppleSDGothicNeo.ttc",
            "C:\\Windows\\Fonts\\msyh.ttc",
            "C:\\Windows\\Fonts\\YuGothR.ttc",
            "C:\\Windows\\Fonts\\malgun.ttf",
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
            "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
        ];
        for (idx, path) in cjk_candidates.iter().enumerate() {
            if let Ok(bytes) = std::fs::read(path) {
                let id = format!("cjk_fallback_{idx}");
                fonts
                    .font_data
                    .insert(id.clone(), FontData::from_owned(bytes).into());
                fonts
                    .families
                    .entry(FontFamily::Proportional)
                    .or_default()
                    .push(id.clone());
                fonts
                    .families
                    .entry(FontFamily::Monospace)
                    .or_default()
                    .push(id);
                loaded_cjk = true;
                // Arial Unicode covers JP/KR/SC/TC in one font; avoid piling 70MB on macOS.
                if path.ends_with("Arial Unicode.ttf")
                    || path.contains("NotoSansCJK")
                    || path.ends_with("DroidSansFallbackFull.ttf")
                {
                    break;
                }
            }
        }
    }

    if loaded_primary || loaded_cjk {
        Some(fonts)
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)]
fn should_clear_background_click(
    primary_clicked: bool,
    item_interacted: bool,
    in_bg_bounds: bool,
    modal_none: bool,
    popup_open_on_entry: bool,
    popup_open_now: bool,
    context_action_triggered: bool,
    marquee_active: bool,
    internal_drag_active: bool,
    has_modifier: bool,
) -> bool {
    primary_clicked
        && !item_interacted
        && in_bg_bounds
        && modal_none
        && !popup_open_on_entry
        && !popup_open_now
        && !context_action_triggered
        && !marquee_active
        && !internal_drag_active
        && !has_modifier
}

fn apply_click_selection(
    ordered_paths: &[PathBuf],
    selected: &mut HashSet<PathBuf>,
    anchor: &mut Option<PathBuf>,
    clicked: &Path,
    cmd_or_ctrl: bool,
    shift: bool,
) {
    if shift {
        let clicked_idx = ordered_paths.iter().position(|p| p.as_path() == clicked);
        let anchor_idx = anchor
            .as_ref()
            .and_then(|a| ordered_paths.iter().position(|p| p == a))
            .or_else(|| ordered_paths.iter().position(|p| selected.contains(p)));
        if let (Some(c_idx), Some(a_idx)) = (clicked_idx, anchor_idx) {
            let (lo, hi) = if a_idx <= c_idx {
                (a_idx, c_idx)
            } else {
                (c_idx, a_idx)
            };
            if !cmd_or_ctrl {
                selected.clear();
            }
            for item in &ordered_paths[lo..=hi] {
                selected.insert(item.clone());
            }
            if anchor.is_none() {
                *anchor = Some(clicked.to_path_buf());
            }
            return;
        }
    }

    if cmd_or_ctrl {
        if !selected.remove(clicked) {
            selected.insert(clicked.to_path_buf());
        }
        *anchor = Some(clicked.to_path_buf());
    } else {
        selected.clear();
        selected.insert(clicked.to_path_buf());
        *anchor = Some(clicked.to_path_buf());
    }
}

fn apply_compact_menu_style(ui: &mut egui::Ui, p: &Palette) {
    ui.style_mut()
        .text_styles
        .insert(egui::TextStyle::Button, egui::FontId::proportional(12.2));
    ui.spacing_mut().item_spacing = Vec2::new(4.0, 1.0);
    ui.spacing_mut().button_padding = Vec2::new(8.0, 2.0);
    ui.spacing_mut().menu_margin = egui::Margin::same(4);
    ui.spacing_mut().interact_size.y = 18.0;
    ui.visuals_mut().widgets.hovered.weak_bg_fill = p.selected_bg;
    ui.visuals_mut().widgets.hovered.bg_stroke = Stroke::NONE;
    ui.visuals_mut().widgets.active.weak_bg_fill = p.selected_bg;
    ui.visuals_mut().widgets.active.bg_stroke = Stroke::NONE;
    ui.visuals_mut().widgets.open.weak_bg_fill = p.selected_bg;
    ui.visuals_mut().widgets.open.bg_stroke = Stroke::NONE;
    ui.set_min_width(172.0);
    ui.set_max_width(250.0);
}

fn menu_btn(
    ui: &mut egui::Ui,
    p: &Palette,
    label: impl Into<String>,
    shortcut: Option<&str>,
    danger: bool,
) -> bool {
    let col = if danger { p.danger } else { p.text_primary };
    let mut btn = egui::Button::new(RichText::new(label.into()).size(12.2).color(col))
        .corner_radius(CornerRadius::same(4))
        .min_size(Vec2::new(0.0, 19.0));
    if let Some(sc) = shortcut {
        btn = btn.shortcut_text(RichText::new(sc).size(10.5).color(p.text_secondary));
    }
    ui.add(btn).clicked()
}

fn menu_sep(ui: &mut egui::Ui, _p: &Palette) {
    ui.add(egui::Separator::default().spacing(4.0));
}

#[allow(clippy::too_many_arguments)]
fn render_item_context_menu(
    ui: &mut egui::Ui,
    p: &Palette,
    ui_lang: Language,
    path: &Path,
    name: &str,
    is_dir: bool,
    selected_count: usize,
    is_search_view: bool,
    is_pinned: bool,
    folder_color: Option<[u8; 3]>,
    open_with_apps: &[AppChoice],
    archive_root: Option<&Path>,
) -> Option<ItemContextAction> {
    apply_compact_menu_style(ui, p);
    let mut action: Option<ItemContextAction> = None;
    let mod_copy = if cfg!(target_os = "macos") { "Cmd+C" } else { "Ctrl+C" };
    let mod_cut = if cfg!(target_os = "macos") { "Cmd+X" } else { "Ctrl+X" };

    if let Some(arc) = archive_root {
        if menu_btn(ui, p, i18n::tr(ui_lang, "common-open"), None, false) {
            action = Some(ItemContextAction::Open {
                path: path.to_path_buf(),
                is_dir,
            });
            ui.close();
        }
        if !is_dir
            && menu_btn(
                ui,
                p,
                i18n::tr(ui_lang, "ctx-extract-entry"),
                None,
                false,
            )
        {
            action = Some(ItemContextAction::ExtractArchiveEntry {
                archive: arc.to_path_buf(),
                inner: path.to_string_lossy().to_string(),
            });
            ui.close();
        }
        if menu_btn(
            ui,
            p,
            i18n::tr(ui_lang, "ctx-extract-all"),
            None,
            false,
        ) {
            action = Some(ItemContextAction::ExtractArchive {
                archive: arc.to_path_buf(),
                to_subdir: true,
            });
            ui.close();
        }
        menu_sep(ui, p);
        if menu_btn(
            ui,
            p,
            i18n::tr(ui_lang, "ctx-copy-inner-path"),
            None,
            false,
        ) {
            action = Some(ItemContextAction::CopyPaths(path.to_path_buf()));
            ui.close();
        }
        return action;
    }

    let is_archive_file = !is_dir && archive::is_browsable_archive(path);
    let open_lbl = if is_archive_file {
        i18n::tr(ui_lang, "ctx-browse-archive")
    } else {
        i18n::tr(ui_lang, "common-open")
    };
    if menu_btn(ui, p, open_lbl, None, false) {
        action = Some(ItemContextAction::Open {
            path: path.to_path_buf(),
            is_dir,
        });
        ui.close();
    }

    if is_archive_file {
        if menu_btn(
            ui,
            p,
            i18n::tr(ui_lang, "action-open-with-os"),
            None,
            false,
        ) {
            action = Some(ItemContextAction::OpenSystem(path.to_path_buf()));
            ui.close();
        }
        if menu_btn(
            ui,
            p,
            i18n::tr(ui_lang, "ctx-extract-here"),
            None,
            false,
        ) {
            action = Some(ItemContextAction::ExtractArchive {
                archive: path.to_path_buf(),
                to_subdir: false,
            });
            ui.close();
        }
        if menu_btn(
            ui,
            p,
            i18n::tr(ui_lang, "ctx-extract-to-folder"),
            None,
            false,
        ) {
            action = Some(ItemContextAction::ExtractArchive {
                archive: path.to_path_buf(),
                to_subdir: true,
            });
            ui.close();
        }
    }

    if !is_dir {
        ui.menu_button(
            i18n::tr(ui_lang, "ctx-open-with"),
            |ui| {
                apply_compact_menu_style(ui, p);
                if open_with_apps.is_empty() {
                    ui.label(
                        RichText::new(i18n::tr(ui_lang, "ctx-no-suggested-apps"))
                        .size(11.5)
                        .color(p.text_secondary),
                    );
                } else {
                    for app in open_with_apps {
                        if menu_btn(ui, p, &app.name, None, false) {
                            action = Some(ItemContextAction::OpenWithApp {
                                path: path.to_path_buf(),
                                target: app.target.clone(),
                            });
                            ui.close();
                        }
                    }
                }
                menu_sep(ui, p);
                if menu_btn(
                    ui,
                    p,
                    i18n::tr(ui_lang, "ctx-choose-app"),
                    None,
                    false,
                ) {
                    action = Some(ItemContextAction::OpenWithPicker(path.to_path_buf()));
                    ui.close();
                }
            },
        );
    }

    if is_search_view
        && menu_btn(
            ui,
            p,
            i18n::tr(ui_lang, "ctx-reveal"),
            None,
            false,
        )
    {
        if let Some(parent) = path.parent() {
            action = Some(ItemContextAction::RevealInFolder {
                parent: parent.to_path_buf(),
                item: path.to_path_buf(),
            });
        }
        ui.close();
    }

    if is_dir
        && menu_btn(
            ui,
            p,
            i18n::tr(ui_lang, "home-open-new-tab"),
            None,
            false,
        )
    {
        action = Some(ItemContextAction::OpenNewTab(path.to_path_buf()));
        ui.close();
    }

    if is_dir
        && menu_btn(
            ui,
            p,
            if is_pinned {
                i18n::tr(ui_lang, "ctx-unpin-fav")
            } else {
                i18n::tr(ui_lang, "ctx-pin-fav")
            },
            None,
            false,
        )
    {
        action = Some(ItemContextAction::TogglePin(path.to_path_buf()));
        ui.close();
    }

    if is_dir {
        ui.menu_button(i18n::tr(ui_lang, "ctx-folder-color"), |ui| {
            apply_compact_menu_style(ui, p);
            ui.set_min_width(196.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::splat(6.0);
                for &(key, rgb) in crate::settings::FOLDER_COLOR_PRESETS {
                    let is_active = folder_color == Some(rgb);
                    let (sw_rect, sw_resp) =
                        ui.allocate_exact_size(Vec2::splat(20.0), Sense::click());
                    let c = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
                    ui.painter().circle_filled(sw_rect.center(), 8.0, c);
                    if is_active || sw_resp.hovered() {
                        ui.painter().circle_stroke(
                            sw_rect.center(),
                            9.5,
                            Stroke::new(if is_active { 2.0 } else { 1.0 }, p.text_primary),
                        );
                    }
                    if sw_resp.on_hover_text(i18n::tr(ui_lang, key)).clicked() {
                        action = Some(ItemContextAction::SetFolderColor {
                            path: path.to_path_buf(),
                            rgb: Some(rgb),
                        });
                        ui.close();
                    }
                }
            });
            ui.add_space(4.0);
            let mut custom_rgb = folder_color
                .unwrap_or_else(|| [p.folder_fill.r(), p.folder_fill.g(), p.folder_fill.b()]);
            ui.label(
                RichText::new(i18n::tr(ui_lang, "ctx-folder-color-custom"))
                    .size(11.5)
                    .color(p.text_secondary),
            );
            let (_, folder_color_committed) = render_color_picker_panel(
                ui,
                p,
                "ctx_folder_color_picker",
                &mut custom_rgb,
                Vec2::new(186.0, 82.0),
                false,
            );
            if folder_color_committed {
                action = Some(ItemContextAction::SetFolderColor {
                    path: path.to_path_buf(),
                    rgb: Some(custom_rgb),
                });
            }
            if folder_color.is_some() {
                menu_sep(ui, p);
                if menu_btn(
                    ui,
                    p,
                    i18n::tr(ui_lang, "ctx-folder-color-reset"),
                    None,
                    false,
                ) {
                    action = Some(ItemContextAction::SetFolderColor {
                        path: path.to_path_buf(),
                        rgb: None,
                    });
                    ui.close();
                }
            }
        });
    }

    let shelf_lbl = if selected_count > 1 {
        i18n::tf(
            ui_lang,
            "ctx-add-to-shelf-n",
            &[("count", Arg::Int(selected_count as u64))],
        )
    } else {
        String::from(i18n::tr(ui_lang, "ctx-add-to-shelf"))
    };
    if menu_btn(ui, p, shelf_lbl, None, false) {
        action = Some(ItemContextAction::AddToShelf(path.to_path_buf()));
        ui.close();
    }

    menu_sep(ui, p);

    let copy_lbl = if selected_count > 1 {
        i18n::tf(ui_lang, "ctx-copy-n", &[("count", Arg::Int(selected_count as u64))])
    } else {
        String::from(i18n::tr(ui_lang, "common-copy"))
    };
    if menu_btn(ui, p, copy_lbl, Some(mod_copy), false) {
        action = Some(ItemContextAction::CopyOrCut {
            op: ClipboardOp::Copy,
            path: path.to_path_buf(),
        });
        ui.close();
    }

    let cut_lbl = if selected_count > 1 {
        i18n::tf(ui_lang, "ctx-cut-n", &[("count", Arg::Int(selected_count as u64))])
    } else {
        String::from(i18n::tr(ui_lang, "common-cut"))
    };
    if menu_btn(ui, p, cut_lbl, Some(mod_cut), false) {
        action = Some(ItemContextAction::CopyOrCut {
            op: ClipboardOp::Cut,
            path: path.to_path_buf(),
        });
        ui.close();
    }

    if menu_btn(
        ui,
        p,
        i18n::tr(ui_lang, "common-duplicate"),
        None,
        false,
    ) {
        action = Some(ItemContextAction::Duplicate(path.to_path_buf()));
        ui.close();
    }

    if selected_count > 1 {
        let batch_lbl = i18n::tf(
            ui_lang,
            "ctx-batch-rename-n",
            &[("count", Arg::Int(selected_count as u64))],
        );
        if menu_btn(ui, p, batch_lbl, Some("F2"), false) {
            action = Some(ItemContextAction::BatchRename(path.to_path_buf()));
            ui.close();
        }
    } else if menu_btn(
        ui,
        p,
        i18n::tr(ui_lang, "common-rename"),
        Some("F2"),
        false,
    ) {
        action = Some(ItemContextAction::Rename {
            target: path.to_path_buf(),
            name: name.to_string(),
        });
        ui.close();
    }

    let zip_lbl = if selected_count > 1 {
        i18n::tf(
            ui_lang,
            "ctx-compress-zip-n",
            &[("count", Arg::Int(selected_count as u64))],
        )
    } else {
        String::from(i18n::tr(ui_lang, "ctx-compress-zip"))
    };
    if menu_btn(ui, p, zip_lbl, None, false) {
        action = Some(ItemContextAction::CompressZip(path.to_path_buf()));
        ui.close();
    }
    if menu_btn(
        ui,
        p,
        String::from(i18n::tr(ui_lang, "ctx-compress-zip-pw")),
        None,
        false,
    ) {
        action = Some(ItemContextAction::CompressZipEncrypted(path.to_path_buf()));
        ui.close();
    }

    let copy_path_lbl = if selected_count > 1 {
        i18n::tf(
            ui_lang,
            "ctx-copy-paths-n",
            &[("count", Arg::Int(selected_count as u64))],
        )
    } else {
        String::from(i18n::tr(ui_lang, "ctx-copy-path"))
    };
    if menu_btn(ui, p, copy_path_lbl, None, false) {
        action = Some(ItemContextAction::CopyPaths(path.to_path_buf()));
        ui.close();
    }

    if menu_btn(
        ui,
        p,
        i18n::tr(ui_lang, "ctx-open-in-terminal"),
        None,
        false,
    ) {
        action = Some(ItemContextAction::OpenTerminal(path.to_path_buf()));
        ui.close();
    }

    menu_sep(ui, p);

    if menu_btn(
        ui,
        p,
        i18n::tr(ui_lang, "ctx-move-to-trash"),
        Some("Del"),
        false,
    ) {
        action = Some(ItemContextAction::Delete {
            path: path.to_path_buf(),
            permanent: false,
        });
        ui.close();
    }

    if menu_btn(
        ui,
        p,
        i18n::tr(ui_lang, "ctx-delete-permanently"),
        Some("Shift+Del"),
        true,
    ) {
        action = Some(ItemContextAction::Delete {
            path: path.to_path_buf(),
            permanent: true,
        });
        ui.close();
    }

    if selected_count <= 1 {
        menu_sep(ui, p);
        if menu_btn(
            ui,
            p,
            i18n::tr(ui_lang, "common-properties"),
            None,
            false,
        ) {
            action = Some(ItemContextAction::Properties(path.to_path_buf()));
            ui.close();
        }
    }

    action
}

fn settings_nav_item(
    ui: &mut egui::Ui,
    p: &Palette,
    active: bool,
    label: &str,
    dot_color: Option<Color32>,
    draw_icon: impl FnOnce(&egui::Painter, egui::Rect, Color32),
) -> bool {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 32.0), Sense::click());
    if active {
        if p.accent_secondary != p.accent {
            paint_accent_alpha_fill(ui.painter(), rect, CornerRadius::same(5), p, 48);
        } else {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(5), p.selected_bg);
        }
        let bar = egui::Rect::from_min_size(
            egui::Pos2::new(rect.left() + 1.0, rect.top() + 6.0),
            Vec2::new(3.0, rect.height() - 12.0),
        );
        ui.painter().rect_filled(bar, CornerRadius::same(2), p.accent);
    } else if resp.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(5), p.card_hover);
    }

    let icon_col = if active { p.accent } else { p.text_secondary };
    let icon_r = egui::Rect::from_center_size(
        egui::Pos2::new(rect.left() + 17.0, rect.center().y),
        Vec2::splat(14.0),
    );
    draw_icon(ui.painter(), icon_r, icon_col);

    let text_col = if active { p.text_primary } else { p.text_secondary };
    let text_right = if dot_color.is_some() {
        rect.right() - 18.0
    } else {
        rect.right() - 8.0
    };
    let text_clip = egui::Rect::from_min_max(
        egui::Pos2::new(rect.left() + 30.0, rect.top()),
        egui::Pos2::new(text_right.max(rect.left() + 40.0), rect.bottom()),
    );
    ui.painter().with_clip_rect(text_clip).text(
        egui::Pos2::new(rect.left() + 31.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(12.5),
        text_col,
    );

    if let Some(dc) = dot_color {
        ui.painter().circle_filled(
            egui::Pos2::new(rect.right() - 10.0, rect.center().y),
            4.0,
            dc,
        );
    }
    resp.clicked()
}

fn settings_card(
    ui: &mut egui::Ui,
    p: &Palette,
    title: Option<&str>,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    egui::Frame::new()
        .fill(p.card_bg)
        .corner_radius(CornerRadius::same(8))
        .stroke(Stroke::new(1.0, p.border))
        .inner_margin(egui::Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.0;
            if let Some(t) = title {
                ui.label(RichText::new(t).size(12.5).strong().color(p.text_primary));
            }
            add_contents(ui);
        });
}

fn settings_kv_row(ui: &mut egui::Ui, label: &str, right_ui: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.set_min_height(26.0);
        ui.label(RichText::new(label).size(12.5));
        ui.with_layout(Layout::right_to_left(Align::Center), right_ui);
    });
}

fn settings_toggle_row(
    ui: &mut egui::Ui,
    p: &Palette,
    label: &str,
    value: &mut bool,
) -> bool {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 28.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(5), p.card_hover);
    }

    let switch_w = 34.0;
    let switch_h = 18.0;
    let switch_rect = egui::Rect::from_center_size(
        egui::Pos2::new(rect.right() - switch_w * 0.5 - 4.0, rect.center().y),
        Vec2::new(switch_w, switch_h),
    );
    let label_clip = egui::Rect::from_min_max(
        egui::Pos2::new(rect.left() + 4.0, rect.top()),
        egui::Pos2::new((switch_rect.left() - 10.0).max(rect.left() + 24.0), rect.bottom()),
    );
    ui.painter().with_clip_rect(label_clip).text(
        egui::Pos2::new(rect.left() + 4.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(12.5),
        p.text_primary,
    );

    let switch_corner = CornerRadius::same((switch_h * 0.5) as u8);
    let (knob_col, knob_x) = if *value {
        paint_accent_fill(ui.painter(), switch_rect, switch_corner, p);
        (p.accent_text, switch_rect.right() - switch_h * 0.5)
    } else {
        ui.painter()
            .rect_filled(switch_rect, switch_corner, p.drive_bar_bg);
        ui.painter().rect_stroke(
            switch_rect,
            switch_corner,
            Stroke::new(1.0, p.border),
            egui::StrokeKind::Inside,
        );
        (p.text_secondary, switch_rect.left() + switch_h * 0.5)
    };
    ui.painter().circle_filled(
        egui::Pos2::new(knob_x, switch_rect.center().y),
        switch_h * 0.5 - 3.0,
        knob_col,
    );

    if resp.clicked() {
        *value = !*value;
        true
    } else {
        false
    }
}

fn settings_segment_btn(
    ui: &mut egui::Ui,
    p: &Palette,
    active: bool,
    label: &str,
) -> egui::Response {
    let text = RichText::new(label).size(12.0).color(if active {
        p.text_primary
    } else {
        p.text_secondary
    });
    let text = if active { text.strong() } else { text };
    ui.add(
        egui::Button::new(text)
            .fill(if active { p.selected_bg } else { p.window_bg })
            .stroke(Stroke::new(
                if active { 1.5 } else { 1.0 },
                if active { p.accent } else { p.border },
            ))
            .corner_radius(CornerRadius::same(6))
            .min_size(Vec2::new(0.0, 26.0)),
    )
}

fn settings_accent_btn(
    ui: &mut egui::Ui,
    p: &Palette,
    active: bool,
    swatch: Color32,
    label: &str,
) -> egui::Response {
    settings_accent_btn_with_swatch(ui, p, active, label, |painter, sw_rect| {
        painter.circle_filled(sw_rect.center(), 6.0, swatch);
    })
}

fn settings_accent_btn_with_swatch(
    ui: &mut egui::Ui,
    p: &Palette,
    active: bool,
    label: &str,
    draw_swatch: impl FnOnce(&egui::Painter, egui::Rect),
) -> egui::Response {
    let font = egui::FontId::proportional(12.0);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), font, p.text_primary);
    let btn_w = galley.size().x + 34.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(btn_w, 28.0), Sense::click());
    let bg = if active {
        p.selected_bg
    } else if resp.hovered() {
        p.card_hover
    } else {
        p.window_bg
    };
    ui.painter().rect_filled(rect, CornerRadius::same(6), bg);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(6),
        Stroke::new(
            if active { 1.5 } else { 1.0 },
            if active { p.accent } else { p.border },
        ),
        egui::StrokeKind::Inside,
    );
    let sw_rect = egui::Rect::from_center_size(
        egui::Pos2::new(rect.left() + 13.0, rect.center().y),
        Vec2::splat(14.0),
    );
    draw_swatch(ui.painter(), sw_rect);
    ui.painter().galley(
        egui::Pos2::new(
            rect.left() + 24.0,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        if active {
            p.text_primary
        } else {
            p.text_secondary
        },
    );
    resp
}

#[derive(Debug, Clone, Default)]
struct ColorPickerMemory {
    last_rgb: [u8; 3],
    h: f32,
    s: f32,
    v: f32,
    hex_buf: String,
    initialized: bool,
}

fn rgb_to_hsv(rgb: [u8; 3]) -> (f32, f32, f32) {
    let r = f32::from(rgb[0]) / 255.0;
    let g = f32::from(rgb[1]) / 255.0;
    let b = f32::from(rgb[2]) / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d <= f32::EPSILON {
        0.0
    } else if (max - r).abs() <= f32::EPSILON {
        60.0 * (((g - b) / d).rem_euclid(6.0))
    } else if (max - g).abs() <= f32::EPSILON {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    let s = if max <= f32::EPSILON { 0.0 } else { d / max };
    (h.clamp(0.0, 360.0), s.clamp(0.0, 1.0), max.clamp(0.0, 1.0))
}

fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [u8; 3] {
    let h = h.rem_euclid(360.0);
    let s = s.clamp(0.0, 1.0);
    let v = v.clamp(0.0, 1.0);
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = v - c;
    let (r1, g1, b1) = match (h / 60.0).floor() as i32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    [
        ((r1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((g1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((b1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
    ]
}

fn parse_hex_rgb(input: &str) -> Option<[u8; 3]> {
    let s = input.trim().trim_start_matches('#');
    if !s.is_ascii() {
        return None;
    }
    match s.len() {
        6 => {
            let r = u8::from_str_radix(&s[0..2], 16).ok()?;
            let g = u8::from_str_radix(&s[2..4], 16).ok()?;
            let b = u8::from_str_radix(&s[4..6], 16).ok()?;
            Some([r, g, b])
        }
        3 => {
            let r = u8::from_str_radix(&s[0..1], 16).ok()?;
            let g = u8::from_str_radix(&s[1..2], 16).ok()?;
            let b = u8::from_str_radix(&s[2..3], 16).ok()?;
            Some([r * 17, g * 17, b * 17])
        }
        _ => None,
    }
}

/// Compact inline HSV + HEX color picker replacing egui's oversized default popup.
fn render_color_picker_panel(
    ui: &mut egui::Ui,
    p: &Palette,
    salt: &str,
    rgb: &mut [u8; 3],
    sq_size: Vec2,
    show_swatches: bool,
) -> (bool, bool) {
    const QUICK_SWATCHES: [[u8; 3]; 8] = [
        [59, 130, 246],
        [34, 197, 94],
        [154, 216, 48],
        [245, 158, 11],
        [244, 63, 94],
        [168, 85, 247],
        [20, 184, 166],
        [14, 165, 233],
    ];

    let state_id = ui.scope_id().with(salt);
    let hex_id = state_id.with("hex_input");
    let mut mem = ui
        .data(|d| d.get_temp::<ColorPickerMemory>(state_id))
        .unwrap_or_default();

    let hex_focused = ui.memory(|m| m.has_focus(hex_id));
    if !mem.initialized || mem.last_rgb != *rgb {
        let (nh, ns, nv) = rgb_to_hsv(*rgb);
        // Preserve stored hue when color becomes gray/black/white unless initializing fresh.
        if !mem.initialized || ns > 0.001 && nv > 0.001 {
            mem.h = nh;
        }
        mem.s = ns;
        mem.v = nv;
        mem.last_rgb = *rgb;
        if !hex_focused {
            mem.hex_buf = format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]);
        }
        mem.initialized = true;
    }

    let mut changed = false;
    let mut committed = false;

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;

        // Left: smooth SV square + Hue bar
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;

            let (sq_rect, sq_resp) = ui.allocate_exact_size(sq_size, Sense::click_and_drag());
            let mut sv_mesh = egui::Mesh::default();
            let cols = 8u32;
            let rows = 4u32;
            for r in 0..=rows {
                let v_frac = 1.0 - (r as f32 / rows as f32);
                let y = egui::lerp(sq_rect.top()..=sq_rect.bottom(), r as f32 / rows as f32);
                for c in 0..=cols {
                    let s_frac = c as f32 / cols as f32;
                    let x = egui::lerp(sq_rect.left()..=sq_rect.right(), s_frac);
                    let cell_rgb = hsv_to_rgb(mem.h, s_frac, v_frac);
                    sv_mesh.colored_vertex(
                        egui::Pos2::new(x, y),
                        Color32::from_rgb(cell_rgb[0], cell_rgb[1], cell_rgb[2]),
                    );
                }
            }
            let stride = cols + 1;
            for r in 0..rows {
                for c in 0..cols {
                    let i0 = r * stride + c;
                    let i1 = i0 + 1;
                    let i2 = i0 + stride + 1;
                    let i3 = i0 + stride;
                    sv_mesh.add_triangle(i0, i1, i2);
                    sv_mesh.add_triangle(i0, i2, i3);
                }
            }
            ui.painter().add(egui::Shape::mesh(sv_mesh));
            ui.painter().rect_stroke(
                sq_rect,
                CornerRadius::same(4),
                Stroke::new(1.0, p.border),
                egui::StrokeKind::Inside,
            );

            if (sq_resp.dragged() || sq_resp.clicked())
                && let Some(pos) = sq_resp.interact_pointer_pos()
            {
                mem.s = ((pos.x - sq_rect.left()) / sq_rect.width()).clamp(0.0, 1.0);
                mem.v = (1.0 - (pos.y - sq_rect.top()) / sq_rect.height()).clamp(0.0, 1.0);
                *rgb = hsv_to_rgb(mem.h, mem.s, mem.v);
                mem.last_rgb = *rgb;
                mem.hex_buf = format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]);
                changed = true;
            }
            if sq_resp.drag_stopped() || sq_resp.clicked() {
                committed = true;
            }

            let knob_pos = egui::Pos2::new(
                sq_rect.left() + mem.s * sq_rect.width(),
                sq_rect.top() + (1.0 - mem.v) * sq_rect.height(),
            );
            ui.painter()
                .circle_stroke(knob_pos, 5.5, Stroke::new(2.0, Color32::WHITE));
            ui.painter()
                .circle_stroke(knob_pos, 6.5, Stroke::new(1.0, Color32::BLACK));

            let (hue_rect, hue_resp) =
                ui.allocate_exact_size(Vec2::new(sq_size.x, 12.0), Sense::click_and_drag());
            let mut hue_mesh = egui::Mesh::default();
            let hue_stops = [
                (0.0_f32, Color32::from_rgb(255, 0, 0)),
                (1.0 / 6.0, Color32::from_rgb(255, 255, 0)),
                (2.0 / 6.0, Color32::from_rgb(0, 255, 0)),
                (3.0 / 6.0, Color32::from_rgb(0, 255, 255)),
                (4.0 / 6.0, Color32::from_rgb(0, 0, 255)),
                (5.0 / 6.0, Color32::from_rgb(255, 0, 255)),
                (1.0, Color32::from_rgb(255, 0, 0)),
            ];
            for &(t, col) in &hue_stops {
                let x = egui::lerp(hue_rect.left()..=hue_rect.right(), t);
                hue_mesh.colored_vertex(egui::Pos2::new(x, hue_rect.top()), col);
                hue_mesh.colored_vertex(egui::Pos2::new(x, hue_rect.bottom()), col);
            }
            for seg in 0..6u32 {
                let i = seg * 2;
                hue_mesh.add_triangle(i, i + 2, i + 3);
                hue_mesh.add_triangle(i, i + 3, i + 1);
            }
            ui.painter().add(egui::Shape::mesh(hue_mesh));
            ui.painter().rect_stroke(
                hue_rect,
                CornerRadius::same(4),
                Stroke::new(1.0, p.border),
                egui::StrokeKind::Inside,
            );

            if (hue_resp.dragged() || hue_resp.clicked())
                && let Some(pos) = hue_resp.interact_pointer_pos()
            {
                mem.h = (((pos.x - hue_rect.left()) / hue_rect.width()) * 360.0).clamp(0.0, 359.9);
                *rgb = hsv_to_rgb(mem.h, mem.s, mem.v);
                mem.last_rgb = *rgb;
                mem.hex_buf = format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]);
                changed = true;
            }
            if hue_resp.drag_stopped() || hue_resp.clicked() {
                committed = true;
            }

            let hue_x = hue_rect.left() + (mem.h / 360.0).clamp(0.0, 1.0) * hue_rect.width();
            ui.painter().circle_filled(
                egui::Pos2::new(hue_x, hue_rect.center().y),
                5.5,
                Color32::WHITE,
            );
            ui.painter().circle_stroke(
                egui::Pos2::new(hue_x, hue_rect.center().y),
                5.5,
                Stroke::new(1.5, Color32::BLACK),
            );
        });

        // Right: quick swatches + live preview + editable #HEX
        if show_swatches {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 8.0;

                for chunk in QUICK_SWATCHES.chunks(4) {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        for &sw in chunk {
                            let (sr, sresp) =
                                ui.allocate_exact_size(Vec2::splat(20.0), Sense::click());
                            let is_cur = *rgb == sw;
                            ui.painter().circle_filled(
                                sr.center(),
                                8.0,
                                Color32::from_rgb(sw[0], sw[1], sw[2]),
                            );
                            if is_cur || sresp.hovered() {
                                ui.painter().circle_stroke(
                                    sr.center(),
                                    9.5,
                                    Stroke::new(
                                        if is_cur { 2.0 } else { 1.0 },
                                        p.text_primary,
                                    ),
                                );
                            }
                            if sresp.clicked() {
                                *rgb = sw;
                                let (nh, ns, nv) = rgb_to_hsv(sw);
                                mem.h = nh;
                                mem.s = ns;
                                mem.v = nv;
                                mem.last_rgb = sw;
                                mem.hex_buf = format!("#{:02X}{:02X}{:02X}", sw[0], sw[1], sw[2]);
                                changed = true;
                                committed = true;
                            }
                        }
                    });
                }

                if render_hex_preview_row(ui, p, hex_id, rgb, &mut mem) {
                    changed = true;
                    committed = true;
                }

                ui.label(
                    RichText::new(format!("RGB({}, {}, {})", rgb[0], rgb[1], rgb[2]))
                        .size(11.0)
                        .color(p.text_secondary),
                );
            });
        }
    });

    if !show_swatches {
        ui.add_space(4.0);
        if render_hex_preview_row(ui, p, hex_id, rgb, &mut mem) {
            changed = true;
            committed = true;
        }
    }

    ui.data_mut(|d| d.insert_temp(state_id, mem));
    (changed, committed)
}

fn render_hex_preview_row(
    ui: &mut egui::Ui,
    p: &Palette,
    hex_id: egui::Id,
    rgb: &mut [u8; 3],
    mem: &mut ColorPickerMemory,
) -> bool {
    let mut updated = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let (prev_r, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
        ui.painter().rect_filled(
            prev_r,
            CornerRadius::same(5),
            Color32::from_rgb(rgb[0], rgb[1], rgb[2]),
        );
        ui.painter().rect_stroke(
            prev_r,
            CornerRadius::same(5),
            Stroke::new(1.0, p.border),
            egui::StrokeKind::Inside,
        );
        let hex_resp = ui.add_sized(
            Vec2::new(84.0, 22.0),
            TextEdit::singleline(&mut mem.hex_buf)
                .id(hex_id)
                .hint_text("#RRGGBB"),
        );
        if hex_resp.changed()
            && let Some(parsed) = parse_hex_rgb(&mem.hex_buf)
        {
            *rgb = parsed;
            let (nh, ns, nv) = rgb_to_hsv(parsed);
            if ns > 0.001 && nv > 0.001 {
                mem.h = nh;
            }
            mem.s = ns;
            mem.v = nv;
            mem.last_rgb = parsed;
            updated = true;
        }
    });
    updated
}

struct TileMetrics {
    card_size: Vec2,
    icon_size: f32,
    thumb_size: Vec2,
    icon_center_y: f32,
    name_top_y: f32,
    name_max_lines: usize,
    name_max_chars: usize,
    sub_center_y: f32,
}

fn compute_tile_metrics(icon_px: u16, name_chars: u16) -> TileMetrics {
    let icon_size = f32::from(icon_px.clamp(24, 72));
    let chars = usize::from(name_chars.clamp(12, 64));
    let thumb_h = (icon_size * 1.26).round();
    let thumb_w = (icon_size * 2.05).round();
    let media_h = thumb_h.max(icon_size);

    let extra_w = (chars.saturating_sub(18) as f32 * 0.95).min(42.0);
    let card_w = (thumb_w + 48.0).max(122.0 + extra_w).clamp(116.0, 224.0).round();

    let name_max_lines = if chars <= 18 {
        1
    } else if chars <= 38 {
        2
    } else {
        3
    };

    let icon_top = 8.0;
    let icon_center_y = icon_top + media_h * 0.5;
    let name_top_y = icon_top + media_h + 6.0;
    let name_block_h = (name_max_lines as f32) * 14.5;
    let sub_center_y = name_top_y + name_block_h + 9.0;
    let card_h = (sub_center_y + 11.0).round();

    TileMetrics {
        card_size: Vec2::new(card_w, card_h),
        icon_size,
        thumb_size: Vec2::new(thumb_w, thumb_h),
        icon_center_y,
        name_top_y,
        name_max_lines,
        name_max_chars: chars,
        sub_center_y,
    }
}

fn styled_checkbox(ui: &mut egui::Ui, p: &Palette, checked: &mut bool, label: &str) -> bool {
    let font = egui::FontId::proportional(12.5);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), font, p.text_primary);
    let box_sz = 15.0_f32;
    let gap = 6.0_f32;
    let pad_x = 4.0_f32;
    let h = ui.spacing().interact_size.y.max(22.0);
    let w = pad_x + box_sz + gap + galley.size().x + pad_x;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());

    if ui.is_rect_visible(rect) {
        let hovered = resp.hovered();
        if hovered {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(4), p.card_hover);
        }
        let box_rect = egui::Rect::from_center_size(
            egui::Pos2::new(rect.left() + pad_x + box_sz * 0.5, rect.center().y),
            Vec2::splat(box_sz),
        );
        if *checked {
            paint_accent_fill(ui.painter(), box_rect, CornerRadius::same(4), p);
            let c = box_rect.center();
            let s = box_sz;
            ui.painter().add(egui::Shape::line(
                vec![
                    egui::Pos2::new(c.x - s * 0.25, c.y + s * 0.02),
                    egui::Pos2::new(c.x - s * 0.05, c.y + s * 0.22),
                    egui::Pos2::new(c.x + s * 0.28, c.y - s * 0.20),
                ],
                Stroke::new(1.85, p.accent_text),
            ));
        } else {
            ui.painter()
                .rect_filled(box_rect, CornerRadius::same(4), p.card_bg);
            ui.painter().rect_stroke(
                box_rect,
                CornerRadius::same(4),
                Stroke::new(1.2, if hovered { p.accent } else { p.border }),
                egui::StrokeKind::Inside,
            );
        }
        ui.painter().galley(
            egui::Pos2::new(
                box_rect.right() + gap,
                rect.center().y - galley.size().y * 0.5,
            ),
            galley,
            if *checked || hovered {
                p.text_primary
            } else {
                p.text_secondary
            },
        );
    }

    if resp.clicked() {
        *checked = !*checked;
        true
    } else {
        false
    }
}

fn toolbar_chip(
    ui: &mut egui::Ui,
    p: &Palette,
    active: bool,
    label: &str,
    draw_icon: impl FnOnce(&egui::Painter, egui::Rect, Color32),
) -> egui::Response {
    let font = egui::FontId::proportional(12.5);
    let text_col = p.text_primary;
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), font, text_col);
    let icon_sz = 14.0;
    let pad_x = 7.0;
    let gap = 5.0;
    let h = ui.spacing().interact_size.y.max(22.0);
    let w = pad_x + icon_sz + gap + galley.size().x + pad_x;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());

    if ui.is_rect_visible(rect) {
        let hovered = resp.hovered();
        if active {
            if p.accent_secondary != p.accent {
                paint_accent_alpha_fill(ui.painter(), rect, CornerRadius::same(4), p, 52);
            } else {
                ui.painter()
                    .rect_filled(rect, CornerRadius::same(4), p.selected_bg);
            }
            ui.painter().rect_stroke(
                rect,
                CornerRadius::same(4),
                Stroke::new(1.0, p.accent),
                egui::StrokeKind::Inside,
            );
        } else if hovered {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(4), p.card_hover);
            ui.painter().rect_stroke(
                rect,
                CornerRadius::same(4),
                Stroke::new(1.0, p.border),
                egui::StrokeKind::Inside,
            );
        }
        let icon_rect = egui::Rect::from_center_size(
            egui::Pos2::new(rect.left() + pad_x + icon_sz * 0.5, rect.center().y),
            Vec2::splat(icon_sz),
        );
        let icon_col = if active {
            p.accent
        } else if hovered {
            p.text_primary
        } else {
            p.text_secondary
        };
        draw_icon(ui.painter(), icon_rect, icon_col);
        ui.painter().galley(
            egui::Pos2::new(
                icon_rect.right() + gap,
                rect.center().y - galley.size().y * 0.5,
            ),
            galley,
            text_col,
        );
    }

    resp
}

const MAX_SHELF_ITEMS: usize = 500;

fn merge_shelf_paths(shelf: &mut Vec<PathBuf>, incoming: &[PathBuf]) -> usize {
    let mut added = 0usize;
    for p in incoming {
        if p.as_os_str().is_empty() || shelf.len() >= MAX_SHELF_ITEMS {
            continue;
        }
        if !shelf.iter().any(|existing| existing == p) {
            shelf.push(p.clone());
            added += 1;
        }
    }
    added
}

#[allow(dead_code)]
fn remove_shelf_paths(shelf: &mut Vec<PathBuf>, moved: &[PathBuf]) {
    let moved_set: HashSet<&PathBuf> = moved.iter().collect();
    shelf.retain(|p| !moved_set.contains(p));
}

fn shelf_zip_target(active_dir: Option<&Path>, items: &[PathBuf]) -> Option<PathBuf> {
    if items.is_empty() {
        return None;
    }
    if let Some(dir) = active_dir {
        let candidate = dir.join("Shelf.zip");
        return if std::fs::symlink_metadata(&candidate).is_err() {
            Some(candidate)
        } else {
            Some(fs_ops::unique_target_path(dir, "Shelf.zip"))
        };
    }
    archive::default_zip_target(items)
}

#[cfg(test)]
mod tests {
    use super::{apply_click_selection, merge_shelf_paths, remove_shelf_paths, shelf_zip_target};
    use std::collections::HashSet;
    use std::path::PathBuf;

    #[test]
    fn selection_supports_ctrl_shift_range() {
        let items: Vec<PathBuf> = ["a", "b", "c", "d", "e"]
            .into_iter()
            .map(PathBuf::from)
            .collect();
        let mut selected = HashSet::new();
        let mut anchor = None;

        // Plain click selects single item and sets anchor.
        apply_click_selection(&items, &mut selected, &mut anchor, &items[1], false, false);
        assert_eq!(selected, HashSet::from([items[1].clone()]));
        assert_eq!(anchor, Some(items[1].clone()));

        // Shift+click selects contiguous range from anchor ("b".."d").
        apply_click_selection(&items, &mut selected, &mut anchor, &items[3], false, true);
        assert_eq!(
            selected,
            HashSet::from([items[1].clone(), items[2].clone(), items[3].clone()])
        );

        // Ctrl/Cmd+click toggles single item off and keeps others.
        apply_click_selection(&items, &mut selected, &mut anchor, &items[2], true, false);
        assert_eq!(
            selected,
            HashSet::from([items[1].clone(), items[3].clone()])
        );
        assert_eq!(anchor, Some(items[2].clone()));

        // Ctrl/Cmd+Shift+click adds range to existing selection.
        apply_click_selection(&items, &mut selected, &mut anchor, &items[4], true, true);
        assert_eq!(
            selected,
            HashSet::from([
                items[1].clone(),
                items[2].clone(),
                items[3].clone(),
                items[4].clone(),
            ])
        );
    }

    #[test]
    fn truncate_text_preserves_utf8_boundaries_across_lengths() {
        let s = "Привет мир 🌍 Привет";
        for max_chars in 0..=25 {
            let out = super::truncate_text(s, max_chars);
            assert!(out.is_char_boundary(out.len()));
        }
        assert_eq!(super::truncate_text("abc", 3), "abc");
        assert_eq!(super::truncate_text("", 5), "");
    }

    #[test]
    fn shelf_merge_remove_and_zip_target_behave_cleanly() {
        let mut shelf = Vec::new();
        let a = PathBuf::from("/tmp/dir1/a.txt");
        let b = PathBuf::from("/tmp/dir2/b.png");
        let empty = PathBuf::from("");

        let added1 = merge_shelf_paths(&mut shelf, &[a.clone(), empty, b.clone(), a.clone()]);
        assert_eq!(added1, 2);
        assert_eq!(shelf, vec![a.clone(), b.clone()]);

        let added2 = merge_shelf_paths(&mut shelf, std::slice::from_ref(&b));
        assert_eq!(added2, 0);

        remove_shelf_paths(&mut shelf, std::slice::from_ref(&a));
        assert_eq!(shelf, vec![b.clone()]);

        let dir = std::env::temp_dir().join(format!("vektor_shelf_zip_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let target1 = shelf_zip_target(Some(&dir), &shelf).unwrap();
        assert_eq!(target1, dir.join("Shelf.zip"));
        std::fs::write(&target1, b"dummy").unwrap();
        let target2 = shelf_zip_target(Some(&dir), &shelf).unwrap();
        assert_ne!(target2, target1);
        assert!(target2.file_name().unwrap().to_string_lossy().contains("Shelf"));
        let _ = std::fs::remove_dir_all(&dir);

        assert!(shelf_zip_target(None, &[]).is_none());
        let fallback = shelf_zip_target(None, std::slice::from_ref(&b)).unwrap();
        assert_eq!(fallback, PathBuf::from("/tmp/dir2/b.zip"));
    }

    #[test]
    fn dir_items_match_detects_new_or_changed_files_and_ignores_identical() {
        let mk = |name: &str, size: u64, modified_secs: i64| crate::fs_ops::FileItem {
            name: name.to_string(),
            path: PathBuf::from(format!("/tmp/{name}")),
            is_dir: false,
            is_hidden: false,
            is_symlink: false,
            size,
            modified_secs,
            kind_label: "File".to_string(),
            extension: "txt".to_string(),
        };
        let a = vec![mk("a.txt", 10, 100), mk("b.txt", 20, 200)];
        let same = vec![mk("a.txt", 10, 100), mk("b.txt", 20, 200)];
        let resized = vec![mk("a.txt", 11, 100), mk("b.txt", 20, 200)];
        let added = vec![mk("a.txt", 10, 100), mk("b.txt", 20, 200), mk("c.txt", 0, 300)];

        assert!(super::dir_items_match(&a, &same));
        assert!(!super::dir_items_match(&a, &resized));
        assert!(!super::dir_items_match(&a, &added));
    }

    #[test]
    fn pane_state_history_back_and_forward_roundtrip() {
        let mut pane = super::PaneState::new(super::Location::Home);
        let settings = super::AppSettings::default();
        let d1 = PathBuf::from("/tmp/vektor_hist_nonexistent_1");
        let d2 = PathBuf::from("/tmp/vektor_hist_nonexistent_2");

        pane.navigate_to(super::Location::Folder(d1.clone()), &settings);
        pane.navigate_to(super::Location::Folder(d2.clone()), &settings);
        assert_eq!(pane.location, super::Location::Folder(d2.clone()));

        assert!(pane.go_back(&settings));
        assert_eq!(pane.location, super::Location::Folder(d1));

        assert!(pane.go_back(&settings));
        assert_eq!(pane.location, super::Location::Home);
        assert!(!pane.go_back(&settings));

        assert!(pane.go_forward(&settings));
        assert!(pane.go_forward(&settings));
        assert_eq!(pane.location, super::Location::Folder(d2));
        assert!(!pane.go_forward(&settings));
    }

    #[test]
    fn pane_matches_dirty_handles_overflow_and_canonical_match() {
        let mut set = HashSet::new();
        assert!(super::pane_matches_dirty(
            std::path::Path::new("/nonexistent_x"),
            &set,
            true
        ));
        assert!(!super::pane_matches_dirty(
            std::path::Path::new("/nonexistent_x"),
            &set,
            false
        ));

        let temp_canon = crate::fs_ops::strip_windows_verbatim(
            &std::fs::canonicalize(std::env::temp_dir()).unwrap(),
        );
        set.insert(temp_canon);
        assert!(super::pane_matches_dirty(&std::env::temp_dir(), &set, false));
        #[cfg(target_os = "windows")]
        {
            let lower_temp = PathBuf::from(
                std::env::temp_dir()
                    .to_string_lossy()
                    .to_ascii_lowercase(),
            );
            assert!(super::pane_matches_dirty(&lower_temp, &set, false));
        }
    }

    #[test]
    fn classify_fda_probes_covers_granted_denied_and_unknown() {
        use super::{FullDiskAccessState, classify_fda_probe_results};
        use std::io::ErrorKind;

        assert_eq!(
            classify_fda_probe_results([Err(ErrorKind::NotFound), Ok(())]),
            FullDiskAccessState::Granted
        );
        assert_eq!(
            classify_fda_probe_results([Err(ErrorKind::PermissionDenied), Err(ErrorKind::NotFound)]),
            FullDiskAccessState::Denied
        );
        assert_eq!(
            classify_fda_probe_results([Err(ErrorKind::NotFound), Err(ErrorKind::Other)]),
            FullDiskAccessState::Unknown
        );
    }

    #[test]
    fn background_click_clear_ignores_menu_close_click() {
        use super::should_clear_background_click;

        // Normal background click in tile view clears selection.
        assert!(should_clear_background_click(
            true, false, true, true, false, false, false, false, false, false
        ));
        // Clicking a context menu item closes the popup before tile background check runs:
        // selection MUST be preserved!
        assert!(!should_clear_background_click(
            true, false, true, true, true, false, true, false, false, false
        ));
        // Closing an open context menu with a click outside must also not wipe selection in that same click.
        assert!(!should_clear_background_click(
            true, false, true, true, true, false, false, false, false, false
        ));
    }

    #[test]
    fn custom_color_picker_hex_and_hsv_roundtrip() {
        use super::{hsv_to_rgb, parse_hex_rgb, rgb_to_hsv};

        assert_eq!(parse_hex_rgb("#9AD830"), Some([154, 216, 48]));
        assert_eq!(parse_hex_rgb("9ad830"), Some([154, 216, 48]));
        assert_eq!(parse_hex_rgb("#f80"), Some([255, 136, 0]));
        assert_eq!(parse_hex_rgb("xyz"), None);

        for sample in [[154, 216, 48], [59, 130, 246], [244, 63, 94], [0, 0, 0], [255, 255, 255]] {
            let (h, s, v) = rgb_to_hsv(sample);
            let round = hsv_to_rgb(h, s, v);
            for i in 0..3 {
                assert!((i16::from(sample[i]) - i16::from(round[i])).abs() <= 1);
            }
        }
    }

    #[test]
    fn compute_tile_metrics_scales_icon_and_name_lines() {
        use super::compute_tile_metrics;

        let compact = compute_tile_metrics(28, 14);
        assert_eq!(compact.icon_size, 28.0);
        assert_eq!(compact.name_max_lines, 1);

        let medium = compute_tile_metrics(38, 24);
        assert_eq!(medium.icon_size, 38.0);
        assert_eq!(medium.name_max_lines, 2);
        assert!(medium.card_size.y > compact.card_size.y);

        let large = compute_tile_metrics(64, 52);
        assert_eq!(large.icon_size, 64.0);
        assert_eq!(large.name_max_lines, 3);
        assert!(large.card_size.x > medium.card_size.x);
        assert!(large.card_size.y > medium.card_size.y);
    }

    #[test]
    fn parse_hex_rgb_rejects_non_ascii_3_or_6_byte_strings_without_panic() {
        use super::parse_hex_rgb;

        assert_eq!(parse_hex_rgb("яx"), None); // 3 UTF-8 bytes
        assert_eq!(parse_hex_rgb("при"), None); // 6 UTF-8 bytes
        assert_eq!(parse_hex_rgb("#яx"), None);
        assert_eq!(parse_hex_rgb("юникод"), None);
        assert_eq!(parse_hex_rgb("  #1a2B3c "), Some([0x1a, 0x2b, 0x3c]));
    }

    #[test]
    fn expand_tilde_expands_home_and_keeps_literal_paths() {
        use super::expand_tilde;

        if let Some(home) = dirs::home_dir() {
            assert_eq!(expand_tilde("~"), home);
            assert_eq!(expand_tilde("~/Downloads"), home.join("Downloads"));
        }
        assert_eq!(expand_tilde("~user/file"), PathBuf::from("~user/file"));
        assert_eq!(expand_tilde("/tmp/plain"), PathBuf::from("/tmp/plain"));
    }

    #[test]
    fn truncate_text_respects_unicode_char_boundaries() {
        use super::truncate_text;

        assert_eq!(truncate_text("Привет", 3), "Привет");
        assert_eq!(truncate_text("ПриветМир", 6), "При...");
        assert_eq!(truncate_text("abc", 10), "abc");
    }

    #[test]
    fn format_count_inserts_space_thousands_separators() {
        use super::format_count;

        assert_eq!(format_count(0), "0");
        assert_eq!(format_count(999), "999");
        assert_eq!(format_count(1_000), "1 000");
        assert_eq!(format_count(1_234_567), "1 234 567");
    }

    #[test]
    fn archive_virtual_key_formats_distinct_archive_and_inner_paths() {
        use super::archive_virtual_key;

        let p = std::path::Path::new("/tmp/a.zip");
        let k1 = archive_virtual_key(p, "dir/a.txt");
        let k2 = archive_virtual_key(p, "dir/b.txt");
        assert_ne!(k1, k2);
        assert!(k1.to_string_lossy().contains("vektor-arc://"));
    }

    #[test]
    fn merge_shelf_paths_dedups_and_enforces_cap() {
        let mut shelf = Vec::new();
        let added = merge_shelf_paths(
            &mut shelf,
            &[
                PathBuf::from(""),
                PathBuf::from("/tmp/x"),
                PathBuf::from("/tmp/x"),
                PathBuf::from("/tmp/y"),
            ],
        );
        assert_eq!(added, 2);
        assert_eq!(shelf.len(), 2);

        let extra: Vec<PathBuf> = (0..600)
            .map(|i| PathBuf::from(format!("/tmp/cap_{i}")))
            .collect();
        merge_shelf_paths(&mut shelf, &extra);
        assert_eq!(shelf.len(), super::MAX_SHELF_ITEMS);
    }

    #[test]
    fn pane_state_caps_history_at_128_and_clears_selection() {
        use super::{Location, PaneState};

        let settings = crate::settings::AppSettings::default();
        let mut pane = PaneState::new(Location::Home);
        pane.selected.insert(PathBuf::from("/tmp/sel"));
        for i in 0..160 {
            pane.navigate_to(Location::Folder(PathBuf::from(format!("/tmp/d_{i}"))), &settings);
        }
        assert_eq!(pane.history.len(), 128);
        assert_eq!(pane.history_idx, 127);
        assert!(pane.selected.is_empty());
    }

    #[test]
    fn pane_state_navigating_after_back_truncates_forward_stack() {
        use super::{Location, PaneState};

        let settings = crate::settings::AppSettings::default();
        let mut pane = PaneState::new(Location::Home);
        let d1 = std::env::temp_dir();
        let d2 = PathBuf::from("/");
        pane.navigate_to(Location::Folder(d1), &settings);
        pane.navigate_to(Location::Folder(d2.clone()), &settings);
        assert!(pane.go_back(&settings));
        pane.navigate_to(Location::Archive {
            archive: PathBuf::from("/tmp/x.zip"),
            inner: String::new(),
        }, &settings);
        assert!(!pane.go_forward(&settings));
        assert_ne!(pane.location, Location::Folder(d2));
    }

    #[test]
    fn apply_click_selection_single_and_ctrl_toggle_behavior() {
        let items = vec![
            PathBuf::from("/a"),
            PathBuf::from("/b"),
            PathBuf::from("/c"),
        ];
        let mut sel = HashSet::new();
        let mut anchor = None;

        apply_click_selection(&items, &mut sel, &mut anchor, &items[1], false, false);
        assert_eq!(sel.len(), 1);
        assert!(sel.contains(&items[1]));

        apply_click_selection(&items, &mut sel, &mut anchor, &items[0], true, false);
        assert_eq!(sel.len(), 2);

        apply_click_selection(&items, &mut sel, &mut anchor, &items[1], true, false);
        assert_eq!(sel.len(), 1);
        assert!(!sel.contains(&items[1]));
    }

    #[test]
    fn apply_click_selection_shift_with_ctrl_unions_range_with_existing() {
        let items = vec![
            PathBuf::from("/0"),
            PathBuf::from("/1"),
            PathBuf::from("/2"),
            PathBuf::from("/3"),
        ];
        let mut sel = HashSet::new();
        sel.insert(items[0].clone());
        let mut anchor = Some(items[1].clone());

        apply_click_selection(&items, &mut sel, &mut anchor, &items[3], true, true);
        assert!(sel.contains(&items[0]));
        assert!(sel.contains(&items[1]));
        assert!(sel.contains(&items[2]));
        assert!(sel.contains(&items[3]));
    }

    #[test]
    fn compute_tile_metrics_clamps_out_of_range_inputs() {
        use super::compute_tile_metrics;

        let tiny = compute_tile_metrics(4, 1);
        let floor = compute_tile_metrics(24, 10);
        assert_eq!(tiny.icon_size, floor.icon_size);
        assert_eq!(tiny.card_size, floor.card_size);

        let huge = compute_tile_metrics(500, 999);
        let ceil = compute_tile_metrics(72, 64);
        assert_eq!(huge.icon_size, ceil.icon_size);
        assert_eq!(huge.card_size, ceil.card_size);
    }

    #[test]
    fn dir_items_match_detects_size_and_mtime_diffs() {
        use super::dir_items_match;
        use crate::fs_ops::FileItem;

        let mk = |size, modified_secs| FileItem {
            name: String::from("a.txt"),
            path: PathBuf::from("/tmp/a.txt"),
            is_dir: false,
            is_hidden: false,
            is_symlink: false,
            size,
            modified_secs,
            kind_label: String::from("TXT"),
            extension: String::from("txt"),
        };
        assert!(dir_items_match(&[mk(10, 5)], &[mk(10, 5)]));
        assert!(!dir_items_match(&[mk(10, 5)], &[mk(11, 5)]));
        assert!(!dir_items_match(&[mk(10, 5)], &[mk(10, 6)]));
    }

    #[test]
    fn shelf_zip_target_increments_when_shelf_zip_exists() {
        let base = std::env::temp_dir().join(format!("vektor_shzip_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let first = base.join("Shelf.zip");
        std::fs::write(&first, b"existing").unwrap();

        let next = shelf_zip_target(Some(&base), &[PathBuf::from("/tmp/item")]).unwrap();
        assert_ne!(next, first);
        assert_eq!(next.parent(), Some(base.as_path()));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn remove_shelf_paths_removes_only_matching_entries() {
        let mut shelf = vec![
            PathBuf::from("/tmp/1"),
            PathBuf::from("/tmp/2"),
            PathBuf::from("/tmp/3"),
        ];
        remove_shelf_paths(&mut shelf, &[PathBuf::from("/tmp/2")]);
        assert_eq!(shelf, vec![PathBuf::from("/tmp/1"), PathBuf::from("/tmp/3")]);
    }

    #[test]
    fn unavailable_fallback_returns_home_for_ejected_volume_and_parent_for_subfolders() {
        use super::{Location, PaneState, resolve_unavailable_fallback};

        let base = std::env::temp_dir().join(format!("vektor_unavail_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let vanished = base.join("deleted_sub").join("nested");
        assert_eq!(
            resolve_unavailable_fallback(&Location::Folder(vanished.clone())),
            Location::Folder(base.clone())
        );

        let vanished_arc = base.join("gone.zip");
        assert_eq!(
            resolve_unavailable_fallback(&Location::Archive {
                archive: vanished_arc,
                inner: String::from("docs"),
            }),
            Location::Folder(base.clone())
        );

        #[cfg(target_os = "macos")]
        {
            let ejected = PathBuf::from("/Volumes/DefinitelyEjectedTestVolume999/Sub");
            assert_eq!(
                resolve_unavailable_fallback(&Location::Folder(ejected)),
                Location::Home
            );
        }

        let mut pane = PaneState::new(Location::Folder(vanished));
        let settings = crate::settings::AppSettings::default();
        assert!(pane.recover_from_unavailable(&settings));
        assert_eq!(pane.location, Location::Folder(base.clone()));
        assert!(pane.last_dir_error.is_none());

        let _ = std::fs::remove_dir_all(&base);
    }
}
