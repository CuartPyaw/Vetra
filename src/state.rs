//! Reactive state controller, thumbnail disk/memory cache, and 32-frame FIFO
//! seek-bar hover preview state for Vetra.

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet, VecDeque},
    fs,
    io::Cursor,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, Condvar, Mutex, OnceLock},
    time::{Duration, Instant, SystemTime},
};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use chrono::{Local, Utc};
use image::{RgbaImage, codecs::jpeg::JpegEncoder};
use nsh_core::{
    desktop::{WindowAttributes, WindowMode},
    element::desktop::WindowRef,
    file_dialog::{FileFilter, OpenDialog, SaveDialog},
    prelude::*,
};
use crate::{
    library::{
        Library, Media, SUBTITLE_EXTENSIONS, THUMBNAIL_CACHE_PREFIX, VIDEO_EXTENSIONS, clock,
        create_private_dir, default_data_dir, discover, is_subtitle, is_video,
        migrate_legacy_data_dir, thumbnail_key,
    },
    mpv::{CancelToken, DecodeError, Decoder, PreviewFrame, SharedFrame, State as MpvState},
    player_bridge::{
        PlayerBridge, PreviewSurfaceBridge, set_active_bridge, set_active_preview_bridge,
    },
    settings::{AppSettings, AppTheme, next_screenshot_path},
    ui::{self, Toast},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NonEmptyPaths {
    pub first: PathBuf,
    pub rest: Vec<PathBuf>,
}

impl NonEmptyPaths {
    pub fn from_vec(paths: Vec<PathBuf>) -> Option<Self> {
        let mut iter = paths.into_iter();
        let first = iter.next()?;
        Some(Self {
            first,
            rest: iter.collect(),
        })
    }

    pub fn into_vec(self) -> Vec<PathBuf> {
        let mut out = Vec::with_capacity(1 + self.rest.len());
        out.push(self.first);
        out.extend(self.rest);
        out
    }

    pub fn iter(&self) -> impl Iterator<Item = &PathBuf> {
        std::iter::once(&self.first).chain(self.rest.iter())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum LaunchIntent {
    #[default]
    OpenHub,
    PlayTargets {
        targets: NonEmptyPaths,
        subtitles: Vec<PathBuf>,
    },
    AttachSubtitles(NonEmptyPaths),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LibraryTab {
    All,
    Recent,
    Favorites,
}

impl LibraryTab {
    pub fn page_name(self) -> &'static str {
        match self {
            Self::All => "视频库",
            Self::Recent => "最近播放",
            Self::Favorites => "收藏",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Self::All => "你的所有视频，井井有条。",
            Self::Recent => "从上次停下的地方，继续。",
            Self::Favorites => "值得再看一次的精彩。",
        }
    }

    pub fn section_title(self) -> &'static str {
        match self {
            Self::All => "全部视频",
            Self::Recent => "观看记录",
            Self::Favorites => "我的收藏",
        }
    }

    pub fn order(self) -> usize {
        match self {
            Self::All => 0,
            Self::Recent => 1,
            Self::Favorites => 2,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HubPage {
    Library(LibraryTab),
    Player,
    Settings,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppRoute {
    FocusedPlayer,
    Hub(HubPage),
}

impl AppRoute {
    pub fn is_focused_player(self) -> bool {
        matches!(self, Self::FocusedPlayer)
    }

    pub fn is_player_active(self) -> bool {
        matches!(self, Self::FocusedPlayer | Self::Hub(HubPage::Player))
    }

    pub fn library_tab(self) -> Option<LibraryTab> {
        match self {
            Self::Hub(HubPage::Library(tab)) => Some(tab),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlayItem {
    pub path: String,
    pub title: String,
}

impl PlayItem {
    pub fn from_media(media: &Media) -> Self {
        Self {
            path: media.path.clone(),
            title: media.title.clone(),
        }
    }

    pub fn external(path: &Path) -> Self {
        let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let path_str = canonical.to_string_lossy().into_owned();
        let title = canonical
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| path_str.clone());
        Self {
            path: path_str,
            title,
        }
    }
}

struct PendingSubtitles {
    target_path: String,
    files: Vec<PathBuf>,
}

enum LibraryStore {
    Unloaded { data_dir: PathBuf },
    Loaded(Library),
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchConfig {
    pub data_dir: PathBuf,
    pub intent: LaunchIntent,
    pub silent: bool,
    pub enable_mpv: bool,
}

impl Default for LaunchConfig {
    fn default() -> Self {
        Self {
            data_dir: default_data_dir(),
            intent: LaunchIntent::OpenHub,
            silent: std::env::var("VETRA_TEST_SILENT").as_deref() == Ok("1"),
            enable_mpv: std::env::var("VETRA_NO_MPV").as_deref() != Ok("1"),
        }
    }
}

pub const VERSION_TEXT: &str = concat!("vetra ", env!("CARGO_PKG_VERSION"));
pub const HELP_TEXT: &str = "Usage: vetra [--data-dir <DIR>] [VIDEO_OR_FOLDER...]\n\nOptions:\n  -data-dir, --data-dir <DIR>  媒体库和缩略图保存目录\n  -V, --version                显示版本信息\n  -h, --help                   显示帮助信息";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CliAction {
    Run(LaunchConfig),
    PrintHelp,
    PrintVersion,
}

pub fn classify_activation<I, S>(args: I, cwd: Option<&Path>) -> Result<CliAction, String>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let mut cfg = LaunchConfig::default();
    let mut targets = Vec::new();
    let mut subtitles = Vec::new();
    let mut iter = args.into_iter().map(Into::into);
    let mut positional_only = false;

    while let Some(arg) = iter.next() {
        if !positional_only {
            if arg == "--" {
                positional_only = true;
                continue;
            }
            if arg == "-data-dir" || arg == "--data-dir" {
                let val = iter
                    .next()
                    .ok_or_else(|| format!("{arg} 需要指定状态目录路径"))?;
                cfg.data_dir = PathBuf::from(val);
                continue;
            }
            if let Some(val) = arg
                .strip_prefix("--data-dir=")
                .or_else(|| arg.strip_prefix("-data-dir="))
            {
                cfg.data_dir = PathBuf::from(val);
                continue;
            }
            if arg == "-h" || arg == "--help" {
                return Ok(CliAction::PrintHelp);
            }
            if arg == "-V" || arg == "--version" {
                return Ok(CliAction::PrintVersion);
            }
        }

        let Some(mut path) = file_uri_to_path(&arg) else {
            continue;
        };
        if path.is_relative()
            && let Some(base) = cwd
        {
            path = base.join(path);
        }
        if is_subtitle(&path) {
            subtitles.push(path);
        } else {
            targets.push(path);
        }
    }

    cfg.intent = match (
        NonEmptyPaths::from_vec(targets),
        NonEmptyPaths::from_vec(subtitles),
    ) {
        (Some(targets), subs) => LaunchIntent::PlayTargets {
            targets,
            subtitles: subs.map(NonEmptyPaths::into_vec).unwrap_or_default(),
        },
        (None, Some(subtitles)) => LaunchIntent::AttachSubtitles(subtitles),
        (None, None) => LaunchIntent::OpenHub,
    };

    Ok(CliAction::Run(cfg))
}

impl LaunchConfig {
    pub fn parse_args<I, S>(args: I) -> Result<CliAction, String>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        classify_activation(args, None)
    }

    pub fn from_args<I, S>(args: I) -> Result<Self, String>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let cwd = std::env::current_dir().ok();
        match classify_activation(args, cwd.as_deref())? {
            CliAction::Run(cfg) => Ok(cfg),
            CliAction::PrintHelp => {
                println!("{HELP_TEXT}");
                std::process::exit(0);
            }
            CliAction::PrintVersion => {
                println!("{VERSION_TEXT}");
                std::process::exit(0);
            }
        }
    }
}

static PROCESS_CONFIG: OnceLock<LaunchConfig> = OnceLock::new();

static TEST_CONFIG: OnceLock<Mutex<Option<LaunchConfig>>> = OnceLock::new();

pub fn set_process_config(cfg: LaunchConfig) {
    let _ = PROCESS_CONFIG.set(cfg);
}

pub fn set_test_config(cfg: Option<LaunchConfig>) {
    let slot = TEST_CONFIG.get_or_init(|| Mutex::new(None));
    *slot.lock().unwrap_or_else(|e| e.into_inner()) = cfg;
}

pub fn current_config() -> LaunchConfig {
    TEST_CONFIG
        .get()
        .and_then(|m| m.lock().unwrap_or_else(|e| e.into_inner()).clone())
        .or_else(|| PROCESS_CONFIG.get().cloned())
        .unwrap_or_default()
}

/// Simple counting semaphore for bounding concurrent background thumbnail jobs.
struct SlotLimiter {
    active: Mutex<usize>,
    cvar: Condvar,
    max: usize,
}

impl SlotLimiter {
    fn new(max: usize) -> Self {
        Self {
            active: Mutex::new(0),
            cvar: Condvar::new(),
            max,
        }
    }

    fn acquire(&self) {
        let mut g = self.active.lock().unwrap_or_else(|e| e.into_inner());
        while *g >= self.max {
            g = self.cvar.wait(g).unwrap_or_else(|e| e.into_inner());
        }
        *g += 1;
    }

    fn release(&self) {
        let mut g = self.active.lock().unwrap_or_else(|e| e.into_inner());
        *g = g.saturating_sub(1);
        self.cvar.notify_one();
    }
}

#[derive(Clone, PartialEq, Eq)]
struct CachedFileStamp {
    path: String,
    len: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
}

impl CachedFileStamp {
    fn read(path: &str) -> Option<Self> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        let meta = fs::metadata(path).ok()?;
        Some(Self {
            path: path.to_owned(),
            len: meta.len(),
            modified: meta.modified().ok(),
            #[cfg(unix)]
            dev: meta.dev(),
            #[cfg(unix)]
            ino: meta.ino(),
        })
    }
}

pub const MAX_ANCHOR_FRAMES: usize = 32;
pub const MAX_EXACT_FRAMES: usize = 64;

/// Two-tier in-memory preview cache separating sparse timeline keyframe anchors
/// (up to 32) from recent exact/played second frames (up to 64, FIFO).
#[derive(Default)]
pub struct SeekPreviewCache {
    anchors: Vec<(u32, SharedFrame)>,
    exact: VecDeque<(u32, SharedFrame)>,
}

impl SeekPreviewCache {
    pub fn get_exact(&self, second: u32) -> Option<SharedFrame> {
        self.exact
            .iter()
            .rfind(|(s, _)| *s == second)
            .map(|(_, f)| f.clone())
    }

    pub fn get_nearest(&self, second: u32) -> Option<(u32, SharedFrame)> {
        if let Some(exact) = self.get_exact(second) {
            return Some((second, exact));
        }
        let mut best: Option<(u32, u32, &SharedFrame)> = None;
        for (s, frame) in self.exact.iter().chain(self.anchors.iter()) {
            let dist = s.abs_diff(second);
            match best {
                None => best = Some((dist, *s, frame)),
                Some((best_dist, best_sec, _)) => {
                    if dist < best_dist || (dist == best_dist && *s < best_sec) {
                        best = Some((dist, *s, frame));
                    }
                }
            }
        }
        best.map(|(_, s, frame)| (s, frame.clone()))
    }

    pub fn insert_exact(&mut self, second: u32, frame: SharedFrame) {
        if let Some((_, slot)) = self.exact.iter_mut().find(|(s, _)| *s == second) {
            *slot = frame;
            return;
        }
        if self.exact.len() >= MAX_EXACT_FRAMES {
            self.exact.pop_front();
        }
        self.exact.push_back((second, frame));
    }

    pub fn insert_anchor(&mut self, second: u32, frame: SharedFrame) {
        if let Some((_, slot)) = self.anchors.iter_mut().find(|(s, _)| *s == second) {
            *slot = frame;
            return;
        }
        if self.anchors.len() < MAX_ANCHOR_FRAMES {
            self.anchors.push((second, frame));
        }
    }

    pub fn has_second(&self, second: u32) -> bool {
        self.exact.iter().any(|(s, _)| *s == second)
            || self.anchors.iter().any(|(s, _)| *s == second)
    }

    pub fn clear(&mut self) {
        self.anchors.clear();
        self.exact.clear();
    }
}

pub fn presample_seconds(duration: f64, max_samples: usize) -> Vec<u32> {
    if !duration.is_finite() || duration <= 0.0 || max_samples == 0 {
        return Vec::new();
    }
    let max_sec = (duration as u32).saturating_sub(1);
    if max_sec == 0 || max_samples == 1 {
        return vec![0];
    }
    let total_secs = max_sec as usize + 1;
    let count = total_secs.min(max_samples);
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let sec = if count <= 1 {
            0
        } else {
            ((i as u64 * max_sec as u64) / (count as u64 - 1)) as u32
        };
        if out.last().copied() != Some(sec) {
            out.push(sec);
        }
    }
    out
}

fn clamp_actual_second(actual: f64, fallback: u32, duration: f64) -> u32 {
    if !actual.is_finite() || actual < 0.0 {
        return fallback;
    }
    let max_sec = if duration.is_finite() && duration > 0.0 {
        (duration as u32).saturating_sub(1)
    } else {
        u32::MAX
    };
    (actual.round() as u32).min(max_sec)
}

#[derive(Default)]
struct SeekPreviewTracker {
    stamp: Option<CachedFileStamp>,
    cache: SeekPreviewCache,
    active_second: Option<u32>,
    displayed_distance: Option<u32>,
    request_id: u64,
    hover_cancel: Option<CancelToken>,
    presample_cancel: Option<CancelToken>,
    presample_started_for: Option<(String, u32)>,
    prewarm_started_for: Option<String>,
}

impl SeekPreviewTracker {
    fn cancel_inflight(&mut self) {
        if let Some(token) = self.hover_cancel.take() {
            token.cancel();
        }
        self.active_second = None;
        self.displayed_distance = None;
        self.request_id = self.request_id.wrapping_add(1);
    }

    fn cancel_presample(&mut self) {
        if let Some(token) = self.presample_cancel.take() {
            token.cancel();
        }
        self.presample_started_for = None;
        self.prewarm_started_for = None;
    }

    fn reset_all(&mut self) {
        self.cancel_inflight();
        self.cancel_presample();
        self.stamp = None;
        self.cache.clear();
    }
}

pub fn encode_jpeg_bytes(img: &RgbaImage, quality: u8) -> Result<Vec<u8>, String> {
    let mut buf = Cursor::new(Vec::with_capacity(24 * 1024));
    let rgb = image::DynamicImage::ImageRgba8(img.clone()).into_rgb8();
    let mut encoder = JpegEncoder::new_with_quality(&mut buf, quality);
    encoder
        .encode_image(&rgb)
        .map_err(|e| format!("JPEG 编码失败：{e}"))?;
    Ok(buf.into_inner())
}

pub fn jpeg_data_uri(bytes: &[u8]) -> SharedString {
    let mut uri = String::with_capacity(bytes.len() * 4 / 3 + 32);
    uri.push_str("data:image/jpeg;base64,");
    BASE64.encode_string(bytes, &mut uri);
    uri.into()
}

#[derive(Clone)]
pub struct VetraController {
    pub route: Signal<AppRoute>,
    pub scroll_top_tick: Signal<u64>,
    pub play_toggle_tick: Signal<u64>,
    pub query: Signal<SharedString>,
    pub items: Signal<Vec<Media>>,
    pub current: Signal<Option<PlayItem>>,
    pub queue: Signal<Vec<PlayItem>>,
    pub queue_visible: Signal<bool>,
    pub tracks_visible: Signal<bool>,
    pub repeat: Signal<bool>,
    pub fullscreen: Signal<bool>,
    pub busy: Signal<bool>,
    pub manage_mode: Signal<bool>,
    pub selected_paths: Signal<HashSet<String>>,
    pub confirm_batch_remove: Signal<bool>,
    pub player_state: Signal<MpvState>,
    pub scrub_position: Signal<Option<f64>>,
    pub thumbs: Signal<HashMap<String, SharedString>>,

    pub preview_visible: Signal<bool>,
    pub preview_x: Signal<f32>,
    pub preview_y: Signal<f32>,
    pub preview_second: Signal<u32>,
    pub seek_bounds: Signal<Bounds<Points>>,
    pub settings: Signal<AppSettings>,
    pub settings_tab: Signal<SharedString>,

    pub data_dir: PathBuf,
    enable_mpv: bool,
    root_owner: Owner,

    library: Rc<RefCell<LibraryStore>>,
    settings_store: Rc<RefCell<AppSettings>>,
    volume_dirty: Rc<RefCell<bool>>,
    pending_subtitles: Rc<RefCell<Option<PendingSubtitles>>>,
    theme_watch_task: Rc<RefCell<Option<Spawned<()>>>>,
    bridge: PlayerBridge,
    preview_bridge: PreviewSurfaceBridge,
    decoder: Option<Arc<Decoder>>,
    thumb_slots: Arc<SlotLimiter>,
    pending_thumbs: Rc<RefCell<HashSet<String>>>,
    preview_tracker: Rc<RefCell<SeekPreviewTracker>>,
    preview_target_x: Rc<RefCell<f32>>,
    preview_damp_task: Rc<RefCell<Option<Spawned<()>>>>,
    last_save: Rc<RefCell<Instant>>,
    ended_latched: Rc<RefCell<bool>>,
    win_ref: Rc<RefCell<Option<WindowRef>>>,
}

impl VetraController {
    pub fn new(cfg: LaunchConfig, win_ref: WindowRef) -> Self {
        let settings_file = cfg.data_dir.join("settings.json");
        let (initial_settings, settings_error) = match AppSettings::load(&settings_file) {
            Ok(settings) => (settings, None),
            Err(err) => (AppSettings::default(), Some(err)),
        };
        let initial_theme = initial_settings.theme;
        let initial_vol = initial_settings.clamped_volume().unwrap_or(80.0);
        let initial_route = match &cfg.intent {
            LaunchIntent::PlayTargets { .. } => AppRoute::FocusedPlayer,
            LaunchIntent::OpenHub | LaunchIntent::AttachSubtitles(_) => {
                AppRoute::Hub(HubPage::Library(LibraryTab::All))
            }
        };

        let bridge = PlayerBridge::new(cfg.silent, initial_vol, cfg.enable_mpv);
        set_active_bridge(Some(bridge.clone()));
        let preview_bridge = PreviewSurfaceBridge::new();
        set_active_preview_bridge(Some(preview_bridge.clone()));
        let decoder = cfg.enable_mpv.then(|| Arc::new(Decoder::new()));

        let init_mpv = MpvState {
            volume: initial_vol,
            ..Default::default()
        };

        let ctrl = Self {
            route: signal(initial_route),
            scroll_top_tick: signal(0),
            play_toggle_tick: signal(0),
            query: signal(SharedString::from("")),
            items: signal(Vec::new()),
            current: signal(None),
            queue: signal(Vec::new()),
            queue_visible: signal(false),
            tracks_visible: signal(false),
            repeat: signal(false),
            fullscreen: signal(false),
            busy: signal(false),
            manage_mode: signal(false),
            selected_paths: signal(HashSet::new()),
            confirm_batch_remove: signal(false),
            player_state: signal(init_mpv),
            scrub_position: signal(None),
            thumbs: signal(HashMap::new()),
            preview_visible: signal(false),
            preview_x: signal(0.0),
            preview_y: signal(0.0),
            preview_second: signal(0),
            seek_bounds: signal(Bounds::default()),
            settings: signal(initial_settings.clone()),
            settings_tab: signal(SharedString::from("基础")),
            data_dir: cfg.data_dir.clone(),
            enable_mpv: cfg.enable_mpv,
            root_owner: Owner::current(),
            library: Rc::new(RefCell::new(LibraryStore::Unloaded {
                data_dir: cfg.data_dir,
            })),
            settings_store: Rc::new(RefCell::new(initial_settings)),
            volume_dirty: Rc::new(RefCell::new(false)),
            pending_subtitles: Rc::new(RefCell::new(None)),
            theme_watch_task: Rc::new(RefCell::new(None)),
            bridge,
            preview_bridge,
            decoder,
            thumb_slots: Arc::new(SlotLimiter::new(2)),
            pending_thumbs: Rc::new(RefCell::new(HashSet::new())),
            preview_tracker: Rc::new(RefCell::new(SeekPreviewTracker::default())),
            preview_target_x: Rc::new(RefCell::new(0.0)),
            preview_damp_task: Rc::new(RefCell::new(None)),
            last_save: Rc::new(RefCell::new(Instant::now())),
            ended_latched: Rc::new(RefCell::new(false)),
            win_ref: Rc::new(RefCell::new(Some(win_ref))),
        };

        if let Some(err) = settings_error {
            eprintln!("{err}");
            ui::toast(Toast::new("设置读取失败").description(err).warning());
        }

        ctrl.apply_theme_mode(initial_theme);
        ctrl.start_pump();

        match cfg.intent {
            LaunchIntent::OpenHub => {
                ctrl.ensure_library_loaded();
            }
            LaunchIntent::AttachSubtitles(_) => {
                ctrl.ensure_library_loaded();
                ui::toast(Toast::new("请先打开视频后再加载外挂字幕").info());
            }
            LaunchIntent::PlayTargets { targets, subtitles } => {
                ctrl.open_external_targets(targets.into_vec(), subtitles);
            }
        }

        ctrl
    }

    pub fn is_focused_player(&self) -> bool {
        self.route.get_untracked().is_focused_player()
    }

    pub fn is_player_active(&self) -> bool {
        self.route.get_untracked().is_player_active()
    }

    pub fn current_library_tab(&self) -> Option<LibraryTab> {
        self.route.get_untracked().library_tab()
    }

    pub fn ensure_library_loaded(&self) {
        let data_dir = {
            let store = self.library.borrow();
            match &*store {
                LibraryStore::Unloaded { data_dir } => data_dir.clone(),
                LibraryStore::Loaded(_) | LibraryStore::Failed => return,
            }
        };

        let migration_error = if data_dir == default_data_dir() {
            match migrate_legacy_data_dir(&data_dir) {
                Ok(true) => {
                    log::info!(
                        "migrated legacy state directory into {}",
                        data_dir.display()
                    );
                    None
                }
                Ok(false) => None,
                Err(err) => Some(err),
            }
        } else {
            None
        };

        let lib_file = data_dir.join("library.json");
        let load_res = if let Some(err) = migration_error {
            Err(err)
        } else {
            Library::load(&lib_file)
        };

        match load_res {
            Ok(lib) => {
                let initial_items = lib.items.clone();
                let lib_vol = lib.volume.clamp(0.0, 100.0);
                let has_library_folders = !self.settings_store.borrow().library_folders.is_empty();

                *self.library.borrow_mut() = LibraryStore::Loaded(lib);
                self.items.set(initial_items);

                if self.settings_store.borrow().volume.is_none() {
                    let snapshot = {
                        let mut store = self.settings_store.borrow_mut();
                        store.set_volume(lib_vol);
                        store.clone()
                    };
                    self.settings.set(snapshot);
                    if !*self.volume_dirty.borrow() {
                        self.player_state.update(|s| s.volume = lib_vol);
                        self.bridge.set_volume(lib_vol);
                    }
                }

                self.preload_cached_thumbnails();

                if has_library_folders {
                    self.rescan_library_folders_inner(false);
                }
            }
            Err(err) => {
                eprintln!("{err}");
                *self.library.borrow_mut() = LibraryStore::Failed;
                ui::toast(Toast::new("媒体库读取失败").description(err).error());
            }
        }
    }

    pub fn enter_hub(&self) {
        self.ensure_library_loaded();
        self.navigate_hub(HubPage::Library(LibraryTab::All));
    }

    pub fn back_to_library(&self) {
        self.navigate_hub(HubPage::Library(LibraryTab::All));
    }

    /// Spawns a controller-lifetime task under the window's root reactive
    /// `Owner`, so shell/page transitions never cancel in-flight rescans,
    /// imports, or decoders started from an unmounting button subtree.
    fn spawn_root<T: 'static>(
        &self,
        future: impl std::future::Future<Output = T> + 'static,
    ) -> Spawned<T> {
        self.root_owner.run(|| spawn(future))
    }

    fn preload_cached_thumbnails(&self) {
        let thumb_dir = self.data_dir.join("thumbnails");
        prune_legacy_thumbnails(&thumb_dir);
        let items = self.items.get_untracked();
        let mut loaded = HashMap::new();
        for item in &items {
            let key = thumbnail_key(item);
            let path = thumb_dir.join(format!("{key}.jpg"));
            if path.is_file() {
                loaded.insert(key, SharedString::from(path.to_string_lossy().into_owned()));
            }
        }
        if !loaded.is_empty() {
            self.thumbs.set(loaded);
        }
    }

    pub fn ensure_thumbnail(&self, item: &Media) {
        let key = thumbnail_key(item);
        if self.thumbs.with_untracked(|m| m.contains_key(&key)) {
            return;
        }
        if !self.pending_thumbs.borrow_mut().insert(key.clone()) {
            return;
        }
        let disk_path = self.data_dir.join("thumbnails").join(format!("{key}.jpg"));
        let media_path = item.path.clone();
        let decoder = self.decoder.clone();
        let limiter = Arc::clone(&self.thumb_slots);
        let thumbs_sig = self.thumbs;
        let pending = Rc::clone(&self.pending_thumbs);

        drop(self.spawn_root(async move {
            let result: Result<Option<SharedString>, DecodeError> = blocking(move || {
                limiter.acquire();
                let out = (|| {
                    if disk_path.is_file() {
                        return Ok(Some(SharedString::from(
                            disk_path.to_string_lossy().into_owned(),
                        )));
                    }
                    let Some(decoder) = decoder else {
                        return Ok(None);
                    };
                    if let Some(parent) = disk_path.parent() {
                        let _ = create_private_dir(parent);
                    }
                    let token = CancelToken::with_timeout(Duration::from_secs(8));
                    let frame = decoder.thumbnail(&token, &media_path)?;
                    let bytes = encode_jpeg_bytes(&frame, 85).map_err(DecodeError::Media)?;
                    let _ = fs::write(&disk_path, &bytes);
                    Ok(Some(SharedString::from(
                        disk_path.to_string_lossy().into_owned(),
                    )))
                })();
                limiter.release();
                out
            })
            .await
            .unwrap_or(Ok(None));

            match result {
                Ok(Some(uri)) => {
                    thumbs_sig.update(|map| {
                        map.insert(key, uri);
                    });
                }
                Err(DecodeError::Cancelled | DecodeError::DeadlineExceeded) => {
                    pending.borrow_mut().remove(&key);
                }
                _ => {}
            }
        }));
    }

    fn start_pump(&self) {
        let this = self.clone();
        drop(set_interval(Duration::from_millis(80), move || {
            this.tick();
        }));
    }

    fn tick(&self) {
        if !self.is_player_active() {
            if self.preview_visible.get_untracked() {
                self.hide_seek_preview();
            }
            if self.scrub_position.get_untracked().is_some() {
                self.scrub_position.set(None);
            }
        }
        if !self.enable_mpv {
            return;
        }
        if let Some(err) = self.bridge.take_error() {
            ui::toast(Toast::new("播放提示").description(err).error());
        }

        let snap = self.bridge.snapshot();
        if !snap.state.loaded && self.scrub_position.get_untracked().is_some() {
            self.scrub_position.set(None);
        }
        if self.player_state.get_untracked() != snap.state {
            self.player_state.set(snap.state.clone());
        }

        if let Some(curr) = self.current.get_untracked() {
            if snap.state.loaded {
                let pending = {
                    let mut slot = self.pending_subtitles.borrow_mut();
                    if slot
                        .as_ref()
                        .is_some_and(|pending| pending.target_path == curr.path)
                    {
                        slot.take().map(|pending| pending.files)
                    } else {
                        None
                    }
                };
                if let Some(subs) = pending {
                    for sub in subs {
                        if let Some(sub_str) = sub.to_str() {
                            self.bridge.add_subtitle(sub_str.to_owned());
                        }
                    }
                }
            }

            self.ingest_played_frames();
            self.sync_progress_in_memory(&snap.state);

            if snap.state.loaded && snap.state.duration > 0.0 {
                self.maybe_start_presampling(&curr.path, snap.state.duration);
            }

            if snap.state.ended && !*self.ended_latched.borrow() {
                *self.ended_latched.borrow_mut() = true;
                self.save();
                self.next(1);
            } else if !snap.state.ended {
                *self.ended_latched.borrow_mut() = false;
            }

            if snap.state.loaded && self.last_save.borrow().elapsed() >= Duration::from_secs(5) {
                self.save();
            }
        }
    }

    fn sync_progress_in_memory(&self, state: &MpvState) {
        let mut store = self.library.borrow_mut();
        let LibraryStore::Loaded(library) = &mut *store else {
            return;
        };
        library.volume = state.volume;
        let Some(curr) = self.current.get_untracked() else {
            return;
        };
        if !state.loaded {
            return;
        }
        if let Some(item) = library.find_mut(&curr.path) {
            let new_pos = if state.ended { 0.0 } else { state.position };
            let changed = (item.position - new_pos).abs() >= 1.0
                || (item.duration - state.duration).abs() >= 0.5;
            item.position = new_pos;
            item.duration = state.duration;
            if changed {
                let snapshot = library.items.clone();
                drop(store);
                self.items.set(snapshot);
            }
        }
    }

    pub fn save(&self) {
        let state = self.player_state.get_untracked();
        self.sync_progress_in_memory(&state);
        {
            let store = self.library.borrow();
            if let LibraryStore::Loaded(library) = &*store
                && let Err(err) = library.save()
            {
                ui::toast(Toast::new("保存失败").description(err).error());
            }
        }
        if *self.volume_dirty.borrow() {
            let snapshot = {
                let store = self.settings_store.borrow();
                if let Err(err) = store.save() {
                    ui::toast(Toast::new("保存设置失败").description(err).error());
                }
                store.clone()
            };
            *self.volume_dirty.borrow_mut() = false;
            self.settings.set(snapshot);
        }
        *self.last_save.borrow_mut() = Instant::now();
    }

    pub fn navigate_hub(&self, target: HubPage) {
        if target != HubPage::Player {
            self.hide_seek_preview();
            if self.scrub_position.get_untracked().is_some() {
                self.scrub_position.set(None);
            }
        }
        let next_route = AppRoute::Hub(target);
        if self.route.get_untracked() != next_route {
            self.exit_manage_mode();
            self.route.set(next_route);
            if matches!(target, HubPage::Library(_)) && !self.query.get_untracked().is_empty() {
                self.query.set("".into());
            }
        } else {
            self.scroll_top_tick.update(|n| *n = n.wrapping_add(1));
        }
    }

    pub fn filtered_items(&self) -> Vec<Media> {
        let tab = self.route.get().library_tab().unwrap_or(LibraryTab::All);
        self.filtered_items_for(tab)
    }

    pub fn filtered_items_for(&self, tab: LibraryTab) -> Vec<Media> {
        let q = self.query.get().to_lowercase();
        let mut list: Vec<Media> = self.items.with(|items| {
            items
                .iter()
                .filter(|item| Self::matches_filter(item, tab, &q))
                .cloned()
                .collect()
        });

        if tab == LibraryTab::Recent {
            list.sort_by_key(|a| std::cmp::Reverse(a.last_played));
        }
        list
    }

    pub fn has_filtered_items_for(&self, tab: LibraryTab) -> bool {
        let q = self.query.get().to_lowercase();
        self.items
            .with(|items| items.iter().any(|item| Self::matches_filter(item, tab, &q)))
    }

    fn matches_filter(item: &Media, tab: LibraryTab, query_lower: &str) -> bool {
        match tab {
            LibraryTab::Favorites if !item.favorite => return false,
            LibraryTab::Recent if item.last_played.is_none() => return false,
            _ => {}
        }
        query_lower.is_empty() || item.title.to_lowercase().contains(query_lower)
    }

    pub fn play_item(&self, item: PlayItem) {
        self.save();
        let (title, start_pos, updated_items) = {
            let mut store = self.library.borrow_mut();
            if let LibraryStore::Loaded(library) = &mut *store
                && let Some(media) = library.find_mut(&item.path)
            {
                let mut pos = media.position;
                if media.duration > 0.0 && pos >= media.duration - 3.0 {
                    pos = 0.0;
                }
                media.last_played = Some(Utc::now());
                let title = media.title.clone();
                let items = library.items.clone();
                let _ = library.save();
                (title, pos, Some(items))
            } else {
                (item.title.clone(), 0.0, None)
            }
        };

        if let Some(items) = updated_items {
            self.items.set(items);
        }

        let resolved = PlayItem {
            path: item.path,
            title,
        };
        let now_stamp = CachedFileStamp::read(&resolved.path);
        {
            let mut tracker = self.preview_tracker.borrow_mut();
            if self
                .current
                .get_untracked()
                .as_ref()
                .map(|c| c.path.as_str())
                != Some(resolved.path.as_str())
                || tracker.stamp != now_stamp
            {
                tracker.reset_all();
                tracker.stamp = now_stamp;
                self.preview_bridge.set_frame(None);
            }
        }
        self.hide_seek_preview();
        self.scrub_position.set(None);
        *self.ended_latched.borrow_mut() = false;
        self.current.set(Some(resolved.clone()));
        self.queue.update(|q| {
            if !q.iter().any(|p| p.path == resolved.path) {
                q.push(resolved.clone());
            }
        });
        if matches!(self.route.get_untracked(), AppRoute::Hub(_)) {
            self.route.set(AppRoute::Hub(HubPage::Player));
        }

        if let Some(win) = self.win_ref.borrow().as_ref() {
            let mut attrs = WindowAttributes::default();
            attrs.title = Some(format!("{} — Vetra", resolved.title));
            win.set(attrs);
        }

        self.bridge.open(resolved.path.clone(), start_pos);
        self.start_prewarm(&resolved.path);
    }

    pub fn play(&self, path: &str) {
        let item = {
            let store = self.library.borrow();
            if let LibraryStore::Loaded(library) = &*store
                && let Some(media) = library.find(path)
            {
                Some(PlayItem::from_media(media))
            } else {
                None
            }
        }
        .or_else(|| {
            self.queue
                .get_untracked()
                .into_iter()
                .find(|p| p.path == path)
        })
        .unwrap_or_else(|| PlayItem::external(Path::new(path)));
        self.play_item(item);
    }

    pub fn play_from_filtered(&self, path: &str) {
        let items: Vec<PlayItem> = self
            .filtered_items()
            .into_iter()
            .map(|m| PlayItem::from_media(&m))
            .collect();
        if !items.is_empty() {
            self.queue.set(items);
        }
        self.play(path);
    }

    fn open_external_targets(&self, targets: Vec<PathBuf>, subtitles: Vec<PathBuf>) {
        if targets.is_empty() {
            ui::toast(Toast::new("没有找到支持的视频文件").warning());
            return;
        }
        let has_dir = targets.iter().any(|p| p.is_dir());
        if !has_dir {
            let mut items = Vec::new();
            let mut seen = HashSet::new();
            for path in &targets {
                if fs::metadata(path).is_ok_and(|m| m.is_file()) && is_video(path) {
                    let item = PlayItem::external(path);
                    if seen.insert(item.path.clone()) {
                        items.push(item);
                    }
                }
            }
            if items.is_empty() {
                ui::toast(Toast::new("没有找到支持的视频文件").warning());
                return;
            }
            let first = items[0].clone();
            self.queue.set(items);
            if !subtitles.is_empty() {
                *self.pending_subtitles.borrow_mut() = Some(PendingSubtitles {
                    target_path: first.path.clone(),
                    files: subtitles,
                });
            } else {
                *self.pending_subtitles.borrow_mut() = None;
            }
            self.play_item(first);
            return;
        }

        if self.busy.get_untracked() {
            ui::toast(Toast::new("正在扫描，请稍候").info());
            return;
        }
        self.busy.set(true);
        let this = self.clone();
        drop(self.spawn_root(async move {
            let res = blocking(move || discover(&targets))
                .await
                .unwrap_or_else(|e| Err(format!("扫描任务异常：{e}")));
            this.busy.set(false);
            match res {
                Ok(found) if found.is_empty() => {
                    ui::toast(Toast::new("没有找到支持的视频文件").warning());
                }
                Ok(found) => {
                    let items: Vec<PlayItem> = found
                        .into_iter()
                        .map(|m| PlayItem {
                            path: m.path,
                            title: m.title,
                        })
                        .collect();
                    let first = items[0].clone();
                    this.queue.set(items);
                    if !subtitles.is_empty() {
                        *this.pending_subtitles.borrow_mut() = Some(PendingSubtitles {
                            target_path: first.path.clone(),
                            files: subtitles,
                        });
                    } else {
                        *this.pending_subtitles.borrow_mut() = None;
                    }
                    this.play_item(first);
                }
                Err(err) => {
                    ui::toast(Toast::new("打开失败").description(err).error());
                }
            }
        }));
    }

    pub fn toggle_play(&self) {
        if self.current.get_untracked().is_none() {
            return;
        }
        if !self.enable_mpv {
            self.player_state.update(|s| s.paused = !s.paused);
            return;
        }
        self.bridge.toggle_play();
    }

    /// Toggles playback from a keyboard shortcut (`Space` / `K`) and pulses
    /// the Play/Pause button so keyboard control matches mouse click feedback.
    pub fn toggle_play_from_key(&self) {
        if self.current.get_untracked().is_none() {
            return;
        }
        self.play_toggle_tick.update(|n| *n = n.wrapping_add(1));
        self.toggle_play();
    }

    pub fn stop_playback(&self) {
        if self.current.get_untracked().is_none() {
            return;
        }
        self.save();
        self.hide_seek_preview();
        self.scrub_position.set(None);
        self.preview_tracker.borrow_mut().reset_all();
        self.preview_bridge.set_frame(None);
        *self.pending_subtitles.borrow_mut() = None;
        *self.ended_latched.borrow_mut() = false;
        self.bridge.stop();
        self.player_state.update(|s| {
            s.loaded = false;
            s.paused = true;
            s.ended = false;
            s.position = 0.0;
            s.duration = 0.0;
            s.width = 0;
            s.height = 0;
            s.title.clear();
            s.codec.clear();
            s.tracks.clear();
        });
        self.current.set(None);
    }

    pub fn next(&self, delta: isize) {
        let queue = self.queue.get_untracked();
        let Some(curr) = self.current.get_untracked() else {
            return;
        };
        let Some(idx) = queue.iter().position(|p| p.path == curr.path) else {
            return;
        };
        if queue.is_empty() {
            return;
        }
        let target = if self.repeat.get_untracked() {
            (idx as isize + delta).rem_euclid(queue.len() as isize)
        } else {
            idx as isize + delta
        };
        if target >= 0 && (target as usize) < queue.len() {
            let next_item = queue[target as usize].clone();
            self.play_item(next_item);
        }
    }

    pub fn displayed_position(&self) -> f64 {
        if let Some(scrub) = self.scrub_position.get() {
            let duration = self.player_state.with_untracked(|s| s.duration);
            if duration > 0.0 {
                scrub.clamp(0.0, duration)
            } else {
                scrub.max(0.0)
            }
        } else {
            self.player_state.get().position
        }
    }

    pub fn scrub_to(&self, seconds: f64) {
        if self.current.get_untracked().is_none() || !seconds.is_finite() {
            return;
        }
        let duration = self.player_state.with_untracked(|s| s.duration);
        let clamped = if duration > 0.0 {
            seconds.clamp(0.0, duration)
        } else {
            seconds.max(0.0)
        };
        self.scrub_position.set(Some(clamped));
    }

    pub fn commit_scrub(&self, seconds: f64) {
        let was_scrubbing = self.scrub_position.get_untracked().is_some();
        if self.current.get_untracked().is_none() || !seconds.is_finite() {
            self.scrub_position.set(None);
            return;
        }
        let duration = self.player_state.with_untracked(|s| s.duration);
        let clamped = if duration > 0.0 {
            seconds.clamp(0.0, duration)
        } else {
            seconds.max(0.0)
        };
        let current_pos = self.player_state.with_untracked(|s| s.position);
        if was_scrubbing || (current_pos - clamped).abs() > 0.05 {
            self.seek_to(clamped);
        }
        self.scrub_position.set(None);
    }

    pub fn seek_to(&self, seconds: f64) {
        if self.current.get_untracked().is_none() || !seconds.is_finite() {
            return;
        }
        let clamped = self.player_state.with_untracked(|s| {
            if s.duration > 0.0 {
                seconds.clamp(0.0, s.duration)
            } else {
                seconds.max(0.0)
            }
        });
        self.player_state.update(|s| {
            s.position = clamped;
            s.ended = false;
            if self.enable_mpv {
                s.seeking = true;
            }
        });
        self.bridge.seek(clamped);
    }

    pub fn seek_by(&self, delta: f64) {
        if self.current.get_untracked().is_none() || !delta.is_finite() {
            return;
        }
        self.scrub_position.set(None);
        self.player_state.update(|s| {
            let raw = (s.position + delta).max(0.0);
            s.position = if s.duration > 0.0 {
                raw.min(s.duration)
            } else {
                raw
            };
            s.ended = false;
            if self.enable_mpv {
                s.seeking = true;
            }
        });
        self.bridge.seek_relative(delta);
    }

    pub fn set_volume(&self, volume: f64) {
        let clamped = volume.clamp(0.0, 100.0);
        self.player_state.update(|s| s.volume = clamped);
        self.settings_store.borrow_mut().set_volume(clamped);
        *self.volume_dirty.borrow_mut() = true;
        if let LibraryStore::Loaded(library) = &mut *self.library.borrow_mut() {
            library.volume = clamped;
        }
        self.bridge.set_volume(clamped);
    }

    pub fn cycle_mute(&self) {
        if !self.enable_mpv {
            self.player_state.update(|s| s.muted = !s.muted);
            return;
        }
        self.bridge.cycle_mute();
    }

    pub fn set_speed(&self, speed: f64) {
        self.player_state.update(|s| s.speed = speed);
        self.bridge.set_speed(speed);
    }

    pub fn set_track(&self, property: &str, value: &str) {
        self.bridge.set_property(property, value);
    }

    pub fn toggle_favorite(&self, path: &str) {
        let mut store = self.library.borrow_mut();
        let LibraryStore::Loaded(library) = &mut *store else {
            return;
        };
        if let Some(item) = library.find_mut(path) {
            item.favorite = !item.favorite;
            let snapshot = library.items.clone();
            let save_res = library.save();
            drop(store);
            self.items.set(snapshot);
            if let Err(err) = save_res {
                ui::toast(Toast::new("保存收藏失败").description(err).error());
            }
        }
    }

    pub fn enqueue(&self, path: &str) {
        let item = {
            let store = self.library.borrow();
            if let LibraryStore::Loaded(library) = &*store
                && let Some(media) = library.find(path)
            {
                PlayItem::from_media(media)
            } else {
                PlayItem::external(Path::new(path))
            }
        };
        self.queue.update(|q| {
            if !q.iter().any(|p| p.path == item.path) {
                q.push(item);
            }
        });
        ui::toast(Toast::new("已加入播放队列").info());
    }

    pub fn remove_from_queue(&self, path: &str) {
        if self
            .current
            .get_untracked()
            .as_ref()
            .map(|c| c.path.as_str())
            == Some(path)
        {
            return;
        }
        self.queue.update(|q| q.retain(|p| p.path != path));
    }

    pub fn enter_manage_mode(&self) {
        let tab = self.current_library_tab().unwrap_or(LibraryTab::All);
        if self.filtered_items_untracked(tab).is_empty() {
            return;
        }
        self.selected_paths.set(HashSet::new());
        self.confirm_batch_remove.set(false);
        self.manage_mode.set(true);
    }

    pub fn exit_manage_mode(&self) {
        if self.manage_mode.get_untracked() {
            self.manage_mode.set(false);
        }
        if self.confirm_batch_remove.get_untracked() {
            self.confirm_batch_remove.set(false);
        }
        if !self.selected_paths.get_untracked().is_empty() {
            self.selected_paths.set(HashSet::new());
        }
    }

    pub fn toggle_select(&self, path: &str) {
        if self
            .current
            .get_untracked()
            .as_ref()
            .map(|c| c.path.as_str())
            == Some(path)
        {
            return;
        }
        self.selected_paths.update(|set| {
            if !set.remove(path) {
                set.insert(path.to_owned());
            }
        });
    }

    pub fn selectable_paths_for(&self, tab: LibraryTab) -> Vec<String> {
        let curr = self.current.get();
        let curr_path = curr.as_ref().map(|c| c.path.as_str());
        self.filtered_items_for(tab)
            .into_iter()
            .filter(|item| curr_path != Some(item.path.as_str()))
            .map(|item| item.path)
            .collect()
    }

    pub fn toggle_select_all(&self) {
        let tab = self.current_library_tab().unwrap_or(LibraryTab::All);
        let curr = self.current.get_untracked();
        let curr_path = curr.as_ref().map(|c| c.path.as_str());
        let selectable: Vec<String> = self
            .filtered_items_untracked(tab)
            .into_iter()
            .filter(|item| curr_path != Some(item.path.as_str()))
            .map(|item| item.path)
            .collect();
        if selectable.is_empty() {
            return;
        }
        let all_selected = self
            .selected_paths
            .with_untracked(|set| selectable.iter().all(|p| set.contains(p)));
        self.selected_paths.update(|set| {
            if all_selected {
                for p in &selectable {
                    set.remove(p);
                }
            } else {
                for p in selectable {
                    set.insert(p);
                }
            }
        });
    }

    pub fn enqueue_selected(&self) {
        let selected = self.selected_paths.get_untracked();
        if selected.is_empty() {
            return;
        }
        let tab = self.current_library_tab().unwrap_or(LibraryTab::All);
        let mut ordered: Vec<PlayItem> = self
            .filtered_items_untracked(tab)
            .into_iter()
            .filter(|item| selected.contains(&item.path))
            .map(|item| PlayItem::from_media(&item))
            .collect();
        for path in &selected {
            if !ordered.iter().any(|item| &item.path == path) {
                ordered.push(PlayItem::external(Path::new(path)));
            }
        }
        let mut added = 0usize;
        self.queue.update(|q| {
            for item in ordered {
                if !q.iter().any(|existing| existing.path == item.path) {
                    q.push(item);
                    added += 1;
                }
            }
        });
        if added > 0 {
            ui::toast(Toast::new(format!("已将 {added} 个视频加入播放队列")).info());
        } else {
            ui::toast(Toast::new("所选视频已在播放队列中").info());
        }
        self.exit_manage_mode();
    }

    pub fn request_batch_remove(&self) {
        if !self.selected_paths.get_untracked().is_empty() {
            self.confirm_batch_remove.set(true);
        }
    }

    pub fn remove_from_library(&self, path: &str) {
        if self
            .current
            .get_untracked()
            .as_ref()
            .map(|c| c.path.as_str())
            == Some(path)
        {
            ui::toast(Toast::new("正在播放的视频无法移除").info());
            return;
        }
        let targets: HashSet<String> = [path.to_owned()].into();
        self.remove_paths_from_library(&targets);
    }

    pub fn remove_selected_from_library(&self) {
        let curr = self.current.get_untracked();
        let curr_path = curr.as_ref().map(|c| c.path.as_str());
        let targets: HashSet<String> = self
            .selected_paths
            .get_untracked()
            .into_iter()
            .filter(|p| curr_path != Some(p.as_str()))
            .collect();
        self.confirm_batch_remove.set(false);
        if targets.is_empty() {
            self.exit_manage_mode();
            return;
        }
        self.remove_paths_from_library(&targets);
        self.exit_manage_mode();
    }

    fn remove_paths_from_library(&self, targets: &HashSet<String>) {
        if targets.is_empty() {
            return;
        }
        let (removed, snapshot, save_res) = {
            let mut store = self.library.borrow_mut();
            let LibraryStore::Loaded(library) = &mut *store else {
                return;
            };
            let removed = library.remove_paths(targets);
            let snapshot = library.items.clone();
            let save_res = library.save();
            (removed, snapshot, save_res)
        };
        if removed.is_empty() {
            return;
        }
        let removed_paths: HashSet<String> = removed.iter().map(|m| m.path.clone()).collect();
        let removed_thumb_keys: Vec<String> = removed.iter().map(thumbnail_key).collect();

        self.items.set(snapshot);
        self.queue
            .update(|q| q.retain(|p| !removed_paths.contains(&p.path)));
        self.selected_paths
            .update(|set| set.retain(|p| !removed_paths.contains(p)));
        self.thumbs.update(|map| {
            for key in &removed_thumb_keys {
                map.remove(key);
            }
        });

        if let Err(err) = save_res {
            ui::toast(Toast::new("移除视频失败").description(err).error());
        } else if removed.len() == 1 {
            ui::toast(
                Toast::new("已从媒体库移除")
                    .description(removed[0].title.clone())
                    .info(),
            );
        } else {
            ui::toast(Toast::new(format!("已从媒体库移除 {} 个视频", removed.len())).info());
        }

        if self.manage_mode.get_untracked() {
            let tab = self.current_library_tab().unwrap_or(LibraryTab::All);
            if self.filtered_items_untracked(tab).is_empty() {
                self.exit_manage_mode();
            }
        }
    }

    fn filtered_items_untracked(&self, tab: LibraryTab) -> Vec<Media> {
        let q = self.query.get_untracked().to_lowercase();
        let mut list: Vec<Media> = self
            .items
            .get_untracked()
            .into_iter()
            .filter(|item| Self::matches_filter(item, tab, &q))
            .collect();
        if tab == LibraryTab::Recent {
            list.sort_by_key(|a| std::cmp::Reverse(a.last_played));
        }
        list
    }

    pub fn toggle_fullscreen(&self) {
        let next = !self.fullscreen.get_untracked();
        self.fullscreen.set(next);
        if next && matches!(self.route.get_untracked(), AppRoute::Hub(_)) {
            self.route.set(AppRoute::Hub(HubPage::Player));
        }
        if let Some(win) = self.win_ref.borrow().as_ref() {
            win.set_mode(if next {
                WindowMode::FullScreen
            } else {
                WindowMode::Normal
            });
        }
    }

    pub fn toggle_maximize(&self) {
        if let Some(win) = self.win_ref.borrow().as_ref() {
            let is_max = win
                .state()
                .is_some_and(|s| s.mode == WindowMode::Maximized);
            win.set_mode(if is_max {
                WindowMode::Normal
            } else {
                WindowMode::Maximized
            });
        }
    }

    pub fn minimize_window(&self) {
        if let Some(win) = self.win_ref.borrow().as_ref() {
            win.minimize();
        }
    }

    pub fn close_window(&self) {
        self.shutdown();
        if let Some(win) = self.win_ref.borrow().as_ref() {
            win.close();
        }
    }

    pub fn pick_media(&self, folders: bool) {
        if self.busy.get_untracked() {
            return;
        }
        let this = self.clone();
        drop(self.spawn_root(async move {
            let dialog = if folders {
                OpenDialog::folders().title("添加视频文件夹")
            } else {
                OpenDialog::files()
                    .multiple(true)
                    .title("打开视频")
                    .filter(FileFilter::new("视频文件", VIDEO_EXTENSIONS.iter().copied()))
            };
            match pick_paths(dialog).await {
                Ok(Some(paths)) if !paths.is_empty() => {
                    if this.is_focused_player() {
                        this.open_external_targets(paths, Vec::new());
                    } else {
                        this.import_paths(paths, !folders);
                    }
                }
                Ok(_) => {}
                Err(err) => {
                    ui::toast(Toast::new("打开文件选择器失败").description(err).error());
                }
            }
        }));
    }

    pub fn import_paths(&self, paths: Vec<PathBuf>, auto_play: bool) {
        self.import_paths_with_subtitles(paths, Vec::new(), auto_play);
    }

    fn import_paths_with_subtitles(
        &self,
        paths: Vec<PathBuf>,
        subtitles: Vec<PathBuf>,
        auto_play: bool,
    ) {
        self.ensure_library_loaded();
        if self.busy.get_untracked() {
            ui::toast(Toast::new("正在导入，请稍候").info());
            return;
        }
        self.busy.set(true);
        let this = self.clone();
        drop(self.spawn_root(async move {
            let res = blocking(move || discover(&paths))
                .await
                .unwrap_or_else(|e| Err(format!("扫描任务异常：{e}")));
            this.busy.set(false);
            match res {
                Ok(found) if found.is_empty() => {
                    ui::toast(Toast::new("没有找到支持的视频文件").warning());
                }
                Ok(found) => {
                    let count = found.len();
                    let new_queue: Vec<PlayItem> = found.iter().map(PlayItem::from_media).collect();
                    let first_item = new_queue[0].clone();
                    let merged = {
                        let mut store = this.library.borrow_mut();
                        if let LibraryStore::Loaded(library) = &mut *store {
                            library.merge(found);
                            let save_res = library.save();
                            let items = library.items.clone();
                            drop(store);
                            if let Err(err) = save_res {
                                ui::toast(Toast::new("保存媒体库失败").description(err).error());
                            }
                            Some(items)
                        } else {
                            None
                        }
                    };
                    if let Some(items) = merged {
                        this.items.set(items);
                    }
                    if auto_play {
                        this.queue.set(new_queue);
                        if !subtitles.is_empty() {
                            *this.pending_subtitles.borrow_mut() = Some(PendingSubtitles {
                                target_path: first_item.path.clone(),
                                files: subtitles,
                            });
                        } else {
                            *this.pending_subtitles.borrow_mut() = None;
                        }
                        this.play_item(first_item);
                    } else {
                        this.navigate_hub(HubPage::Library(LibraryTab::All));
                        ui::toast(Toast::new(format!("已导入 {count} 个视频")).success());
                    }
                }
                Err(err) => {
                    ui::toast(Toast::new("导入失败").description(err).error());
                }
            }
        }));
    }

    pub fn pick_subtitle(&self) {
        let this = self.clone();
        drop(self.spawn_root(async move {
            let dialog = OpenDialog::files()
                .title("添加外挂字幕")
                .filter(FileFilter::new(
                    "字幕文件",
                    SUBTITLE_EXTENSIONS.iter().copied(),
                ));
            match pick_paths(dialog).await {
                Ok(Some(paths)) if !paths.is_empty() => {
                    if let Some(first) = paths.first().and_then(|p| p.to_str()) {
                        this.bridge.add_subtitle(first.to_owned());
                        ui::toast(Toast::new("已加载外挂字幕").success());
                    }
                }
                Ok(_) => {}
                Err(err) => {
                    ui::toast(Toast::new("打开字幕失败").description(err).error());
                }
            }
        }));
    }

    pub fn take_screenshot(&self) {
        if !self.player_state.get_untracked().loaded {
            return;
        }
        let settings = self.settings.get_untracked();
        let dir = settings.effective_screenshot_dir(&self.data_dir);
        let stamp = Local::now().format("%Y%m%d-%H%M%S").to_string();

        if settings.screenshot_ask_every_time {
            let this = self.clone();
            drop(self.spawn_root(async move {
                let default_name = format!("Vetra-{stamp}.png");
                let dialog = SaveDialog::new()
                    .title("保存视频截图")
                    .directory(dir)
                    .file_name(default_name)
                    .filter(FileFilter::new("PNG 图片", ["png"]));
                match pick_save_path(dialog).await {
                    Ok(Some(path)) => {
                        let display = path.display().to_string();
                        let bridge = this.bridge.clone();
                        let path_str = path.to_string_lossy().into_owned();
                        let shot_res = blocking(move || bridge.screenshot(path_str))
                            .await
                            .unwrap_or_else(|e| Err(e.to_string()));
                        match shot_res {
                            Ok(()) => {
                                ui::toast(
                                    Toast::new("截图已保存")
                                        .description(display)
                                        .success(),
                                );
                            }
                            Err(err) => {
                                ui::toast(Toast::new("截图失败").description(err).error());
                            }
                        }
                    }
                    Ok(None) => {}
                    Err(err) => {
                        ui::toast(Toast::new("打开保存对话框失败").description(err).error());
                    }
                }
            }));
        } else {
            let bridge = self.bridge.clone();
            drop(self.spawn_root(async move {
                let shot_res = blocking(move || -> Result<String, String> {
                    fs::create_dir_all(&dir)
                        .map_err(|e| format!("创建截图目录失败 ({})：{e}", dir.display()))?;
                    let path = next_screenshot_path(&dir, &stamp);
                    let display = path.display().to_string();
                    let path_str = path.to_string_lossy().into_owned();
                    bridge.screenshot(path_str)?;
                    Ok(display)
                })
                .await
                .unwrap_or_else(|e| Err(e.to_string()));
                match shot_res {
                    Ok(display) => {
                        ui::toast(Toast::new("截图已保存").description(display).success());
                    }
                    Err(err) => {
                        ui::toast(Toast::new("截图失败").description(err).error());
                    }
                }
            }));
        }
    }

    // ---- Settings & Library Folders ----------------------------------------

    fn apply_theme_mode(&self, theme: AppTheme) {
        self.stop_theme_watch();
        let resolved = theme.resolve_appearance();
        set_color_scheme(resolved);
        if theme == AppTheme::System {
            let last = Rc::new(RefCell::new(resolved));
            let handle = self.root_owner.run(|| {
                set_interval(Duration::from_millis(1500), move || {
                    let next = AppTheme::System.resolve_appearance();
                    let mut prev = last.borrow_mut();
                    if *prev != next {
                        *prev = next;
                        set_color_scheme(next);
                    }
                })
            });
            *self.theme_watch_task.borrow_mut() = Some(handle);
        }
    }

    fn stop_theme_watch(&self) {
        if let Some(handle) = self.theme_watch_task.borrow_mut().take() {
            handle.cancel();
        }
    }

    pub fn set_settings_tab(&self, tab: &str) {
        self.settings_tab.set(SharedString::from(tab.to_owned()));
    }

    pub fn set_app_theme(&self, theme: AppTheme) {
        let (snapshot, save_res) = {
            let mut store = self.settings_store.borrow_mut();
            store.theme = theme;
            let res = store.save();
            (store.clone(), res)
        };
        self.settings.set(snapshot);
        self.apply_theme_mode(theme);
        if let Err(err) = save_res {
            ui::toast(Toast::new("保存外观设置失败").description(err).error());
        }
    }

    pub fn pick_library_folder(&self) {
        let this = self.clone();
        drop(self.spawn_root(async move {
            let dialog = OpenDialog::folders().title("添加媒体库位置");
            match pick_paths(dialog).await {
                Ok(Some(paths)) => {
                    for path in paths {
                        this.add_library_folder(path);
                    }
                }
                Ok(None) => {}
                Err(err) => {
                    ui::toast(Toast::new("打开文件夹选择器失败").description(err).error());
                }
            }
        }));
    }

    pub fn add_library_folder(&self, path: PathBuf) {
        let add_res = {
            let mut store = self.settings_store.borrow_mut();
            match store.add_library_folder(&path) {
                Ok((canonical, true)) => {
                    let save_res = store.save();
                    Ok(Some((canonical, store.clone(), save_res)))
                }
                Ok((_, false)) => Ok(None),
                Err(err) => Err(err),
            }
        };

        let (canonical, snapshot, save_res) = match add_res {
            Ok(Some(added)) => added,
            Ok(None) => {
                ui::toast(Toast::new("该文件夹已在媒体库位置中").info());
                return;
            }
            Err(err) => {
                ui::toast(Toast::new("添加媒体库位置失败").description(err).error());
                return;
            }
        };

        self.settings.set(snapshot);
        if let Err(err) = save_res {
            ui::toast(Toast::new("保存设置失败").description(err).error());
        }

        if self.busy.get_untracked() {
            ui::toast(
                Toast::new("已添加媒体库位置")
                    .description("当前正在扫描中，稍后可点击重新扫描")
                    .info(),
            );
            return;
        }

        self.busy.set(true);
        let this = self.clone();
        let scan_path = PathBuf::from(canonical);
        drop(self.spawn_root(async move {
            let res = blocking(move || discover(&[scan_path]))
                .await
                .unwrap_or_else(|e| Err(format!("扫描任务异常：{e}")));
            this.busy.set(false);
            match res {
                Ok(found) => {
                    let total_found = found.len();
                    let update_res = {
                        let mut store = this.library.borrow_mut();
                        if let LibraryStore::Loaded(library) = &mut *store {
                            let before_len = library.items.len();
                            library.merge(found);
                            let added_count = library.items.len().saturating_sub(before_len);
                            let save_res = library.save();
                            let snapshot = library.items.clone();
                            Some((added_count, snapshot, save_res))
                        } else {
                            None
                        }
                    };
                    let Some((added_count, snapshot, save_res)) = update_res else {
                        return;
                    };
                    this.items.set(snapshot);
                    if let Err(err) = save_res {
                        ui::toast(Toast::new("保存媒体库失败").description(err).error());
                    } else if added_count > 0 {
                        ui::toast(
                            Toast::new("已添加媒体库位置")
                                .description(format!("新增 {added_count} 个视频"))
                                .success(),
                        );
                    } else if total_found > 0 {
                        ui::toast(
                            Toast::new("已添加媒体库位置")
                                .description(format!("检测到 {total_found} 个已有视频"))
                                .success(),
                        );
                    } else {
                        ui::toast(
                            Toast::new("已添加媒体库位置")
                                .description("暂未发现支持的视频文件")
                                .success(),
                        );
                    }
                }
                Err(err) => {
                    ui::toast(Toast::new("扫描媒体库位置失败").description(err).error());
                }
            }
        }));
    }

    pub fn remove_library_folder(&self, folder: &str) {
        let removed_entry = {
            let mut store = self.settings_store.borrow_mut();
            if !store.remove_library_folder(folder) {
                None
            } else {
                let kept: Vec<PathBuf> = store.library_folders.iter().map(PathBuf::from).collect();
                let save_res = store.save();
                Some((kept, store.clone(), save_res))
            }
        };
        let Some((kept_folders, settings_snapshot, settings_save_res)) = removed_entry else {
            return;
        };

        self.settings.set(settings_snapshot);
        if let Err(err) = settings_save_res {
            ui::toast(Toast::new("保存设置失败").description(err).error());
        }

        let (removed, snapshot, lib_save_res) = {
            let mut store = self.library.borrow_mut();
            if let LibraryStore::Loaded(library) = &mut *store {
                let removed = library.remove_in_folder(Path::new(folder), &kept_folders);
                let save_res = if removed.is_empty() {
                    Ok(())
                } else {
                    library.save()
                };
                let snapshot = library.items.clone();
                (removed, snapshot, save_res)
            } else {
                (Vec::new(), self.items.get_untracked(), Ok(()))
            }
        };

        if !removed.is_empty() {
            self.apply_removed_media(&removed, snapshot);
        }

        if let Err(err) = lib_save_res {
            ui::toast(Toast::new("更新媒体库失败").description(err).error());
        } else if !removed.is_empty() {
            ui::toast(
                Toast::new("已移除媒体库位置")
                    .description(format!("同时移除了 {} 个关联视频", removed.len()))
                    .info(),
            );
        } else {
            ui::toast(Toast::new("已移除媒体库位置").info());
        }
    }

    pub fn rescan_library_folders(&self) {
        self.rescan_library_folders_inner(true);
    }

    fn rescan_library_folders_inner(&self, interactive: bool) {
        if self.busy.get_untracked() {
            if interactive {
                ui::toast(Toast::new("正在扫描，请稍候").info());
            }
            return;
        }
        let folders = self.settings_store.borrow().library_folders.clone();
        if folders.is_empty() {
            if interactive {
                ui::toast(Toast::new("尚未添加媒体库位置").info());
            }
            return;
        }

        self.busy.set(true);
        let this = self.clone();
        drop(self.spawn_root(async move {
            let res = blocking(move || {
                let mut scanned_folders = Vec::new();
                let mut discovered_items = Vec::new();
                let mut discovered_paths = HashSet::new();
                let mut warnings = Vec::new();

                for folder_str in folders {
                    let folder_path = PathBuf::from(&folder_str);
                    if !folder_path.is_dir() {
                        warnings.push(format!("目录不可访问：{}", folder_path.display()));
                        continue;
                    }
                    let scan_root =
                        fs::canonicalize(&folder_path).unwrap_or_else(|_| folder_path.clone());
                    match discover(std::slice::from_ref(&scan_root)) {
                        Ok(found) => {
                            if scan_root != folder_path {
                                scanned_folders.push(folder_path);
                            }
                            scanned_folders.push(scan_root);
                            for item in found {
                                discovered_paths.insert(item.path.clone());
                                discovered_items.push(item);
                            }
                        }
                        Err(err) => {
                            warnings.push(err);
                        }
                    }
                }

                (
                    scanned_folders,
                    discovered_items,
                    discovered_paths,
                    warnings,
                )
            })
            .await;

            this.busy.set(false);
            let Ok((scanned_folders, discovered_items, discovered_paths, warnings)) = res else {
                if interactive {
                    ui::toast(Toast::new("扫描媒体库失败").error());
                }
                return;
            };

            let update_res = {
                let mut store = this.library.borrow_mut();
                if let LibraryStore::Loaded(library) = &mut *store {
                    let before_len = library.items.len();
                    let before_items = library.items.clone();
                    library.merge(discovered_items);
                    let added_count = library.items.len().saturating_sub(before_len);
                    let pruned =
                        library.prune_missing_in_folders(&scanned_folders, &discovered_paths);
                    let changed =
                        added_count > 0 || !pruned.is_empty() || library.items != before_items;
                    let save_res = if changed { library.save() } else { Ok(()) };
                    let snapshot = library.items.clone();
                    Some((added_count, pruned, changed, snapshot, save_res))
                } else {
                    None
                }
            };
            let Some((added_count, pruned, changed, snapshot, save_res)) = update_res else {
                return;
            };

            if !pruned.is_empty() {
                this.apply_removed_media(&pruned, snapshot);
            } else if changed {
                this.items.set(snapshot);
            }

            let pruned_count = pruned.len();
            let warn_count = warnings.len();
            if let Err(err) = save_res {
                ui::toast(Toast::new("保存媒体库失败").description(err).error());
            } else if warn_count > 0 {
                let mut parts = Vec::new();
                if added_count > 0 {
                    parts.push(format!("新增 {added_count} 个视频"));
                }
                if pruned_count > 0 {
                    parts.push(format!("清理 {pruned_count} 个失效条目"));
                }
                parts.push(format!("跳过 {warn_count} 个不可访问目录"));
                ui::toast(
                    Toast::new("媒体库扫描完成")
                        .description(parts.join("，"))
                        .warning(),
                );
            } else if added_count > 0 || pruned_count > 0 {
                let desc = match (added_count, pruned_count) {
                    (a, p) if a > 0 && p > 0 => format!("新增 {a} 个视频，清理 {p} 个失效条目"),
                    (a, _) if a > 0 => format!("新增 {a} 个视频"),
                    (_, p) => format!("清理 {p} 个失效条目"),
                };
                ui::toast(Toast::new("媒体库已同步").description(desc).success());
            } else if interactive {
                ui::toast(
                    Toast::new("媒体库已是最新")
                        .description("未发现新增或失效视频")
                        .info(),
                );
            }
        }));
    }

    fn apply_removed_media(&self, removed: &[Media], snapshot: Vec<Media>) {
        let removed_paths: HashSet<String> = removed.iter().map(|m| m.path.clone()).collect();
        let removed_thumb_keys: Vec<String> = removed.iter().map(thumbnail_key).collect();

        self.items.set(snapshot);
        self.queue
            .update(|q| q.retain(|p| !removed_paths.contains(&p.path)));
        self.selected_paths
            .update(|set| set.retain(|p| !removed_paths.contains(p)));
        self.thumbs.update(|map| {
            for key in &removed_thumb_keys {
                map.remove(key);
            }
        });
        {
            let mut pending = self.pending_thumbs.borrow_mut();
            for key in &removed_thumb_keys {
                pending.remove(key);
            }
        }

        if self
            .current
            .get_untracked()
            .is_some_and(|curr| removed_paths.contains(&curr.path))
        {
            self.stop_playback();
        }

        if self.manage_mode.get_untracked() {
            let tab = self.current_library_tab().unwrap_or(LibraryTab::All);
            if self.filtered_items_untracked(tab).is_empty() {
                self.exit_manage_mode();
            }
        }
    }

    pub fn effective_screenshot_dir(&self) -> PathBuf {
        self.settings_store
            .borrow()
            .effective_screenshot_dir(&self.data_dir)
    }

    pub fn pick_screenshot_dir(&self) {
        let this = self.clone();
        let start_dir = self.effective_screenshot_dir();
        drop(self.spawn_root(async move {
            let mut dialog = OpenDialog::folders().title("选择截图保存位置");
            if start_dir.is_dir() {
                dialog = dialog.directory(start_dir);
            }
            match pick_paths(dialog).await {
                Ok(Some(paths)) => {
                    if let Some(first) = paths.into_iter().next() {
                        this.set_screenshot_dir(Some(first));
                    }
                }
                Ok(None) => {}
                Err(err) => {
                    ui::toast(Toast::new("打开文件夹选择器失败").description(err).error());
                }
            }
        }));
    }

    pub fn set_screenshot_dir(&self, dir: Option<PathBuf>) {
        let normalized = dir
            .map(|p| {
                fs::canonicalize(&p)
                    .unwrap_or(p)
                    .to_string_lossy()
                    .into_owned()
            })
            .filter(|s| !s.trim().is_empty());
        let is_custom = normalized.is_some();
        let (snapshot, save_res) = {
            let mut store = self.settings_store.borrow_mut();
            store.screenshot_dir = normalized;
            let res = store.save();
            (store.clone(), res)
        };
        self.settings.set(snapshot);
        if let Err(err) = save_res {
            ui::toast(Toast::new("保存截图设置失败").description(err).error());
        } else if is_custom {
            ui::toast(Toast::new("截图保存位置已更新").success());
        } else {
            ui::toast(Toast::new("已恢复默认截图保存位置").success());
        }
    }

    pub fn set_screenshot_ask_every_time(&self, ask: bool) {
        let (snapshot, save_res) = {
            let mut store = self.settings_store.borrow_mut();
            store.screenshot_ask_every_time = ask;
            let res = store.save();
            (store.clone(), res)
        };
        self.settings.set(snapshot);
        if let Err(err) = save_res {
            ui::toast(Toast::new("保存截图设置失败").description(err).error());
        }
    }

    pub fn clear_thumbnail_cache(&self) {
        let thumb_dir = self.data_dir.join("thumbnails");
        let mut removed_count = 0usize;
        let mut first_err: Option<String> = None;

        match fs::read_dir(&thumb_dir) {
            Ok(entries) => {
                for entry in entries {
                    match entry {
                        Ok(entry) => {
                            let path = entry.path();
                            let is_file = entry
                                .file_type()
                                .is_ok_and(|ft| ft.is_file() || ft.is_symlink());
                            if is_file {
                                match fs::remove_file(&path) {
                                    Ok(()) => removed_count += 1,
                                    Err(err) if first_err.is_none() => {
                                        first_err = Some(format!(
                                            "删除 {} 失败：{err}",
                                            path.display()
                                        ));
                                    }
                                    Err(_) => {}
                                }
                            }
                        }
                        Err(err) if first_err.is_none() => {
                            first_err = Some(format!("读取缓存目录失败：{err}"));
                        }
                        Err(_) => {}
                    }
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                first_err = Some(format!("读取缓存目录失败：{err}"));
            }
        }

        self.thumbs.set(HashMap::new());
        self.pending_thumbs.borrow_mut().clear();

        if let Some(err) = first_err {
            ui::toast(
                Toast::new("清理缩略图缓存未完全完成")
                    .description(err)
                    .warning(),
            );
        } else if removed_count > 0 {
            ui::toast(
                Toast::new("已清理缩略图缓存")
                    .description(format!("共移除 {removed_count} 个缓存文件"))
                    .success(),
            );
        } else {
            ui::toast(
                Toast::new("已清理缩略图缓存")
                    .description("缓存目录已为空")
                    .info(),
            );
        }
    }

    pub fn reset_settings(&self) {
        let (snapshot, save_res) = {
            let mut store = self.settings_store.borrow_mut();
            store.reset_defaults();
            let res = store.save();
            (store.clone(), res)
        };
        self.settings.set(snapshot);
        self.apply_theme_mode(AppTheme::Dark);
        if let Err(err) = save_res {
            ui::toast(Toast::new("恢复默认设置失败").description(err).error());
        } else {
            ui::toast(Toast::new("已恢复默认设置").success());
        }
    }

    pub fn handle_file_drop(&self, uris: &[String]) {
        let paths: Vec<PathBuf> = uris
            .iter()
            .filter_map(|uri| file_uri_to_path(uri))
            .collect();
        if paths.is_empty() {
            return;
        }
        let mut targets = Vec::new();
        let mut subtitles = Vec::new();
        for path in paths {
            if is_subtitle(&path) {
                subtitles.push(path);
            } else {
                targets.push(path);
            }
        }
        if targets.is_empty() {
            if self.current.get_untracked().is_some() {
                for sub in subtitles {
                    if let Some(sub_str) = sub.to_str() {
                        self.bridge.add_subtitle(sub_str.to_owned());
                    }
                }
                ui::toast(Toast::new("已加载外挂字幕").success());
            } else {
                ui::toast(Toast::new("请先打开视频后再加载外挂字幕").info());
            }
            return;
        }
        if self.is_focused_player() {
            self.open_external_targets(targets, subtitles);
        } else {
            self.import_paths_with_subtitles(targets, subtitles, true);
        }
    }

    // ---- Seek-bar hover preview (`进度悬浮预览`) ----------------------------

    fn ingest_played_frames(&self) {
        let frames = self.bridge.drain_played_frames();
        if frames.is_empty() {
            return;
        }
        let visible = self.preview_visible.get_untracked();
        let mut tracker = self.preview_tracker.borrow_mut();
        let mut promoted: Option<(u32, SharedFrame)> = None;
        for (sec, frame) in frames {
            if visible
                && let Some(active_sec) = tracker.active_second
                && (sec == active_sec
                    || (tracker.cache.get_exact(active_sec).is_none()
                        && tracker
                            .displayed_distance
                            .is_none_or(|d| sec.abs_diff(active_sec) < d)))
            {
                promoted = Some((sec.abs_diff(active_sec), frame.clone()));
            }
            tracker.cache.insert_exact(sec, frame);
        }
        if let Some((dist, frame)) = promoted {
            tracker.displayed_distance = Some(dist);
            drop(tracker);
            self.preview_bridge.set_frame(Some(frame));
        }
    }

    fn store_anchor_and_maybe_promote(&self, actual_sec: u32, frame: SharedFrame) {
        let visible = self.preview_visible.get_untracked();
        let mut tracker = self.preview_tracker.borrow_mut();
        tracker.cache.insert_anchor(actual_sec, frame.clone());
        if visible
            && let Some(active_sec) = tracker.active_second
            && tracker.cache.get_exact(active_sec).is_none()
        {
            let dist = actual_sec.abs_diff(active_sec);
            if tracker.displayed_distance.is_none_or(|d| dist < d) {
                tracker.displayed_distance = Some(dist);
                drop(tracker);
                self.preview_bridge.set_frame(Some(frame));
            }
        }
    }

    fn start_prewarm(&self, path: &str) {
        let Some(decoder) = self.decoder.clone() else {
            return;
        };
        let token = {
            let mut tracker = self.preview_tracker.borrow_mut();
            if tracker.prewarm_started_for.as_deref() == Some(path) {
                return;
            }
            tracker.prewarm_started_for = Some(path.to_owned());
            tracker
                .presample_cancel
                .get_or_insert_with(CancelToken::new)
                .clone()
        };

        let this = self.clone();
        let path_owned = path.to_owned();
        let token_check = token.clone();
        drop(self.spawn_root(async move {
            let res: Result<PreviewFrame, DecodeError> = blocking(move || {
                let work_token = token.child_with_timeout(Duration::from_secs(8));
                decoder.presample_keyframe(&work_token, &path_owned, 0.0)
            })
            .await
            .unwrap_or_else(|e| Err(DecodeError::Media(e.to_string())));

            if token_check.check().is_err() {
                return;
            }
            if let Ok(pf) = res {
                let dur = this.player_state.get_untracked().duration;
                let actual_sec = clamp_actual_second(pf.actual_second, 0, dur);
                this.store_anchor_and_maybe_promote(actual_sec, pf.frame);
            }
        }));
    }

    fn maybe_start_presampling(&self, path: &str, duration: f64) {
        if !duration.is_finite() || duration <= 0.0 {
            return;
        }
        let Some(decoder) = self.decoder.clone() else {
            return;
        };
        let max_sec = (duration as u32).saturating_sub(1);
        let token = {
            let mut tracker = self.preview_tracker.borrow_mut();
            if tracker
                .presample_started_for
                .as_ref()
                .is_some_and(|(p, m)| p == path && *m == max_sec)
            {
                return;
            }
            if tracker
                .presample_started_for
                .as_ref()
                .is_some_and(|(p, _)| p != path)
            {
                tracker.cancel_presample();
            }
            tracker.presample_started_for = Some((path.to_owned(), max_sec));
            tracker.prewarm_started_for = Some(path.to_owned());
            tracker
                .presample_cancel
                .get_or_insert_with(CancelToken::new)
                .clone()
        };

        let targets = presample_seconds(duration, MAX_ANCHOR_FRAMES);
        if targets.is_empty() {
            return;
        }
        let this = self.clone();
        let path_owned = path.to_owned();
        drop(self.spawn_root(async move {
            for sec in targets {
                if token.check().is_err() {
                    break;
                }
                if this.preview_tracker.borrow().cache.has_second(sec) {
                    continue;
                }
                let dec = Arc::clone(&decoder);
                let p = path_owned.clone();
                let t = token.clone();
                let res = blocking(move || {
                    let work_token = t.child_with_timeout(Duration::from_secs(4));
                    dec.presample_keyframe(&work_token, &p, sec as f64)
                })
                .await
                .unwrap_or_else(|e| Err(DecodeError::Media(e.to_string())));

                if token.check().is_err() {
                    break;
                }
                match res {
                    Ok(pf) => {
                        let actual_sec = clamp_actual_second(pf.actual_second, sec, duration);
                        this.store_anchor_and_maybe_promote(actual_sec, pf.frame);
                    }
                    Err(
                        DecodeError::Cancelled
                        | DecodeError::Closed
                        | DecodeError::Media(_)
                        | DecodeError::DeadlineExceeded,
                    ) => break,
                    Err(DecodeError::PreviewPending) => {}
                }
            }
        }));
    }

    pub fn update_seek_hover(&self, local_x: f32, page_pos: Point<Points>, win_width: f32) {
        self.ingest_played_frames();

        let state = self.player_state.get_untracked();
        let Some(curr) = self.current.get_untracked() else {
            self.hide_seek_preview();
            return;
        };
        let curr_path = curr.path;
        let bounds = self.seek_bounds.get_untracked();
        let track_w = bounds.size.width.0;
        if !state.loaded || state.duration <= 0.0 || track_w <= 16.0 {
            self.hide_seek_preview();
            return;
        }

        let inset = 6.0_f32;
        let fraction = ((local_x - inset) / (track_w - 2.0 * inset).max(1.0)).clamp(0.0, 1.0);
        // Sample once per whole second; cap at last whole second to avoid seeking into audio tail.
        let max_sec = (state.duration as u32).saturating_sub(1);
        let second = ((fraction as f64 * state.duration) as u32).min(max_sec);

        let left = (page_pos.x.0 - 112.0).clamp(8.0, (win_width - 232.0).max(8.0));
        let top = (page_pos.y.0 - 172.0).max(8.0);
        let bar_top = if bounds.origin.y.0 > 20.0 {
            (bounds.origin.y.0 - 166.0).max(8.0)
        } else {
            top
        };

        let was_visible = self.preview_visible.get_untracked();
        *self.preview_target_x.borrow_mut() = left;
        if !was_visible || reduce_motion() {
            self.stop_preview_damping();
            self.preview_x.set(left);
        } else {
            self.ensure_preview_damping();
        }
        self.preview_y.set(bar_top);

        let mut stamp_changed = false;
        let mut tracker = self.preview_tracker.borrow_mut();
        if !was_visible || tracker.stamp.is_none() {
            let now_stamp = CachedFileStamp::read(&curr_path);
            if tracker.stamp != now_stamp {
                tracker.reset_all();
                tracker.stamp = now_stamp;
                stamp_changed = true;
            }
        }

        if was_visible && tracker.active_second == Some(second) {
            return;
        }

        tracker.cancel_inflight();
        tracker.active_second = Some(second);
        self.preview_second.set(second);

        if let Some(exact_frame) = tracker.cache.get_exact(second) {
            tracker.displayed_distance = Some(0);
            drop(tracker);
            self.preview_bridge.set_frame(Some(exact_frame));
            if !was_visible {
                self.preview_visible.set(true);
            }
            if stamp_changed {
                self.maybe_start_presampling(&curr_path, state.duration);
            }
            return;
        }

        if let Some((near_sec, near_frame)) = tracker.cache.get_nearest(second) {
            tracker.displayed_distance = Some(near_sec.abs_diff(second));
            self.preview_bridge.set_frame(Some(near_frame));
        } else {
            tracker.displayed_distance = None;
            self.preview_bridge.set_frame(None);
        }

        let Some(decoder) = self.decoder.clone() else {
            drop(tracker);
            if !was_visible {
                self.preview_visible.set(true);
            }
            return;
        };

        let req_id = tracker.request_id;
        let cancel = CancelToken::new();
        tracker.hover_cancel = Some(cancel.clone());
        drop(tracker);

        if !was_visible {
            self.preview_visible.set(true);
        }
        if stamp_changed {
            self.maybe_start_presampling(&curr_path, state.duration);
        }

        let tracker_rc = Rc::clone(&self.preview_tracker);
        let preview_bridge = self.preview_bridge.clone();
        let path_for_task = curr_path;
        drop(self.spawn_root(async move {
            // 0 ms on initial bar entry; 18 ms light debounce while scrubbing across seconds.
            if was_visible {
                timer(Duration::from_millis(18)).await;
            }
            if cancel.check().is_err() {
                return;
            }
            let work_token = cancel.child_with_timeout(Duration::from_secs(8));
            let res: Result<PreviewFrame, DecodeError> = blocking(move || {
                decoder.preview_frame(&work_token, &path_for_task, second as f64)
            })
            .await
            .unwrap_or_else(|e| Err(DecodeError::Media(e.to_string())));

            if cancel.check().is_err() {
                return;
            }
            let mut tracker = tracker_rc.borrow_mut();
            if tracker.request_id != req_id || tracker.active_second != Some(second) {
                return;
            }
            if let Ok(pf) = res {
                tracker.cache.insert_exact(second, pf.frame.clone());
                tracker.displayed_distance = Some(0);
                drop(tracker);
                preview_bridge.set_frame(Some(pf.frame));
            }
        }));
    }

    fn ensure_preview_damping(&self) {
        if self.preview_damp_task.borrow().is_some() {
            return;
        }
        let preview_x = self.preview_x;
        let preview_visible = self.preview_visible;
        let target_rc = Rc::clone(&self.preview_target_x);
        let task_rc = Rc::clone(&self.preview_damp_task);
        let mut last_tick = Instant::now();
        let handle = self.spawn_root(async move {
            loop {
                timer(Duration::from_millis(16)).await;
                if !preview_visible.get_untracked() {
                    break;
                }
                let now = Instant::now();
                let dt = now.duration_since(last_tick).as_secs_f32().min(0.05);
                last_tick = now;
                let current = preview_x.get_untracked();
                let target = *target_rc.borrow();
                let next = ui::exp_damp(current, target, ui::MOUSE_DAMP_RATE, dt);
                if (target - next).abs() < 0.25 {
                    preview_x.set(target);
                    break;
                }
                preview_x.set(next);
            }
            *task_rc.borrow_mut() = None;
        });
        *self.preview_damp_task.borrow_mut() = Some(handle);
    }

    fn stop_preview_damping(&self) {
        if let Some(handle) = self.preview_damp_task.borrow_mut().take() {
            handle.cancel();
        }
    }

    pub fn hide_seek_preview(&self) {
        self.stop_preview_damping();
        if self.preview_visible.get_untracked() {
            self.preview_visible.set(false);
        }
        self.preview_tracker.borrow_mut().cancel_inflight();
    }

    pub fn shutdown(&self) {
        self.stop_theme_watch();
        self.hide_seek_preview();
        self.scrub_position.set(None);
        self.preview_tracker.borrow_mut().reset_all();
        self.preview_bridge.set_frame(None);
        self.save();
        if let Some(decoder) = &self.decoder {
            decoder.close();
        }
        self.bridge.shutdown();
        set_active_bridge(None);
        set_active_preview_bridge(None);
    }

    pub fn preview_time_label(&self) -> String {
        clock(self.preview_second.get() as f64)
    }
}

fn file_uri_to_path(uri: &str) -> Option<PathBuf> {
    if uri.is_empty() {
        return None;
    }
    let Some(raw) = uri.strip_prefix("file://") else {
        return Some(PathBuf::from(uri));
    };
    let raw = raw
        .strip_prefix("localhost")
        .filter(|rest| rest.starts_with('/'))
        .unwrap_or(raw);
    if !raw.starts_with('/') {
        return None;
    }
    let mut bytes = Vec::with_capacity(raw.len());
    let src = raw.as_bytes();
    let mut i = 0;
    while i < src.len() {
        if src[i] == b'%'
            && i + 2 < src.len()
            && let Ok(hex) = std::str::from_utf8(&src[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex, 16)
        {
            bytes.push(val);
            i += 3;
            continue;
        }
        bytes.push(src[i]);
        i += 1;
    }
    String::from_utf8(bytes).ok().map(PathBuf::from)
}

fn prune_legacy_thumbnails(thumb_dir: &Path) {
    let Ok(entries) = fs::read_dir(thumb_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let is_file = entry
            .file_type()
            .is_ok_and(|ft| ft.is_file() || ft.is_symlink());
        if !is_file {
            continue;
        }
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if name_str.ends_with(".jpg") && !name_str.starts_with(THUMBNAIL_CACHE_PREFIX) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy_frame(tag: u8) -> SharedFrame {
        SharedFrame {
            seq: 0,
            width: 4,
            height: 4,
            stride: 16,
            bytes: Arc::new(vec![tag; 64]),
        }
    }

    #[test]
    fn seek_preview_cache_tiers_nearest_tiebreak_and_fifo_eviction() {
        let mut cache = SeekPreviewCache::default();
        assert!(cache.get_nearest(10).is_none());

        // Anchors at 10 and 20
        cache.insert_anchor(10, dummy_frame(10));
        cache.insert_anchor(20, dummy_frame(20));
        // Equal distance (15 -> 10 or 20): tie-break to smaller second (10)
        let (sec, frame) = cache.get_nearest(15).expect("nearest");
        assert_eq!(sec, 10);
        assert_eq!(frame.bytes[0], 10);

        // Exact frame at same second overrides anchor on lookup
        cache.insert_anchor(12, dummy_frame(112));
        cache.insert_exact(12, dummy_frame(212));
        assert_eq!(cache.get_exact(12).unwrap().bytes[0], 212);
        assert_eq!(cache.get_nearest(12).unwrap().1.bytes[0], 212);

        // Fill exact cache past MAX_EXACT_FRAMES (64) and verify FIFO eviction preserves anchors
        for s in 100..170_u32 {
            cache.insert_exact(s, dummy_frame((s % 250) as u8));
        }
        // `12` and early entries `100..106` should have been evicted from exact
        assert!(cache.get_exact(12).is_none());
        assert!(cache.get_exact(105).is_none());
        assert!(cache.get_exact(107).is_some());
        assert!(cache.get_exact(169).is_some());
        // Anchors (10, 12, 20) must remain intact
        assert!(cache.has_second(10));
        assert!(cache.has_second(12));
        assert!(cache.has_second(20));

        // Updating an existing exact entry in place does not evict others
        cache.insert_exact(107, dummy_frame(99));
        assert_eq!(cache.get_exact(107).unwrap().bytes[0], 99);
        assert!(cache.get_exact(108).is_some());

        cache.clear();
        assert!(cache.get_nearest(10).is_none());
        assert!(!cache.has_second(10));
    }

    #[test]
    fn presample_seconds_covers_edge_durations_and_long_movies() {
        assert!(presample_seconds(0.0, 32).is_empty());
        assert!(presample_seconds(-5.0, 32).is_empty());
        assert!(presample_seconds(f64::NAN, 32).is_empty());
        assert_eq!(presample_seconds(0.5, 32), vec![0]);
        assert_eq!(presample_seconds(1.8, 32), vec![0]);
        assert_eq!(
            presample_seconds(10.0, 32),
            vec![0, 1, 2, 3, 4, 5, 6, 7, 8, 9]
        );

        let long = presample_seconds(7200.0, 32);
        assert_eq!(long.len(), 32);
        assert_eq!(long.first().copied(), Some(0));
        assert_eq!(long.last().copied(), Some(7199));
        assert!(long.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn parse_args_supports_version_help_and_data_dir() {
        assert_eq!(
            LaunchConfig::parse_args(["--version"]).unwrap(),
            CliAction::PrintVersion
        );
        assert_eq!(
            LaunchConfig::parse_args(["-V"]).unwrap(),
            CliAction::PrintVersion
        );
        assert_eq!(
            LaunchConfig::parse_args(["--help"]).unwrap(),
            CliAction::PrintHelp
        );
        assert_eq!(
            LaunchConfig::parse_args(["-h"]).unwrap(),
            CliAction::PrintHelp
        );
        assert_eq!(VERSION_TEXT, format!("vetra {}", env!("CARGO_PKG_VERSION")));

        let CliAction::Run(cfg) =
            LaunchConfig::parse_args(["--data-dir=/tmp/vetra-test", "movie.mkv"]).unwrap()
        else {
            panic!("expected Run action");
        };
        assert_eq!(cfg.data_dir, PathBuf::from("/tmp/vetra-test"));
        assert_eq!(
            cfg.intent,
            LaunchIntent::PlayTargets {
                targets: NonEmptyPaths {
                    first: PathBuf::from("movie.mkv"),
                    rest: Vec::new(),
                },
                subtitles: Vec::new(),
            }
        );
    }

    #[test]
    fn classify_activation_handles_empty_files_uris_cwd_subtitles_and_errors() {
        let cwd = Path::new("/home/tester/Videos");

        let CliAction::Run(empty) = classify_activation::<[&str; 0], &str>([], Some(cwd)).unwrap()
        else {
            panic!("expected Run");
        };
        assert_eq!(empty.intent, LaunchIntent::OpenHub);

        let CliAction::Run(mixed) = classify_activation(
            [
                "-data-dir",
                "/tmp/custom-data",
                "relative/clip.mp4",
                "file:///mnt/media/My%20Movie.mkv",
                "file://localhost/tmp/%E6%B5%8B%E8%AF%95.webm",
                "/tmp/100%20literal.mp4",
                "subs/zh.srt",
                "file:///mnt/media/track.ASS",
            ],
            Some(cwd),
        )
        .unwrap() else {
            panic!("expected Run");
        };
        assert_eq!(mixed.data_dir, PathBuf::from("/tmp/custom-data"));
        assert_eq!(
            mixed.intent,
            LaunchIntent::PlayTargets {
                targets: NonEmptyPaths {
                    first: PathBuf::from("/home/tester/Videos/relative/clip.mp4"),
                    rest: vec![
                        PathBuf::from("/mnt/media/My Movie.mkv"),
                        PathBuf::from("/tmp/测试.webm"),
                        PathBuf::from("/tmp/100%20literal.mp4"),
                    ],
                },
                subtitles: vec![
                    PathBuf::from("/home/tester/Videos/subs/zh.srt"),
                    PathBuf::from("/mnt/media/track.ASS"),
                ],
            }
        );

        let CliAction::Run(sub_only) =
            classify_activation(["ep01.vtt", "file:///tmp/ep01.srt"], Some(cwd)).unwrap()
        else {
            panic!("expected Run");
        };
        assert_eq!(
            sub_only.intent,
            LaunchIntent::AttachSubtitles(NonEmptyPaths {
                first: PathBuf::from("/home/tester/Videos/ep01.vtt"),
                rest: vec![PathBuf::from("/tmp/ep01.srt")],
            })
        );

        let CliAction::Run(after_dash) =
            classify_activation(["--", "--help.mp4"], Some(cwd)).unwrap()
        else {
            panic!("expected Run");
        };
        assert_eq!(
            after_dash.intent,
            LaunchIntent::PlayTargets {
                targets: NonEmptyPaths {
                    first: PathBuf::from("/home/tester/Videos/--help.mp4"),
                    rest: Vec::new(),
                },
                subtitles: Vec::new(),
            }
        );

        assert!(classify_activation(["--data-dir"], Some(cwd)).is_err());
        assert!(classify_activation(["-data-dir"], Some(cwd)).is_err());
    }

    #[test]
    fn prune_legacy_thumbnails_removes_only_unversioned_jpgs() {
        let dir = tempfile::tempdir().expect("tempdir");
        let legacy = dir.path().join("0123456789abcdef.jpg");
        let current = dir
            .path()
            .join(format!("{THUMBNAIL_CACHE_PREFIX}0123456789abcdef.jpg"));
        let other = dir.path().join("keep.txt");
        fs::write(&legacy, b"old").expect("write legacy");
        fs::write(&current, b"new").expect("write current");
        fs::write(&other, b"keep").expect("write other");

        prune_legacy_thumbnails(dir.path());
        assert!(!legacy.exists(), "legacy thumbnail must be removed");
        assert!(current.exists(), "versioned thumbnail must stay");
        assert!(other.exists(), "non-jpg file must stay");

        prune_legacy_thumbnails(dir.path());
        assert!(current.exists(), "cleanup must be idempotent");
    }
}
