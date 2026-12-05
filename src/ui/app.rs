use crate::archive;
use crate::dnd::{self, AppChoice};
use crate::drives::{self, DriveInfo, StandardFolder, format_bytes_localized, localized_folder_name};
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
    AccentPreset, AppSettings, AutoUpdateMode, Language, RowDensity, SearchScope, SortField,
    StartView, ThemeMode, ViewMode,
};
use crate::ui::icons;
use crate::ui::theme::{Palette, apply_theme, resolve_accent_color};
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

    fn title(&self, is_ru: bool) -> String {
        match &self.location {
            Location::Home => {
                if is_ru {
                    String::from("Главная")
                } else {
                    String::from("Home")
                }
            }
            Location::Folder(p) => localized_folder_name(p, is_ru),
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

    fn title(&self, is_ru: bool) -> String {
        self.active().title(is_ru)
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
    CopyOrCut { op: ClipboardOp, path: PathBuf },
    Duplicate(PathBuf),
    CompressZip(PathBuf),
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
enum ModalState {
    None,
    NewFolder { parent: PathBuf, name: String },
    NewFile { parent: PathBuf, name: String },
    Rename { target: PathBuf, new_name: String },
    BatchRename { targets: Vec<PathBuf>, opts: BatchRenameOptions },
    OpenWith { target: PathBuf, cmd: String },
    ConfirmDelete { paths: Vec<PathBuf>, permanent: bool },
    Properties(ItemProperties),
    Settings,
}

pub struct VektorApp {
    settings: AppSettings,
    index_mgr: IndexManager,
    job_mgr: JobManager,
    preview: PreviewManager,
    os_icons: OsIconCache,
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
    clipboard: Option<FileClipboard>,
    clipboard_os_snapshot: Vec<PathBuf>,
    os_clipboard_has_files: bool,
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
    marquee: Option<MarqueeDrag>,
    marquee_candidate: Option<MarqueeCandidate>,
    internal_drag: Option<InternalDrag>,
    drop_hover_dir: Option<PathBuf>,
    pane_drop_zones: [Option<(ActivePane, egui::Rect, PathBuf)>; 2],
    open_with_cache: Option<(PathBuf, Vec<AppChoice>)>,
    pending_open_with_picker: Option<PathBuf>,
    archive_temp_dir: PathBuf,
}

impl VektorApp {
    pub fn new(cc: &eframe::CreationContext<'_>, initial_path: Option<PathBuf>) -> Self {
        configure_fonts(&cc.egui_ctx);
        let settings = AppSettings::load();
        apply_theme(&cc.egui_ctx, settings.theme, settings.accent);

        let mut initial_select: Option<PathBuf> = None;
        let start_loc = if let Some(raw_p) = initial_path {
            let p = std::fs::canonicalize(&raw_p).unwrap_or_else(|_| {
                if raw_p.is_absolute() {
                    raw_p
                } else {
                    std::env::current_dir()
                        .map(|cwd| cwd.join(&raw_p))
                        .unwrap_or(raw_p)
                }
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
        updater.maybe_schedule_startup_check(settings.auto_update, settings.last_update_check_secs);
        let update_status = updater.status();
        let initial_os_clip = dnd::get_clipboard_files();

        Self {
            settings,
            index_mgr,
            job_mgr: JobManager::new(),
            preview: PreviewManager::new(),
            os_icons: OsIconCache::new(),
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
            clipboard: None,
            clipboard_os_snapshot: Vec::new(),
            os_clipboard_has_files: !initial_os_clip.is_empty(),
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
            marquee: None,
            marquee_candidate: None,
            internal_drag: None,
            drop_hover_dir: None,
            pane_drop_zones: [None, None],
            open_with_cache: None,
            pending_open_with_picker: None,
            archive_temp_dir: crate::settings::app_data_dir()
                .join("tmp")
                .join(format!("arc_{}", std::process::id())),
        }
    }

    fn is_ru(&self) -> bool {
        self.settings.language == Language::Ru
    }

    fn t<'a>(&self, ru: &'a str, en: &'a str) -> &'a str {
        if self.is_ru() { ru } else { en }
    }

    fn set_notice(&mut self, msg: impl Into<String>, is_error: bool) {
        self.status_notice = Some((msg.into(), is_error, Instant::now()));
    }

    fn trigger_update_restart(&mut self, ctx: &Context) {
        match self.updater.apply_ready_update(true) {
            Ok(true) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Ok(false) => self.set_notice(
                self.t("Обновление еще не готово", "Update is not ready yet"),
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
        self.drives = drives::list_drives();
        let tab = &mut self.tabs[self.active_tab];
        tab.last_search_key.clear();
        tab.cached_candidates_filter_key.clear();
        tab.cached_candidates = Arc::new(Vec::new());
        reload_pane_dir(&mut tab.left, &self.settings);
        if let Some(ref mut right) = tab.right {
            reload_pane_dir(right, &self.settings);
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

    fn toggle_preview(&mut self) {
        if self.preview.open {
            self.preview.close();
            return;
        }
        if let Some(path) = self.current_preview_candidate() {
            self.preview.open = true;
            self.preview.request_for(path);
        } else {
            self.preview.open = true;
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
        } else {
            self.clipboard_os_snapshot.clear();
        }
        self.clipboard = Some(FileClipboard { op, paths });
        let msg = match (op, self.is_ru()) {
            (ClipboardOp::Copy, true) => format!("Скопировано объектов: {count}"),
            (ClipboardOp::Copy, false) => format!("Copied {count} item(s)"),
            (ClipboardOp::Cut, true) => format!("Вырезано объектов: {count}"),
            (ClipboardOp::Cut, false) => format!("Cut {count} item(s)"),
        };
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
        self.job_mgr.spawn_paste(clip, dest);
        if is_cut {
            self.clipboard = None;
            self.clipboard_os_snapshot.clear();
        }
    }

    fn request_properties(&mut self, path: PathBuf) {
        self.pending_props = Some(jobs::spawn_inspect_properties(path));
    }

    fn undo_last_rename(&mut self) {
        let Some(batch) = self.rename_undo_stack.pop() else {
            return;
        };
        let mut restored_paths = Vec::with_capacity(batch.len());
        let mut undone_reversed = Vec::with_capacity(batch.len());
        let mut err_msg = None;
        for (current_path, original_path) in batch.into_iter().rev() {
            match fs_ops::undo_rename(&current_path, &original_path) {
                Ok(restored) => {
                    undone_reversed.push((current_path, original_path));
                    restored_paths.push(restored);
                }
                Err(e) => {
                    err_msg = Some(e);
                    break;
                }
            }
        }
        if let Some(e) = err_msg {
            // Roll back partial undo on conflict so undo stack stays consistent.
            for (prev_cur, prev_orig) in undone_reversed.into_iter().rev() {
                let _ = fs_ops::undo_rename(&prev_orig, &prev_cur);
            }
            self.set_notice(e, true);
            return;
        }
        self.refresh_all_folder_tabs();
        if let Some(first) = restored_paths.first().cloned() {
            let pane = self.tabs[self.active_tab].active_mut();
            pane.selected = restored_paths.into_iter().collect();
            pane.selection_anchor = Some(first.clone());
            if self.preview.open {
                self.preview.request_for(first);
            }
        }
        self.set_notice(self.t("Переименование отменено", "Rename undone"), false);
    }

    fn move_selection_by(&mut self, delta: isize) {
        let tab = &mut self.tabs[self.active_tab];
        let mut newly_selected: Option<PathBuf> = None;

        if !tab.search_query.trim().is_empty() {
            if let Some(ref resp) = tab.search_response
                && !resp.hits.is_empty()
            {
                let cur_idx = tab
                    .search_selected
                    .as_ref()
                    .and_then(|p| resp.hits.iter().position(|h| &h.full_path == p));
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
                let cur_idx = pane
                    .items
                    .iter()
                    .position(|it| pane.selected.contains(&it.path));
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
            if self.preview.open {
                self.preview.request_for(p);
            }
        }
    }

    fn open_modal(&mut self, modal: ModalState) {
        self.focus_modal_next = matches!(
            modal,
            ModalState::NewFolder { .. }
                | ModalState::NewFile { .. }
                | ModalState::Rename { .. }
                | ModalState::OpenWith { .. }
        );
        self.modal = modal;
    }

    fn poll_background_work(&mut self, ctx: &Context) {
        let mut any_pending = false;

        for tab in &mut self.tabs {
            any_pending |= poll_pane_read(&mut tab.left);
            if let Some(ref mut right) = tab.right {
                any_pending |= poll_pane_read(right);
            }
            if let Some(ref ps) = tab.pending_search {
                if !ps.done.load(Ordering::Acquire) {
                    any_pending = true;
                } else if let Some(finished) = tab.pending_search.take()
                    && finished.generation == tab.search_gen
                    && !finished.cancel.load(Ordering::Relaxed)
                    && let Ok(mut guard) = finished.result.lock()
                    && let Some((resp, new_cands)) = guard.take()
                {
                    tab.search_response = Some(resp);
                    tab.last_search_key = finished.key;
                    tab.last_index_gen = finished.index_gen;
                    tab.cached_candidates_raw = finished.raw_query;
                    tab.cached_candidates_filter_key = finished.base_filter_key;
                    tab.cached_candidates = Arc::new(new_cands);
                    tab.cached_content_mode = tab.search_content_mode;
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
            let is_ru = self.is_ru();
            self.refresh_all_folder_tabs();
            let mut had_delete_or_move = false;
            for job in completed {
                if matches!(job.kind, JobKind::Delete | JobKind::Trash | JobKind::Move) {
                    had_delete_or_move = true;
                }
                let err_opt = job.error.lock().ok().and_then(|mut g| g.take());
                if let Some(err) = err_opt {
                    let msg = if err == "Cancelled" {
                        if is_ru {
                            format!("Отменено: {}", job.label)
                        } else {
                            format!("Cancelled: {}", job.label)
                        }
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
                    let verb = match (job.kind, is_ru) {
                        (JobKind::Copy, true) => "Скопировано",
                        (JobKind::Copy, false) => "Copied",
                        (JobKind::Move, true) => "Перемещено",
                        (JobKind::Move, false) => "Moved",
                        (JobKind::Trash, true) => "Перемещено в корзину",
                        (JobKind::Trash, false) => "Moved to trash",
                        (JobKind::Delete, true) => "Удалено",
                        (JobKind::Delete, false) => "Deleted",
                        (JobKind::Compress, true) => "Сжато",
                        (JobKind::Compress, false) => "Compressed",
                        (JobKind::Extract, true) => "Распаковано",
                        (JobKind::Extract, false) => "Extracted",
                    };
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
                        self.preview.request_for(next_p);
                    } else {
                        self.preview.clear_content();
                    }
                }
            }
        }

        if any_pending || self.job_mgr.has_active() {
            let delay_ms = if self.preview.open && self.preview.media.status.playing {
                33
            } else {
                60
            };
            ctx.request_repaint_after(Duration::from_millis(delay_ms));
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
        let cancel_c = Arc::clone(&cancel);
        let done_c = Arc::clone(&done);
        let res_c = Arc::clone(&result);

        std::thread::spawn(move || {
            if let Ok(guard) = idx_arc.read()
                && !cancel_c.load(Ordering::Relaxed)
            {
                let outcome = search::execute_search_with_candidates(
                    &guard,
                    &query,
                    candidates_arc.as_deref().map(|v| v.as_slice()),
                    Some(&cancel_c),
                );
                if !cancel_c.load(Ordering::Relaxed)
                    && let Ok(mut out) = res_c.lock()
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
            pdf_prev,
            pdf_next,
        ) = ctx.input(|i| {
            let cmd = i.modifiers.command;
            let shift = i.modifiers.shift;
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
                i.key_pressed(Key::F5),
                i.key_pressed(Key::Escape),
                !wants_kb && i.key_pressed(Key::Space),
                !wants_kb && i.key_pressed(Key::ArrowDown),
                !wants_kb && i.key_pressed(Key::ArrowUp),
                !wants_kb && i.key_pressed(Key::Enter),
                !wants_kb && i.key_pressed(Key::Backspace),
                !wants_kb && shift && i.key_pressed(Key::Delete),
                !wants_kb && !shift && i.key_pressed(Key::Delete),
                !wants_kb && (i.key_pressed(Key::ArrowLeft) || i.key_pressed(Key::PageUp)),
                !wants_kb && (i.key_pressed(Key::ArrowRight) || i.key_pressed(Key::PageDown)),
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
                name: String::from(self.t("Новая папка", "New Folder")),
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
                    self.navigate_to(Location::Archive {
                        archive: target,
                        inner: String::new(),
                    });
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

impl eframe::App for VektorApp {
    fn on_exit(&mut self) {
        let _ = std::fs::remove_dir_all(&self.archive_temp_dir);
        if self.settings.auto_update == AutoUpdateMode::Auto {
            let _ = self.updater.apply_ready_update(false);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.drop_hover_dir = None;
        self.pane_drop_zones = [None, None];
        let focused_now = ctx.input(|i| i.focused);
        if focused_now && !self.was_window_focused {
            self.refresh_os_clipboard_flag();
        }
        self.was_window_focused = focused_now;
        if !self.fonts_configured {
            configure_fonts(&ctx);
            self.fonts_configured = true;
        }
        let palette = apply_theme(&ctx, self.settings.theme, self.settings.accent);

        if self.last_drive_refresh.elapsed() >= Duration::from_secs(5) {
            self.drives = drives::list_drives();
            self.last_drive_refresh = Instant::now();
        }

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
                    let is_ru = self.is_ru();
                    let tab_count = self.tabs.len();
                    let mut switch_to = None;
                    let mut close_idx = None;

                    for i in 0..tab_count {
                        let is_active = i == self.active_tab;
                        let title = self.tabs[i].title(is_ru);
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
                    }
                    if let Some(i) = close_idx {
                        self.close_tab(i);
                    }

                    if ui
                        .button(RichText::new("+").size(13.5))
                        .on_hover_text(self.t("Новая вкладка (Ctrl/Cmd+T)", "New tab (Ctrl/Cmd+T)"))
                        .clicked()
                    {
                        self.open_new_tab(Location::Home);
                    }

                    let mut trigger_restart = false;
                    let mut trigger_download = false;
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let settings_lbl = self.t("Настройки", "Settings");
                        if toolbar_chip(
                            ui,
                            p,
                            matches!(self.modal, ModalState::Settings),
                            settings_lbl,
                            icons::draw_gear_icon,
                        )
                        .clicked()
                        {
                            self.modal = ModalState::Settings;
                        }
                        match &self.update_status {
                            UpdateStatus::ReadyToInstall { version } => {
                                let label = format!(
                                    "{} v{version}",
                                    self.t("Обновить до", "Update to")
                                );
                                if ui
                                    .button(RichText::new(label).color(p.accent))
                                    .on_hover_text(self.t(
                                        "Установить скачанное обновление и перезапустить",
                                        "Install downloaded update and restart",
                                    ))
                                    .clicked()
                                {
                                    trigger_restart = true;
                                }
                            }
                            UpdateStatus::Available { version, .. } => {
                                let label = format!(
                                    "{} v{version}",
                                    self.t("Скачать", "Download")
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
                    let active_pane = self.tabs[self.active_tab].active();
                    let can_back = active_pane.history_idx > 0;
                    let can_fwd = active_pane.history_idx + 1 < active_pane.history.len();
                    let can_up = !matches!(active_pane.location, Location::Home);

                    if icon_button(ui, p, can_back, self.t("Назад", "Back"), icons::draw_arrow_left) {
                        self.go_back();
                    }
                    if icon_button(ui, p, can_fwd, self.t("Вперед", "Forward"), icons::draw_arrow_right) {
                        self.go_forward();
                    }
                    if icon_button(
                        ui,
                        p,
                        can_up,
                        self.t("Вверх (Backspace)", "Up (Backspace)"),
                        icons::draw_arrow_up,
                    ) {
                        self.go_up();
                    }
                    if icon_button(
                        ui,
                        p,
                        true,
                        self.t("Обновить (F5)", "Refresh (F5)"),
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
                        let scope_lbl = match (self.settings.search_scope, self.is_ru()) {
                            (SearchScope::AllIndexed, true) => "Все диски",
                            (SearchScope::AllIndexed, false) => "All drives",
                            (SearchScope::CurrentFolder, true) => "Эта папка",
                            (SearchScope::CurrentFolder, false) => "This folder",
                        };
                        if ui
                            .button(scope_lbl)
                            .on_hover_text(self.t(
                                "Где искать: все диски или текущая папка",
                                "Where to search: all indexed drives or current folder",
                            ))
                            .clicked()
                        {
                            self.settings.search_scope = match self.settings.search_scope {
                                SearchScope::AllIndexed => SearchScope::CurrentFolder,
                                SearchScope::CurrentFolder => SearchScope::AllIndexed,
                            };
                            self.save_settings();
                            self.tabs[self.active_tab].last_search_key.clear();
                        }

                        let content_lbl = if self.is_ru() {
                            "Внутри файлов"
                        } else {
                            "Inside files"
                        };
                        if ui
                            .selectable_label(
                                self.tabs[self.active_tab].search_content_mode,
                                content_lbl,
                            )
                            .on_hover_text(self.t(
                                "Искать текст внутри файлов (или используйте in:\"фраза\")",
                                "Search inside file contents (or use in:\"phrase\")",
                            ))
                            .clicked()
                        {
                            let tab = &mut self.tabs[self.active_tab];
                            tab.search_content_mode = !tab.search_content_mode;
                            tab.last_search_key.clear();
                        }

                        let type_lbl = match (self.tabs[self.active_tab].search_type, self.is_ru()) {
                            (SearchTypeFilter::All, true) => "Тип: Все",
                            (SearchTypeFilter::All, false) => "Type: All",
                            (SearchTypeFilter::FilesOnly, true) => "Только файлы",
                            (SearchTypeFilter::FilesOnly, false) => "Files only",
                            (SearchTypeFilter::FoldersOnly, true) => "Только папки",
                            (SearchTypeFilter::FoldersOnly, false) => "Dirs only",
                        };
                        if ui
                            .button(type_lbl)
                            .on_hover_text(self.t(
                                "Фильтр по типу: все, только файлы или только папки",
                                "Filter by kind: all, files only, or folders only",
                            ))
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

                        let hint = self.t("Поиск...", "Search...");
                        let tip = self.t(
                            "Поиск (Ctrl/Cmd+F). ^начало, *.ext, ext:rs,md, size:>10mb, modified:7d, is:file, in:\"текст\"",
                            "Search (Ctrl/Cmd+F). ^prefix, *.ext, ext:rs,md, size:>10mb, modified:7d, is:file, in:\"text\"",
                        );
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
                let is_ru = self.is_ru();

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
                let need_right_w = if in_folder { 395.0 } else { 205.0 };

                let mut actions_inline = false;
                let mut right_inline = false;

                ui.horizontal(|ui| {
                    let mut changed_view_opts = false;

                    if ui
                        .checkbox(
                            &mut self.settings.show_hidden,
                            if is_ru { "Скрытые" } else { "Hidden" },
                        )
                        .changed()
                    {
                        changed_view_opts = true;
                    }
                    if ui
                        .checkbox(
                            &mut self.settings.show_extensions,
                            if is_ru { "Расширения" } else { "Extensions" },
                        )
                        .changed()
                    {
                        changed_view_opts = true;
                    }
                    if ui
                        .checkbox(
                            &mut self.settings.folders_first,
                            if is_ru { "Папки сверху" } else { "Folders first" },
                        )
                        .changed()
                    {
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
                        if is_ru { "Список" } else { "List" },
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
                        if is_ru { "Плитка" } else { "Tiles" },
                        icons::draw_tiles_icon,
                    )
                    .clicked()
                    {
                        self.settings.view_mode = ViewMode::Tiles;
                        self.save_settings();
                    }

                    ui.separator();

                    let sort_label = match (self.settings.sort_by, is_ru) {
                        (SortField::Name, true) => "Имя",
                        (SortField::Name, false) => "Name",
                        (SortField::Size, true) => "Размер",
                        (SortField::Size, false) => "Size",
                        (SortField::Modified, true) => "Дата",
                        (SortField::Modified, false) => "Date",
                        (SortField::Kind, true) => "Тип",
                        (SortField::Kind, false) => "Type",
                    };
                    let dir_mark = if self.settings.sort_asc { "^" } else { "v" };
                    egui::ComboBox::from_id_salt("sort_combo")
                        .selected_text(format!("{sort_label} {dir_mark}"))
                        .width(86.0)
                        .show_ui(ui, |ui| {
                            for (field, ru_name, en_name) in [
                                (SortField::Name, "Имя", "Name"),
                                (SortField::Size, "Размер", "Size"),
                                (SortField::Modified, "Дата", "Date"),
                                (SortField::Kind, "Тип", "Type"),
                            ] {
                                let label = if is_ru { ru_name } else { en_name };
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
                        self.render_action_bar_context_buttons(ui, is_ru);
                    }

                    right_inline = ui.available_width() >= need_right_w;
                    if right_inline {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            self.render_action_bar_right_toggles(ui, p, is_ru, true);
                        });
                    }
                });

                if (has_context_actions && !actions_inline) || !right_inline {
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        if has_context_actions && !actions_inline {
                            self.render_action_bar_context_buttons(ui, is_ru);
                        }
                        if !right_inline {
                            if has_context_actions && !actions_inline {
                                ui.separator();
                            }
                            self.render_action_bar_right_toggles(ui, p, is_ru, false);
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

    fn render_action_bar_context_buttons(&mut self, ui: &mut egui::Ui, is_ru: bool) {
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
                .button(if is_ru { "+ Папка" } else { "+ Folder" })
                .clicked()
            {
                self.open_modal(ModalState::NewFolder {
                    parent: cur.clone(),
                    name: String::from(if is_ru {
                        "Новая папка"
                    } else {
                        "New Folder"
                    }),
                });
            }
            if ui
                .button(if is_ru { "+ Файл" } else { "+ File" })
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
                if is_ru { "Размеры..." } else { "Sizing..." }
            } else if is_ru {
                "Размеры папок"
            } else {
                "Folder sizes"
            };
            if ui
                .selectable_label(scanning_sizes, sizes_lbl)
                .on_hover_text(if is_ru {
                    "Посчитать размер всех подпапок в фоне"
                } else {
                    "Calculate subfolder disk sizes in background"
                })
                .clicked()
            {
                self.start_folder_size_scan();
            }
        } else if !search_active
            && let Location::Archive { ref archive, .. } =
                self.tabs[self.active_tab].active().location.clone()
        {
            if ui
                .button(if is_ru {
                    "Распаковать архив"
                } else {
                    "Extract archive"
                })
                .clicked()
            {
                let dest = archive::default_extract_subdir(archive);
                self.job_mgr.spawn_extract(archive.clone(), dest);
            }
            if ui
                .button(if is_ru {
                    "Открыть системно"
                } else {
                    "Open with OS"
                })
                .clicked()
                && let Err(e) = fs_ops::open_with_system(archive)
            {
                self.set_notice(e, true);
            }
        }
        if has_sel && (!in_archive || search_active) {
            if ui.button(if is_ru { "Копировать" } else { "Copy" }).clicked() {
                self.copy_selected(ClipboardOp::Copy);
            }
            if ui.button(if is_ru { "Вырезать" } else { "Cut" }).clicked() {
                self.copy_selected(ClipboardOp::Cut);
            }
            if ui.button(if is_ru { "В корзину" } else { "Trash" }).clicked() {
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
            && ui.button(if is_ru { "Вставить" } else { "Paste" }).clicked()
        {
            self.paste_into_active();
        }
    }

    fn render_action_bar_right_toggles(
        &mut self,
        ui: &mut egui::Ui,
        p: &Palette,
        is_ru: bool,
        rtl_order: bool,
    ) {
        #[derive(Clone, Copy)]
        enum RightToggle {
            Preview,
            Split,
            Terminal,
            Pin,
        }
        let order: &[RightToggle] = if rtl_order {
            &[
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
            ]
        };
        let active_dir = self.active_folder_path();
        for &item in order {
            match item {
                RightToggle::Preview => {
                    let preview_active = self.preview.open;
                    if toolbar_chip(
                        ui,
                        p,
                        preview_active,
                        if is_ru { "Превью" } else { "Preview" },
                        icons::draw_preview_icon,
                    )
                    .on_hover_text(if is_ru {
                        "Быстрый просмотр (Пробел)"
                    } else {
                        "Quick Preview (Space)"
                    })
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
                        if is_ru { "2 панели" } else { "Split" },
                        icons::draw_split_icon,
                    )
                    .on_hover_text(if is_ru {
                        "Двухпанельный режим (Ctrl/Cmd+\\)"
                    } else {
                        "Split View (Ctrl/Cmd+\\)"
                    })
                    .clicked()
                    {
                        self.toggle_split_view();
                    }
                }
                RightToggle::Terminal => {
                    if let Some(cur) = active_dir.as_ref()
                        && ui.button(if is_ru { "Терминал" } else { "Terminal" }).clicked()
                        && let Err(e) = fs_ops::open_in_terminal(cur)
                    {
                        self.set_notice(e, true);
                    }
                }
                RightToggle::Pin => {
                    if let Some(cur) = active_dir.as_ref() {
                        let is_pinned = self.settings.pinned_folders.contains(cur);
                        let pin_lbl = if is_pinned {
                            if is_ru { "В избранном" } else { "Pinned" }
                        } else if is_ru {
                            "В избранное"
                        } else {
                            "Pin"
                        };
                        let pin_tip = if is_pinned {
                            if is_ru {
                                "Убрать папку из избранного"
                            } else {
                                "Unpin folder from Favorites"
                            }
                        } else if is_ru {
                            "Закрепить папку в избранном"
                        } else {
                            "Pin folder to Favorites"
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
            let hint = self.t("Введите путь...", "Enter path...").to_string();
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
                            self.t("Путь не найден", "Path not found"),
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
                let is_ru = self.is_ru();
                let loc = self.tabs[self.active_tab].active().location.clone();
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    if let Some(hit) = render_breadcrumbs_tail(
                        ui,
                        p,
                        is_ru,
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
                        let edit_tip = if is_ru {
                            "Нажмите, чтобы скопировать или изменить путь (Ctrl/Cmd+L)"
                        } else {
                            "Click to copy or edit path (Ctrl/Cmd+L)"
                        };
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(if is_ru { "Путь" } else { "Edit" })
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
                let is_ru = self.is_ru();
                ScrollArea::vertical().show(ui, |ui| {
                    let active_loc = self.tabs[self.active_tab].active().location.clone();
                    let is_home = matches!(active_loc, Location::Home)
                        && self.tabs[self.active_tab].search_query.is_empty();
                    if sidebar_row(
                        ui,
                        p,
                        is_home,
                        false,
                        self.t("Главная", "Home"),
                        |painter, rect| icons::draw_home_icon(painter, rect, p.accent),
                    )
                    .clicked()
                    {
                        self.navigate_to(Location::Home);
                    }

                    let pinned_clone = self.settings.pinned_folders.clone();
                    if !pinned_clone.is_empty() {
                        ui.add_space(12.0);
                        ui.label(
                            RichText::new(self.t("Избранное", "Pinned"))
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
                            let name = localized_folder_name(pf, is_ru);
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
                            icons::draw_star_icon(ui.painter(), icon_rect, p.accent);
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
                                    self.t("Убрать из избранного", "Unpin"),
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
                        RichText::new(self.t("Папки", "Folders"))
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
                        let title = localized_folder_name(&sf.path, is_ru);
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
                            self.navigate_to(Location::Folder(sf.path));
                        }
                    }
                    if let Some(sd) = std_drop_candidate {
                        self.drop_hover_dir = Some(sd);
                    }

                    ui.add_space(12.0);
                    ui.label(
                        RichText::new(self.t("Диски", "Drives"))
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
                        ui.painter().text(
                            rect.min + Vec2::new(28.0, 10.0),
                            egui::Align2::LEFT_CENTER,
                            &d.name,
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

                        if resp.clicked() {
                            self.navigate_to(Location::Folder(d.mount_point));
                        }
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
        let is_ru = self.is_ru();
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
                            String::from(if is_ru { "Предпросмотр" } else { "Preview" })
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
                        RichText::new(if is_ru { "Загрузка..." } else { "Loading..." })
                            .color(p.text_secondary),
                    );
                    return;
                }

                let meta_opt = self.preview.meta.clone();
                let syntax_theme = crate::syntax::HighlightTheme::from_palette(
                    p,
                    matches!(self.settings.theme, ThemeMode::Dark),
                );
                let Some(ref data) = self.preview.data else {
                    ui.add_space(12.0);
                    ui.label(
                        RichText::new(if is_ru {
                            "Выберите файл для просмотра"
                        } else {
                            "Select a file to preview"
                        })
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
                            if is_ru { "Разрешение" } else { "Resolution" },
                            res_val,
                        )];
                        if let Some(ref meta) = meta_opt {
                            render_preview_meta_card(
                                ui,
                                p,
                                is_ru,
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
                                if is_ru { "Строк" } else { "Lines" },
                                format_bytes_localized(*total_bytes, is_ru),
                                format_timestamp(meta.modified_secs),
                            )
                        } else {
                            format!(
                                "{}  |  {}: {line_lbl}",
                                encoding,
                                if is_ru { "Строк" } else { "Lines" },
                            )
                        };
                        ui.label(RichText::new(summary).size(11.0).color(p.text_secondary));
                        if *truncated {
                            ui.label(
                                RichText::new(if is_ru {
                                    format!(
                                        "Показаны первые 64 КБ из {}",
                                        format_bytes_localized(*total_bytes, true)
                                    )
                                } else {
                                    format!(
                                        "Showing first 64 KB of {}",
                                        format_bytes_localized(*total_bytes, false)
                                    )
                                })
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
                                        if is_ru { "Чтение" } else { "Rendered" },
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
                                        if is_ru { "Исходник" } else { "Source" },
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
                            is_ru,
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
                                is_ru,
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
                                if is_ru { "Слайдов" } else { "Slides" }
                            } else if doc.format_label.contains("Word") {
                                if is_ru { "Абзацев" } else { "Paragraphs" }
                            } else if is_ru {
                                "Стр."
                            } else {
                                "Pages"
                            };
                            info_parts.push(format!("{lbl}: {pages}"));
                        }
                        if doc.word_count > 0 {
                            info_parts.push(format!(
                                "{}: {}",
                                if is_ru { "Слов" } else { "Words" },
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
                                is_ru,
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
                                            RichText::new(if is_ru {
                                                "Показана начальная часть документа"
                                            } else {
                                                "Showing initial portion of document"
                                            })
                                            .size(11.0)
                                            .color(p.text_secondary),
                                        );
                                    }
                                });
                        } else if self.preview.texture.is_none() {
                            ui.add_space(8.0);
                            ui.label(
                                RichText::new(if is_ru {
                                    "Текстовый слой не найден (возможно, скан или защищённый PDF)"
                                } else {
                                    "No extractable text layer found (possibly scanned or encrypted)"
                                })
                                .size(11.5)
                                .color(p.text_secondary),
                            );
                        }

                        if let Some(ref meta) = meta_opt {
                            ui.add_space(6.0);
                            render_preview_path_footer(
                                ui,
                                p,
                                is_ru,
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
                            is_ru,
                            book,
                            &mut self.preview.pdf,
                        );
                        if let Some(ref meta) = meta_opt {
                            ui.add_space(6.0);
                            render_preview_path_footer(
                                ui,
                                p,
                                is_ru,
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
                                if is_ru { "Листов" } else { "Sheets" },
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
                                    if is_ru { "Строк" } else { "Rows" },
                                    format_count(sheet.total_rows),
                                    if is_ru { "Столбцов" } else { "Cols" },
                                    sheet.total_cols,
                                    if sheet.truncated { " (preview cap)" } else { "" }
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
                                is_ru,
                                &meta.path,
                                &mut open_path_req,
                                &mut copy_path_req,
                            );
                        }
                    }
                    PreviewData::Archive(arch) => {
                        ui.label(
                            RichText::new(format!(
                                "{}: {}  |  {}: {}  |  {}",
                                if is_ru { "Файлов" } else { "Files" },
                                format_count(arch.total_files),
                                if is_ru { "Папок" } else { "Dirs" },
                                format_count(arch.total_dirs),
                                format_bytes_localized(arch.total_uncompressed, is_ru),
                            ))
                            .size(11.0)
                            .color(p.text_secondary),
                        );
                        if arch.truncated {
                            ui.label(
                                RichText::new(if is_ru {
                                    "Показаны первые 2 000 записей"
                                } else {
                                    "Showing first 2,000 entries"
                                })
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
                                                        RichText::new(format_bytes_localized(
                                                            e.uncompressed_size,
                                                            is_ru,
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
                        if let Some(ref meta) = meta_opt {
                            ui.add_space(6.0);
                            render_preview_path_footer(
                                ui,
                                p,
                                is_ru,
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
                            is_ru,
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
                                is_ru,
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
                            is_ru,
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
                                if is_ru { "Разрешение" } else { "Resolution" },
                                format!("{w} x {h} px"),
                            ));
                        }
                        if let Some(ref meta) = meta_opt {
                            render_preview_meta_card(
                                ui,
                                p,
                                is_ru,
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
                    } => {
                        ui.add_space(10.0);
                        let (icon_rect, _) =
                            ui.allocate_exact_size(Vec2::splat(48.0), Sense::hover());
                        icons::draw_folder_icon(ui.painter(), icon_rect, p, false);
                        ui.add_space(10.0);
                        let suffix = if *capped { "+" } else { "" };
                        let extra = vec![
                            (
                                if is_ru { "Внутри" } else { "Direct items" },
                                format_count(*direct_items),
                            ),
                            (
                                if is_ru { "Объем" } else { "Scanned size" },
                                format!("{}{suffix}", format_bytes_localized(*size_bytes, is_ru)),
                            ),
                        ];
                        if let Some(ref meta) = meta_opt {
                            render_preview_meta_card(
                                ui,
                                p,
                                is_ru,
                                meta,
                                &extra,
                                &mut open_path_req,
                                &mut copy_path_req,
                            );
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
                                    format_bytes_localized(head_bytes.len() as u64, is_ru),
                                    format_bytes_localized(*size_bytes, is_ru),
                                    format_timestamp(meta.modified_secs),
                                )
                            } else {
                                format!(
                                    "{kind_label}  |  Hex ({} / {})",
                                    format_bytes_localized(head_bytes.len() as u64, is_ru),
                                    format_bytes_localized(*size_bytes, is_ru),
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
                                is_ru,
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
                                    is_ru,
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
                                RichText::new(if is_ru {
                                    "Встроенный предпросмотр недоступен для этого формата"
                                } else {
                                    "Inline preview unavailable for this file format"
                                })
                                .size(11.5)
                                .color(p.text_secondary),
                            );
                            ui.add_space(8.0);
                            if let Some(ref meta) = meta_opt {
                                render_preview_meta_card(
                                    ui,
                                    p,
                                    is_ru,
                                    meta,
                                    &[],
                                    &mut open_path_req,
                                    &mut copy_path_req,
                                );
                            } else {
                                ui.label(
                                    RichText::new(format!(
                                        "{}: {kind_label} ({})",
                                        if is_ru { "Тип" } else { "Kind" },
                                        format_bytes_localized(*size_bytes, is_ru)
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
            self.set_notice(self.t("Путь скопирован", "Path copied"), false);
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
                    let is_ru = self.is_ru();
                    let tab = &self.tabs[self.active_tab];
                    let active_pane = tab.active();
                    let left_text = if let Some(ref resp) = tab.search_response {
                        format!(
                            "{}: {}",
                            self.t("Найдено", "Found"),
                            format_count(resp.total_matches)
                        )
                    } else if matches!(active_pane.location, Location::Home) {
                        format!(
                            "{}: {}",
                            self.t("Дисков", "Drives"),
                            self.drives.len()
                        )
                    } else {
                        let sel_count = active_pane.selected.len();
                        if sel_count > 0 {
                            let sel_bytes: u64 = active_pane
                                .items
                                .iter()
                                .filter(|it| active_pane.selected.contains(&it.path) && !it.is_dir)
                                .map(|it| it.size)
                                .sum();
                            format!(
                                "{}: {}, {}: {} ({})",
                                self.t("Объектов", "Items"),
                                format_count(active_pane.items.len()),
                                self.t("выбрано", "selected"),
                                sel_count,
                                format_bytes_localized(sel_bytes, is_ru)
                            )
                        } else {
                            format!(
                                "{}: {}",
                                self.t("Объектов", "Items"),
                                format_count(active_pane.items.len())
                            )
                        }
                    };
                    ui.label(RichText::new(left_text).size(11.5).color(p.text_secondary));

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let scanning = self.index_mgr.is_scanning.load(Ordering::Relaxed);
                        let index_txt = if scanning {
                            let cnt = self.index_mgr.scanned_count.load(Ordering::Relaxed);
                            format!("{}: {}...", self.t("Индексация", "Scanning"), format_count(cnt))
                        } else {
                            let cnt = self.index_mgr.total_count.load(Ordering::Relaxed);
                            format!("{}: {}", self.t("Индекс", "Index"), format_count(cnt))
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
        let is_ru = self.is_ru();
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
                        let verb = match (job.kind, is_ru) {
                            (JobKind::Copy, true) => "Копирование",
                            (JobKind::Copy, false) => "Copying",
                            (JobKind::Move, true) => "Перемещение",
                            (JobKind::Move, false) => "Moving",
                            (JobKind::Trash, true) => "Корзина",
                            (JobKind::Trash, false) => "Trashing",
                            (JobKind::Delete, true) => "Удаление",
                            (JobKind::Delete, false) => "Deleting",
                            (JobKind::Compress, true) => "Архивация",
                            (JobKind::Compress, false) => "Compressing",
                            (JobKind::Extract, true) => "Распаковка",
                            (JobKind::Extract, false) => "Extracting",
                        };
                        let bt = job.bytes_total.load(Ordering::Relaxed);
                        let bd = job.bytes_done.load(Ordering::Relaxed);
                        let info = if bt > 0 {
                            format!(
                                "{verb}: {} ({} / {})",
                                job.label,
                                format_bytes_localized(bd, is_ru),
                                format_bytes_localized(bt, is_ru)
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
                                if is_ru { "Отмена..." } else { "Cancelling..." }
                            } else if is_ru {
                                "Отмена"
                            } else {
                                "Cancel"
                            };
                            if ui.add_enabled(!cancelling, egui::Button::new(btn_lbl)).clicked() {
                                job.cancelled.store(true, Ordering::Relaxed);
                            }
                        });
                    });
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
        let is_ru = self.is_ru();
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
                            is_ru,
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
                                    if is_ru { "Вверх" } else { "Up" },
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
            ui.painter()
                .rect_filled(top_strip, CornerRadius::ZERO, bar_col);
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
        if let Location::Folder(ref path) = loc {
            let slot = match side {
                ActivePane::Left => 0,
                ActivePane::Right => 1,
            };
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
        let is_ru = self.is_ru();
        ScrollArea::vertical().show(ui, |ui| {
            ui.label(
                RichText::new(if is_ru { "Диски" } else { "Drives" })
                    .size(14.5)
                    .strong()
                    .color(p.text_primary),
            );
            ui.add_space(12.0);

            let drives_list = self.drives.clone();
            let mut open_folder = None;
            let mut open_tab_folder = None;
            let mut unpin_folder = None;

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
                    let fill_col = if d.used_fraction() > 0.9 {
                        p.drive_bar_warn
                    } else {
                        p.drive_bar_fill
                    };
                    ui.painter()
                        .rect_filled(fill, CornerRadius::same(3), fill_col);

                    let free_txt = if is_ru {
                        format!(
                            "{} свободно из {}",
                            format_bytes_localized(d.available_bytes, true),
                            format_bytes_localized(d.total_bytes, true),
                        )
                    } else {
                        format!(
                            "{} free of {}",
                            format_bytes_localized(d.available_bytes, false),
                            format_bytes_localized(d.total_bytes, false),
                        )
                    };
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
                            if is_ru {
                                "Открыть в новой вкладке"
                            } else {
                                "Open in new tab"
                            },
                            None,
                            false,
                        ) {
                            open_tab_folder = Some(d.mount_point.clone());
                            ui.close();
                        }
                    });
                }
            });

            ui.add_space(24.0);
            ui.label(
                RichText::new(if is_ru {
                    "Закрепленные папки"
                } else {
                    "Pinned Folders"
                })
                .size(14.5)
                .strong()
                .color(p.text_primary),
            );
            ui.add_space(12.0);

            let pinned = self.settings.pinned_folders.clone();
            if pinned.is_empty() {
                ui.label(
                    RichText::new(if is_ru {
                        "Чтобы закрепить папку, откройте её и нажмите «В избранное»."
                    } else {
                        "Open any folder and click Pin to add it here."
                    })
                    .size(12.5)
                    .color(p.text_secondary),
                );
            } else {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::splat(12.0);
                    for pf in &pinned {
                        let name = localized_folder_name(pf, is_ru);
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
                        icons::draw_folder_icon(ui.painter(), icon_rect, p, false);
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
                                if is_ru {
                                    "Открыть в новой вкладке"
                                } else {
                                    "Open in new tab"
                                },
                                None,
                                false,
                            ) {
                                open_tab_folder = Some(pf.clone());
                                ui.close();
                            }
                            if menu_btn(
                                ui,
                                p,
                                if is_ru { "Открепить" } else { "Unpin" },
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
        if let Some(err) = pane.last_dir_error.clone() {
            ui.label(RichText::new(err).color(p.danger).size(13.5));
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
                RichText::new(self.t("Загрузка...", "Loading..."))
                    .size(13.5)
                    .color(p.text_secondary),
            );
            return;
        }

        let is_ru = self.is_ru();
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

        if items.is_empty() {
            ui.label(
                RichText::new(if is_ru { "Папка пуста" } else { "Folder is empty" })
                    .size(13.5)
                    .color(p.text_secondary),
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
                            if is_ru { "Имя" } else { "Name" },
                            cur_sort == SortField::Name,
                            cur_asc,
                        ) {
                            sort_req = Some(SortField::Name);
                        }
                        if render_sort_header(
                            ui,
                            p,
                            size_w,
                            if is_ru { "Размер" } else { "Size" },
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
                                if is_ru { "Изменен" } else { "Modified" },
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
                                if is_ru { "Тип" } else { "Type" },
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
                                icons::draw_folder_icon(ui.painter(), icon_rect, p, it.is_hidden);
                            } else {
                                paint_file_icon_cached(
                                    &mut self.os_icons,
                                    ui.painter(),
                                    icon_rect,
                                    p,
                                    &it.kind_label,
                                    &it.extension,
                                    it.is_hidden,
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
                                    if is_ru { "скрыт" } else { "hidden" },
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
                                Some(sz) => format_bytes_localized(sz, is_ru),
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
                                } else if !mod_cmd
                                    && !mod_shift
                                    && self.marquee.is_none()
                                    && self.internal_drag.is_none()
                                {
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
                            resp.context_menu(|ui| {
                                if let Some(act) = render_item_context_menu(
                                    ui,
                                    p,
                                    is_ru,
                                    &it.path,
                                    &it.name,
                                    it.is_dir,
                                    eff_sel_count,
                                    false,
                                    is_pinned,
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
                    let mut tile_interacted = false;
                    let sa_out = ScrollArea::vertical().show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            for it in &items {
                                let is_sel = selected_set.contains(&it.path);
                                let (rect, resp) = ui.allocate_exact_size(
                                    Vec2::new(132.0, 96.0),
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
                                    Pos2_add(rect.min, Vec2::new(rect.width() * 0.5, 32.0)),
                                    Vec2::splat(38.0),
                                );
                                if it.is_dir {
                                    icons::draw_folder_icon(
                                        ui.painter(),
                                        icon_rect,
                                        p,
                                        it.is_hidden,
                                    );
                                } else {
                                    paint_file_icon_cached(
                                        &mut self.os_icons,
                                        ui.painter(),
                                        icon_rect,
                                        p,
                                        &it.kind_label,
                                        &it.extension,
                                        it.is_hidden,
                                    );
                                }

                                let disp = fs_ops::display_name(&it.name, it.is_dir, show_ext);
                                ui.painter().text(
                                    Pos2_add(rect.min, Vec2::new(rect.width() * 0.5, 68.0)),
                                    egui::Align2::CENTER_CENTER,
                                    truncate_text(&disp, 16),
                                    egui::FontId::proportional(12.0),
                                    if it.is_hidden { p.text_secondary } else { p.text_primary },
                                );

                                let sub = if it.is_dir {
                                    if it.is_hidden {
                                        if is_ru { "Папка (скрыт)" } else { "Dir (hidden)" }
                                            .to_string()
                                    } else if is_ru {
                                        "Папка".to_string()
                                    } else {
                                        "Folder".to_string()
                                    }
                                } else {
                                    format_bytes_localized(it.size, is_ru)
                                };
                                ui.painter().text(
                                    Pos2_add(rect.min, Vec2::new(rect.width() * 0.5, 84.0)),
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
                                resp.context_menu(|ui| {
                                    if let Some(act) = render_item_context_menu(
                                        ui,
                                        p,
                                        is_ru,
                                        &it.path,
                                        &it.name,
                                        it.is_dir,
                                        eff_sel_count,
                                        false,
                                        is_pinned,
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
                    if ui.ctx().input(|i| i.pointer.primary_clicked())
                        && !tile_interacted
                        && hover_ptr.is_some_and(|hp| {
                            sa_out.inner_rect.contains(hp) && hp.x < sa_out.inner_rect.max.x - 14.0
                        })
                        && matches!(self.modal, ModalState::None)
                        && !egui::Popup::is_any_open(ui.ctx())
                        && self.marquee.is_none()
                        && self.internal_drag.is_none()
                        && !mod_cmd
                        && !mod_shift
                    {
                        self.tabs[self.active_tab].active_pane = side;
                        let pane = self.tabs[self.active_tab].pane_mut(side);
                        pane.selected.clear();
                        pane.selection_anchor = None;
                        self.sync_address_from_active();
                    }
                }
            }
        }

        let avail = ui.available_size();
        if avail.x > 10.0 && avail.y > 10.0 {
            let empty_alloc = Vec2::new(avail.x, avail.y.max(48.0));
            let empty_resp = ui.allocate_response(empty_alloc, Sense::click_and_drag());
            let union_clip = list_clip_rect
                .map(|c| c.union(empty_resp.rect))
                .unwrap_or(empty_resp.rect);
            list_clip_rect = Some(union_clip);

            if empty_resp.clicked()
                && self.marquee.is_none()
                && self.internal_drag.is_none()
            {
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
                        if is_ru { "Новая папка" } else { "New folder" },
                        Some(mod_new),
                        false,
                    ) {
                        modal_req = Some(ModalState::NewFolder {
                            parent: dir.to_path_buf(),
                            name: String::from(if is_ru { "Новая папка" } else { "New Folder" }),
                        });
                        ui.close();
                    }
                    if menu_btn(
                        ui,
                        p,
                        if is_ru { "Новый файл" } else { "New file" },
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
                            if is_ru { "Вставить" } else { "Paste" },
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
                        if is_ru {
                            "Открыть в терминале"
                        } else {
                            "Open in terminal"
                        },
                        None,
                        false,
                    ) {
                        term_req = Some(dir.to_path_buf());
                        ui.close();
                    }
                    if menu_btn(
                        ui,
                        p,
                        if is_ru { "Обновить" } else { "Refresh" },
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
                && !egui::Popup::is_any_open(ui.ctx())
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
                self.navigate_to(Location::Archive {
                    archive: f,
                    inner: String::new(),
                });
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
                RichText::new(self.t("Выполняется поиск...", "Searching..."))
                    .color(p.text_secondary),
            );
            return;
        };

        let is_ru = self.is_ru();
        ui.horizontal(|ui| {
            let header = if resp.total_matches > resp.hits.len() {
                if is_ru {
                    format!(
                        "Найдено: {} (показано {})",
                        format_count(resp.total_matches),
                        resp.hits.len()
                    )
                } else {
                    format!(
                        "Found: {} (showing {})",
                        format_count(resp.total_matches),
                        resp.hits.len()
                    )
                }
            } else {
                format!(
                    "{}: {}",
                    if is_ru { "Найдено" } else { "Found" },
                    format_count(resp.total_matches)
                )
            };
            ui.label(RichText::new(header).size(13.0).strong().color(p.text_primary));
        });
        ui.add_space(4.0);
        ui.separator();

        if resp.hits.is_empty() {
            ui.add_space(12.0);
            ui.label(
                RichText::new(self.t(
                    "Ничего не найдено по этому имени.",
                    "No files or folders match this name.",
                ))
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
                    RichText::new(if is_ru { "Имя" } else { "Name" })
                        .size(12.0)
                        .strong()
                        .color(p.text_secondary),
                ),
            );
            ui.add_sized(
                Vec2::new(path_w, 20.0),
                egui::Label::new(
                    RichText::new(if is_ru { "Расположение" } else { "Location" })
                        .size(12.0)
                        .strong()
                        .color(p.text_secondary),
                ),
            );
            ui.add_sized(
                Vec2::new(size_w, 20.0),
                egui::Label::new(
                    RichText::new(if is_ru { "Размер" } else { "Size" })
                        .size(12.0)
                        .strong()
                        .color(p.text_secondary),
                ),
            );
            ui.label(
                RichText::new(if is_ru { "Тип" } else { "Type" })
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
                    icons::draw_folder_icon(ui.painter(), icon_rect, p, hit.is_hidden);
                } else {
                    let hit_ext = Path::new(&hit.name)
                        .extension()
                        .and_then(|e| e.to_str())
                        .unwrap_or("");
                    paint_file_icon_cached(
                        &mut self.os_icons,
                        ui.painter(),
                        icon_rect,
                        p,
                        &hit.kind_label,
                        hit_ext,
                        hit.is_hidden,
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
                        if is_ru { "скрыт" } else { "hidden" },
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
                    format_bytes_localized(hit.size, is_ru)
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
                item_resp.context_menu(|ui| {
                    if let Some(act) = render_item_context_menu(
                        ui,
                        p,
                        is_ru,
                        &hit.full_path,
                        &hit.name,
                        hit.is_dir,
                        eff_sel_count,
                        true,
                        is_pinned,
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
            if empty_resp.clicked() && self.marquee.is_none() && self.internal_drag.is_none() {
                let tab = &mut self.tabs[self.active_tab];
                tab.search_multi.clear();
                tab.search_selected = None;
                tab.search_anchor = None;
            }
        }
        if primary_pressed
            && matches!(self.modal, ModalState::None)
            && !egui::Popup::is_any_open(ui.ctx())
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
                self.navigate_to(Location::Archive {
                    archive: f,
                    inner: String::new(),
                });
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
        let is_ru = self.is_ru();

        match self.modal.clone() {
            ModalState::None => {}
            ModalState::NewFolder { parent, mut name } => {
                egui::Window::new(if is_ru { "Новая папка" } else { "New Folder" })
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                    .show(ctx, |ui| {
                        ui.label(format!(
                            "{}: {}",
                            if is_ru { "В папке" } else { "Parent" },
                            parent.display()
                        ));
                        let resp = ui.text_edit_singleline(&mut name);
                        if self.focus_modal_next || ui.memory(|m| m.focused()).is_none() {
                            resp.request_focus();
                            self.focus_modal_next = false;
                        }
                        let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                        ui.horizontal(|ui| {
                            if ui.button(if is_ru { "Создать" } else { "Create" }).clicked() || enter {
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
                            } else if ui.button(if is_ru { "Отмена" } else { "Cancel" }).clicked() {
                                next_modal = Some(ModalState::None);
                            } else {
                                next_modal = Some(ModalState::NewFolder { parent, name });
                            }
                        });
                    });
            }
            ModalState::NewFile { parent, mut name } => {
                egui::Window::new(if is_ru { "Новый файл" } else { "New File" })
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                    .show(ctx, |ui| {
                        let resp = ui.text_edit_singleline(&mut name);
                        if self.focus_modal_next || ui.memory(|m| m.focused()).is_none() {
                            resp.request_focus();
                            self.focus_modal_next = false;
                        }
                        let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                        ui.horizontal(|ui| {
                            if ui.button(if is_ru { "Создать" } else { "Create" }).clicked() || enter {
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
                            } else if ui.button(if is_ru { "Отмена" } else { "Cancel" }).clicked() {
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
                egui::Window::new(if is_ru { "Переименовать" } else { "Rename" })
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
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
                            } else if ui.button(if is_ru { "Отмена" } else { "Cancel" }).clicked() {
                                next_modal = Some(ModalState::None);
                            } else {
                                next_modal = Some(ModalState::Rename { target, new_name });
                            }
                        });
                    });
            }
            ModalState::BatchRename { targets, mut opts } => {
                egui::Window::new(if is_ru {
                    "Пакетное переименование"
                } else {
                    "Batch Rename"
                })
                .collapsible(false)
                .default_width(560.0)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(if is_ru { "Найти:" } else { "Find:" });
                        let r = ui.text_edit_singleline(&mut opts.find);
                        if self.focus_modal_next {
                            r.request_focus();
                            self.focus_modal_next = false;
                        }
                        ui.label(if is_ru { "Заменить:" } else { "Replace:" });
                        ui.text_edit_singleline(&mut opts.replace);
                    });
                    ui.horizontal(|ui| {
                        ui.checkbox(
                            &mut opts.case_sensitive,
                            if is_ru { "Регистр" } else { "Match case" },
                        );
                        ui.checkbox(
                            &mut opts.include_ext,
                            if is_ru {
                                "Включать расширение"
                            } else {
                                "Include extension"
                            },
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.label(if is_ru { "Шаблон:" } else { "Template:" });
                        ui.add(
                            TextEdit::singleline(&mut opts.template)
                                .desired_width(180.0)
                                .hint_text("{name}_{n}"),
                        );
                        ui.label(if is_ru { "Старт:" } else { "Start:" });
                        ui.add(egui::DragValue::new(&mut opts.start_num).range(0..=999_999));
                        ui.label(if is_ru { "Цифр:" } else { "Digits:" });
                        ui.add(egui::DragValue::new(&mut opts.pad_digits).range(1..=8));
                    });
                    ui.horizontal(|ui| {
                        ui.label(if is_ru { "Регистр:" } else { "Case:" });
                        for (mode, ru_l, en_l) in [
                            (BatchCaseMode::Unchanged, "Как есть", "Keep"),
                            (BatchCaseMode::Lowercase, "нижний", "lower"),
                            (BatchCaseMode::Uppercase, "ВЕРХНИЙ", "UPPER"),
                            (BatchCaseMode::TitleCase, "Заглавные", "Title"),
                        ] {
                            ui.selectable_value(
                                &mut opts.case_mode,
                                mode,
                                if is_ru { ru_l } else { en_l },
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
                        let apply_lbl = if is_ru {
                            format!("Переименовать ({changed_count})")
                        } else {
                            format!("Rename ({changed_count})")
                        };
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
                                    let n = done_pairs.len();
                                    let msg = if is_ru {
                                        format!("Переименовано объектов: {n}")
                                    } else {
                                        format!("Renamed {n} item(s)")
                                    };
                                    self.set_notice(msg, false);
                                }
                                Err(e) => self.set_notice(e, true),
                            }
                            next_modal = Some(ModalState::None);
                        } else if ui.button(if is_ru { "Отмена" } else { "Cancel" }).clicked() {
                            next_modal = Some(ModalState::None);
                        } else {
                            next_modal = Some(ModalState::BatchRename { targets, opts });
                        }
                    });
                });
            }
            ModalState::OpenWith { target, mut cmd } => {
                egui::Window::new(if is_ru { "Открыть с помощью" } else { "Open With" })
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                    .show(ctx, |ui| {
                        let name = target
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_else(|| target.to_string_lossy().to_string());
                        ui.label(name);
                        ui.label(
                            RichText::new(if is_ru {
                                "Команда или путь к программе (например: code, subl, gimp):"
                            } else {
                                "Application command or path (e.g. code, subl, gimp):"
                            })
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
                                    egui::Button::new(if is_ru { "Открыть" } else { "Open" }),
                                )
                                .clicked()
                                || (enter && valid)
                            {
                                if let Err(e) = dnd::open_with_app(&target, cmd.trim()) {
                                    self.set_notice(e, true);
                                }
                                next_modal = Some(ModalState::None);
                            } else if ui.button(if is_ru { "Отмена" } else { "Cancel" }).clicked() {
                                next_modal = Some(ModalState::None);
                            } else {
                                next_modal = Some(ModalState::OpenWith { target, cmd });
                            }
                        });
                    });
            }
            ModalState::ConfirmDelete { paths, permanent } => {
                let title = if permanent {
                    if is_ru { "Удалить навсегда?" } else { "Delete permanently?" }
                } else {
                    if is_ru { "Переместить в корзину?" } else { "Move to trash?" }
                };
                egui::Window::new(title)
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                    .show(ctx, |ui| {
                        ui.label(format!(
                            "{}: {}",
                            if is_ru { "Объектов" } else { "Items" },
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
                                if is_ru { "Удалить" } else { "Delete" }
                            } else {
                                if is_ru { "В корзину" } else { "Trash" }
                            };
                            if ui
                                .button(RichText::new(btn_lbl).color(p.danger))
                                .clicked()
                            {
                                self.job_mgr.spawn_delete(paths, permanent);
                                next_modal = Some(ModalState::None);
                            } else if ui.button(if is_ru { "Отмена" } else { "Cancel" }).clicked() {
                                next_modal = Some(ModalState::None);
                            }
                        });
                    });
            }
            ModalState::Properties(props) => {
                egui::Window::new(if is_ru { "Свойства" } else { "Properties" })
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                    .show(ctx, |ui| {
                        egui::Grid::new("props_grid")
                            .num_columns(2)
                            .spacing([14.0, 6.0])
                            .show(ui, |ui| {
                                ui.label(if is_ru { "Имя:" } else { "Name:" });
                                ui.label(&props.name);
                                ui.end_row();

                                ui.label(if is_ru { "Путь:" } else { "Path:" });
                                ui.label(&props.full_path);
                                ui.end_row();

                                ui.label(if is_ru { "Тип:" } else { "Kind:" });
                                ui.label(&props.kind);
                                ui.end_row();

                                ui.label(if is_ru { "Размер:" } else { "Size:" });
                                ui.label(format!(
                                    "{} ({} B)",
                                    format_bytes_localized(props.size_bytes, is_ru),
                                    props.size_bytes
                                ));
                                ui.end_row();

                                ui.label(if is_ru { "Изменен:" } else { "Modified:" });
                                ui.label(&props.modified_text);
                                ui.end_row();

                                ui.label(if is_ru { "Создан:" } else { "Created:" });
                                ui.label(&props.created_text);
                                ui.end_row();

                                ui.label(if is_ru { "Скрытый:" } else { "Hidden:" });
                                ui.label(if props.is_hidden {
                                    if is_ru { "Да" } else { "Yes" }
                                } else {
                                    if is_ru { "Нет" } else { "No" }
                                });
                                ui.end_row();

                                ui.label(if is_ru { "Права:" } else { "Permissions:" });
                                ui.label(&props.permissions_text);
                                ui.end_row();
                            });
                        ui.add_space(8.0);
                        if ui.button(if is_ru { "Закрыть" } else { "Close" }).clicked() {
                            next_modal = Some(ModalState::None);
                        }
                    });
            }
            ModalState::Settings => {
                let mut open = true;
                egui::Window::new(if is_ru { "Настройки Vektor" } else { "Vektor Settings" })
                    .open(&mut open)
                    .collapsible(false)
                    .default_width(480.0)
                    .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                    .show(ctx, |ui| {
                        ScrollArea::vertical().max_height(460.0).show(ui, |ui| {
                        let mut changed = false;

                        ui.label(RichText::new(if is_ru { "Внешний вид" } else { "Appearance" }).strong());
                        ui.horizontal(|ui| {
                            ui.label(if is_ru { "Язык:" } else { "Language:" });
                            if ui
                                .selectable_value(&mut self.settings.language, Language::Ru, "Русский")
                                .changed()
                            {
                                changed = true;
                            }
                            if ui
                                .selectable_value(&mut self.settings.language, Language::En, "English")
                                .changed()
                            {
                                changed = true;
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label(if is_ru { "Тема:" } else { "Theme:" });
                            if ui
                                .selectable_value(
                                    &mut self.settings.theme,
                                    ThemeMode::Light,
                                    if is_ru { "Светлая" } else { "Light" },
                                )
                                .changed()
                            {
                                changed = true;
                            }
                            if ui
                                .selectable_value(
                                    &mut self.settings.theme,
                                    ThemeMode::Dark,
                                    if is_ru { "Темная" } else { "Dark" },
                                )
                                .changed()
                            {
                                changed = true;
                            }
                        });
                        ui.horizontal_wrapped(|ui| {
                            ui.label(if is_ru { "Акцент:" } else { "Accent:" });
                            for (preset, ru_l, en_l) in [
                                (AccentPreset::Blue, "Синий", "Blue"),
                                (AccentPreset::Lime, "Лайм", "Lime"),
                                (AccentPreset::Violet, "Фиолет", "Violet"),
                                (AccentPreset::Amber, "Янтарь", "Amber"),
                            ] {
                                if ui
                                    .selectable_value(
                                        &mut self.settings.accent,
                                        preset,
                                        if is_ru { ru_l } else { en_l },
                                    )
                                    .changed()
                                {
                                    changed = true;
                                }
                            }
                            let is_custom = matches!(self.settings.accent, AccentPreset::Custom(_));
                            let mut custom_rgb = match self.settings.accent {
                                AccentPreset::Custom(rgb) => rgb,
                                other => {
                                    let c = resolve_accent_color(self.settings.theme, other);
                                    [c.r(), c.g(), c.b()]
                                }
                            };
                            if ui
                                .selectable_label(is_custom, if is_ru { "Свой" } else { "Custom" })
                                .clicked()
                            {
                                self.settings.accent = AccentPreset::Custom(custom_rgb);
                                changed = true;
                            }
                            if ui.color_edit_button_srgb(&mut custom_rgb).changed() {
                                self.settings.accent = AccentPreset::Custom(custom_rgb);
                                changed = true;
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label(if is_ru { "Плотность строк:" } else { "Row density:" });
                            for (dens, ru_l, en_l) in [
                                (RowDensity::Compact, "Компактно", "Compact"),
                                (RowDensity::Normal, "Обычно", "Normal"),
                                (RowDensity::Comfortable, "Крупно", "Comfortable"),
                            ] {
                                if ui
                                    .selectable_value(
                                        &mut self.settings.row_density,
                                        dens,
                                        if is_ru { ru_l } else { en_l },
                                    )
                                    .changed()
                                {
                                    changed = true;
                                }
                            }
                        });
                        if ui
                            .checkbox(
                                &mut self.settings.compact_toolbar,
                                if is_ru {
                                    "Компактные верхние панели"
                                } else {
                                    "Compact top toolbars"
                                },
                            )
                            .changed()
                        {
                            changed = true;
                        }

                        ui.separator();
                        ui.label(RichText::new(if is_ru { "Файлы и поиск" } else { "Files & Search" }).strong());
                        if ui
                            .checkbox(
                                &mut self.settings.show_hidden,
                                if is_ru {
                                    "Всегда показывать скрытые файлы и папки"
                                } else {
                                    "Always show hidden files and folders"
                                },
                            )
                            .changed()
                        {
                            changed = true;
                            self.refresh_all_folder_tabs();
                        }
                        if ui
                            .checkbox(
                                &mut self.settings.search_include_hidden,
                                if is_ru {
                                    "Поиск проверяет скрытые файлы и папки даже если они скрыты в списке"
                                } else {
                                    "Search always checks hidden items"
                                },
                            )
                            .changed()
                        {
                            changed = true;
                        }
                        if ui
                            .checkbox(
                                &mut self.settings.show_extensions,
                                if is_ru {
                                    "Показывать расширения файлов"
                                } else {
                                    "Show file extensions"
                                },
                            )
                            .changed()
                        {
                            changed = true;
                        }
                        if ui
                            .checkbox(
                                &mut self.settings.folders_first,
                                if is_ru {
                                    "Папки всегда сверху"
                                } else {
                                    "Keep folders on top"
                                },
                            )
                            .changed()
                        {
                            changed = true;
                            self.resort_all_folder_tabs();
                        }

                        ui.horizontal(|ui| {
                            ui.label(if is_ru { "При запуске открывать:" } else { "On startup open:" });
                            if ui
                                .selectable_label(
                                    matches!(self.settings.start_view, StartView::Home),
                                    if is_ru { "Главная" } else { "Home" },
                                )
                                .clicked()
                            {
                                self.settings.start_view = StartView::Home;
                                changed = true;
                            }
                            if ui
                                .selectable_label(
                                    matches!(self.settings.start_view, StartView::LastFolder),
                                    if is_ru { "Последнюю папку" } else { "Last folder" },
                                )
                                .clicked()
                            {
                                self.settings.start_view = StartView::LastFolder;
                                changed = true;
                            }
                        });

                        ui.separator();
                        ui.label(RichText::new(if is_ru { "Индексируемые диски/папки" } else { "Indexed Roots" }).strong());
                        let mut remove_idx = None;
                        for (i, root) in self.settings.indexed_roots.iter().enumerate() {
                            ui.horizontal(|ui| {
                                ui.label(root.to_string_lossy().to_string());
                                if ui.button("x").clicked() {
                                    remove_idx = Some(i);
                                }
                            });
                        }
                        if let Some(i) = remove_idx {
                            self.settings.indexed_roots.remove(i);
                            changed = true;
                        }

                        ui.horizontal(|ui| {
                            let hint = if cfg!(target_os = "windows") {
                                "D:\\ ..."
                            } else if cfg!(target_os = "macos") {
                                "/Volumes/SSD ..."
                            } else {
                                "/mnt/data ..."
                            };
                            ui.add(TextEdit::singleline(&mut self.new_root_input).hint_text(hint));
                            if ui.button(if is_ru { "Добавить" } else { "Add" }).clicked() {
                                let raw = self.new_root_input.trim();
                                if !raw.is_empty() {
                                    let p = expand_tilde(raw);
                                    if !p.exists() {
                                        self.set_notice(
                                            format!(
                                                "{}: {}",
                                                if is_ru { "Путь не найден" } else { "Path not found" },
                                                p.display()
                                            ),
                                            true,
                                        );
                                    } else if self.settings.indexed_roots.contains(&p) {
                                        self.set_notice(
                                            if is_ru {
                                                "Этот путь уже добавлен"
                                            } else {
                                                "Root already added"
                                            },
                                            false,
                                        );
                                    } else {
                                        self.settings.indexed_roots.push(p);
                                        self.new_root_input.clear();
                                        changed = true;
                                    }
                                }
                            }
                            if ui
                                .button(if is_ru {
                                    "Переиндексировать сейчас"
                                } else {
                                    "Rebuild index now"
                                })
                                .clicked()
                            {
                                self.watcher_warn_shown = false;
                                self.index_mgr
                                    .trigger_rescan(self.settings.indexed_roots.clone());
                            }
                        });

                        if let Ok(guard) = self.index_mgr.watcher_warning.try_read()
                            && let Some(ref warn) = *guard
                        {
                            ui.add_space(6.0);
                            ui.label(RichText::new(warn).size(11.5).color(p.danger));
                        }

                        ui.separator();
                        ui.label(RichText::new(if is_ru { "Обновления" } else { "Updates" }).strong());
                        ui.label(
                            RichText::new(format!(
                                "{} v{CURRENT_VERSION}",
                                if is_ru { "Текущая версия:" } else { "Current version:" }
                            ))
                            .size(11.5)
                            .color(p.text_secondary),
                        );
                        ui.horizontal_wrapped(|ui| {
                            ui.label(if is_ru { "Режим:" } else { "Mode:" });
                            for (mode, ru_l, en_l) in [
                                (
                                    AutoUpdateMode::Auto,
                                    "Вкл (фоном и при закрытии)",
                                    "Auto (background + on close)",
                                ),
                                (
                                    AutoUpdateMode::NotifyOnly,
                                    "Только уведомлять",
                                    "Notify only",
                                ),
                                (AutoUpdateMode::Disabled, "Выкл", "Off"),
                            ] {
                                if ui
                                    .selectable_value(
                                        &mut self.settings.auto_update,
                                        mode,
                                        if is_ru { ru_l } else { en_l },
                                    )
                                    .changed()
                                {
                                    changed = true;
                                    if mode == AutoUpdateMode::Auto
                                        && matches!(
                                            self.update_status,
                                            UpdateStatus::Available { .. }
                                        )
                                    {
                                        self.updater.download_available();
                                    }
                                }
                            }
                        });
                        ui.horizontal(|ui| {
                            let busy = matches!(
                                self.update_status,
                                UpdateStatus::Checking | UpdateStatus::Downloading { .. }
                            );
                            if ui
                                .add_enabled(
                                    !busy,
                                    egui::Button::new(if is_ru {
                                        "Проверить сейчас"
                                    } else {
                                        "Check now"
                                    }),
                                )
                                .clicked()
                            {
                                self.updater
                                    .check_now(self.settings.auto_update == AutoUpdateMode::Auto);
                            }

                            match self.update_status.clone() {
                                UpdateStatus::Idle => {}
                                UpdateStatus::Checking => {
                                    ui.label(
                                        RichText::new(if is_ru {
                                            "Проверка обновлений..."
                                        } else {
                                            "Checking for updates..."
                                        })
                                        .size(11.5)
                                        .color(p.text_secondary),
                                    );
                                }
                                UpdateStatus::Downloading { version } => {
                                    ui.label(
                                        RichText::new(format!(
                                            "{} v{version}...",
                                            if is_ru { "Скачивание" } else { "Downloading" }
                                        ))
                                        .size(11.5)
                                        .color(p.accent),
                                    );
                                }
                                UpdateStatus::Available { version, .. } => {
                                    ui.label(
                                        RichText::new(format!(
                                            "{} v{version}",
                                            if is_ru { "Доступна" } else { "Available:" }
                                        ))
                                        .size(11.5)
                                        .color(p.accent),
                                    );
                                    if ui
                                        .button(if is_ru { "Скачать" } else { "Download" })
                                        .clicked()
                                    {
                                        self.updater.download_available();
                                    }
                                }
                                UpdateStatus::ReadyToInstall { version } => {
                                    ui.label(
                                        RichText::new(format!(
                                            "v{version} {}",
                                            if is_ru {
                                                "готова к установке"
                                            } else {
                                                "ready to install"
                                            }
                                        ))
                                        .size(11.5)
                                        .color(p.accent),
                                    );
                                    if ui
                                        .button(if is_ru {
                                            "Перезапустить и обновить"
                                        } else {
                                            "Restart & update"
                                        })
                                        .clicked()
                                    {
                                        self.trigger_update_restart(ctx);
                                    }
                                }
                                UpdateStatus::UpToDate { .. } => {
                                    ui.label(
                                        RichText::new(if is_ru {
                                            "Установлена актуальная версия"
                                        } else {
                                            "Up to date"
                                        })
                                        .size(11.5)
                                        .color(p.text_secondary),
                                    );
                                }
                                UpdateStatus::Error(err) => {
                                    ui.label(RichText::new(err).size(11.5).color(p.danger));
                                }
                            }
                        });

                        if changed {
                            self.save_settings();
                        }
                        });
                    });
                if !open {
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
    fn stage_archive_entry(&self, arc: &Path, inner: &str) -> Result<PathBuf, String> {
        let clean = archive::sanitize_rel_path(inner)
            .ok_or_else(|| String::from("Invalid archive entry path"))?;
        let _ = crate::settings::ensure_private_dir(&self.archive_temp_dir);
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in clean.as_bytes() {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        let fname = clean.rsplit('/').next().unwrap_or("entry");
        let staged = self.archive_temp_dir.join(format!("{h:016x}_{fname}"));
        archive::extract_single_to_path(arc, &clean, &staged)?;
        Ok(staged)
    }

    fn open_archive_entry(&mut self, arc: &Path, inner: &str) {
        match self.stage_archive_entry(arc, inner) {
            Ok(staged) => {
                if let Err(e) = fs_ops::open_with_system(&staged) {
                    self.set_notice(e, true);
                }
            }
            Err(e) => self.set_notice(e, true),
        }
    }

    fn preview_archive_entry(&mut self, arc: &Path, inner: &str) {
        match self.stage_archive_entry(arc, inner) {
            Ok(staged) => self.preview.request_for(staged),
            Err(e) => self.set_notice(e, true),
        }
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
                    self.navigate_to(Location::Archive {
                        archive: path,
                        inner: String::new(),
                    });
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
            ItemContextAction::CopyOrCut { op, path } => {
                let paths = self.selected_paths_for_target(side, &path);
                let count = paths.len();
                if dnd::set_clipboard_files(&paths) {
                    self.clipboard_os_snapshot = paths.clone();
                    self.os_clipboard_has_files = true;
                } else {
                    self.clipboard_os_snapshot.clear();
                }
                self.clipboard = Some(FileClipboard { op, paths });
                let msg = match (op, self.is_ru()) {
                    (ClipboardOp::Copy, true) => format!("Скопировано объектов: {count}"),
                    (ClipboardOp::Copy, false) => format!("Copied {count} item(s)"),
                    (ClipboardOp::Cut, true) => format!("Вырезано объектов: {count}"),
                    (ClipboardOp::Cut, false) => format!("Cut {count} item(s)"),
                };
                self.set_notice(msg, false);
            }
            ItemContextAction::CompressZip(path) => {
                let paths = self.selected_paths_for_target(side, &path);
                if let Some(dest_zip) = archive::default_zip_target(&paths) {
                    self.job_mgr.spawn_compress(paths, dest_zip);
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
                self.job_mgr.spawn_extract(archive, dest_dir);
            }
            ItemContextAction::ExtractArchiveEntry { archive, inner } => {
                let dest_dir = archive
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| self.archive_temp_dir.clone());
                let file_name = inner
                    .rsplit('/')
                    .next()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("extracted");
                let mut target = dest_dir.join(file_name);
                if std::fs::symlink_metadata(&target).is_ok() {
                    target = fs_ops::unique_target_path(&dest_dir, file_name);
                }
                match archive::extract_single_to_path(&archive, &inner, &target) {
                    Ok(()) => {
                        self.refresh_all_folder_tabs();
                        let msg = if self.is_ru() {
                            format!("Извлечено: {}", target.file_name().unwrap_or_default().to_string_lossy())
                        } else {
                            format!("Extracted: {}", target.file_name().unwrap_or_default().to_string_lossy())
                        };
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
                    if self.is_ru() {
                        format!("Скопировано путей: {count}")
                    } else {
                        format!("Copied {count} path(s)")
                    }
                } else {
                    String::from(self.t("Путь скопирован", "Path copied"))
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
        let is_ru = self.is_ru();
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
                let folder_name = localized_folder_name(&dest, is_ru);
                let verb = if modifiers.shift {
                    if is_ru { "Переместить в" } else { "Move to" }
                } else if is_ru {
                    "Копировать в"
                } else {
                    "Copy into"
                };
                self.paint_drag_badge(ctx, p, cursor, &format!("{verb}: {folder_name}"));
            }
        }

        let Some(mut drag) = self.internal_drag.take() else {
            return;
        };

        if !primary_down {
            if drag.active {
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
                                paths: valid_paths,
                            },
                            dest,
                        );
                    }
                } else if !dnd::supports_external_drag_out()
                    && hover_pos.is_none()
                {
                    self.set_notice(
                        self.t(
                            "Перетаскивание в другие приложения поддерживается на macOS и Windows",
                            "Dragging out to external apps is supported on macOS and Windows",
                        ),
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

            if self.drop_hover_dir.is_none()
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
            let target_dir = self.drop_hover_dir.clone().or_else(|| {
                cursor.and_then(|pos| {
                    self.pane_zone_at(pos)
                        .filter(|(tp, _, pd)| {
                            !(drag.origin_pane == Some(*tp)
                                && drag.origin_dir.as_deref() == Some(pd.as_path()))
                        })
                        .map(|(_, _, pd)| pd)
                })
            });
            let mut label = if count == 1 {
                drag.paths[0]
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| drag.paths[0].to_string_lossy().to_string())
            } else if is_ru {
                format!("{count} объектов")
            } else {
                format!("{count} items")
            };
            if let Some(ref td) = target_dir {
                let verb = if copy_mod {
                    if is_ru { "Копировать в" } else { "Copy to" }
                } else if is_ru {
                    "Переместить в"
                } else {
                    "Move to"
                };
                label = format!("{label} -> {verb}: {}", localized_folder_name(td, is_ru));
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

fn poll_pane_read(pane: &mut PaneState) -> bool {
    let Some(ref pr) = pane.pending_read else {
        return false;
    };
    if !pr.done.load(Ordering::Acquire) {
        return true;
    }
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
                pane.selected
                    .retain(|sel| items.iter().any(|it| &it.path == sel));
                if pane
                    .selection_anchor
                    .as_ref()
                    .is_some_and(|a| !items.iter().any(|it| &it.path == a))
                {
                    pane.selection_anchor = None;
                }
                pane.items = items;
                pane.last_dir_error = None;
            }
            Err(e) => {
                pane.selected.clear();
                pane.selection_anchor = None;
                pane.items.clear();
                pane.last_dir_error = Some(e);
            }
        }
    }
    pane.pending_read = None;
    pane.is_loading = false;
    false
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
                let mapped = archive::list_archive_dir(&arc_c, &inner_c, sort_by, sort_asc, folders_first)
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
                    });
                if let Ok(mut g) = res_c.lock() {
                    *g = Some(mapped);
                }
                done_c.store(true, Ordering::Release);
            });
            pane.pending_read = Some(PendingDirRead {
                path: vkey,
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
    is_ru: bool,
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
                        RichText::new(if is_ru { "Главная" } else { "Home" })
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
                let parent_lbl = localized_folder_name(parent, is_ru);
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
    is_ru: bool,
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
                        RichText::new(if is_ru { "Тип" } else { "Kind" })
                            .size(11.5)
                            .color(p.text_secondary),
                    );
                    ui.label(RichText::new(&meta.kind_label).size(11.5).color(p.text_primary));
                    ui.end_row();

                    ui.label(
                        RichText::new(if is_ru { "Размер" } else { "Size" })
                            .size(11.5)
                            .color(p.text_secondary),
                    );
                    ui.label(
                        RichText::new(format_bytes_localized(meta.size_bytes, is_ru))
                            .size(11.5)
                            .color(p.text_primary),
                    );
                    ui.end_row();

                    ui.label(
                        RichText::new(if is_ru { "Изменен" } else { "Modified" })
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
                RichText::new(if is_ru { "Путь" } else { "Path" })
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
            render_preview_actions(ui, is_ru, &meta.path, open_path_req, copy_path_req);
        });
}

fn render_preview_find_bar(
    ui: &mut egui::Ui,
    p: &Palette,
    is_ru: bool,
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
        let hint = if is_ru {
            "Поиск в тексте..."
        } else {
            "Find in preview..."
        };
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
    is_ru: bool,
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
    render_preview_actions(ui, is_ru, path, open_path_req, copy_path_req);
}

fn render_preview_actions(
    ui: &mut egui::Ui,
    is_ru: bool,
    path: &Path,
    open_path_req: &mut Option<PathBuf>,
    copy_path_req: &mut Option<PathBuf>,
) {
    ui.horizontal(|ui| {
        if ui.button(if is_ru { "Открыть" } else { "Open" }).clicked() {
            *open_path_req = Some(path.to_path_buf());
        }
        if ui
            .button(if is_ru { "Копировать путь" } else { "Copy path" })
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
    is_ru: bool,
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
                            if is_ru { "Воспроизведение" } else { "Playing" }
                        } else if is_ru {
                            "На паузе"
                        } else {
                            "Paused"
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
                        if is_ru { "Пауза" } else { "Pause" }
                    } else if is_ru {
                        "Воспроизвести"
                    } else {
                        "Play"
                    })
                    .clicked()
                {
                    actions.push(MediaUiAction::TogglePlay);
                }

                if ui
                    .button(if is_ru { "-10с" } else { "-10s" })
                    .on_hover_text(if is_ru { "Назад на 10 сек" } else { "Back 10s" })
                    .clicked()
                {
                    actions.push(MediaUiAction::Seek((st.position_secs - 10.0).max(0.0)));
                }
                if ui
                    .button(if is_ru { "+10с" } else { "+10s" })
                    .on_hover_text(if is_ru { "Вперед на 10 сек" } else { "Forward 10s" })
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
                        if is_ru { "Включить звук" } else { "Unmute" }
                    } else if is_ru {
                        "Без звука"
                    } else {
                        "Mute"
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
    is_ru: bool,
    book: &PdfBookData,
    pdf: &mut crate::pdf::PdfBookController,
) {
    let mut info_parts = vec![String::from(if is_ru { "PDF Книга" } else { "PDF Book" })];
    if book.total_pages > 0 {
        info_parts.push(format!(
            "{}: {}",
            if is_ru { "Стр." } else { "Pages" },
            book.total_pages
        ));
    }
    if book.word_count > 0 {
        info_parts.push(format!(
            "{}: {}",
            if is_ru { "Слов" } else { "Words" },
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
            RichText::new(if is_ru {
                "Документ защищен паролем. Рендер страниц недоступен."
            } else {
                "Password-protected PDF. Page rendering unavailable."
            })
            .size(11.0)
            .color(p.text_secondary),
        );
    }

    ui.add_space(4.0);
    // Toolbar row 1: Mode switcher + Zoom
    ui.horizontal(|ui| {
        if pdf.can_render_pages && book.total_pages > 0 {
            let book_lbl = if is_ru { "Книга" } else { "Book" };
            let scroll_lbl = if is_ru { "Лента" } else { "Scroll" };
            if ui
                .selectable_label(pdf.view_mode == PdfViewMode::Book, book_lbl)
                .on_hover_text(if is_ru {
                    "Постраничный режим книги"
                } else {
                    "Single-page book mode"
                })
                .clicked()
            {
                pdf.view_mode = PdfViewMode::Book;
                pdf.reset_page_scroll = true;
                pdf.request_with_neighbors(pdf.current_page);
            }
            if ui
                .selectable_label(pdf.view_mode == PdfViewMode::Scroll, scroll_lbl)
                .on_hover_text(if is_ru {
                    "Непрерывная лента страниц (вверх-вниз)"
                } else {
                    "Continuous vertical scroll mode"
                })
                .clicked()
            {
                pdf.view_mode = PdfViewMode::Scroll;
                pdf.pending_scroll_to_page = Some(pdf.current_page);
                pdf.request_with_neighbors(pdf.current_page);
            }
        }
        let text_lbl = if is_ru { "Текст" } else { "Text" };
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
                    .on_hover_text(if is_ru {
                        "Сбросить масштаб 100%"
                    } else {
                        "Reset zoom to 100%"
                    })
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
                .on_hover_text(if is_ru {
                    "Назад (Left / PageUp)"
                } else {
                    "Previous page (Left / PageUp)"
                })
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
                .on_hover_text(if is_ru {
                    "Вперёд (Right / PageDown)"
                } else {
                    "Next page (Right / PageDown)"
                })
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
                        RichText::new(if is_ru {
                            "Текстовый слой не найден в этом PDF."
                        } else {
                            "No extractable text layer found in this PDF."
                        })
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
                            RichText::new(if is_ru {
                                "Текстовый слой сокращён до первых 48 000 символов."
                            } else {
                                "Text preview capped at first 48,000 characters."
                            })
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
                                is_ru,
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
                                let prev_lbl = if is_ru { "< Назад" } else { "< Prev" };
                                if ui
                                    .add_enabled(cur > 0, egui::Button::new(prev_lbl).small())
                                    .clicked()
                                {
                                    pdf.step_page(-1);
                                }
                                ui.label(
                                    RichText::new(format!(
                                        "{} {} / {}",
                                        if is_ru { "Стр." } else { "Page" },
                                        cur + 1,
                                        view_pages
                                    ))
                                    .size(11.0)
                                    .color(p.text_secondary),
                                );
                                let next_lbl = if is_ru { "Вперёд >" } else { "Next >" };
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
                                        is_ru,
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
    is_ru: bool,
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
        let lbl = if failed {
            if is_ru {
                format!("Ошибка рендера стр. {}", page_idx + 1)
            } else {
                format!("Failed to render page {}", page_idx + 1)
            }
        } else if is_ru {
            format!("Страница {}...", page_idx + 1)
        } else {
            format!("Page {}...", page_idx + 1)
        };
        ui.painter().text(
            page_rect.center(),
            egui::Align2::CENTER_CENTER,
            lbl,
            egui::FontId::proportional(13.0),
            Color32::from_rgb(120, 126, 138),
        );
    }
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

fn configure_fonts(ctx: &Context) {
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

    for path in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            let mut fonts = FontDefinitions::default();
            fonts.font_data.insert(
                "system_sans".to_owned(),
                FontData::from_owned(bytes).into(),
            );
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .insert(0, "system_sans".to_owned());
            ctx.set_fonts(fonts);
            return;
        }
    }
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
    is_ru: bool,
    path: &Path,
    name: &str,
    is_dir: bool,
    selected_count: usize,
    is_search_view: bool,
    is_pinned: bool,
    open_with_apps: &[AppChoice],
    archive_root: Option<&Path>,
) -> Option<ItemContextAction> {
    apply_compact_menu_style(ui, p);
    let mut action: Option<ItemContextAction> = None;
    let mod_copy = if cfg!(target_os = "macos") { "Cmd+C" } else { "Ctrl+C" };
    let mod_cut = if cfg!(target_os = "macos") { "Cmd+X" } else { "Ctrl+X" };

    if let Some(arc) = archive_root {
        if menu_btn(ui, p, if is_ru { "Открыть" } else { "Open" }, None, false) {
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
                if is_ru {
                    "Извлечь файл рядом с архивом"
                } else {
                    "Extract file next to archive"
                },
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
            if is_ru {
                "Распаковать весь архив"
            } else {
                "Extract entire archive"
            },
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
            if is_ru {
                "Копировать путь в архиве"
            } else {
                "Copy inner path"
            },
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
        if is_ru {
            "Открыть как папку"
        } else {
            "Browse archive"
        }
    } else if is_ru {
        "Открыть"
    } else {
        "Open"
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
            if is_ru {
                "Открыть системно"
            } else {
                "Open with OS"
            },
            None,
            false,
        ) {
            action = Some(ItemContextAction::OpenSystem(path.to_path_buf()));
            ui.close();
        }
        if menu_btn(
            ui,
            p,
            if is_ru {
                "Распаковать сюда"
            } else {
                "Extract here"
            },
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
            if is_ru {
                "Распаковать в папку"
            } else {
                "Extract to folder"
            },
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
            if is_ru {
                "Открыть с помощью"
            } else {
                "Open with"
            },
            |ui| {
                apply_compact_menu_style(ui, p);
                if open_with_apps.is_empty() {
                    ui.label(
                        RichText::new(if is_ru {
                            "Нет готового списка"
                        } else {
                            "No suggested apps"
                        })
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
                    if is_ru {
                        "Выбрать программу..."
                    } else {
                        "Choose application..."
                    },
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
            if is_ru {
                "Показать в папке"
            } else {
                "Reveal in folder"
            },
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
            if is_ru {
                "Открыть в новой вкладке"
            } else {
                "Open in new tab"
            },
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
                if is_ru {
                    "Убрать из избранного"
                } else {
                    "Unpin from Favorites"
                }
            } else if is_ru {
                "В избранное"
            } else {
                "Pin to Favorites"
            },
            None,
            false,
        )
    {
        action = Some(ItemContextAction::TogglePin(path.to_path_buf()));
        ui.close();
    }

    menu_sep(ui, p);

    let copy_lbl = if selected_count > 1 {
        if is_ru {
            format!("Копировать ({selected_count})")
        } else {
            format!("Copy ({selected_count})")
        }
    } else if is_ru {
        String::from("Копировать")
    } else {
        String::from("Copy")
    };
    if menu_btn(ui, p, copy_lbl, Some(mod_copy), false) {
        action = Some(ItemContextAction::CopyOrCut {
            op: ClipboardOp::Copy,
            path: path.to_path_buf(),
        });
        ui.close();
    }

    let cut_lbl = if selected_count > 1 {
        if is_ru {
            format!("Вырезать ({selected_count})")
        } else {
            format!("Cut ({selected_count})")
        }
    } else if is_ru {
        String::from("Вырезать")
    } else {
        String::from("Cut")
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
        if is_ru { "Дублировать" } else { "Duplicate" },
        None,
        false,
    ) {
        action = Some(ItemContextAction::Duplicate(path.to_path_buf()));
        ui.close();
    }

    if selected_count > 1 {
        let batch_lbl = if is_ru {
            format!("Пакетное переименование ({selected_count})")
        } else {
            format!("Batch rename ({selected_count})")
        };
        if menu_btn(ui, p, batch_lbl, Some("F2"), false) {
            action = Some(ItemContextAction::BatchRename(path.to_path_buf()));
            ui.close();
        }
    } else if menu_btn(
        ui,
        p,
        if is_ru { "Переименовать" } else { "Rename" },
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
        if is_ru {
            format!("Сжать в ZIP ({selected_count})")
        } else {
            format!("Compress to ZIP ({selected_count})")
        }
    } else if is_ru {
        String::from("Сжать в ZIP")
    } else {
        String::from("Compress to ZIP")
    };
    if menu_btn(ui, p, zip_lbl, None, false) {
        action = Some(ItemContextAction::CompressZip(path.to_path_buf()));
        ui.close();
    }

    let copy_path_lbl = if selected_count > 1 {
        if is_ru {
            format!("Копировать пути ({selected_count})")
        } else {
            format!("Copy paths ({selected_count})")
        }
    } else if is_ru {
        String::from("Копировать путь")
    } else {
        String::from("Copy path")
    };
    if menu_btn(ui, p, copy_path_lbl, None, false) {
        action = Some(ItemContextAction::CopyPaths(path.to_path_buf()));
        ui.close();
    }

    if menu_btn(
        ui,
        p,
        if is_ru {
            "Открыть в терминале"
        } else {
            "Open in terminal"
        },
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
        if is_ru { "В корзину" } else { "Move to trash" },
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
        if is_ru {
            "Удалить навсегда"
        } else {
            "Delete permanently"
        },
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
            if is_ru { "Свойства" } else { "Properties" },
            None,
            false,
        ) {
            action = Some(ItemContextAction::Properties(path.to_path_buf()));
            ui.close();
        }
    }

    action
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
    let icon_sz = 13.0;
    let pad_x = 7.0;
    let gap = 5.0;
    let h = ui.spacing().interact_size.y.max(22.0);
    let w = pad_x + icon_sz + gap + galley.size().x + pad_x;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());

    if ui.is_rect_visible(rect) {
        let hovered = resp.hovered();
        let bg = if active {
            p.selected_bg
        } else if hovered {
            p.card_hover
        } else {
            Color32::TRANSPARENT
        };
        let stroke = if active {
            Stroke::new(1.0, p.accent)
        } else if hovered {
            Stroke::new(1.0, p.border)
        } else {
            Stroke::NONE
        };
        ui.painter().rect_filled(rect, CornerRadius::same(4), bg);
        if stroke != Stroke::NONE {
            ui.painter()
                .rect_stroke(rect, CornerRadius::same(4), stroke, egui::StrokeKind::Inside);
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

#[cfg(test)]
mod tests {
    use super::apply_click_selection;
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
}
