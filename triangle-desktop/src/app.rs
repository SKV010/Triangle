use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use eframe::egui;
use tokio::sync::{Notify, mpsc as tokio_mpsc};
use triangle_core::{
    MediaItem, MediaType, NodeConfig, PeerInfo, SUPPORTED_VIDEO_EXTENSIONS, SwarmStats,
    TriangleNode, is_supported_video_path,
};

use crate::config::{
    MIN_RAM_BUFFER_MB, PortableConfig, format_bytes, infer_media_type_and_mime,
};
use crate::library::{AssetLibrary, LibraryFolder};
use crate::log_buffer::{
    LogBuffer, LogEvent, LogLevel, LogPlatform, LogSubsystem, TelemetryStore,
    format_event_line, format_events_jsonl, format_timestamp_hms,
};
use crate::mpv_ffi::MpvLibrary;
use crate::theme::{
    self, BG_CANVAS, BG_CARD, BG_CARD_HOVER, BG_HOVER, BG_SIDEBAR, BG_TOPBAR,
    BORDER_CARD_HOVER, ERROR_RED, ONLINE_GREEN,
    SHARING_GREEN, SHARING_GREEN_HOVER, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};
use crate::video_player::{
    PlayerViewContext, QueueAction, QueueViewEntry, ResolutionPreset, VideoPlayer,
};

enum UiCommand {
    RestartNode(PortableConfig),
    ToggleSharing(bool),
    AddFiles(Vec<PathBuf>),
    Unshare(String),
    AddLibraryFolder(PathBuf),
    ToggleLibraryFolderEnabled { path: PathBuf, enabled: bool },
    ToggleLibraryFolderRecursive { path: PathBuf, recursive: bool },
    RemoveLibraryFolder(PathBuf),
    RestoreHiddenInFolder(PathBuf),
    RescanLibrary,
    RefreshCatalogs,
    PlayItem {
        item: MediaItem,
        peer_node_id: Option<String>,
    },
    FetchQueueThumbnails(Vec<(String, Option<String>)>),
    StopPlayback,
    Shutdown,
}

struct PendingStreamReady {
    item: MediaItem,
    peer_node_id: Option<String>,
    url: String,
}

type DecodedThumb = ([usize; 2], Vec<u8>);

/// Shared state driven strictly on the independent background backend thread.
/// The `egui` UI thread reads snapshots only when visible and wakes on `revision` changes.
struct SharedBackendState {
    revision: u64,
    node_starting: bool,
    device_name: String,
    sharing_enabled: bool,
    local_items: Vec<MediaItem>,
    peers: Vec<PeerInfo>,
    peer_catalogs: HashMap<String, Vec<MediaItem>>,
    active_stats: Option<SwarmStats>,
    active_streams_count: usize,
    ring_used_bytes: u64,
    ring_capacity_bytes: u64,
    status_error: Option<String>,
    pending_stream: Option<PendingStreamReady>,
    pending_toast: Option<String>,
    pending_thumbnails: HashMap<String, DecodedThumb>,
    pending_thumbnail_order: VecDeque<String>,
    failed_thumbnails: HashSet<String>,
    library_folders: Vec<(LibraryFolder, usize)>,
    library_scanning: bool,
}

impl SharedBackendState {
    fn new(device_name: String, sharing_enabled: bool) -> Self {
        Self {
            revision: 0,
            node_starting: true,
            device_name,
            sharing_enabled,
            local_items: Vec::new(),
            peers: Vec::new(),
            peer_catalogs: HashMap::new(),
            active_stats: None,
            active_streams_count: 0,
            ring_used_bytes: 0,
            ring_capacity_bytes: 64 * 1024 * 1024,
            status_error: None,
            pending_stream: None,
            pending_toast: None,
            pending_thumbnails: HashMap::new(),
            pending_thumbnail_order: VecDeque::new(),
            failed_thumbnails: HashSet::new(),
            library_folders: Vec::new(),
            library_scanning: false,
        }
    }

    fn bump(&mut self, repaint_ctx: &egui::Context) {
        self.revision = self.revision.wrapping_add(1).max(1);
        repaint_ctx.request_repaint();
    }

    fn push_thumbnail(&mut self, infohash: String, size: [usize; 2], rgba: Vec<u8>) {
        self.failed_thumbnails.remove(&infohash);
        self.pending_thumbnails.insert(infohash.clone(), (size, rgba));
        self.pending_thumbnail_order.retain(|k| k != &infohash);
        self.pending_thumbnail_order.push_back(infohash);
        while self.pending_thumbnails.len() > 64 {
            if let Some(oldest) = self.pending_thumbnail_order.pop_front() {
                self.pending_thumbnails.remove(&oldest);
            } else {
                break;
            }
        }
    }
}

struct ActivePlayback {
    item: MediaItem,
    peer_node_id: Option<String>,
}

#[derive(Default)]
struct PopupWindowState {
    active: bool,
    saved_inner_size: Option<egui::Vec2>,
    saved_outer_pos: Option<egui::Pos2>,
}

const DEFAULT_CARD_AMBIENT: egui::Color32 = egui::Color32::from_rgb(56, 56, 56);

struct CachedThumbnail {
    texture: egui::TextureHandle,
    ambient_color: egui::Color32,
}

#[derive(Clone)]
struct QueueEntry {
    item: MediaItem,
    peer_node_id: Option<String>,
}

const AUTOSCROLL_DEADZONE_PX: f32 = 12.0;
const WHEEL_BASE_VELOCITY_PX_PER_SEC: f32 = 820.0;
const WHEEL_MAX_VELOCITY_PX_PER_SEC: f32 = 4500.0;
const WHEEL_FLICK_WINDOW_SECS: f64 = 0.18;
const WHEEL_FLICK_MAX_MULT: f32 = 2.2;
const WHEEL_COAST_FRICTION: f32 = 4.8;
const WHEEL_STOP_VELOCITY_THRESHOLD: f32 = 8.0;

#[derive(Default)]
struct AutoscrollState {
    active: bool,
    anchor: egui::Pos2,
    drag_outside_deadzone: bool,
    opened_this_frame: bool,
    suppressed_release_button: Option<egui::PointerButton>,
}

#[derive(Clone)]
enum ContextMenuKind {
    VideoCard(FeedItem),
    OnStreamFile(String),
    EmptyBackground,
}

struct ContextMenuState {
    pos: egui::Pos2,
    opened_this_frame: bool,
    last_rect: Option<egui::Rect>,
    kind: ContextMenuKind,
}

enum ContextMenuAction {
    Play(FeedItem),
    AddToQueue(FeedItem),
    Unshare(String),
    AddFiles,
    Refresh,
    ToggleSharing,
    OpenSettings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    General,
    Library,
    Logs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LogFilterLevel {
    All,
    DebugPlus,
    InfoPlus,
    WarnPlus,
    Error,
}

impl LogFilterLevel {
    fn matches(self, level: LogLevel) -> bool {
        match self {
            Self::All => true,
            Self::DebugPlus => level >= LogLevel::Debug,
            Self::InfoPlus => level >= LogLevel::Info,
            Self::WarnPlus => level >= LogLevel::Warn,
            Self::Error => level == LogLevel::Error,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LogSubsystemFilter {
    All,
    NetHttp,
    Peer,
    Buffer,
    Player,
    System,
}

impl LogSubsystemFilter {
    fn matches(self, sub: LogSubsystem) -> bool {
        match self {
            Self::All => true,
            Self::NetHttp => matches!(sub, LogSubsystem::Net | LogSubsystem::Http | LogSubsystem::Stream),
            Self::Peer => sub == LogSubsystem::Peer,
            Self::Buffer => sub == LogSubsystem::Buffer,
            Self::Player => sub == LogSubsystem::Player,
            Self::System => matches!(sub, LogSubsystem::System | LogSubsystem::Library),
        }
    }
}

#[derive(Clone)]
struct FeedItem {
    peer_name: String,
    peer_node_id: Option<String>,
    item: MediaItem,
}

pub struct TriangleApp {
    backend_thread: Option<std::thread::JoinHandle<()>>,
    backend_done: Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
    shared_state: Arc<Mutex<SharedBackendState>>,
    synced_revision: u64,
    cmd_tx: tokio_mpsc::UnboundedSender<UiCommand>,
    config: PortableConfig,
    config_path: PathBuf,
    device_name_draft: String,
    ram_mb_draft: String,
    default_resolution_draft: String,
    show_settings_modal: bool,
    settings_tab: SettingsTab,
    settings_tab_anim_start: Option<Instant>,
    device_name_editing: bool,
    device_name_focus_once: bool,
    ram_mb_floor_pulse_until: Option<Instant>,
    log_buffer: LogBuffer,
    logs_node_filter: Option<String>,
    logs_subsystem_filter: LogSubsystemFilter,
    logs_filter_level: LogFilterLevel,
    logs_search: String,
    logs_auto_scroll: bool,
    logs_paused: bool,
    logs_paused_snapshot: Option<Vec<LogEvent>>,
    logs_expanded_ids: HashSet<u64>,
    logs_copied_until: Option<Instant>,
    logs_exported_until: Option<Instant>,
    active_streams_count: usize,
    ring_used_bytes: u64,
    ring_capacity_bytes: u64,
    library_folders: Vec<(LibraryFolder, usize)>,
    library_scanning: bool,
    sharing_enabled: bool,
    sidebar_open: bool,
    sidebar_width: f32,
    devices_expanded: bool,
    on_stream_expanded: bool,
    selected_peer_id: Option<String>,
    peers: Vec<PeerInfo>,
    peer_catalogs: HashMap<String, Vec<MediaItem>>,
    local_items: Vec<MediaItem>,
    active_stats: Option<SwarmStats>,
    active_playback: Option<ActivePlayback>,
    video_player: VideoPlayer,
    logo_texture: Option<egui::TextureHandle>,
    sync_anim_until: Option<Instant>,
    toast: Option<(String, Instant)>,
    is_fullscreen: bool,
    os_fullscreen_confirmed: bool,
    popup: PopupWindowState,
    playback_queue: Vec<QueueEntry>,
    queue_index: Option<usize>,
    scroll_offset_y: f32,
    scroll_velocity_y: f32,
    last_wheel_time: Option<f64>,
    scroll_max_y: f32,
    scrollbar_dragging: bool,
    autoscroll: AutoscrollState,
    context_menu: Option<ContextMenuState>,
    thumbnails: HashMap<String, CachedThumbnail>,
    thumbnail_order: VecDeque<String>,
    thumb_in_flight: HashSet<String>,
    thumb_failed: HashSet<String>,
    status_error: Option<String>,
    node_starting: bool,
}

impl TriangleApp {
    pub fn new(cc: &eframe::CreationContext<'_>, log_buffer: LogBuffer) -> Self {
        theme::apply_triangle_dark_visuals(&cc.egui_ctx);
        cc.egui_ctx.style_mut_of(egui::Theme::Dark, |style| {
            style.visuals.window_corner_radius = egui::CornerRadius::same(14);
            style.visuals.menu_corner_radius = egui::CornerRadius::same(14);
        });

        let exe_dir = PortableConfig::exe_dir().unwrap_or_else(|_| PathBuf::from("."));
        let config_path =
            PortableConfig::default_path().unwrap_or_else(|_| exe_dir.join("config.json"));
        let config = PortableConfig::load_from(&config_path);

        let (cmd_tx, cmd_rx) = tokio_mpsc::unbounded_channel();
        let shared_state = Arc::new(Mutex::new(SharedBackendState::new(
            config.device_name.clone(),
            config.sharing_enabled,
        )));

        let video_player = VideoPlayer::new(&exe_dir, &cc.egui_ctx, &config.default_resolution);
        let logo_texture = load_logo_texture(&cc.egui_ctx);

        let worker_cfg = config.clone();
        let worker_cfg_path = config_path.clone();
        let repaint_ctx = cc.egui_ctx.clone();
        let mpv_lib = video_player.mpv_lib();
        let shared_bg = Arc::clone(&shared_state);
        let hq_telemetry = log_buffer.arc_store();
        let backend_done = Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
        let backend_done_bg = Arc::clone(&backend_done);

        // Run the entire networking, mDNS discovery, peer heartbeat, and node runtime
        // on an independent OS background worker thread that continues running when minimized.
        let backend_thread = std::thread::Builder::new()
            .name("triangle-backend".to_owned())
            .spawn(move || {
                let rt = tokio::runtime::Builder::new_multi_thread()
                    .enable_all()
                    .worker_threads(4)
                    .build()
                    .expect("failed to start background Tokio runtime");
                rt.block_on(backend_loop(
                    worker_cfg,
                    worker_cfg_path,
                    cmd_rx,
                    shared_bg,
                    repaint_ctx,
                    mpv_lib,
                    hq_telemetry,
                ));
                rt.shutdown_timeout(Duration::from_millis(100));
                let (lock, cvar) = &*backend_done_bg;
                if let Ok(mut done) = lock.lock() {
                    *done = true;
                    cvar.notify_all();
                }
            })
            .ok();

        let initial_ram_cap = config.max_ram_buffer_bytes();
        Self {
            backend_thread,
            backend_done,
            shared_state,
            synced_revision: 0,
            cmd_tx,
            device_name_draft: config.device_name.clone(),
            ram_mb_draft: config.max_ram_buffer_mb.to_string(),
            default_resolution_draft: config.default_resolution.clone(),
            show_settings_modal: false,
            settings_tab: SettingsTab::General,
            settings_tab_anim_start: None,
            device_name_editing: false,
            device_name_focus_once: false,
            ram_mb_floor_pulse_until: None,
            log_buffer,
            logs_node_filter: None,
            logs_subsystem_filter: LogSubsystemFilter::All,
            logs_filter_level: LogFilterLevel::All,
            logs_search: String::new(),
            logs_auto_scroll: true,
            logs_paused: false,
            logs_paused_snapshot: None,
            logs_expanded_ids: HashSet::new(),
            logs_copied_until: None,
            logs_exported_until: None,
            active_streams_count: 0,
            ring_used_bytes: 0,
            ring_capacity_bytes: initial_ram_cap,
            library_folders: Vec::new(),
            library_scanning: false,
            sharing_enabled: config.sharing_enabled,
            sidebar_open: false,
            sidebar_width: 240.0,
            devices_expanded: false,
            on_stream_expanded: false,
            selected_peer_id: None,
            peers: Vec::new(),
            peer_catalogs: HashMap::new(),
            local_items: Vec::new(),
            active_stats: None,
            active_playback: None,
            video_player,
            logo_texture,
            sync_anim_until: Some(Instant::now() + Duration::from_millis(1400)),
            toast: None,
            is_fullscreen: false,
            os_fullscreen_confirmed: false,
            popup: PopupWindowState::default(),
            playback_queue: Vec::new(),
            queue_index: None,
            scroll_offset_y: 0.0,
            scroll_velocity_y: 0.0,
            last_wheel_time: None,
            scroll_max_y: 0.0,
            scrollbar_dragging: false,
            autoscroll: AutoscrollState::default(),
            context_menu: None,
            thumbnails: HashMap::new(),
            thumbnail_order: VecDeque::new(),
            thumb_in_flight: HashSet::new(),
            thumb_failed: HashSet::new(),
            status_error: None,
            node_starting: true,
            config,
            config_path,
        }
    }

    fn sync_from_shared_state(&mut self, ctx: &egui::Context) {
        let Ok(mut state) = self.shared_state.lock() else {
            return;
        };
        if state.revision == self.synced_revision {
            return;
        }
        self.synced_revision = state.revision;

        let was_starting = self.node_starting;
        self.node_starting = state.node_starting;
        if was_starting && !state.node_starting {
            self.device_name_draft = state.device_name.clone();
            self.ram_mb_draft = self.config.max_ram_buffer_mb.to_string();
        }
        self.sharing_enabled = state.sharing_enabled;
        self.config.sharing_enabled = state.sharing_enabled;
        self.local_items = state.local_items.clone();
        self.peers = state.peers.clone();
        self.peer_catalogs = state.peer_catalogs.clone();
        self.active_stats = state.active_stats.clone();
        self.active_streams_count = state.active_streams_count;
        self.ring_used_bytes = state.ring_used_bytes;
        self.ring_capacity_bytes = state.ring_capacity_bytes;
        self.status_error = state.status_error.clone();
        self.library_folders = state.library_folders.clone();
        self.library_scanning = state.library_scanning;

        if let Some(err_msg) = &self.status_error
            && !err_msg.is_empty()
            && self.active_playback.is_none()
            && self.is_fullscreen
        {
            self.is_fullscreen = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        }

        let toast_msg = state.pending_toast.take();
        let stream_ready = state.pending_stream.take();
        let failed_thumbs: Vec<String> = state.failed_thumbnails.drain().collect();
        let ready_thumbs: Vec<(String, DecodedThumb)> =
            state.pending_thumbnails.drain().collect();
        state.pending_thumbnail_order.clear();
        drop(state);

        if let Some(msg) = toast_msg {
            self.show_toast(msg);
        }

        for infohash in failed_thumbs {
            self.thumb_in_flight.remove(&infohash);
            self.thumb_failed.insert(infohash);
        }
        for (infohash, (size, rgba)) in ready_thumbs {
            self.thumb_in_flight.remove(&infohash);
            self.thumb_failed.remove(&infohash);
            self.insert_thumbnail(ctx, infohash, size, rgba);
        }

        if let Some(PendingStreamReady {
            item,
            peer_node_id,
            url,
        }) = stream_ready
        {
            self.video_player
                .load_url(&url, item.title.clone(), Some(item.infohash.clone()));
            self.active_playback = Some(ActivePlayback { item, peer_node_id });
            if !self.popup.active && !self.is_fullscreen {
                self.is_fullscreen = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
            }
            self.status_error = None;
        }
    }

    fn insert_thumbnail(
        &mut self,
        ctx: &egui::Context,
        infohash: String,
        size: [usize; 2],
        rgba: Vec<u8>,
    ) {
        if size[0] == 0 || size[1] == 0 || rgba.len() != size[0] * size[1] * 4 {
            return;
        }
        let ambient_color = extract_ambient_color(size, &rgba);
        let image = egui::ColorImage::from_rgba_unmultiplied(size, &rgba);
        let tex = ctx.load_texture(
            format!("thumb:{infohash}"),
            image,
            egui::TextureOptions::LINEAR,
        );
        self.thumbnails.insert(
            infohash.clone(),
            CachedThumbnail {
                texture: tex,
                ambient_color,
            },
        );
        self.thumbnail_order.retain(|k| k != &infohash);
        self.thumbnail_order.push_back(infohash);
        while self.thumbnails.len() > 64 {
            if let Some(oldest) = self.thumbnail_order.pop_front() {
                self.thumbnails.remove(&oldest);
            } else {
                break;
            }
        }
    }

    fn close_playback(&mut self, ctx: &egui::Context) {
        if self.popup.active {
            self.exit_popup_mode(ctx);
        }
        self.video_player.stop();
        self.active_playback = None;
        self.active_stats = None;
        self.playback_queue.clear();
        self.queue_index = None;
        self.os_fullscreen_confirmed = false;
        if self.is_fullscreen {
            self.is_fullscreen = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        }
        let _ = self.cmd_tx.send(UiCommand::StopPlayback);
    }

    fn enter_popup_mode(&mut self, ctx: &egui::Context) {
        if self.popup.active {
            return;
        }
        if self.is_fullscreen {
            self.is_fullscreen = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        }
        let (inner_rect, outer_rect) = ctx.input(|i| {
            let vp = i.viewport();
            (vp.inner_rect, vp.outer_rect)
        });
        self.popup.saved_inner_size = inner_rect.map(|r| r.size());
        self.popup.saved_outer_pos = outer_rect.map(|r| r.min);

        let width = 480.0_f32;
        let height = self
            .video_player
            .source_aspect_ratio()
            .filter(|ar| ar.is_finite() && *ar > 0.2)
            .map_or(270.0, |ar| (width / ar).clamp(180.0, 480.0));

        ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(egui::vec2(320.0, 180.0)));
        ctx.send_viewport_cmd(egui::ViewportCommand::Decorations(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(
            egui::WindowLevel::AlwaysOnTop,
        ));
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(width, height)));
        self.popup.active = true;
    }

    fn exit_popup_mode(&mut self, ctx: &egui::Context) {
        if !self.popup.active {
            return;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(egui::WindowLevel::Normal));
        ctx.send_viewport_cmd(egui::ViewportCommand::Decorations(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(egui::vec2(840.0, 520.0)));
        let restore_size = self
            .popup
            .saved_inner_size
            .take()
            .unwrap_or(egui::vec2(1180.0, 740.0));
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(restore_size));
        if let Some(pos) = self.popup.saved_outer_pos.take() {
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
        }
        self.popup.active = false;
    }

    fn toggle_popup_mode(&mut self, ctx: &egui::Context) {
        if self.popup.active {
            self.exit_popup_mode(ctx);
        } else {
            self.enter_popup_mode(ctx);
        }
    }

    fn populate_queue_for_video(&mut self, entry: &FeedItem) {
        let existing_manual = std::mem::take(&mut self.playback_queue);
        let mut entries = Vec::new();
        let source_items = match &entry.peer_node_id {
            Some(node_id) => self.peer_catalogs.get(node_id).map(Vec::as_slice),
            None => Some(self.local_items.as_slice()),
        };
        if let Some(items) = source_items {
            for item in items {
                if item.media_type == MediaType::Video {
                    entries.push(QueueEntry {
                        item: item.clone(),
                        peer_node_id: entry.peer_node_id.clone(),
                    });
                }
            }
        }
        if entries.is_empty() {
            entries.push(QueueEntry {
                item: entry.item.clone(),
                peer_node_id: entry.peer_node_id.clone(),
            });
        }
        for queued in existing_manual {
            if !entries
                .iter()
                .any(|e| e.item.infohash == queued.item.infohash)
            {
                entries.push(queued);
            }
        }
        let idx = entries
            .iter()
            .position(|e| e.item.infohash == entry.item.infohash)
            .unwrap_or(0);
        self.playback_queue = entries;
        self.queue_index = Some(idx);
        self.enqueue_missing_queue_thumbnails();
    }

    fn enqueue_feed_item(&mut self, entry: &FeedItem) {
        if self
            .playback_queue
            .iter()
            .any(|e| e.item.infohash == entry.item.infohash)
        {
            self.show_toast("Already in queue");
            return;
        }
        self.playback_queue.push(QueueEntry {
            item: entry.item.clone(),
            peer_node_id: entry.peer_node_id.clone(),
        });
        if self.queue_index.is_none() {
            self.queue_index = Some(0);
        }
        self.enqueue_missing_queue_thumbnails();
        self.show_toast(format!("Added \"{}\" to queue", entry.item.title));
    }

    fn play_feed_entry(&mut self, ctx: &egui::Context, entry: &FeedItem) {
        self.populate_queue_for_video(entry);
        self.autoscroll.active = false;
        self.context_menu = None;
        self.is_fullscreen = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
        if self.active_playback.is_some() {
            self.video_player.stop();
        }
        let _ = self.cmd_tx.send(UiCommand::PlayItem {
            item: entry.item.clone(),
            peer_node_id: entry.peer_node_id.clone(),
        });
    }

    fn advance_next_queue_item(&mut self) {
        if let Some(curr) = self.queue_index
            && curr + 1 < self.playback_queue.len()
        {
            self.play_queue_index(curr + 1);
        }
    }

    fn toggle_sharing(&mut self) {
        let next = !self.sharing_enabled;
        self.sharing_enabled = next;
        let _ = self.cmd_tx.send(UiCommand::ToggleSharing(next));
        self.show_toast(if next {
            "Sharing enabled"
        } else {
            "Sharing paused"
        });
    }

    fn open_settings_modal(&mut self) {
        self.device_name_draft = self.config.device_name.clone();
        self.ram_mb_draft = self.config.max_ram_buffer_mb.to_string();
        self.default_resolution_draft = self.config.default_resolution.clone();
        self.device_name_editing = false;
        self.device_name_focus_once = false;
        self.ram_mb_floor_pulse_until = None;
        self.settings_tab_anim_start = Some(Instant::now());
        self.show_settings_modal = true;
    }

    fn parsed_ram_mb_draft(&self) -> u64 {
        self.ram_mb_draft
            .trim()
            .parse::<u64>()
            .unwrap_or(self.config.max_ram_buffer_mb)
            .max(MIN_RAM_BUFFER_MB)
    }

    fn settings_has_pending_changes(&self) -> bool {
        let name_draft = {
            let trimmed = self.device_name_draft.trim();
            if trimmed.is_empty() {
                self.config.device_name.as_str()
            } else {
                trimmed
            }
        };
        name_draft != self.config.device_name
            || self.parsed_ram_mb_draft() != self.config.max_ram_buffer_mb
            || self.default_resolution_draft != self.config.default_resolution
    }

    fn play_queue_index(&mut self, idx: usize) {
        let Some(entry) = self.playback_queue.get(idx).cloned() else {
            return;
        };
        self.queue_index = Some(idx);
        if self.active_playback.is_some() {
            self.video_player.stop();
        }
        let _ = self.cmd_tx.send(UiCommand::PlayItem {
            item: entry.item,
            peer_node_id: entry.peer_node_id,
        });
    }

    fn advance_queue_on_eof(&mut self) {
        if self.video_player.is_loop_enabled() || !self.video_player.is_autoplay_enabled() {
            return;
        }
        let Some(curr) = self.queue_index else {
            return;
        };
        let next = curr + 1;
        if next < self.playback_queue.len() {
            self.play_queue_index(next);
        }
    }

    fn refresh_queue_from_catalog(&mut self) {
        let Some(active) = &self.active_playback else {
            return;
        };
        let mut entries: Vec<QueueEntry> = if let Some(peer_id) = &active.peer_node_id {
            self.peer_catalogs
                .get(peer_id)
                .map(|items| {
                    items
                        .iter()
                        .filter(|item| item.media_type == MediaType::Video)
                        .map(|item| QueueEntry {
                            item: item.clone(),
                            peer_node_id: Some(peer_id.clone()),
                        })
                        .collect()
                })
                .unwrap_or_default()
        } else {
            self.local_items
                .iter()
                .filter(|item| item.media_type == MediaType::Video)
                .map(|item| QueueEntry {
                    item: item.clone(),
                    peer_node_id: None,
                })
                .collect()
        };
        if !entries
            .iter()
            .any(|e| e.item.infohash == active.item.infohash)
        {
            entries.insert(
                0,
                QueueEntry {
                    item: active.item.clone(),
                    peer_node_id: active.peer_node_id.clone(),
                },
            );
        }
        self.queue_index = entries
            .iter()
            .position(|e| e.item.infohash == active.item.infohash);
        self.playback_queue = entries;
        self.thumb_failed.clear();
        self.enqueue_missing_queue_thumbnails();
    }

    fn enqueue_missing_queue_thumbnails(&mut self) {
        let mut missing = Vec::new();
        for entry in &self.playback_queue {
            let ih = &entry.item.infohash;
            if !self.thumbnails.contains_key(ih)
                && !self.thumb_in_flight.contains(ih)
                && !self.thumb_failed.contains(ih)
            {
                self.thumb_in_flight.insert(ih.clone());
                missing.push((ih.clone(), entry.peer_node_id.clone()));
            }
        }
        if !missing.is_empty() {
            let _ = self.cmd_tx.send(UiCommand::FetchQueueThumbnails(missing));
        }
    }

    fn enqueue_missing_thumbnails_for_feed(&mut self, feed: &[FeedItem]) {
        let mut missing = Vec::new();
        for entry in feed {
            if entry.item.media_type != MediaType::Video {
                continue;
            }
            let ih = &entry.item.infohash;
            if !self.thumbnails.contains_key(ih)
                && !self.thumb_in_flight.contains(ih)
                && !self.thumb_failed.contains(ih)
            {
                self.thumb_in_flight.insert(ih.clone());
                missing.push((ih.clone(), entry.peer_node_id.clone()));
            }
        }
        if !missing.is_empty() {
            let _ = self.cmd_tx.send(UiCommand::FetchQueueThumbnails(missing));
        }
    }

    fn apply_queue_action(&mut self, action: QueueAction) {
        match action {
            QueueAction::Play(idx) => {
                self.play_queue_index(idx);
            }
            QueueAction::Reorder { from, to }
                if from < self.playback_queue.len()
                    && to < self.playback_queue.len()
                    && from != to =>
            {
                let item = self.playback_queue.remove(from);
                self.playback_queue.insert(to, item);
                if let Some(curr) = self.queue_index {
                    if curr == from {
                        self.queue_index = Some(to);
                    } else if from < curr && curr <= to {
                        self.queue_index = Some(curr - 1);
                    } else if to <= curr && curr < from {
                        self.queue_index = Some(curr + 1);
                    }
                }
            }
            QueueAction::Remove(idx) if idx < self.playback_queue.len() => {
                self.playback_queue.remove(idx);
                if let Some(curr) = self.queue_index {
                    if self.playback_queue.is_empty() || idx == curr {
                        self.queue_index = None;
                    } else if idx < curr {
                        self.queue_index = Some(curr - 1);
                    }
                }
            }
            QueueAction::Refresh => {
                self.refresh_queue_from_catalog();
            }
            _ => {}
        }
    }

    fn show_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now() + Duration::from_millis(2000)));
    }

    fn pick_and_share_files(&mut self) {
        if let Some(paths) = rfd::FileDialog::new()
            .add_filter("Video Files", SUPPORTED_VIDEO_EXTENSIONS)
            .pick_files()
        {
            let _ = self.cmd_tx.send(UiCommand::AddFiles(paths));
        }
    }

    fn handle_dropped_files(&mut self, paths: Vec<PathBuf>) {
        if !paths.is_empty() {
            let _ = self.cmd_tx.send(UiCommand::AddFiles(paths));
        }
    }

    fn draw_drop_dock_overlay(&self, ctx: &egui::Context, hovered_count: usize) {
        let screen_rect = ctx.input(|i| i.content_rect());
        egui::Area::new(egui::Id::from(ctx.viewport_id()).with("drop_dock_overlay"))
            .fixed_pos(screen_rect.min)
            .order(egui::Order::Foreground)
            .interactable(false)
            .show(ctx, |ui| {
                let painter = ui.painter();
                painter.rect_filled(
                    screen_rect,
                    egui::CornerRadius::ZERO,
                    egui::Color32::from_rgba_unmultiplied(15, 15, 15, 224),
                );

                let dock_rect = screen_rect.shrink(20.0);
                if dock_rect.width() <= 40.0 || dock_rect.height() <= 40.0 {
                    return;
                }

                painter.rect_filled(
                    dock_rect,
                    egui::CornerRadius::same(16),
                    egui::Color32::from_rgb(22, 22, 22),
                );
                paint_dashed_rounded_rect(
                    painter,
                    dock_rect,
                    16.0,
                    egui::Stroke::new(
                        1.5,
                        egui::Color32::from_rgba_unmultiplied(255, 255, 255, 64),
                    ),
                    10.0,
                    7.0,
                );

                let center = dock_rect.center();
                let icon_rect = egui::Rect::from_center_size(
                    egui::pos2(center.x, center.y - 34.0),
                    egui::vec2(40.0, 40.0),
                );
                paint_drop_upload_icon(painter, icon_rect, TEXT_PRIMARY);

                painter.text(
                    egui::pos2(center.x, center.y + 8.0),
                    egui::Align2::CENTER_CENTER,
                    "Drop files to stream",
                    egui::FontId::proportional(20.0),
                    TEXT_PRIMARY,
                );

                let subtitle = if hovered_count > 1 {
                    format!("Release to add {hovered_count} files")
                } else {
                    "Release to add for streaming".to_owned()
                };
                painter.text(
                    egui::pos2(center.x, center.y + 34.0),
                    egui::Align2::CENTER_CENTER,
                    subtitle,
                    egui::FontId::proportional(13.5),
                    TEXT_SECONDARY,
                );
            });
        ctx.request_repaint();
    }

    fn trigger_sync(&mut self) {
        self.sync_anim_until = Some(Instant::now() + Duration::from_millis(1200));
        self.thumb_failed.clear();
        let _ = self.cmd_tx.send(UiCommand::RefreshCatalogs);
    }

    fn is_syncing(&self) -> bool {
        self.sync_anim_until
            .is_some_and(|until| Instant::now() < until)
    }

    fn filtered_feed(&self) -> Vec<FeedItem> {
        let mut feed = Vec::new();
        let mut seen = HashSet::new();

        for peer in &self.peers {
            if let Some(selected) = &self.selected_peer_id
                && &peer.node_id != selected
            {
                continue;
            }
            if let Some(items) = self.peer_catalogs.get(&peer.node_id) {
                for item in items {
                    if seen.insert(item.infohash.clone()) {
                        feed.push(FeedItem {
                            peer_name: peer.device_name.clone(),
                            peer_node_id: Some(peer.node_id.clone()),
                            item: item.clone(),
                        });
                    }
                }
            }
        }
        feed
    }

    fn draw_top_bar(&mut self, ui: &mut egui::Ui) {
        const MENU_HITBOX_SIZE: f32 = 36.0;
        const MENU_GLYPH_WIDTH: f32 = 18.0;
        const MENU_LEADING_SPACE: f32 =
            HOME_LEFT_MARGIN - (MENU_HITBOX_SIZE - MENU_GLYPH_WIDTH) * 0.5;

        let frame = egui::Frame::new()
            .fill(BG_TOPBAR)
            .stroke(egui::Stroke::NONE)
            .inner_margin(egui::Margin {
                left: 0,
                right: 16,
                top: 0,
                bottom: 0,
            });
        egui::Panel::top("top_bar")
            .exact_size(44.0)
            .frame(frame)
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.add_space(MENU_LEADING_SPACE);

                    // Far left: 3-line YouTube-style hamburger menu toggle button
                    let (menu_rect, menu_resp) = ui.allocate_exact_size(
                        egui::vec2(MENU_HITBOX_SIZE, MENU_HITBOX_SIZE),
                        egui::Sense::click(),
                    );
                    let menu_hover = ui.ctx().animate_bool_with_time(
                        menu_resp.id.with("hover"),
                        menu_resp.hovered(),
                        0.14,
                    );
                    if menu_resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if menu_hover > 0.01 {
                        ui.painter().circle_filled(
                            menu_rect.center(),
                            MENU_HITBOX_SIZE * 0.5,
                            theme::lerp_color(
                                egui::Color32::TRANSPARENT,
                                egui::Color32::from_rgba_unmultiplied(255, 255, 255, 26),
                                menu_hover,
                            ),
                        );
                    }
                    let menu_color = theme::lerp_color(
                        egui::Color32::from_rgb(0xB3, 0xB3, 0xB3),
                        egui::Color32::WHITE,
                        menu_hover,
                    );
                    let mc = menu_rect.center();
                    let stroke = egui::Stroke::new(1.8, menu_color);
                    let half_w = MENU_GLYPH_WIDTH * 0.5;
                    for dy in [-5.0_f32, 0.0, 5.0] {
                        ui.painter().line_segment(
                            [
                                egui::pos2(mc.x - half_w, mc.y + dy),
                                egui::pos2(mc.x + half_w, mc.y + dy),
                            ],
                            stroke,
                        );
                    }
                    if menu_resp.on_hover_text("Menu").clicked() {
                        self.sidebar_open = !self.sidebar_open;
                    }

                    ui.add_space(8.0);

                    // Left: Embedded 24x24 Triangle icon + Triangle title
                    let (brand_rect, brand_resp) =
                        ui.allocate_exact_size(egui::vec2(124.0, 32.0), egui::Sense::click());
                    if brand_resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }

                    let icon_rect = egui::Rect::from_min_size(
                        egui::pos2(brand_rect.left(), brand_rect.center().y - 12.0),
                        egui::vec2(24.0, 24.0),
                    );
                    if let Some(tex) = &self.logo_texture {
                        ui.painter().image(
                            tex.id(),
                            icon_rect,
                            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                            egui::Color32::WHITE,
                        );
                    }

                    let title_color = if brand_resp.hovered() {
                        egui::Color32::WHITE
                    } else {
                        TEXT_PRIMARY
                    };
                    ui.painter().text(
                        egui::pos2(icon_rect.right() + 8.0, brand_rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        "Triangle",
                        egui::FontId::proportional(16.5),
                        title_color,
                    );
                    if brand_resp.clicked() {
                        self.close_playback(ui.ctx());
                        self.selected_peer_id = None;
                    }
                });
            });
    }

    fn draw_sidebar(&mut self, ui: &mut egui::Ui) {
        let anim_t = ui.ctx().animate_bool_with_time(
            ui.scope_id().with("left_sidebar_open_anim"),
            self.sidebar_open,
            0.18,
        );
        if anim_t <= 0.001 {
            return;
        }
        let target_width = self.sidebar_width.clamp(180.0, 420.0);
        let is_fully_open = anim_t >= 1.0 && self.sidebar_open;

        let frame = egui::Frame::new()
            .fill(BG_SIDEBAR)
            .stroke(egui::Stroke::NONE)
            .inner_margin(egui::Margin::ZERO);
        let mut panel = egui::Panel::left("left_sidebar")
            .frame(frame)
            .show_separator_line(false);
        panel = if is_fully_open {
            panel
                .resizable(true)
                .default_size(target_width)
                .size_range(180.0..=420.0)
        } else {
            panel
                .resizable(false)
                .exact_size((target_width * anim_t).round().max(1.0))
        };

        let panel_resp = panel.show(ui, |ui| {
            let panel_rect = ui.max_rect();
            ui.set_clip_rect(panel_rect);

            let content_w = if is_fully_open {
                panel_rect.width().max(180.0)
            } else {
                target_width
            };
            let footer_h = 60.0;
            let footer_top = (panel_rect.bottom() - footer_h).max(panel_rect.top());
            let top_rect = egui::Rect::from_min_size(
                panel_rect.min,
                egui::vec2(content_w, (footer_top - panel_rect.top()).max(0.0)),
            );
            let footer_rect = egui::Rect::from_min_size(
                egui::pos2(panel_rect.left(), footer_top),
                egui::vec2(content_w, (panel_rect.bottom() - footer_top).max(0.0)),
            );

            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(top_rect)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
                |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("sidebar_accordion_scroll")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            self.draw_devices_accordion(ui);
                            self.draw_on_stream_accordion(ui);
                        });
                },
            );

            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(footer_rect)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
                |ui| {
                    self.draw_sidebar_footer(ui);
                },
            );
        });

        if is_fully_open {
            self.sidebar_width = panel_resp.response.rect.width().clamp(180.0, 420.0);
        }
    }

    fn draw_accordion_header(
        ui: &mut egui::Ui,
        id_salt: &str,
        title: &str,
        count: usize,
        expanded: &mut bool,
    ) {
        let row_w = ui.available_width();
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(row_w, 38.0), egui::Sense::click());
        let hover_t = ui
            .ctx()
            .animate_bool_with_time(resp.id.with(id_salt), resp.hovered(), 0.14);
        let expand_t = ui.ctx().animate_bool_with_time(
            resp.id.with(id_salt).with("expand"),
            *expanded,
            0.16,
        );

        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if hover_t > 0.01 {
            ui.painter().rect_filled(
                rect,
                egui::CornerRadius::same(10),
                theme::lerp_color(egui::Color32::TRANSPARENT, BG_CARD_HOVER, hover_t),
            );
        }

        let chevron_center = egui::pos2(rect.left() + 14.0, rect.center().y);
        theme::draw_chevron_icon(
            ui.painter(),
            chevron_center,
            expand_t,
            theme::lerp_color(TEXT_MUTED, TEXT_PRIMARY, hover_t.max(expand_t * 0.6)),
        );

        ui.painter().text(
            egui::pos2(rect.left() + 28.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            title,
            egui::FontId::proportional(14.0),
            TEXT_PRIMARY,
        );

        ui.painter().text(
            egui::pos2(rect.right() - 14.0, rect.center().y),
            egui::Align2::RIGHT_CENTER,
            format!("{count}"),
            egui::FontId::proportional(12.5),
            TEXT_SECONDARY,
        );

        if resp.clicked() {
            *expanded = !*expanded;
        }
    }

    fn draw_devices_accordion(&mut self, ui: &mut egui::Ui) {
        let count = self.peers.len();
        let mut expanded = self.devices_expanded;
        Self::draw_accordion_header(ui, "acc_devices", "Devices", count, &mut expanded);
        self.devices_expanded = expanded;

        if !self.devices_expanded || self.peers.is_empty() {
            return;
        }

        egui::Frame::new()
            .fill(BG_CARD)
            .inner_margin(egui::Margin::symmetric(10, 6))
            .show(ui, |ui| {
                // "All" reset row
                let all_selected = self.selected_peer_id.is_none();
                let (all_rect, all_resp) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), 28.0),
                    egui::Sense::click(),
                );
                let all_hover = ui.ctx().animate_bool_with_time(
                    all_resp.id.with("hover"),
                    all_resp.hovered(),
                    0.12,
                );
                if all_resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                let all_bg = if all_selected {
                    BG_CARD_HOVER
                } else {
                    theme::lerp_color(egui::Color32::TRANSPARENT, BG_HOVER, all_hover)
                };
                if all_bg != egui::Color32::TRANSPARENT {
                    ui.painter()
                        .rect_filled(all_rect, egui::CornerRadius::same(10), all_bg);
                }
                ui.painter().text(
                    egui::pos2(all_rect.left() + 10.0, all_rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    "All Devices",
                    egui::FontId::proportional(12.5),
                    if all_selected {
                        TEXT_PRIMARY
                    } else {
                        TEXT_SECONDARY
                    },
                );
                if all_resp.clicked() {
                    if self.selected_peer_id.is_some() {
                        self.scroll_offset_y = 0.0;
                        self.scroll_velocity_y = 0.0;
                        self.last_wheel_time = None;
                    }
                    self.selected_peer_id = None;
                }

                let peers_snapshot = self.peers.clone();
                for peer in peers_snapshot {
                    let selected = self.selected_peer_id.as_deref() == Some(peer.node_id.as_str());
                    let item_count = self
                        .peer_catalogs
                        .get(&peer.node_id)
                        .map(Vec::len)
                        .unwrap_or(0);
                    let (rect, resp) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 30.0),
                        egui::Sense::click(),
                    );
                    let hover_t = ui.ctx().animate_bool_with_time(
                        resp.id.with("hover"),
                        resp.hovered(),
                        0.12,
                    );
                    if resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    let bg = if selected {
                        BG_CARD_HOVER
                    } else {
                        theme::lerp_color(egui::Color32::TRANSPARENT, BG_HOVER, hover_t)
                    };
                    if bg != egui::Color32::TRANSPARENT {
                        ui.painter()
                            .rect_filled(rect, egui::CornerRadius::same(10), bg);
                    }

                    // Live online green dot
                    ui.painter().circle_filled(
                        egui::pos2(rect.left() + 12.0, rect.center().y),
                        3.5,
                        ONLINE_GREEN,
                    );
                    let name_clip = egui::Rect::from_min_max(
                        egui::pos2(rect.left() + 22.0, rect.top()),
                        egui::pos2(rect.right() - 28.0, rect.bottom()),
                    );
                    ui.painter().with_clip_rect(name_clip).text(
                        egui::pos2(name_clip.left(), rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        &peer.device_name,
                        egui::FontId::proportional(12.5),
                        if selected { TEXT_PRIMARY } else { TEXT_SECONDARY },
                    );
                    ui.painter().text(
                        egui::pos2(rect.right() - 8.0, rect.center().y),
                        egui::Align2::RIGHT_CENTER,
                        format!("{item_count}"),
                        egui::FontId::proportional(11.0),
                        TEXT_MUTED,
                    );

                    if resp.clicked() {
                        self.scroll_offset_y = 0.0;
                        self.scroll_velocity_y = 0.0;
                        self.last_wheel_time = None;
                        self.selected_peer_id = if selected {
                            None
                        } else {
                            Some(peer.node_id.clone())
                        };
                    }
                }
            });
    }

    fn draw_on_stream_accordion(&mut self, ui: &mut egui::Ui) {
        let active_remote_title = self
            .active_playback
            .as_ref()
            .filter(|active| {
                !self
                    .local_items
                    .iter()
                    .any(|item| item.infohash == active.item.infohash)
            })
            .map(|active| active.item.title.clone());
        let count = self.local_items.len() + usize::from(active_remote_title.is_some());
        let mut expanded = self.on_stream_expanded;
        Self::draw_accordion_header(ui, "acc_on_stream", "On Stream", count, &mut expanded);
        self.on_stream_expanded = expanded;

        if !self.on_stream_expanded
            || (self.local_items.is_empty() && active_remote_title.is_none())
        {
            return;
        }

        let mut to_unshare: Option<String> = None;
        let mut context_row: Option<(egui::Pos2, String)> = None;
        let suppress_interactions = self.is_home_interaction_suppressed();
        egui::Frame::new()
            .fill(BG_CARD)
            .inner_margin(egui::Margin::symmetric(10, 6))
            .show(ui, |ui| {
                if let Some(title) = &active_remote_title {
                    let (rect, _) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 28.0),
                        egui::Sense::hover(),
                    );
                    ui.painter()
                        .rect_filled(rect, egui::CornerRadius::same(10), BG_CARD_HOVER);
                    ui.painter().circle_filled(
                        egui::pos2(rect.left() + 10.0, rect.center().y),
                        3.5,
                        SHARING_GREEN_HOVER,
                    );
                    let clip = egui::Rect::from_min_max(
                        egui::pos2(rect.left() + 20.0, rect.top()),
                        egui::pos2(rect.right() - 8.0, rect.bottom()),
                    );
                    ui.painter().with_clip_rect(clip).text(
                        egui::pos2(clip.left(), rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        title,
                        egui::FontId::proportional(12.0),
                        TEXT_PRIMARY,
                    );
                    ui.add_space(2.0);
                }

                for (idx, item) in self.local_items.iter().enumerate() {
                    if idx > 0 || active_remote_title.is_some() {
                        ui.add_space(4.0);
                    }
                    let row_frame = egui::Frame::new()
                        .fill(BG_CARD_HOVER)
                        .corner_radius(egui::CornerRadius::same(10))
                        .inner_margin(egui::Margin::symmetric(8, 6))
                        .show(ui, |ui| {
                            ui.allocate_ui_with_layout(
                                egui::vec2(ui.available_width(), 28.0),
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.spacing_mut().item_spacing.x = 0.0;
                                    let (close_rect, close_resp) = ui.allocate_exact_size(
                                        egui::vec2(28.0, 28.0),
                                        egui::Sense::click(),
                                    );
                                    if close_resp.hovered() {
                                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                    }
                                    let hover_t = ui.ctx().animate_bool_with_time(
                                        close_resp.id.with("hover"),
                                        close_resp.hovered(),
                                        0.12,
                                    );
                                    if hover_t > 0.01 {
                                        ui.painter().circle_filled(
                                            close_rect.center(),
                                            14.0,
                                            egui::Color32::from_rgba_unmultiplied(
                                                229,
                                                9,
                                                20,
                                                (hover_t * 0.14 * 255.0).round() as u8,
                                            ),
                                        );
                                    }
                                    let icon_color = theme::lerp_color(
                                        egui::Color32::from_rgb(0x8A, 0x8A, 0x8A),
                                        egui::Color32::from_rgb(0xE5, 0x09, 0x14),
                                        hover_t,
                                    );
                                    let c = close_rect.center();
                                    let half = 5.0;
                                    let stroke = egui::Stroke::new(1.8, icon_color);
                                    ui.painter().line_segment(
                                        [
                                            egui::pos2(c.x - half, c.y - half),
                                            egui::pos2(c.x + half, c.y + half),
                                        ],
                                        stroke,
                                    );
                                    ui.painter().line_segment(
                                        [
                                            egui::pos2(c.x + half, c.y - half),
                                            egui::pos2(c.x - half, c.y + half),
                                        ],
                                        stroke,
                                    );
                                    if close_resp.on_hover_text("Unshare").clicked() {
                                        to_unshare = Some(item.infohash.clone());
                                    }

                                    ui.add_space(8.0);

                                    let title_w = ui.available_width().max(20.0);
                                    let (title_rect, _) = ui.allocate_exact_size(
                                        egui::vec2(title_w, 28.0),
                                        egui::Sense::hover(),
                                    );
                                    let title_job = egui::text::LayoutJob {
                                        text: item.title.clone(),
                                        sections: vec![egui::text::LayoutSection {
                                            leading_space: 0.0,
                                            byte_range: egui::text::ByteIndex(0)
                                                ..egui::text::ByteIndex(item.title.len()),
                                            format: egui::TextFormat {
                                                font_id: egui::FontId::proportional(12.0),
                                                color: TEXT_SECONDARY,
                                                ..Default::default()
                                            },
                                        }],
                                        wrap: egui::text::TextWrapping {
                                            max_width: title_w,
                                            max_rows: 1,
                                            break_anywhere: false,
                                            overflow_character: Some('…'),
                                        },
                                        ..Default::default()
                                    };
                                    let galley = ui.painter().layout_job(title_job);
                                    let galley_pos = egui::pos2(
                                        title_rect.left(),
                                        title_rect.center().y - galley.size().y * 0.5,
                                    );
                                    ui.painter().with_clip_rect(title_rect).galley(
                                        galley_pos,
                                        galley,
                                        TEXT_SECONDARY,
                                    );
                                },
                            );
                        });
                    if !suppress_interactions && !self.show_settings_modal {
                        let row_rect = row_frame.response.rect;
                        if let Some(pos) = secondary_click_pos_in_rect(ui.ctx(), row_rect) {
                            context_row = Some((pos, item.infohash.clone()));
                        }
                    }
                }
            });

        if let Some((pos, infohash)) = context_row {
            self.context_menu = Some(ContextMenuState {
                pos,
                opened_this_frame: true,
                last_rect: None,
                kind: ContextMenuKind::OnStreamFile(infohash),
            });
        }
        if let Some(infohash) = to_unshare {
            let _ = self.cmd_tx.send(UiCommand::Unshare(infohash));
            self.show_toast("Removed from LAN catalog");
        }
    }

    fn draw_sidebar_footer(&mut self, ui: &mut egui::Ui) {
        let time = ui.ctx().input(|i| i.time);

        egui::Frame::new()
            .fill(BG_SIDEBAR)
            .stroke(egui::Stroke::NONE)
            .inner_margin(egui::Margin::symmetric(12, 12))
            .show(ui, |ui| {
                let avail_w = ui.available_width();
                let gap = ((avail_w - 4.0 * 36.0) / 5.0).max(4.0);
                let rest_col = egui::Color32::from_rgb(0xB3, 0xB3, 0xB3);

                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.add_space(gap);

                    // 1. Add Files (+) icon
                    let (add_resp, add_center, add_hover) = footer_icon_slot(ui);
                    draw_footer_add_icon(
                        ui.painter(),
                        add_center,
                        theme::lerp_color(rest_col, egui::Color32::WHITE, add_hover),
                    );
                    if add_resp.on_hover_text("Add files").clicked() {
                        self.pick_and_share_files();
                    }

                    ui.add_space(gap);

                    // 2. Broadcast Signal sharing toggle icon
                    let (share_resp, share_center, share_hover) = footer_icon_slot(ui);
                    let on_t = ui.ctx().animate_bool_with_time(
                        share_resp.id.with("sharing_on"),
                        self.sharing_enabled,
                        0.18,
                    );
                    let off_col = theme::lerp_color(
                        egui::Color32::from_rgb(0x8A, 0x8A, 0x8A),
                        egui::Color32::from_rgb(0xCC, 0xCC, 0xCC),
                        share_hover,
                    );
                    let on_col = egui::Color32::from_rgb(0xE5, 0x09, 0x14);
                    let icon_color = theme::lerp_color(off_col, on_col, on_t);
                    draw_broadcast_signal_icon(ui.painter(), share_center, icon_color);

                    let tooltip = if self.sharing_enabled {
                        "Sharing On"
                    } else {
                        "Sharing Off"
                    };
                    if share_resp.on_hover_text(tooltip).clicked() {
                        self.toggle_sharing();
                    }

                    ui.add_space(gap);

                    // 3. Refresh / Sync button
                    let (sync_resp, sync_center, sync_hover) = footer_icon_slot(ui);
                    let angle = if self.is_syncing() {
                        (time * 5.2) as f32
                    } else {
                        0.0
                    };
                    draw_footer_refresh_icon(
                        ui.painter(),
                        sync_center,
                        angle,
                        theme::lerp_color(rest_col, egui::Color32::WHITE, sync_hover),
                    );
                    if sync_resp.on_hover_text("Refresh LAN peers & catalogs").clicked() {
                        self.trigger_sync();
                    }

                    ui.add_space(gap);

                    // 4. Settings gear icon
                    let (gear_resp, gear_center, gear_hover) = footer_icon_slot(ui);
                    draw_footer_settings_icon(
                        ui.painter(),
                        gear_center,
                        theme::lerp_color(rest_col, egui::Color32::WHITE, gear_hover),
                    );
                    if gear_resp.on_hover_text("Settings").clicked() {
                        self.open_settings_modal();
                    }
                });
            });
    }

    fn draw_settings_modal(&mut self, ctx: &egui::Context) {
        let modal_t = ctx.animate_bool_with_time(
            egui::Id::from(ctx.viewport_id()).with("settings_modal_fade"),
            self.show_settings_modal,
            0.18,
        );
        if !self.show_settings_modal && modal_t <= 0.01 {
            return;
        }
        let ease_t = 1.0 - (1.0 - modal_t).powi(3);

        let logs_dd_state_id = egui::Id::from(ctx.viewport_id()).with("logs_open_dropdown");
        if !self.show_settings_modal || self.settings_tab != SettingsTab::Logs {
            ctx.data_mut(|d| d.insert_temp::<Option<egui::Id>>(logs_dd_state_id, None));
        }
        let logs_dd_open = ctx.data(|d| {
            d.get_temp::<Option<egui::Id>>(logs_dd_state_id)
                .flatten()
                .is_some()
        });

        if self.show_settings_modal
            && !egui::Popup::is_any_open(ctx)
            && !logs_dd_open
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            if self.device_name_editing {
                self.device_name_editing = false;
            } else {
                self.show_settings_modal = false;
            }
        }

        // Smooth fading backdrop (rgba(0, 0, 0, 0.68))
        let screen_rect = ctx.input(|i| i.content_rect());
        egui::Area::new(egui::Id::from(ctx.viewport_id()).with("settings_modal_backdrop"))
            .fixed_pos(screen_rect.min)
            .order(egui::Order::Middle)
            .show(ctx, |ui| {
                let (_, bg_resp) =
                    ui.allocate_exact_size(screen_rect.size(), egui::Sense::click());
                ui.painter().rect_filled(
                    screen_rect,
                    egui::CornerRadius::ZERO,
                    egui::Color32::from_rgba_unmultiplied(0, 0, 0, (175.0 * ease_t).round() as u8),
                );
                if bg_resp.clicked() {
                    self.device_name_editing = false;
                    self.show_settings_modal = false;
                }
            });

        let mut should_close = false;
        let mut should_save = false;

        let modal_w = 860.0_f32.min((screen_rect.width() * 0.92).max(460.0));
        let modal_h = 580.0_f32.min((screen_rect.height() * 0.88).max(360.0));
        let y_slide = (1.0 - ease_t) * 12.0;
        let modal_pos = egui::pos2(
            (screen_rect.center().x - modal_w * 0.5).round(),
            (screen_rect.center().y - modal_h * 0.5 + y_slide).round(),
        );

        let modal_frame = egui::Frame::new()
            .fill(egui::Color32::from_rgb(0x0F, 0x0F, 0x0F))
            .corner_radius(egui::CornerRadius::same(16))
            .stroke(egui::Stroke::new(
                1.0,
                egui::Color32::from_rgb(0x26, 0x26, 0x26),
            ))
            .shadow(egui::Shadow {
                offset: [0, 16],
                blur: 40,
                spread: 4,
                color: egui::Color32::from_rgba_unmultiplied(
                    0,
                    0,
                    0,
                    (190.0 * ease_t).round() as u8,
                ),
            })
            .inner_margin(egui::Margin::ZERO);

        egui::Area::new(egui::Id::from(ctx.viewport_id()).with("settings_modal_panel"))
            .fixed_pos(modal_pos)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                ui.set_min_size(egui::vec2(modal_w, modal_h));
                ui.set_max_size(egui::vec2(modal_w, modal_h));
                modal_frame.show(ui, |ui| {
                    ui.set_min_size(egui::vec2(modal_w, modal_h));
                    ui.set_max_size(egui::vec2(modal_w, modal_h));
                    ui.multiply_opacity(ease_t);
                    ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                    ui.style_mut().interaction.selectable_labels = false;

                    let rail_w = 180.0;
                    let full_rect = ui.max_rect();
                    let rail_rect = egui::Rect::from_min_size(
                        full_rect.min,
                        egui::vec2(rail_w, modal_h),
                    );
                    let content_rect = egui::Rect::from_min_max(
                        egui::pos2(rail_rect.right(), full_rect.top()),
                        full_rect.max,
                    );

                    // Left rail subtle surface + right divider
                    ui.painter().rect_filled(
                        rail_rect,
                        egui::CornerRadius {
                            nw: 16,
                            sw: 16,
                            ne: 0,
                            se: 0,
                        },
                        egui::Color32::from_rgb(0x13, 0x13, 0x13),
                    );
                    ui.painter().line_segment(
                        [
                            egui::pos2(rail_rect.right(), rail_rect.top()),
                            egui::pos2(rail_rect.right(), rail_rect.bottom()),
                        ],
                        egui::Stroke::new(1.0, egui::Color32::from_rgb(0x20, 0x20, 0x20)),
                    );

                    // Left Sidebar Rail UI
                    let rail_inner = rail_rect.shrink2(egui::vec2(14.0, 22.0));
                    ui.scope_builder(
                        egui::UiBuilder::new()
                            .max_rect(rail_inner)
                            .layout(egui::Layout::top_down(egui::Align::Min)),
                        |ui| {
                            ui.add_space(2.0);
                            ui.horizontal(|ui| {
                                ui.add_space(10.0);
                                ui.label(
                                    egui::RichText::new("Settings")
                                        .size(18.0)
                                        .strong()
                                        .color(egui::Color32::WHITE),
                                );
                            });
                            ui.add_space(18.0);

                            let nav_items = [
                                (SettingsTab::General, "General"),
                                (SettingsTab::Library, "Library"),
                                (SettingsTab::Logs, "Logs"),
                            ];
                            let active_idx = match self.settings_tab {
                                SettingsTab::General => 0.0,
                                SettingsTab::Library => 1.0,
                                SettingsTab::Logs => 2.0,
                            };
                            let pill_idx = ui.ctx().animate_value_with_time(
                                ui.make_persistent_id("settings_rail_pill_idx"),
                                active_idx,
                                0.18,
                            );

                            let row_h = 36.0;
                            let row_gap = 4.0;
                            let nav_top = ui.cursor().top();
                            let nav_w = ui.available_width();

                            // Sliding active pill + left accent bar
                            let pill_y = nav_top + pill_idx * (row_h + row_gap);
                            let pill_rect = egui::Rect::from_min_size(
                                egui::pos2(rail_inner.left(), pill_y),
                                egui::vec2(nav_w, row_h),
                            );
                            ui.painter().rect_filled(
                                pill_rect,
                                egui::CornerRadius::same(8),
                                egui::Color32::from_rgb(0x22, 0x22, 0x22),
                            );
                            let accent_rect = egui::Rect::from_center_size(
                                egui::pos2(pill_rect.left() + 2.5, pill_rect.center().y),
                                egui::vec2(3.0, 16.0),
                            );
                            ui.painter().rect_filled(
                                accent_rect,
                                egui::CornerRadius::same(2),
                                egui::Color32::WHITE,
                            );

                            for (idx, (tab, label)) in nav_items.iter().enumerate() {
                                if idx > 0 {
                                    ui.add_space(row_gap);
                                }
                                let active = self.settings_tab == *tab;
                                let (row_rect, row_resp) = ui.allocate_exact_size(
                                    egui::vec2(nav_w, row_h),
                                    egui::Sense::click(),
                                );
                                if row_resp.hovered() {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                                let hover_t = ui.ctx().animate_bool_with_time(
                                    row_resp.id.with("nav_hover"),
                                    row_resp.hovered(),
                                    0.12,
                                );
                                if !active && hover_t > 0.01 {
                                    ui.painter().rect_filled(
                                        row_rect,
                                        egui::CornerRadius::same(8),
                                        egui::Color32::from_rgba_unmultiplied(
                                            255,
                                            255,
                                            255,
                                            (hover_t * 12.0).round() as u8,
                                        ),
                                    );
                                }
                                let fg = if active {
                                    egui::Color32::WHITE
                                } else {
                                    theme::lerp_color(
                                        egui::Color32::from_rgb(0x8E, 0x8E, 0x8E),
                                        egui::Color32::from_rgb(0xD8, 0xD8, 0xD8),
                                        hover_t,
                                    )
                                };
                                let icon_center =
                                    egui::pos2(row_rect.left() + 22.0, row_rect.center().y);
                                draw_settings_nav_icon(ui.painter(), *tab, icon_center, fg);
                                ui.painter().text(
                                    egui::pos2(row_rect.left() + 38.0, row_rect.center().y),
                                    egui::Align2::LEFT_CENTER,
                                    label,
                                    egui::FontId::proportional(13.5),
                                    fg,
                                );
                                if row_resp.clicked() && self.settings_tab != *tab {
                                    self.settings_tab = *tab;
                                    self.settings_tab_anim_start = Some(Instant::now());
                                    self.device_name_editing = false;
                                }
                            }
                        },
                    );

                    // Right Content Pane
                    let pane_inner = content_rect.shrink(24.0);
                    ui.scope_builder(
                        egui::UiBuilder::new()
                            .max_rect(pane_inner)
                            .layout(egui::Layout::top_down(egui::Align::Min)),
                        |ui| {
                            // Top header: Active tab title (+ LIVE badge on Logs) and × close button
                            ui.allocate_ui_with_layout(
                                egui::vec2(ui.available_width(), 32.0),
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.spacing_mut().item_spacing.x = 0.0;
                                    let (close_rect, close_resp) = ui.allocate_exact_size(
                                        egui::vec2(32.0, 32.0),
                                        egui::Sense::click(),
                                    );
                                    if close_resp.hovered() {
                                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                    }
                                    let close_hover = ui.ctx().animate_bool_with_time(
                                        close_resp.id.with("hover"),
                                        close_resp.hovered(),
                                        0.12,
                                    );
                                    let close_down = ui.ctx().animate_bool_with_time(
                                        close_resp.id.with("down"),
                                        close_resp.is_pointer_button_down_on(),
                                        0.08,
                                    );
                                    let r = 16.0 - close_down * 1.5;
                                    if close_hover > 0.01 || close_down > 0.01 {
                                        ui.painter().circle_filled(
                                            close_rect.center(),
                                            r,
                                            egui::Color32::from_rgba_unmultiplied(
                                                255,
                                                255,
                                                255,
                                                ((close_hover * 0.09 + close_down * 0.06) * 255.0)
                                                    .round()
                                                    as u8,
                                            ),
                                        );
                                    }
                                    let x_color = theme::lerp_color(
                                        egui::Color32::from_rgb(0x9E, 0x9E, 0x9E),
                                        egui::Color32::WHITE,
                                        close_hover,
                                    );
                                    let c = close_rect.center();
                                    let half = 5.5 - close_down * 0.5;
                                    let x_stroke = egui::Stroke::new(1.8, x_color);
                                    ui.painter().line_segment(
                                        [
                                            egui::pos2(c.x - half, c.y - half),
                                            egui::pos2(c.x + half, c.y + half),
                                        ],
                                        x_stroke,
                                    );
                                    ui.painter().line_segment(
                                        [
                                            egui::pos2(c.x + half, c.y - half),
                                            egui::pos2(c.x - half, c.y + half),
                                        ],
                                        x_stroke,
                                    );
                                    if close_resp.clicked() {
                                        should_close = true;
                                    }

                                    ui.with_layout(
                                        egui::Layout::left_to_right(egui::Align::Center),
                                        |ui| {
                                            ui.spacing_mut().item_spacing.x = 10.0;
                                            let title = match self.settings_tab {
                                                SettingsTab::General => "General",
                                                SettingsTab::Library => "Library",
                                                SettingsTab::Logs => "Logs",
                                            };
                                            ui.label(
                                                egui::RichText::new(title)
                                                    .size(16.0)
                                                    .strong()
                                                    .color(egui::Color32::WHITE),
                                            );
                                        },
                                    );
                                },
                            );

                            ui.add_space(16.0);

                            // Tab body area (reserves space for bottom footer on General & Library)
                            let show_footer = self.settings_tab != SettingsTab::Logs;
                            let footer_t = ui.ctx().animate_bool_with_time(
                                ui.make_persistent_id("settings_footer_visible"),
                                show_footer,
                                0.16,
                            );
                            let footer_h = 44.0 * footer_t;
                            let body_top = ui.cursor().top();
                            let body_bottom =
                                (pane_inner.bottom() - footer_h).max(body_top + 80.0);
                            let body_rect = egui::Rect::from_min_max(
                                egui::pos2(pane_inner.left(), body_top),
                                egui::pos2(pane_inner.right(), body_bottom),
                            );
                            let footer_rect = egui::Rect::from_min_max(
                                egui::pos2(pane_inner.left(), pane_inner.bottom() - footer_h),
                                pane_inner.max,
                            );

                            let tab_t = match self.settings_tab_anim_start {
                                Some(start) => {
                                    let elapsed = start.elapsed().as_secs_f32();
                                    let raw = (elapsed / 0.16).clamp(0.0, 1.0);
                                    if raw < 1.0 {
                                        ui.ctx().request_repaint();
                                    } else {
                                        self.settings_tab_anim_start = None;
                                    }
                                    1.0 - (1.0 - raw).powi(3)
                                }
                                None => 1.0,
                            };

                            ui.scope_builder(
                                egui::UiBuilder::new()
                                    .max_rect(body_rect)
                                    .layout(egui::Layout::top_down(egui::Align::Min)),
                                |ui| {
                                    ui.set_clip_rect(body_rect);
                                    ui.set_max_size(body_rect.size());
                                    ui.multiply_opacity(tab_t);
                                    let slide_y = (1.0 - tab_t) * 6.0;
                                    if slide_y > 0.1 {
                                        ui.add_space(slide_y);
                                    }
                                    match self.settings_tab {
                                        SettingsTab::General => {
                                            egui::ScrollArea::vertical()
                                                .id_salt("settings_general_scroll")
                                                .auto_shrink([false, false])
                                                .show(ui, |ui| {
                                                    self.draw_settings_general_tab(ui);
                                                });
                                        }
                                        SettingsTab::Library => {
                                            self.draw_settings_library_tab(ui);
                                        }
                                        SettingsTab::Logs => {
                                            self.draw_settings_logs_tab(ui);
                                        }
                                    }
                                },
                            );

                            // Bottom-right footer: Unsaved badge + Cancel & Save (General & Library only)
                            if footer_t > 0.05 {
                                let has_changes = self.settings_has_pending_changes();
                                let dirty_t = ui.ctx().animate_bool_with_time(
                                    ui.make_persistent_id("settings_dirty_badge"),
                                    has_changes,
                                    0.15,
                                );
                                ui.scope_builder(
                                    egui::UiBuilder::new()
                                        .max_rect(footer_rect)
                                        .layout(egui::Layout::right_to_left(egui::Align::Max)),
                                    |ui| {
                                        ui.multiply_opacity(footer_t);
                                        ui.spacing_mut().item_spacing.x = 10.0;

                                        let save_label = if self.node_starting {
                                            "Saving..."
                                        } else {
                                            "Save"
                                        };
                                        let save_bg = theme::lerp_color(
                                            egui::Color32::from_rgb(0x26, 0x26, 0x26),
                                            egui::Color32::WHITE,
                                            dirty_t,
                                        );
                                        let save_hover = theme::lerp_color(
                                            egui::Color32::from_rgb(0x32, 0x32, 0x32),
                                            egui::Color32::from_rgb(0xE5, 0xE5, 0xE5),
                                            dirty_t,
                                        );
                                        let save_fg = theme::lerp_color(
                                            egui::Color32::from_rgb(0xD0, 0xD0, 0xD0),
                                            egui::Color32::from_rgb(0x0F, 0x0F, 0x0F),
                                            dirty_t,
                                        );
                                        let save_resp = draw_modal_pill_button(
                                            ui,
                                            save_label,
                                            13.0,
                                            true,
                                            save_fg,
                                            save_bg,
                                            save_hover,
                                            36.0,
                                            20.0,
                                            !self.node_starting,
                                        );
                                        if save_resp.clicked() {
                                            should_save = true;
                                        }

                                        let cancel_resp = draw_modal_pill_button(
                                            ui,
                                            "Cancel",
                                            13.0,
                                            false,
                                            egui::Color32::from_rgb(0xE0, 0xE0, 0xE0),
                                            egui::Color32::from_rgb(0x1E, 0x1E, 0x1E),
                                            egui::Color32::from_rgb(0x2A, 0x2A, 0x2A),
                                            36.0,
                                            18.0,
                                            true,
                                        );
                                        if cancel_resp.clicked() {
                                            should_close = true;
                                        }

                                        if dirty_t > 0.02 {
                                            ui.with_layout(
                                                egui::Layout::left_to_right(egui::Align::Center),
                                                |ui| {
                                                    ui.add_space(2.0);
                                                    ui.label(
                                                        egui::RichText::new("Unsaved changes")
                                                            .size(11.5)
                                                            .color(
                                                                egui::Color32::from_rgba_unmultiplied(
                                                                    0x9E,
                                                                    0x9E,
                                                                    0x9E,
                                                                    (dirty_t * 255.0).round() as u8,
                                                                ),
                                                            ),
                                                    );
                                                },
                                            );
                                        }
                                    },
                                );
                            }
                        },
                    );
                });
            });

        if should_save {
            let parsed_mb = self.parsed_ram_mb_draft();
            self.config.device_name = self.device_name_draft.trim().to_owned();
            self.config.max_ram_buffer_mb = parsed_mb;
            self.config.default_resolution = self.default_resolution_draft.clone();
            self.config = self.config.clone().normalized();
            self.video_player
                .set_default_resolution(&self.config.default_resolution);
            let _ = self.config.save_to(&self.config_path);
            self.node_starting = true;
            let _ = self
                .cmd_tx
                .send(UiCommand::RestartNode(self.config.clone()));
            self.device_name_editing = false;
            self.show_settings_modal = false;
            self.show_toast("Settings saved — restarting node...");
        } else if should_close {
            self.device_name_editing = false;
            self.show_settings_modal = false;
        }
    }

    fn draw_settings_general_tab(&mut self, ui: &mut egui::Ui) {
        let label_color = egui::Color32::from_rgb(0xE0, 0xE0, 0xE0);
        let card_fill = egui::Color32::from_rgb(0x18, 0x18, 0x18);
        let card_border = egui::Color32::from_rgb(0x26, 0x26, 0x26);
        let avail_w = ui.available_width().max(120.0);

        // 1. Device Name (inline edit with pencil icon)
        ui.label(
            egui::RichText::new("Device Name")
                .size(13.0)
                .strong()
                .color(label_color),
        );
        ui.add_space(8.0);

        let name_id = ui.make_persistent_id("settings_device_name_inline");
        let (name_rect, name_hover_resp) =
            ui.allocate_exact_size(egui::vec2(avail_w, 40.0), egui::Sense::hover());
        let name_hovered = ui.rect_contains_pointer(name_rect);
        let edit_t = ui.ctx().animate_bool_with_time(
            name_id.with("editing"),
            self.device_name_editing,
            0.14,
        );
        let name_bg = theme::lerp_color(
            card_fill,
            egui::Color32::from_rgb(0x1F, 0x1F, 0x1F),
            if self.device_name_editing || name_hovered {
                1.0
            } else {
                0.0
            },
        );
        let name_stroke = theme::lerp_color(
            card_border,
            egui::Color32::from_rgba_unmultiplied(255, 255, 255, 110),
            edit_t,
        );
        ui.painter()
            .rect_filled(name_rect, egui::CornerRadius::same(10), name_bg);
        ui.painter().rect_stroke(
            name_rect,
            egui::CornerRadius::same(10),
            egui::Stroke::new(1.0 + 0.4 * edit_t, name_stroke),
            egui::StrokeKind::Inside,
        );

        let pencil_rect = egui::Rect::from_center_size(
            egui::pos2(name_rect.right() - 20.0, name_rect.center().y),
            egui::vec2(28.0, 28.0),
        );
        let pencil_resp = ui.interact(
            pencil_rect,
            name_id.with("pencil_btn"),
            egui::Sense::click(),
        );
        if pencil_resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let pencil_hover = ui.ctx().animate_bool_with_time(
            pencil_resp.id.with("hover"),
            pencil_resp.hovered(),
            0.12,
        );
        let pencil_down = ui.ctx().animate_bool_with_time(
            pencil_resp.id.with("down"),
            pencil_resp.is_pointer_button_down_on(),
            0.08,
        );
        if pencil_hover > 0.01 || pencil_down > 0.01 {
            ui.painter().circle_filled(
                pencil_rect.center(),
                14.0 - pencil_down * 1.5,
                egui::Color32::from_rgba_unmultiplied(
                    255,
                    255,
                    255,
                    ((pencil_hover * 0.09 + pencil_down * 0.08) * 255.0).round() as u8,
                ),
            );
        }
        let icon_col = theme::lerp_color(
            egui::Color32::from_rgb(0x90, 0x90, 0x90),
            egui::Color32::WHITE,
            pencil_hover.max(edit_t),
        );
        if self.device_name_editing {
            draw_check_icon(ui.painter(), pencil_rect.center(), icon_col);
        } else {
            draw_pencil_icon(ui.painter(), pencil_rect.center(), icon_col);
        }

        let text_area = egui::Rect::from_min_max(
            egui::pos2(name_rect.left() + 12.0, name_rect.top()),
            egui::pos2(pencil_rect.left() - 8.0, name_rect.bottom()),
        );
        if self.device_name_editing {
            let mut commit_edit = false;
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(text_area)
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
                |ui| {
                    ui.style_mut().visuals.selection.stroke = egui::Stroke::NONE;
                    let edit = egui::TextEdit::singleline(&mut self.device_name_draft)
                        .id(name_id)
                        .frame(egui::Frame::NONE)
                        .margin(egui::Margin::ZERO)
                        .align(egui::Align2::LEFT_CENTER)
                        .font(egui::FontId::proportional(13.5))
                        .text_color(egui::Color32::WHITE)
                        .desired_width(text_area.width());
                    let te_resp = ui.add(edit);
                    if self.device_name_focus_once {
                        te_resp.request_focus();
                        self.device_name_focus_once = false;
                    }
                    if te_resp.lost_focus()
                        || ui.input(|i| i.key_pressed(egui::Key::Enter))
                    {
                        commit_edit = true;
                    }
                },
            );
            if pencil_resp.clicked() || commit_edit {
                self.device_name_editing = false;
                self.device_name_focus_once = false;
            }
        } else {
            let mut shown = if self.device_name_draft.trim().is_empty() {
                self.config.device_name.clone()
            } else {
                self.device_name_draft.clone()
            };
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(text_area)
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
                |ui| {
                    ui.style_mut().visuals.selection.stroke = egui::Stroke::NONE;
                    let edit = egui::TextEdit::singleline(&mut shown)
                        .id(name_id.with("readonly"))
                        .interactive(false)
                        .frame(egui::Frame::NONE)
                        .margin(egui::Margin::ZERO)
                        .align(egui::Align2::LEFT_CENTER)
                        .font(egui::FontId::proportional(13.5))
                        .text_color(egui::Color32::WHITE)
                        .desired_width(text_area.width());
                    ui.add(edit);
                },
            );
            let display_resp = ui.interact(
                text_area,
                name_id.with("display_click"),
                egui::Sense::click(),
            );
            if display_resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
            }
            if pencil_resp.clicked() || display_resp.clicked() {
                self.device_name_editing = true;
                self.device_name_focus_once = true;
            }
        }
        let _ = name_hover_resp;

        ui.add_space(18.0);

        // 2. RAM (direct editable numeric input, min 8 enforced on blur/Enter/Save)
        ui.label(
            egui::RichText::new("RAM")
                .size(13.0)
                .strong()
                .color(label_color),
        );
        ui.add_space(8.0);

        let floor_pulse_t = match self.ram_mb_floor_pulse_until {
            Some(until) => {
                let now = Instant::now();
                if now < until {
                    ui.ctx().request_repaint();
                    let rem = (until - now).as_secs_f32() / 0.32;
                    (rem * std::f32::consts::PI).sin().clamp(0.0, 1.0)
                } else {
                    self.ram_mb_floor_pulse_until = None;
                    0.0
                }
            }
            None => 0.0,
        };

        let ram_id = ui.make_persistent_id("settings_ram_mb_input");
        let ram_focused = ui.ctx().memory(|m| m.has_focus(ram_id));
        let (ram_rect, _) = ui.allocate_exact_size(egui::vec2(avail_w, 40.0), egui::Sense::hover());
        let ram_hovered = ui.rect_contains_pointer(ram_rect);
        let ram_focus_t =
            ui.ctx()
                .animate_bool_with_time(ram_id.with("focus"), ram_focused, 0.14);
        let ram_bg = theme::lerp_color(
            card_fill,
            egui::Color32::from_rgb(0x1F, 0x1F, 0x1F),
            if ram_focused || ram_hovered { 1.0 } else { 0.0 },
        );
        let mut ram_stroke = theme::lerp_color(
            card_border,
            egui::Color32::from_rgba_unmultiplied(255, 255, 255, 110),
            ram_focus_t,
        );
        if floor_pulse_t > 0.01 {
            ram_stroke = theme::lerp_color(
                ram_stroke,
                egui::Color32::from_rgb(0xFF, 0x6B, 0x6B),
                floor_pulse_t * 0.9,
            );
        }
        ui.painter()
            .rect_filled(ram_rect, egui::CornerRadius::same(10), ram_bg);
        ui.painter().rect_stroke(
            ram_rect,
            egui::CornerRadius::same(10),
            egui::Stroke::new(1.0 + 0.4 * ram_focus_t, ram_stroke),
            egui::StrokeKind::Inside,
        );

        let unit_color = theme::lerp_color(
            egui::Color32::from_rgb(0x78, 0x78, 0x78),
            egui::Color32::from_rgb(0xB0, 0xB0, 0xB0),
            ram_focus_t,
        );
        let ram_row_rect = ram_rect.shrink2(egui::vec2(12.0, 0.0));
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(ram_row_rect)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
            |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.add(
                    egui::Label::new(egui::RichText::new("MiB").size(13.0).color(unit_color))
                        .selectable(false),
                );
                ui.style_mut().visuals.selection.stroke = egui::Stroke::NONE;
                let edit = egui::TextEdit::singleline(&mut self.ram_mb_draft)
                    .id(ram_id)
                    .frame(egui::Frame::NONE)
                    .margin(egui::Margin::ZERO)
                    .align(egui::Align2::LEFT_CENTER)
                    .font(egui::FontId::proportional(13.5))
                    .text_color(egui::Color32::WHITE)
                    .hint_text(
                        egui::RichText::new("64")
                            .size(13.5)
                            .color(egui::Color32::from_rgb(0x60, 0x60, 0x60)),
                    )
                    .desired_width(ui.available_width());
                let resp = ui.add(edit);
                if resp.changed() {
                    self.ram_mb_draft.retain(|c| c.is_ascii_digit());
                }
                if resp.lost_focus() || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    let parsed = self.ram_mb_draft.trim().parse::<u64>().ok();
                    match parsed {
                        Some(v) if v >= MIN_RAM_BUFFER_MB => {
                            self.ram_mb_draft = v.to_string();
                        }
                        _ => {
                            self.ram_mb_draft = MIN_RAM_BUFFER_MB.to_string();
                            self.ram_mb_floor_pulse_until =
                                Some(Instant::now() + Duration::from_millis(320));
                        }
                    }
                }
            },
        );

        ui.add_space(18.0);

        // 3. Default Video Resolution (Original | 480p | 720p | 1080p | 1440p | 4K)
        ui.label(
            egui::RichText::new("Default Video Resolution")
                .size(13.0)
                .strong()
                .color(label_color),
        );
        ui.add_space(8.0);

        let presets = [
            ResolutionPreset::Original,
            ResolutionPreset::P480,
            ResolutionPreset::P720,
            ResolutionPreset::P1080,
            ResolutionPreset::P1440,
            ResolutionPreset::P2160,
        ];
        let cols = 3usize;
        let rows = 2usize;
        let current_preset = ResolutionPreset::from_key(&self.default_resolution_draft);
        let active_idx = presets
            .iter()
            .position(|&p| p == current_preset)
            .unwrap_or(0);
        let target_col = (active_idx % cols) as f32;
        let target_row = (active_idx / cols) as f32;

        let anim_col = ui.ctx().animate_value_with_time(
            ui.make_persistent_id("settings_res_col"),
            target_col,
            0.18,
        );
        let anim_row = ui.ctx().animate_value_with_time(
            ui.make_persistent_id("settings_res_row"),
            target_row,
            0.18,
        );

        let pad = 10.0;
        let gap_x = 10.0;
        let gap_y = 10.0;
        let pill_h = 38.0;
        let grid_h = pad * 2.0 + pill_h * rows as f32 + gap_y * (rows as f32 - 1.0);

        let seg_track =
            egui::Rect::from_min_size(ui.cursor().min, egui::vec2(avail_w, grid_h));
        ui.allocate_space(egui::vec2(avail_w, grid_h));
        ui.painter()
            .rect_filled(seg_track, egui::CornerRadius::same(10), card_fill);
        ui.painter().rect_stroke(
            seg_track,
            egui::CornerRadius::same(10),
            egui::Stroke::new(1.0, card_border),
            egui::StrokeKind::Inside,
        );

        let inner_track = seg_track.shrink(pad);
        let cell_w = (inner_track.width() - gap_x * (cols as f32 - 1.0)) / cols as f32;

        // Smooth 2D sliding active pill
        let active_pill = egui::Rect::from_min_size(
            egui::pos2(
                inner_track.left() + anim_col * (cell_w + gap_x),
                inner_track.top() + anim_row * (pill_h + gap_y),
            ),
            egui::vec2(cell_w, pill_h),
        );
        ui.painter().rect_filled(
            active_pill,
            egui::CornerRadius::same(8),
            egui::Color32::from_rgb(0x2C, 0x2C, 0x2C),
        );
        ui.painter().rect_stroke(
            active_pill,
            egui::CornerRadius::same(8),
            egui::Stroke::new(1.0, egui::Color32::from_rgb(0x42, 0x42, 0x42)),
            egui::StrokeKind::Inside,
        );

        for (i, preset) in presets.iter().enumerate() {
            let col = i % cols;
            let row = i / cols;
            let item_rect = egui::Rect::from_min_size(
                egui::pos2(
                    inner_track.left() + col as f32 * (cell_w + gap_x),
                    inner_track.top() + row as f32 * (pill_h + gap_y),
                ),
                egui::vec2(cell_w, pill_h),
            );
            let resp = ui.interact(
                item_rect,
                ui.make_persistent_id(("settings_res_seg", i)),
                egui::Sense::click(),
            );
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            let selected = current_preset == *preset;
            let hover_t = ui.ctx().animate_bool_with_time(
                resp.id.with("hover"),
                resp.hovered(),
                0.12,
            );
            if !selected && hover_t > 0.01 {
                ui.painter().rect_filled(
                    item_rect,
                    egui::CornerRadius::same(8),
                    egui::Color32::from_rgba_unmultiplied(
                        255,
                        255,
                        255,
                        (hover_t * 10.0).round() as u8,
                    ),
                );
            }
            let dist = ((anim_col - col as f32).powi(2) + (anim_row - row as f32).powi(2)).sqrt();
            let active_t = (1.0 - dist).clamp(0.0, 1.0);
            let fg = if selected {
                egui::Color32::WHITE
            } else {
                theme::lerp_color(
                    egui::Color32::from_rgb(0x8A, 0x8A, 0x8A),
                    egui::Color32::from_rgb(0xD8, 0xD8, 0xD8),
                    hover_t.max(active_t),
                )
            };
            ui.painter().text(
                item_rect.center(),
                egui::Align2::CENTER_CENTER,
                preset.label(),
                egui::FontId::proportional(13.0),
                fg,
            );
            if resp.clicked() {
                self.default_resolution_draft = preset.key().to_owned();
            }
        }
    }

    fn draw_settings_library_tab(&mut self, ui: &mut egui::Ui) {
        // Header bar: "+ Add Folder" and "Rescan"
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), 36.0),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let rescan_label = if self.library_scanning {
                    "Scanning..."
                } else {
                    "Rescan"
                };
                if draw_library_button(
                    ui,
                    rescan_label,
                    LibraryButtonStyle {
                        font_size: 12.5,
                        strong: false,
                        text_color: egui::Color32::from_rgb(0xD4, 0xD4, 0xD4),
                        bg_rest: egui::Color32::from_rgb(0x1A, 0x1A, 0x1A),
                        bg_hover: egui::Color32::from_rgb(0x26, 0x26, 0x26),
                        border_rest: egui::Color32::from_rgb(0x2C, 0x2C, 0x2C),
                        border_hover: egui::Color32::from_rgb(0x46, 0x46, 0x46),
                        height: 34.0,
                        pad_x: 14.0,
                        corner_radius: 8,
                        enabled: !self.library_scanning,
                    },
                )
                .clicked()
                {
                    let _ = self.cmd_tx.send(UiCommand::RescanLibrary);
                }

                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    if draw_library_button(
                        ui,
                        "+ Add Folder",
                        LibraryButtonStyle {
                            font_size: 12.5,
                            strong: true,
                            text_color: egui::Color32::WHITE,
                            bg_rest: egui::Color32::from_rgb(0x24, 0x24, 0x24),
                            bg_hover: egui::Color32::from_rgb(0x30, 0x30, 0x30),
                            border_rest: egui::Color32::from_rgb(0x38, 0x38, 0x38),
                            border_hover: egui::Color32::from_rgb(0x52, 0x52, 0x52),
                            height: 34.0,
                            pad_x: 14.0,
                            corner_radius: 8,
                            enabled: true,
                        },
                    )
                    .clicked()
                        && let Some(folder) = rfd::FileDialog::new().pick_folder()
                    {
                        let _ = self.cmd_tx.send(UiCommand::AddLibraryFolder(folder));
                    }
                });
            },
        );

        ui.add_space(12.0);

        if self.library_folders.is_empty() {
            egui::Frame::new()
                .fill(egui::Color32::from_rgb(0x18, 0x18, 0x18))
                .stroke(egui::Stroke::new(
                    1.0,
                    egui::Color32::from_rgb(0x26, 0x26, 0x26),
                ))
                .corner_radius(egui::CornerRadius::same(10))
                .inner_margin(egui::Margin::symmetric(14, 18))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(
                        egui::RichText::new(
                            "Add a folder to automatically stream its videos to LAN devices.",
                        )
                        .size(12.5)
                        .color(egui::Color32::from_rgb(0x8A, 0x8A, 0x8A)),
                    );
                });
            return;
        }

        let scroll_h = ui.available_height().max(120.0);
        let folders_snapshot = self.library_folders.clone();
        egui::ScrollArea::vertical()
            .id_salt("settings_library_folders_scroll")
            .max_height(scroll_h)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                for (folder, excluded_count) in folders_snapshot {
                    let full_path = folder.path.to_string_lossy().into_owned();
                    let folder_name = folder
                        .path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&full_path)
                        .to_owned();

                    egui::Frame::new()
                        .fill(egui::Color32::from_rgb(0x18, 0x18, 0x18))
                        .stroke(egui::Stroke::new(
                            1.0,
                            egui::Color32::from_rgb(0x26, 0x26, 0x26),
                        ))
                        .corner_radius(egui::CornerRadius::same(10))
                        .inner_margin(egui::Margin::symmetric(12, 10))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.allocate_ui_with_layout(
                                egui::vec2(ui.available_width(), 30.0),
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;

                                    // Remove folder (×) icon button (28x28 rounded-rect matching row controls)
                                    let (close_rect, close_resp) = ui.allocate_exact_size(
                                        egui::vec2(28.0, 28.0),
                                        egui::Sense::click(),
                                    );
                                    if close_resp.hovered() {
                                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                    }
                                    let close_hover = ui.ctx().animate_bool_with_time(
                                        close_resp.id.with("hover"),
                                        close_resp.hovered(),
                                        0.12,
                                    );
                                    let close_down = ui.ctx().animate_bool_with_time(
                                        close_resp.id.with("down"),
                                        close_resp.is_pointer_button_down_on(),
                                        0.08,
                                    );
                                    let close_draw_rect = close_rect.shrink(close_down * 1.1);
                                    let close_bg = theme::lerp_color(
                                        egui::Color32::from_rgb(0x1E, 0x1E, 0x1E),
                                        egui::Color32::from_rgb(0x36, 0x1B, 0x1D),
                                        close_hover,
                                    );
                                    let close_border = theme::lerp_color(
                                        egui::Color32::from_rgb(0x2E, 0x2E, 0x2E),
                                        egui::Color32::from_rgb(0x88, 0x2A, 0x2E),
                                        close_hover,
                                    );
                                    ui.painter().rect_filled(
                                        close_draw_rect,
                                        egui::CornerRadius::same(8),
                                        close_bg,
                                    );
                                    ui.painter().rect_stroke(
                                        close_draw_rect,
                                        egui::CornerRadius::same(8),
                                        egui::Stroke::new(1.0, close_border),
                                        egui::StrokeKind::Inside,
                                    );
                                    let x_col = theme::lerp_color(
                                        egui::Color32::from_rgb(0x8E, 0x8E, 0x8E),
                                        egui::Color32::from_rgb(0xFF, 0x5A, 0x5F),
                                        close_hover,
                                    );
                                    let c = close_draw_rect.center();
                                    let half = 4.0;
                                    let stroke = egui::Stroke::new(1.6, x_col);
                                    ui.painter().line_segment(
                                        [
                                            egui::pos2(c.x - half, c.y - half),
                                            egui::pos2(c.x + half, c.y + half),
                                        ],
                                        stroke,
                                    );
                                    ui.painter().line_segment(
                                        [
                                            egui::pos2(c.x + half, c.y - half),
                                            egui::pos2(c.x - half, c.y + half),
                                        ],
                                        stroke,
                                    );
                                    if close_resp.on_hover_text("Remove folder").clicked() {
                                        let _ = self.cmd_tx.send(UiCommand::RemoveLibraryFolder(
                                            folder.path.clone(),
                                        ));
                                    }

                                    let toggle_colors = |active: bool| {
                                        if active {
                                            (
                                                egui::Color32::WHITE,
                                                egui::Color32::from_rgb(0x28, 0x28, 0x28),
                                                egui::Color32::from_rgb(0x32, 0x32, 0x32),
                                                egui::Color32::from_rgba_unmultiplied(
                                                    255, 255, 255, 56,
                                                ),
                                                egui::Color32::from_rgba_unmultiplied(
                                                    255, 255, 255, 90,
                                                ),
                                            )
                                        } else {
                                            (
                                                egui::Color32::from_rgb(0x8E, 0x8E, 0x8E),
                                                egui::Color32::from_rgb(0x16, 0x16, 0x16),
                                                egui::Color32::from_rgb(0x20, 0x20, 0x20),
                                                egui::Color32::from_rgb(0x28, 0x28, 0x28),
                                                egui::Color32::from_rgb(0x3E, 0x3E, 0x3E),
                                            )
                                        }
                                    };

                                    // Recursive toggle
                                    let (rec_fg, rec_bg, rec_hover, rec_border, rec_border_hover) =
                                        toggle_colors(folder.recursive);
                                    if draw_library_button(
                                        ui,
                                        "Recursive",
                                        LibraryButtonStyle {
                                            font_size: 11.5,
                                            strong: folder.recursive,
                                            text_color: rec_fg,
                                            bg_rest: rec_bg,
                                            bg_hover: rec_hover,
                                            border_rest: rec_border,
                                            border_hover: rec_border_hover,
                                            height: 28.0,
                                            pad_x: 10.0,
                                            corner_radius: 8,
                                            enabled: true,
                                        },
                                    )
                                    .on_hover_text("Include subfolders")
                                    .clicked()
                                    {
                                        let _ = self.cmd_tx.send(
                                            UiCommand::ToggleLibraryFolderRecursive {
                                                path: folder.path.clone(),
                                                recursive: !folder.recursive,
                                            },
                                        );
                                    }

                                    // Enabled toggle
                                    let (en_fg, en_bg, en_hover, en_border, en_border_hover) =
                                        toggle_colors(folder.enabled);
                                    if draw_library_button(
                                        ui,
                                        if folder.enabled { "On" } else { "Off" },
                                        LibraryButtonStyle {
                                            font_size: 11.5,
                                            strong: folder.enabled,
                                            text_color: en_fg,
                                            bg_rest: en_bg,
                                            bg_hover: en_hover,
                                            border_rest: en_border,
                                            border_hover: en_border_hover,
                                            height: 28.0,
                                            pad_x: 10.0,
                                            corner_radius: 8,
                                            enabled: true,
                                        },
                                    )
                                    .on_hover_text("Toggle folder sharing")
                                    .clicked()
                                    {
                                        let _ = self.cmd_tx.send(
                                            UiCommand::ToggleLibraryFolderEnabled {
                                                path: folder.path.clone(),
                                                enabled: !folder.enabled,
                                            },
                                        );
                                    }

                                    // 16px total separation between text column and button group (6px item_spacing + 10px)
                                    ui.add_space(10.0);

                                    // Folder name + muted path (flush-left column)
                                    let text_w = ui.available_width().max(30.0);
                                    let (info_rect, info_resp) = ui.allocate_exact_size(
                                        egui::vec2(text_w, 30.0),
                                        egui::Sense::hover(),
                                    );
                                    let name_job = egui::text::LayoutJob {
                                        text: folder_name.clone(),
                                        sections: vec![egui::text::LayoutSection {
                                            leading_space: 0.0,
                                            byte_range: egui::text::ByteIndex(0)
                                                ..egui::text::ByteIndex(folder_name.len()),
                                            format: egui::TextFormat {
                                                font_id: egui::FontId::proportional(13.0),
                                                color: egui::Color32::WHITE,
                                                ..Default::default()
                                            },
                                        }],
                                        wrap: egui::text::TextWrapping {
                                            max_width: text_w,
                                            max_rows: 1,
                                            break_anywhere: false,
                                            overflow_character: Some('…'),
                                        },
                                        ..Default::default()
                                    };
                                    let path_job = egui::text::LayoutJob {
                                        text: full_path.clone(),
                                        sections: vec![egui::text::LayoutSection {
                                            leading_space: 0.0,
                                            byte_range: egui::text::ByteIndex(0)
                                                ..egui::text::ByteIndex(full_path.len()),
                                            format: egui::TextFormat {
                                                font_id: egui::FontId::proportional(10.5),
                                                color: egui::Color32::from_rgb(0x8A, 0x8A, 0x8A),
                                                ..Default::default()
                                            },
                                        }],
                                        wrap: egui::text::TextWrapping {
                                            max_width: text_w,
                                            max_rows: 1,
                                            break_anywhere: false,
                                            overflow_character: Some('…'),
                                        },
                                        ..Default::default()
                                    };
                                    let name_galley = ui.painter().layout_job(name_job);
                                    ui.painter().with_clip_rect(info_rect).galley(
                                        egui::pos2(info_rect.left(), info_rect.top()),
                                        name_galley,
                                        egui::Color32::WHITE,
                                    );
                                    let path_rect = egui::Rect::from_min_max(
                                        egui::pos2(info_rect.left(), info_rect.top() + 15.0),
                                        info_rect.max,
                                    );
                                    ui.scope_builder(
                                        egui::UiBuilder::new()
                                            .max_rect(path_rect)
                                            .layout(egui::Layout::left_to_right(egui::Align::Min)),
                                        |ui| {
                                            ui.add(
                                                egui::Label::new(path_job)
                                                    .truncate()
                                                    .selectable(true),
                                            )
                                            .on_hover_text(&full_path);
                                        },
                                    );
                                    info_resp.on_hover_text(&full_path);
                                },
                            );

                            if excluded_count > 0 {
                                ui.add_space(6.0);
                                let restore_resp = ui.add(
                                    egui::Button::new(
                                        egui::RichText::new(format!(
                                            "Restore hidden ({excluded_count})"
                                        ))
                                        .size(11.5)
                                        .color(egui::Color32::from_rgb(0x9E, 0x9E, 0x9E)),
                                    )
                                    .frame(false),
                                );
                                if restore_resp.hovered() {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                                if restore_resp.clicked() {
                                    let _ = self.cmd_tx.send(UiCommand::RestoreHiddenInFolder(
                                        folder.path.clone(),
                                    ));
                                }
                            }
                        });
                }
            });
    }

    fn draw_settings_logs_tab(&mut self, ui: &mut egui::Ui) {
        if !self.logs_paused {
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        }

        let mut live_entries = if self.logs_paused {
            self.logs_paused_snapshot
                .get_or_insert_with(|| self.log_buffer.snapshot())
                .clone()
        } else {
            self.logs_paused_snapshot = None;
            self.log_buffer.snapshot()
        };
        // Strictly order by HQ ingestion sequence (`id`), normalizing away client clock skew.
        live_entries.sort_by_key(|e| e.id);
        let total_buffered = live_entries.len();
        let known_nodes = self.log_buffer.known_nodes();
        let local_node_id = self.log_buffer.local_node_id();
        if let Some(selected_id) = &self.logs_node_filter
            && selected_id != &local_node_id
            && !known_nodes.iter().any(|n| &n.node_id == selected_id)
        {
            self.logs_node_filter = None;
        }

        let search_q = self.logs_search.trim().to_ascii_lowercase();
        let filtered: Vec<&LogEvent> = live_entries
            .iter()
            .filter(|entry| {
                self.logs_filter_level.matches(entry.level)
                    && self.logs_subsystem_filter.matches(entry.subsystem)
                    && self
                        .logs_node_filter
                        .as_deref()
                        .is_none_or(|id| entry.node_id == id)
                    && event_matches_search(entry, &search_q)
            })
            .collect();

        // Borderless, muted status line directly under the header
        let ring_cap = self
            .ring_capacity_bytes
            .max(self.config.max_ram_buffer_bytes());
        let ring_used = self
            .active_stats
            .as_ref()
            .map(|s| s.ram_cached_bytes)
            .unwrap_or(self.ring_used_bytes);
        let peer_count = self.peers.len();
        let stream_count = if self.active_streams_count > 0 {
            self.active_streams_count
        } else if self.active_playback.is_some() {
            1
        } else {
            0
        };
        let status_line = format!(
            "{peer_count} peers  ·  {stream_count} streams  ·  {} / {}  ·  {total_buffered} events",
            format_bytes(ring_used),
            format_bytes(ring_cap),
        );
        ui.label(
            egui::RichText::new(status_line)
                .font(egui::FontId::monospace(11.5))
                .color(egui::Color32::from_rgb(0x8E, 0x8E, 0x8E)),
        );

        ui.add_space(10.0);

        // Row 1: Flexible-width search input + 3 compact dark dropdown selects aligned flush right
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), 34.0),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;

                // 3. Level dropdown
                let level_label = match self.logs_filter_level {
                    LogFilterLevel::All => "Level",
                    LogFilterLevel::DebugPlus => "Debug+",
                    LogFilterLevel::InfoPlus => "Info+",
                    LogFilterLevel::WarnPlus => "Warn+",
                    LogFilterLevel::Error => "Error",
                };
                draw_logs_dropdown(
                    ui,
                    "logs_level_dropdown",
                    level_label,
                    self.logs_filter_level != LogFilterLevel::All,
                    82.0,
                    true,
                    |ui| {
                        for (level, label) in [
                            (LogFilterLevel::All, "All"),
                            (LogFilterLevel::DebugPlus, "Debug+"),
                            (LogFilterLevel::InfoPlus, "Info+"),
                            (LogFilterLevel::WarnPlus, "Warn+"),
                            (LogFilterLevel::Error, "Error"),
                        ] {
                            let active = self.logs_filter_level == level;
                            if draw_logs_dropdown_item(ui, label, active).clicked() {
                                self.logs_filter_level = level;
                                return true;
                            }
                        }
                        false
                    },
                );

                // 2. Subsystem dropdown
                let sub_label = match self.logs_subsystem_filter {
                    LogSubsystemFilter::All => "Subsystem",
                    LogSubsystemFilter::NetHttp => "Net/HTTP",
                    LogSubsystemFilter::Peer => "Peer",
                    LogSubsystemFilter::Buffer => "Buffer",
                    LogSubsystemFilter::Player => "Player",
                    LogSubsystemFilter::System => "System",
                };
                draw_logs_dropdown(
                    ui,
                    "logs_subsystem_dropdown",
                    sub_label,
                    self.logs_subsystem_filter != LogSubsystemFilter::All,
                    92.0,
                    false,
                    |ui| {
                        for (sub_filter, label) in [
                            (LogSubsystemFilter::All, "All"),
                            (LogSubsystemFilter::NetHttp, "Net/HTTP"),
                            (LogSubsystemFilter::Peer, "Peer"),
                            (LogSubsystemFilter::Buffer, "Buffer"),
                            (LogSubsystemFilter::Player, "Player"),
                            (LogSubsystemFilter::System, "System"),
                        ] {
                            let active = self.logs_subsystem_filter == sub_filter;
                            if draw_logs_dropdown_item(ui, label, active).clicked() {
                                self.logs_subsystem_filter = sub_filter;
                                return true;
                            }
                        }
                        false
                    },
                );

                // 1. Node dropdown
                let node_label: String = match self.logs_node_filter.as_deref() {
                    None => "All Nodes".to_owned(),
                    Some(id) if id == local_node_id => "PC (HQ)".to_owned(),
                    Some(id) => known_nodes
                        .iter()
                        .find(|n| n.node_id == id)
                        .map(|n| {
                            if n.node_name.trim().is_empty() {
                                n.node_id.clone()
                            } else {
                                n.node_name.clone()
                            }
                        })
                        .unwrap_or_else(|| id.to_owned()),
                };
                draw_logs_dropdown(
                    ui,
                    "logs_node_dropdown",
                    &node_label,
                    self.logs_node_filter.is_some(),
                    92.0,
                    false,
                    |ui| {
                        if draw_logs_dropdown_item(ui, "All Nodes", self.logs_node_filter.is_none())
                            .clicked()
                        {
                            self.logs_node_filter = None;
                            return true;
                        }
                        let hq_active =
                            self.logs_node_filter.as_deref() == Some(local_node_id.as_str());
                        if draw_logs_dropdown_item(ui, "PC (HQ)", hq_active).clicked() {
                            self.logs_node_filter = Some(local_node_id.clone());
                            return true;
                        }
                        for remote in known_nodes
                            .iter()
                            .filter(|n| n.node_id != local_node_id)
                        {
                            let active =
                                self.logs_node_filter.as_deref() == Some(remote.node_id.as_str());
                            let chip_label = if remote.node_name.trim().is_empty() {
                                remote.node_id.as_str()
                            } else {
                                remote.node_name.as_str()
                            };
                            if draw_logs_dropdown_item(ui, chip_label, active).clicked() {
                                self.logs_node_filter = Some(remote.node_id.clone());
                                return true;
                            }
                        }
                        false
                    },
                );

                // Flexible-width search input filling remaining space
                let search_id = ui.make_persistent_id("logs_search_input");
                let focused = ui.ctx().memory(|m| m.has_focus(search_id));
                let search_w = ui.available_width().max(110.0);
                let (search_rect, _) =
                    ui.allocate_exact_size(egui::vec2(search_w, 34.0), egui::Sense::hover());
                let search_hovered = ui.rect_contains_pointer(search_rect);
                let focus_t =
                    ui.ctx()
                        .animate_bool_with_time(search_id.with("focus"), focused, 0.14);
                let search_bg = theme::lerp_color(
                    egui::Color32::from_rgb(0x1A, 0x1A, 0x1A),
                    egui::Color32::from_rgb(0x22, 0x22, 0x22),
                    if focused || search_hovered { 1.0 } else { 0.0 },
                );
                let search_stroke = theme::lerp_color(
                    egui::Color32::from_rgb(0x2B, 0x2B, 0x2B),
                    egui::Color32::from_rgb(0x5A, 0x5A, 0x5A),
                    focus_t,
                );
                ui.painter().rect_filled(
                    search_rect,
                    egui::CornerRadius::same(8),
                    search_bg,
                );
                ui.painter().rect_stroke(
                    search_rect,
                    egui::CornerRadius::same(8),
                    egui::Stroke::new(1.0 + 0.2 * focus_t, search_stroke),
                    egui::StrokeKind::Inside,
                );

                let search_inner_rect = search_rect.shrink2(egui::vec2(12.0, 0.0));
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(search_inner_rect)
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                    |ui| {
                        ui.style_mut().visuals.selection.stroke = egui::Stroke::NONE;
                        ui.add_sized(
                            search_inner_rect.size(),
                            egui::TextEdit::singleline(&mut self.logs_search)
                                .id(search_id)
                                .frame(egui::Frame::NONE)
                                .margin(egui::Margin::ZERO)
                                .align(egui::Align2::LEFT_CENTER)
                                .font(egui::FontId::proportional(12.5))
                                .text_color(egui::Color32::WHITE)
                                .hint_text(
                                    egui::RichText::new("Filter logs...")
                                        .size(12.5)
                                        .color(egui::Color32::from_rgb(0x70, 0x70, 0x70)),
                                )
                                .desired_width(search_inner_rect.width()),
                        );
                    },
                );
            },
        );

        ui.add_space(8.0);

        // Row 2: Quiet Action Strip (unified 8px rounded-rectangle buttons)
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), 28.0),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;

                if draw_library_button(
                    ui,
                    "Clear",
                    LibraryButtonStyle {
                        font_size: 11.5,
                        strong: false,
                        text_color: egui::Color32::from_rgb(0xD4, 0xD4, 0xD4),
                        bg_rest: egui::Color32::from_rgb(0x1A, 0x1A, 0x1A),
                        bg_hover: egui::Color32::from_rgb(0x36, 0x1B, 0x1D),
                        border_rest: egui::Color32::from_rgb(0x2C, 0x2C, 0x2C),
                        border_hover: egui::Color32::from_rgb(0x88, 0x2A, 0x2E),
                        height: 28.0,
                        pad_x: 10.0,
                        corner_radius: 8,
                        enabled: total_buffered > 0,
                    },
                )
                .clicked()
                {
                    self.log_buffer.clear();
                    self.logs_paused_snapshot = if self.logs_paused {
                        Some(Vec::new())
                    } else {
                        None
                    };
                    self.logs_expanded_ids.clear();
                }

                let exported_active = self
                    .logs_exported_until
                    .is_some_and(|until| Instant::now() < until);
                let export_label = if exported_active { "Exported" } else { "Export" };
                if draw_library_button(
                    ui,
                    export_label,
                    LibraryButtonStyle {
                        font_size: 11.5,
                        strong: exported_active,
                        text_color: if exported_active {
                            egui::Color32::from_rgb(0x66, 0xBB, 0x6A)
                        } else {
                            egui::Color32::from_rgb(0xD4, 0xD4, 0xD4)
                        },
                        bg_rest: egui::Color32::from_rgb(0x1A, 0x1A, 0x1A),
                        bg_hover: egui::Color32::from_rgb(0x26, 0x26, 0x26),
                        border_rest: egui::Color32::from_rgb(0x2C, 0x2C, 0x2C),
                        border_hover: egui::Color32::from_rgb(0x46, 0x46, 0x46),
                        height: 28.0,
                        pad_x: 10.0,
                        corner_radius: 8,
                        enabled: !filtered.is_empty(),
                    },
                )
                .clicked()
                    && let Some(save_path) = rfd::FileDialog::new()
                        .set_title("Export Triangle HQ Telemetry Logs")
                        .add_filter("JSON Lines (*.jsonl)", &["jsonl"])
                        .add_filter("Plain Text (*.txt)", &["txt"])
                        .set_file_name("triangle-hq-logs.jsonl")
                        .save_file()
                {
                    let is_txt = save_path
                        .extension()
                        .and_then(|s| s.to_str())
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("txt"));
                    let contents = if is_txt {
                        let mut text = String::new();
                        for entry in &filtered {
                            if !text.is_empty() {
                                text.push('\n');
                            }
                            text.push_str(&format_event_line(entry));
                        }
                        text
                    } else {
                        format_events_jsonl(&filtered)
                    };
                    if let Err(err) = std::fs::write(&save_path, contents.as_bytes()) {
                        self.show_toast(format!("Export failed: {err}"));
                    } else {
                        self.logs_exported_until = Some(Instant::now() + Duration::from_millis(1800));
                        self.show_toast(format!("Exported {} log events", filtered.len()));
                    }
                }

                let copied_active = self
                    .logs_copied_until
                    .is_some_and(|until| Instant::now() < until);
                let copy_label = if copied_active { "Copied" } else { "Copy" };
                if draw_library_button(
                    ui,
                    copy_label,
                    LibraryButtonStyle {
                        font_size: 11.5,
                        strong: copied_active,
                        text_color: if copied_active {
                            egui::Color32::from_rgb(0x66, 0xBB, 0x6A)
                        } else {
                            egui::Color32::from_rgb(0xD4, 0xD4, 0xD4)
                        },
                        bg_rest: egui::Color32::from_rgb(0x1A, 0x1A, 0x1A),
                        bg_hover: egui::Color32::from_rgb(0x26, 0x26, 0x26),
                        border_rest: egui::Color32::from_rgb(0x2C, 0x2C, 0x2C),
                        border_hover: egui::Color32::from_rgb(0x46, 0x46, 0x46),
                        height: 28.0,
                        pad_x: 10.0,
                        corner_radius: 8,
                        enabled: !filtered.is_empty(),
                    },
                )
                .clicked()
                {
                    let mut text = String::new();
                    for entry in &filtered {
                        if !text.is_empty() {
                            text.push('\n');
                        }
                        text.push_str(&format_event_line(entry));
                    }
                    ui.ctx().copy_text(text);
                    self.logs_copied_until = Some(Instant::now() + Duration::from_millis(1500));
                }

                if draw_library_button(
                    ui,
                    "Auto-scroll",
                    LibraryButtonStyle {
                        font_size: 11.5,
                        strong: self.logs_auto_scroll,
                        text_color: if self.logs_auto_scroll {
                            egui::Color32::WHITE
                        } else {
                            egui::Color32::from_rgb(0x8E, 0x8E, 0x8E)
                        },
                        bg_rest: if self.logs_auto_scroll {
                            egui::Color32::from_rgb(0x2A, 0x2A, 0x2A)
                        } else {
                            egui::Color32::from_rgb(0x1A, 0x1A, 0x1A)
                        },
                        bg_hover: egui::Color32::from_rgb(0x32, 0x32, 0x32),
                        border_rest: if self.logs_auto_scroll {
                            egui::Color32::from_rgb(0x48, 0x48, 0x48)
                        } else {
                            egui::Color32::from_rgb(0x2C, 0x2C, 0x2C)
                        },
                        border_hover: egui::Color32::from_rgb(0x58, 0x58, 0x58),
                        height: 28.0,
                        pad_x: 10.0,
                        corner_radius: 8,
                        enabled: true,
                    },
                )
                .clicked()
                {
                    self.logs_auto_scroll = !self.logs_auto_scroll;
                }

                if draw_library_button(
                    ui,
                    if self.logs_paused { "Resume" } else { "Pause" },
                    LibraryButtonStyle {
                        font_size: 11.5,
                        strong: self.logs_paused,
                        text_color: if self.logs_paused {
                            egui::Color32::from_rgb(0xFF, 0xB7, 0x4D)
                        } else {
                            egui::Color32::from_rgb(0xD4, 0xD4, 0xD4)
                        },
                        bg_rest: if self.logs_paused {
                            egui::Color32::from_rgb(0x2C, 0x22, 0x14)
                        } else {
                            egui::Color32::from_rgb(0x1A, 0x1A, 0x1A)
                        },
                        bg_hover: if self.logs_paused {
                            egui::Color32::from_rgb(0x38, 0x2B, 0x18)
                        } else {
                            egui::Color32::from_rgb(0x26, 0x26, 0x26)
                        },
                        border_rest: if self.logs_paused {
                            egui::Color32::from_rgb(0x66, 0x4B, 0x22)
                        } else {
                            egui::Color32::from_rgb(0x2C, 0x2C, 0x2C)
                        },
                        border_hover: if self.logs_paused {
                            egui::Color32::from_rgb(0x88, 0x64, 0x2D)
                        } else {
                            egui::Color32::from_rgb(0x46, 0x46, 0x46)
                        },
                        height: 28.0,
                        pad_x: 10.0,
                        corner_radius: 8,
                        enabled: true,
                    },
                )
                .clicked()
                {
                    self.logs_paused = !self.logs_paused;
                    if self.logs_paused {
                        self.logs_paused_snapshot = Some(self.log_buffer.snapshot());
                    } else {
                        self.logs_paused_snapshot = None;
                    }
                }
            },
        );

        ui.add_space(10.0);

        // Structured Log Console Viewport (#0A0A0A rounded container)
        let console_h = (ui.available_height() - 4.0).max(140.0);
        egui::Frame::new()
            .fill(egui::Color32::from_rgb(0x0A, 0x0A, 0x0A))
            .stroke(egui::Stroke::new(
                1.0,
                egui::Color32::from_rgb(0x22, 0x22, 0x22),
            ))
            .corner_radius(egui::CornerRadius::same(10))
            .inner_margin(egui::Margin::same(8))
            .show(ui, |ui| {
                let inner_h = (console_h - 16.0).max(100.0);
                let row_w = ui.available_width();
                ui.set_width(row_w);
                ui.set_height(inner_h);
                let stick_bottom = self.logs_auto_scroll && !self.logs_paused;
                egui::ScrollArea::vertical()
                    .id_salt("settings_logs_scroll")
                    .max_height(inner_h)
                    .auto_shrink([false, false])
                    .stick_to_bottom(stick_bottom)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        if filtered.is_empty() {
                            let empty_rect = ui.available_rect_before_wrap();
                            ui.painter().text(
                                empty_rect.center(),
                                egui::Align2::CENTER_CENTER,
                                if total_buffered == 0 {
                                    "No telemetry events yet"
                                } else {
                                    "No log events match the active filters"
                                },
                                egui::FontId::proportional(12.5),
                                egui::Color32::from_rgb(0x6E, 0x6E, 0x6E),
                            );
                            return;
                        }

                        ui.style_mut().interaction.selectable_labels = true;
                        for entry in filtered {
                            draw_structured_log_row(
                                ui,
                                entry,
                                row_w - 6.0,
                                &mut self.logs_expanded_ids,
                            );
                        }
                    });
            });
    }

    fn draw_main_content(&mut self, ui: &mut egui::Ui) {
        let is_video_playback = self.active_playback.is_some();
        let margin = if self.is_fullscreen || self.popup.active || is_video_playback {
            egui::Margin::ZERO
        } else {
            egui::Margin {
                left: 0,
                right: 0,
                top: 18,
                bottom: 18,
            }
        };
        let frame = egui::Frame::new()
            .fill(BG_CANVAS)
            .stroke(egui::Stroke::NONE)
            .inner_margin(margin);

        egui::CentralPanel::default().frame(frame).show(ui, |ui| {
            if !self.is_fullscreen
                && !self.popup.active
                && let Some(err) = self.status_error.clone()
            {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.add_space(HOME_LEFT_MARGIN);
                    egui::Frame::new()
                        .fill(egui::Color32::from_rgb(0x2B, 0x16, 0x18))
                        .corner_radius(egui::CornerRadius::same(8))
                        .inner_margin(egui::Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new(err).color(ERROR_RED));
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.small_button("Dismiss").clicked() {
                                            self.status_error = None;
                                            if let Ok(mut guard) = self.shared_state.lock() {
                                                guard.status_error = None;
                                            }
                                        }
                                    },
                                );
                            });
                        });
                    ui.add_space(HOME_LEFT_MARGIN);
                });
                ui.add_space(10.0);
            }

            if self.active_playback.is_some() {
                self.draw_player_view(ui);
            } else {
                self.draw_media_list(ui);
            }
        });
    }

    fn draw_media_list(&mut self, ui: &mut egui::Ui) {
        if let Some(peer_id) = &self.selected_peer_id {
            let peer_name = self
                .peers
                .iter()
                .find(|p| &p.node_id == peer_id)
                .map(|p| p.device_name.as_str())
                .unwrap_or("Peer");
            ui.horizontal(|ui| {
                ui.add_space(HOME_LEFT_MARGIN);
                ui.label(
                    egui::RichText::new(format!("Device: {peer_name}"))
                        .size(13.0)
                        .color(TEXT_SECONDARY),
                );
                let clear_btn = egui::Button::new(
                    egui::RichText::new("All").size(11.5).color(TEXT_PRIMARY),
                )
                .fill(BG_CARD_HOVER)
                .corner_radius(egui::CornerRadius::same(6));
                if ui.add(clear_btn).clicked() {
                    self.selected_peer_id = None;
                }
            });
            ui.add_space(10.0);
        }

        let feed = self.filtered_feed();
        if feed.is_empty() {
            self.draw_scanning_skeleton(ui);
            return;
        }

        self.enqueue_missing_thumbnails_for_feed(&feed);

        self.draw_home_scroll_grid(ui, |this, ui, grid_avail_w| {
            let (cols, card_w) = home_grid_layout(grid_avail_w);
            let total_rows = feed.len().div_ceil(cols);
            let mut any_card_secondary = false;
            for (row_idx, chunk) in feed.chunks(cols).enumerate() {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = HOME_GRID_H_GAP;
                    for entry in chunk {
                        if this.draw_media_card(ui, entry, card_w) {
                            any_card_secondary = true;
                        }
                    }
                });
                if row_idx + 1 < total_rows {
                    ui.add_space(HOME_GRID_V_GAP);
                }
            }
            any_card_secondary
        });
    }

    fn draw_scanning_skeleton(&mut self, ui: &mut egui::Ui) {
        let time = ui.ctx().input(|i| i.time);
        self.draw_home_scroll_grid(ui, |_this, ui, grid_avail_w| {
            let (cols, card_w) = home_grid_layout(grid_avail_w);
            let thumb_h = (card_w * 9.0 / 16.0).round();
            let footer_h = 56.0;
            let card_h = thumb_h + 10.0 + footer_h;
            let shimmer_lo = egui::Color32::from_rgb(0x1A, 0x1A, 0x1A);
            let shimmer_hi = egui::Color32::from_rgb(0x24, 0x24, 0x24);
            const TOTAL_CARDS: usize = 6;
            let total_rows = TOTAL_CARDS.div_ceil(cols);

            for row_idx in 0..total_rows {
                let row_start = row_idx * cols;
                let row_end = (row_start + cols).min(TOTAL_CARDS);
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = HOME_GRID_H_GAP;
                    for (col_idx, _) in (row_start..row_end).enumerate() {
                        let phase = (col_idx + row_idx) as f64 * 0.35;
                        let wave = (0.5 - 0.5 * (time * 2.4 - phase).cos()) as f32;
                        let fill = theme::lerp_color(shimmer_lo, shimmer_hi, wave);
                        let (card_rect, _) = ui.allocate_exact_size(
                            egui::vec2(card_w, card_h),
                            egui::Sense::hover(),
                        );
                        let p = ui.painter();

                        let thumb_rect = egui::Rect::from_min_size(
                            card_rect.min,
                            egui::vec2(card_w, thumb_h),
                        );
                        p.rect_filled(thumb_rect, egui::CornerRadius::same(14), fill);

                        let footer_top = thumb_rect.bottom() + 10.0;
                        let avatar_center =
                            egui::pos2(card_rect.left() + 16.0, footer_top + 16.0);
                        p.circle_filled(avatar_center, 16.0, fill);

                        let text_left = card_rect.left() + 42.0;
                        let avail_text_w = (card_w - 42.0).max(20.0);
                        let top_bar = egui::Rect::from_min_size(
                            egui::pos2(text_left, footer_top),
                            egui::vec2((avail_text_w * 0.78).round(), 14.0),
                        );
                        p.rect_filled(top_bar, egui::CornerRadius::same(7), fill);

                        let bottom_bar = egui::Rect::from_min_size(
                            egui::pos2(text_left, footer_top + 14.0 + 8.0),
                            egui::vec2((avail_text_w * 0.46).round(), 11.0),
                        );
                        p.rect_filled(bottom_bar, egui::CornerRadius::same(6), fill);
                    }
                });
                if row_idx + 1 < total_rows {
                    ui.add_space(HOME_GRID_V_GAP);
                }
            }
            false
        });
    }

    fn draw_home_scroll_grid(
        &mut self,
        ui: &mut egui::Ui,
        add_contents: impl FnOnce(&mut Self, &mut egui::Ui, f32) -> bool,
    ) {
        let viewport_rect = ui.available_rect_before_wrap();
        let content_hit_rect = egui::Rect::from_min_max(
            viewport_rect.min,
            egui::pos2(
                (viewport_rect.right() - HOME_SCROLL_GUTTER).max(viewport_rect.left()),
                viewport_rect.bottom(),
            ),
        );
        let scrollbar_hit_rect = egui::Rect::from_min_max(
            egui::pos2(content_hit_rect.right(), viewport_rect.top()),
            viewport_rect.max,
        );
        let ctx = ui.ctx().clone();
        let over_menu = self.is_point_over_context_menu(&ctx);

        if !self.is_home_interaction_suppressed()
            && !self.show_settings_modal
            && !over_menu
            && !self.autoscroll.active
            && let Some(pos) = ctx.input(|i| {
                i.pointer
                    .button_pressed(egui::PointerButton::Middle)
                    .then(|| i.pointer.interact_pos().or_else(|| i.pointer.latest_pos()))
                    .flatten()
            })
            && content_hit_rect.contains(pos)
        {
            self.context_menu = None;
            self.scroll_velocity_y = 0.0;
            self.last_wheel_time = None;
            self.autoscroll = AutoscrollState {
                active: true,
                anchor: pos,
                drag_outside_deadzone: false,
                opened_this_frame: true,
                suppressed_release_button: None,
            };
            ctx.set_cursor_icon(egui::CursorIcon::ResizeVertical);
        }

        let (primary_down, primary_pressed, pointer_pos) = ctx.input(|i| {
            (
                i.pointer.primary_down(),
                i.pointer.primary_pressed(),
                i.pointer.interact_pos().or_else(|| i.pointer.latest_pos()),
            )
        });
        if !primary_down {
            self.scrollbar_dragging = false;
        } else if primary_pressed && pointer_pos.is_some_and(|p| scrollbar_hit_rect.contains(p)) {
            self.scrollbar_dragging = true;
            self.scroll_velocity_y = 0.0;
            self.last_wheel_time = None;
        }

        if !self.autoscroll.active
            && !self.show_settings_modal
            && self.context_menu.is_none()
            && !egui::Popup::is_any_open(&ctx)
        {
            let hovered_home = pointer_pos.is_some_and(|p| viewport_rect.contains(p));
            if hovered_home {
                let (wheel_notches, now_secs) = ctx.input(|i| {
                    (
                        extract_vertical_wheel_notches(&i.raw.events, viewport_rect.height()),
                        i.time,
                    )
                });
                if wheel_notches != 0.0 {
                    self.scrollbar_dragging = false;
                    // Positive MouseWheel delta.y scrolls up (decreasing scroll_offset_y).
                    let (next_vel, next_time) = apply_wheel_impulse(
                        self.scroll_velocity_y,
                        self.last_wheel_time,
                        -wheel_notches,
                        now_secs,
                    );
                    self.scroll_velocity_y = next_vel;
                    self.last_wheel_time = next_time;
                    ctx.input_mut(|i| {
                        i.smooth_scroll_delta = egui::Vec2::ZERO;
                        i.raw
                            .events
                            .retain(|ev| !matches!(ev, egui::Event::MouseWheel { .. }));
                    });
                }
            }

            if !self.scrollbar_dragging && self.scroll_velocity_y != 0.0 {
                let dt = ctx.input(|i| i.unstable_dt).clamp(0.001, 0.05);
                let (next_offset, next_vel) = step_momentum_scroll(
                    self.scroll_offset_y,
                    self.scroll_velocity_y,
                    self.scroll_max_y,
                    dt,
                );
                self.scroll_offset_y = next_offset;
                self.scroll_velocity_y = next_vel;
            }
        }

        let scroll_offset_y = self.scroll_offset_y;
        let (output, card_secondary_clicked) =
            show_home_scroll_area(ui, scroll_offset_y, |ui, grid_avail_w| {
                add_contents(self, ui, grid_avail_w)
            });

        let new_max_y = (output.content_size.y - output.inner_rect.height()).max(0.0);
        self.scroll_max_y = new_max_y;
        if self.scrollbar_dragging {
            let bar_y = output.state.clamped_offset().y.clamp(0.0, new_max_y);
            self.scroll_offset_y = bar_y;
            self.scroll_velocity_y = 0.0;
        } else {
            let clamped = self.scroll_offset_y.clamp(0.0, new_max_y);
            if (clamped - self.scroll_offset_y).abs() > f32::EPSILON {
                self.scroll_offset_y = clamped;
                self.scroll_velocity_y = 0.0;
            }
        }

        if !card_secondary_clicked
            && !self.is_home_interaction_suppressed()
            && !self.show_settings_modal
            && !over_menu
            && let Some(pos) = secondary_click_pos_in_rect(&ctx, content_hit_rect)
        {
            self.context_menu = Some(ContextMenuState {
                pos,
                opened_this_frame: true,
                last_rect: None,
                kind: ContextMenuKind::EmptyBackground,
            });
        }
    }

    fn draw_media_card(&mut self, ui: &mut egui::Ui, entry: &FeedItem, card_w: f32) -> bool {
        let item = &entry.item;
        let thumb_h = (card_w * 9.0 / 16.0).round();
        let footer_h = 56.0;
        let card_h = thumb_h + 10.0 + footer_h;
        let (card_rect, _) =
            ui.allocate_exact_size(egui::vec2(card_w, card_h), egui::Sense::hover());

        let suppress_interactions =
            self.is_home_interaction_suppressed() || self.is_point_over_context_menu(ui.ctx());
        let card_id = ui.make_persistent_id(("media_card", &item.infohash));
        let card_resp = ui.interact(card_rect, card_id, egui::Sense::click());
        let hovered = card_resp.hovered() && !suppress_interactions;
        let hover_t = ui
            .ctx()
            .animate_bool_with_time(card_id.with("hover"), hovered, 0.16);
        if hovered {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }

        let thumb_rect =
            egui::Rect::from_min_size(card_rect.min, egui::vec2(card_w, thumb_h));
        let footer_rect = egui::Rect::from_min_size(
            egui::pos2(card_rect.left(), thumb_rect.bottom() + 10.0),
            egui::vec2(card_w, footer_h),
        );

        let text_left = footer_rect.left() + 42.0;
        let text_right = footer_rect.right().max(text_left + 20.0);

        let is_active = self
            .active_playback
            .as_ref()
            .is_some_and(|a| a.item.infohash == item.infohash);

        let p = ui.painter();

        // Expanded full-card ambient hover plate painted behind thumbnail and footer
        if hover_t > 0.005 {
            let ambient = self
                .thumbnails
                .get(&item.infohash)
                .map_or(DEFAULT_CARD_AMBIENT, |c| c.ambient_color);
            let alpha = (hover_t * 0.24 * 255.0).round().clamp(0.0, 255.0) as u8;
            if alpha > 0 {
                p.rect_filled(
                    card_rect.expand(8.0),
                    egui::CornerRadius::same(18),
                    egui::Color32::from_rgba_unmultiplied(
                        ambient.r(),
                        ambient.g(),
                        ambient.b(),
                        alpha,
                    ),
                );
            }
        }

        // 16:9 Thumbnail
        if let Some(cached) = self.thumbnails.get(&item.infohash) {
            let tex = &cached.texture;
            egui::Image::new((tex.id(), thumb_rect.size()))
                .uv(aspect_fill_uv(tex.size(), thumb_rect.size()))
                .corner_radius(14.0)
                .paint_at(ui, thumb_rect);
        } else {
            p.rect_filled(
                thumb_rect,
                egui::CornerRadius::same(14),
                egui::Color32::from_rgb(0x1E, 0x1E, 0x1E),
            );
            let emblem_col = egui::Color32::from_rgb(0x6E, 0x6E, 0x6E);
            theme::draw_play_icon(p, thumb_rect.center(), 24.0, emblem_col);
        }

        if is_active {
            p.rect_stroke(
                thumb_rect,
                egui::CornerRadius::same(14),
                egui::Stroke::new(1.5, SHARING_GREEN),
                egui::StrokeKind::Inside,
            );
        }

        // Bottom-right duration badge (omitted if duration is None or 0)
        let (clean_title, ext_badge) = display_title_and_ext(&item.title);
        if let Some(dur_secs) = item.duration_secs.filter(|&s| s > 0) {
            let dur_text = format_duration_badge(dur_secs);
            let badge_galley = p.layout_no_wrap(
                dur_text,
                egui::FontId::monospace(11.0),
                egui::Color32::WHITE,
            );
            let badge_size = badge_galley.size() + egui::vec2(10.0, 4.0);
            let badge_rect = egui::Rect::from_min_size(
                egui::pos2(
                    thumb_rect.right() - badge_size.x - 8.0,
                    thumb_rect.bottom() - badge_size.y - 8.0,
                ),
                badge_size,
            );
            p.rect_filled(
                badge_rect,
                egui::CornerRadius::same(6),
                egui::Color32::from_rgba_unmultiplied(0, 0, 0, 204),
            );
            p.galley(
                egui::pos2(badge_rect.left() + 5.0, badge_rect.top() + 2.0),
                badge_galley,
                egui::Color32::WHITE,
            );
        }

        // Card Footer: Left 32x32 peer avatar
        let avatar_center = egui::pos2(footer_rect.left() + 16.0, footer_rect.top() + 16.0);
        p.circle_filled(avatar_center, 16.0, egui::Color32::from_rgb(0x26, 0x26, 0x26));
        let initial = entry
            .peer_name
            .chars()
            .next()
            .unwrap_or('P')
            .to_ascii_uppercase()
            .to_string();
        p.text(
            avatar_center,
            egui::Align2::CENTER_CENTER,
            initial,
            egui::FontId::proportional(13.0),
            egui::Color32::WHITE,
        );

        // Card Footer: Middle title (max 2 lines) + metadata line
        let text_w = (text_right - text_left).max(20.0);
        let title_job = egui::text::LayoutJob {
            text: clean_title.to_owned(),
            sections: vec![egui::text::LayoutSection {
                leading_space: 0.0,
                byte_range: egui::text::ByteIndex(0)..egui::text::ByteIndex(clean_title.len()),
                format: egui::TextFormat {
                    font_id: egui::FontId::proportional(14.0),
                    color: egui::Color32::WHITE,
                    ..Default::default()
                },
            }],
            wrap: egui::text::TextWrapping {
                max_width: text_w,
                max_rows: 2,
                break_anywhere: false,
                overflow_character: Some('…'),
            },
            ..Default::default()
        };
        let title_galley = p.layout_job(title_job);
        let title_h = title_galley.size().y;
        p.galley(egui::pos2(text_left, footer_rect.top()), title_galley, egui::Color32::WHITE);

        let sub_text = format!(
            "{} • {} • {}",
            entry.peer_name,
            format_bytes(item.size_bytes),
            ext_badge
        );
        let sub_job = egui::text::LayoutJob {
            text: sub_text.clone(),
            sections: vec![egui::text::LayoutSection {
                leading_space: 0.0,
                byte_range: egui::text::ByteIndex(0)..egui::text::ByteIndex(sub_text.len()),
                format: egui::TextFormat {
                    font_id: egui::FontId::proportional(12.0),
                    color: egui::Color32::from_rgb(0x9E, 0x9E, 0x9E),
                    ..Default::default()
                },
            }],
            wrap: egui::text::TextWrapping {
                max_width: text_w,
                max_rows: 1,
                break_anywhere: false,
                overflow_character: Some('…'),
            },
            ..Default::default()
        };
        let sub_galley = p.layout_job(sub_job);
        p.galley(
            egui::pos2(text_left, footer_rect.top() + title_h + 4.0),
            sub_galley,
            egui::Color32::from_rgb(0x9E, 0x9E, 0x9E),
        );

        if !suppress_interactions && card_resp.clicked() {
            self.play_feed_entry(ui.ctx(), entry);
        }
        if !suppress_interactions
            && !self.show_settings_modal
            && card_resp.secondary_clicked()
        {
            let menu_pos = ui.ctx().input(|i| {
                i.pointer
                    .interact_pos()
                    .or_else(|| i.pointer.latest_pos())
                    .unwrap_or(card_rect.center())
            });
            self.context_menu = Some(ContextMenuState {
                pos: menu_pos,
                opened_this_frame: true,
                last_rect: None,
                kind: ContextMenuKind::VideoCard(entry.clone()),
            });
            return true;
        }
        false
    }

    fn draw_player_view(&mut self, ui: &mut egui::Ui) {
        let Some(active) = &self.active_playback else {
            return;
        };
        let active_title = active.item.title.clone();
        let active_size = format_bytes(active.item.size_bytes);
        let peer_name = match active.peer_node_id.as_ref() {
            Some(id) => self
                .peers
                .iter()
                .find(|p| &p.node_id == id)
                .map(|p| p.device_name.clone())
                .unwrap_or_else(|| "LAN Peer".to_owned()),
            None => "Local".to_owned(),
        };

        let (clean_title, ext) = display_title_and_ext(&active_title);
        let media_meta = format!("{peer_name} • {ext} • {active_size}");
        let queue_view: Vec<QueueViewEntry<'_>> = self
            .playback_queue
            .iter()
            .enumerate()
            .map(|(idx, entry)| {
                let entry_peer = match entry.peer_node_id.as_ref() {
                    Some(id) => self
                        .peers
                        .iter()
                        .find(|p| &p.node_id == id)
                        .map(|p| p.device_name.clone())
                        .unwrap_or_else(|| "LAN Peer".to_owned()),
                    None => "Local".to_owned(),
                };
                let (title, ext) = display_title_and_ext(&entry.item.title);
                QueueViewEntry {
                    title: title.to_owned(),
                    peer_and_size: format!(
                        "{entry_peer} • {}",
                        format_bytes(entry.item.size_bytes)
                    ),
                    format_badge: ext.to_owned(),
                    is_playing: self.queue_index == Some(idx),
                    thumbnail: self
                        .thumbnails
                        .get(&entry.item.infohash)
                        .map(|c| &c.texture),
                }
            })
            .collect();
        let ram_stats = self
            .active_stats
            .as_ref()
            .map(|s| (s.ram_cached_bytes, s.ram_capacity_bytes));
        let action = self.video_player.ui(
            ui,
            &mut self.is_fullscreen,
            PlayerViewContext {
                popup_mode: self.popup.active,
                title: Some(clean_title),
                media_meta: Some(&media_meta),
                queue: &queue_view,
                ram_stats,
            },
        );
        if action.close_popup || action.back_clicked {
            self.close_playback(ui.ctx());
        } else if action.toggle_popup {
            self.toggle_popup_mode(ui.ctx());
        } else if action.prev_clicked {
            if let Some(curr) = self.queue_index
                && curr > 0
            {
                self.play_queue_index(curr - 1);
            }
        } else if action.next_clicked {
            self.advance_next_queue_item();
        } else if let Some(qa) = action.queue_action {
            self.apply_queue_action(qa);
        }
    }

    fn is_home_interaction_suppressed(&self) -> bool {
        self.autoscroll.active || self.autoscroll.suppressed_release_button.is_some()
    }

    fn is_point_over_context_menu(&self, ctx: &egui::Context) -> bool {
        let Some(menu) = &self.context_menu else {
            return false;
        };
        let Some(rect) = menu.last_rect else {
            return false;
        };
        ctx.input(|i| {
            i.pointer
                .interact_pos()
                .or_else(|| i.pointer.latest_pos())
                .is_some_and(|p| rect.contains(p))
        })
    }

    fn handle_global_mouse_and_navigation(&mut self, ctx: &egui::Context) {
        if let Some(btn) = self.autoscroll.suppressed_release_button {
            let still_down = ctx.input(|i| i.pointer.button_down(btn));
            if !still_down {
                self.autoscroll.suppressed_release_button = None;
            }
        }

        // Logitech G102 Back button (PointerButton::Extra1)
        if ctx.input(|i| i.pointer.button_pressed(egui::PointerButton::Extra1)) {
            if self.autoscroll.active {
                self.autoscroll.active = false;
            } else if self.context_menu.is_some() {
                self.context_menu = None;
            } else if egui::Popup::is_any_open(ctx) {
                egui::Popup::close_all(ctx);
            } else if self.show_settings_modal {
                self.show_settings_modal = false;
            } else if self.active_playback.is_some() {
                self.close_playback(ctx);
            } else if self.sidebar_open {
                self.sidebar_open = false;
            }
        }

        // Logitech G102 Forward button (PointerButton::Extra2)
        if ctx.input(|i| i.pointer.button_pressed(egui::PointerButton::Extra2)) {
            if self.active_playback.is_some() {
                self.advance_next_queue_item();
            } else if !self.show_settings_modal && !self.is_fullscreen && !self.popup.active {
                self.autoscroll.active = false;
                self.context_menu = None;
                self.sidebar_open = !self.sidebar_open;
            }
        }

        if self.autoscroll.active {
            if self.active_playback.is_some() || self.show_settings_modal {
                self.autoscroll.active = false;
            } else {
                let (unfocused, esc_pressed, ptr_pos, middle_down, exit_button) =
                    ctx.input_mut(|i| {
                        let unfocused = i
                            .raw
                            .events
                            .iter()
                            .any(|ev| matches!(ev, egui::Event::WindowFocused(false)));
                        let esc = i.consume_key(egui::Modifiers::NONE, egui::Key::Escape);
                        let exit_btn = if i.pointer.button_pressed(egui::PointerButton::Primary) {
                            Some(egui::PointerButton::Primary)
                        } else if i.pointer.button_pressed(egui::PointerButton::Secondary) {
                            Some(egui::PointerButton::Secondary)
                        } else if !self.autoscroll.opened_this_frame
                            && i.pointer.button_pressed(egui::PointerButton::Middle)
                        {
                            Some(egui::PointerButton::Middle)
                        } else {
                            None
                        };
                        (
                            unfocused,
                            esc,
                            i.pointer.latest_pos(),
                            i.pointer.button_down(egui::PointerButton::Middle),
                            exit_btn,
                        )
                    });

                if unfocused || esc_pressed {
                    self.autoscroll.active = false;
                } else if let Some(btn) = exit_button {
                    self.autoscroll.active = false;
                    self.autoscroll.suppressed_release_button = Some(btn);
                } else if self.autoscroll.drag_outside_deadzone && !middle_down {
                    // Hold-and-drag MMB release exits automatically.
                    self.autoscroll.active = false;
                } else {
                    if let Some(pos) = ptr_pos {
                        let dy = pos.y - self.autoscroll.anchor.y;
                        if middle_down && dy.abs() > AUTOSCROLL_DEADZONE_PX {
                            self.autoscroll.drag_outside_deadzone = true;
                        }
                        let velocity = autoscroll_velocity(dy);
                        if velocity != 0.0 && self.scroll_max_y > 0.0 {
                            let dt = ctx.input(|i| i.unstable_dt).clamp(0.001, 0.05);
                            let next_y = (self.scroll_offset_y + velocity * dt)
                                .clamp(0.0, self.scroll_max_y);
                            self.scroll_offset_y = next_y;
                            self.scroll_velocity_y = 0.0;
                            ctx.request_repaint();
                        }
                    }
                    ctx.set_cursor_icon(egui::CursorIcon::ResizeVertical);
                    self.autoscroll.opened_this_frame = false;
                }
            }
        }
    }

    fn finish_frame_input_suppression(&mut self, ctx: &egui::Context) {
        if let Some(btn) = self.autoscroll.suppressed_release_button {
            let down = ctx.input(|i| i.pointer.button_down(btn));
            if !down {
                self.autoscroll.suppressed_release_button = None;
            }
        }
    }

    fn draw_autoscroll_anchor(&self, ctx: &egui::Context) {
        if !self.autoscroll.active {
            return;
        }
        let anchor = self.autoscroll.anchor;
        let size = egui::vec2(26.0, 26.0);
        let top_left = anchor - size * 0.5;
        egui::Area::new(egui::Id::from(ctx.viewport_id()).with("mmb_autoscroll_anchor"))
            .fixed_pos(top_left)
            .order(egui::Order::Foreground)
            .interactable(false)
            .show(ctx, |ui| {
                let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                let p = ui.painter();
                let c = rect.center();
                p.circle(
                    c,
                    13.0,
                    egui::Color32::from_rgba_unmultiplied(18, 18, 18, 224),
                    egui::Stroke::new(
                        1.0,
                        egui::Color32::from_rgba_unmultiplied(255, 255, 255, 72),
                    ),
                );
                p.circle_filled(
                    c,
                    2.0,
                    egui::Color32::from_rgba_unmultiplied(240, 240, 240, 235),
                );
                let arrow_col = egui::Color32::from_rgba_unmultiplied(220, 220, 220, 215);
                let arrow_stroke = egui::Stroke::new(1.5, arrow_col);
                p.line_segment(
                    [egui::pos2(c.x - 3.5, c.y - 5.5), egui::pos2(c.x, c.y - 8.5)],
                    arrow_stroke,
                );
                p.line_segment(
                    [egui::pos2(c.x, c.y - 8.5), egui::pos2(c.x + 3.5, c.y - 5.5)],
                    arrow_stroke,
                );
                p.line_segment(
                    [egui::pos2(c.x - 3.5, c.y + 5.5), egui::pos2(c.x, c.y + 8.5)],
                    arrow_stroke,
                );
                p.line_segment(
                    [egui::pos2(c.x, c.y + 8.5), egui::pos2(c.x + 3.5, c.y + 5.5)],
                    arrow_stroke,
                );
            });
    }

    fn draw_context_menu(&mut self, ctx: &egui::Context) {
        let Some(mut menu) = self.context_menu.take() else {
            return;
        };

        let row_count: f32 = match &menu.kind {
            ContextMenuKind::VideoCard(_) => 3.0,
            ContextMenuKind::OnStreamFile(_) => 1.0,
            ContextMenuKind::EmptyBackground => 4.0,
        };
        let menu_w = 176.0_f32;
        let est_h = row_count * 32.0 + (row_count - 1.0).max(0.0) * 2.0 + 12.0;
        let screen = ctx.content_rect();
        let clamped_pos = egui::pos2(
            menu.pos
                .x
                .min((screen.right() - menu_w - 8.0).max(screen.left() + 8.0))
                .max(screen.left() + 8.0),
            menu.pos
                .y
                .min((screen.bottom() - est_h - 8.0).max(screen.top() + 8.0))
                .max(screen.top() + 8.0),
        );

        let sharing_enabled = self.sharing_enabled;
        let mut chosen_action: Option<ContextMenuAction> = None;

        let area_resp =
            egui::Area::new(egui::Id::from(ctx.viewport_id()).with("home_context_menu"))
                .fixed_pos(clamped_pos)
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    egui::Frame::new()
                        .fill(egui::Color32::from_rgb(0x18, 0x18, 0x18))
                        .stroke(egui::Stroke::NONE)
                        .corner_radius(egui::CornerRadius::same(10))
                        .inner_margin(egui::Margin::same(6))
                        .shadow(egui::Shadow {
                            offset: [0, 6],
                            blur: 18,
                            spread: 0,
                            color: egui::Color32::from_rgba_unmultiplied(0, 0, 0, 145),
                        })
                        .show(ui, |ui| {
                            ui.set_min_width(menu_w - 12.0);
                            ui.set_max_width(menu_w - 12.0);
                            ui.spacing_mut().item_spacing.y = 2.0;
                            match &menu.kind {
                                ContextMenuKind::VideoCard(entry) => {
                                    if draw_context_menu_row(ui, "Play", None).clicked() {
                                        chosen_action =
                                            Some(ContextMenuAction::Play(entry.clone()));
                                    }
                                    if draw_context_menu_row(ui, "Add to Queue", None).clicked() {
                                        chosen_action =
                                            Some(ContextMenuAction::AddToQueue(entry.clone()));
                                    }
                                    if draw_context_menu_row(ui, "Refresh", None).clicked() {
                                        chosen_action = Some(ContextMenuAction::Refresh);
                                    }
                                }
                                ContextMenuKind::OnStreamFile(infohash) => {
                                    if draw_context_menu_row(ui, "Unshare", None).clicked() {
                                        chosen_action =
                                            Some(ContextMenuAction::Unshare(infohash.clone()));
                                    }
                                }
                                ContextMenuKind::EmptyBackground => {
                                    if draw_context_menu_row(ui, "Add Files", None).clicked() {
                                        chosen_action = Some(ContextMenuAction::AddFiles);
                                    }
                                    if draw_context_menu_row(ui, "Refresh", None).clicked() {
                                        chosen_action = Some(ContextMenuAction::Refresh);
                                    }
                                    let dot_color = if sharing_enabled {
                                        ONLINE_GREEN
                                    } else {
                                        TEXT_MUTED
                                    };
                                    if draw_context_menu_row(
                                        ui,
                                        "Toggle Sharing",
                                        Some(dot_color),
                                    )
                                    .clicked()
                                    {
                                        chosen_action = Some(ContextMenuAction::ToggleSharing);
                                    }
                                    if draw_context_menu_row(ui, "Settings", None).clicked() {
                                        chosen_action = Some(ContextMenuAction::OpenSettings);
                                    }
                                }
                            }
                        });
                });

        let menu_rect = area_resp.response.rect;
        if let Some(act) = chosen_action {
            match act {
                ContextMenuAction::Play(entry) => self.play_feed_entry(ctx, &entry),
                ContextMenuAction::AddToQueue(entry) => self.enqueue_feed_item(&entry),
                ContextMenuAction::Unshare(infohash) => {
                    let _ = self.cmd_tx.send(UiCommand::Unshare(infohash));
                    self.show_toast("Removed from LAN catalog");
                }
                ContextMenuAction::AddFiles => self.pick_and_share_files(),
                ContextMenuAction::Refresh => self.trigger_sync(),
                ContextMenuAction::ToggleSharing => self.toggle_sharing(),
                ContextMenuAction::OpenSettings => self.open_settings_modal(),
            }
            return;
        }

        let clicked_outside = !menu.opened_this_frame
            && ctx.input(|i| {
                let any_press = i.pointer.button_pressed(egui::PointerButton::Primary)
                    || i.pointer.button_pressed(egui::PointerButton::Secondary)
                    || i.pointer.button_pressed(egui::PointerButton::Middle);
                any_press
                    && i.pointer
                        .interact_pos()
                        .or_else(|| i.pointer.latest_pos())
                        .is_none_or(|p| !menu_rect.contains(p))
            });
        if !clicked_outside {
            menu.opened_this_frame = false;
            menu.last_rect = Some(menu_rect);
            self.context_menu = Some(menu);
        }
    }

    fn draw_toast(&mut self, ctx: &egui::Context) {
        let Some((msg, until)) = &self.toast else {
            return;
        };
        let now = Instant::now();
        if now >= *until {
            self.toast = None;
            return;
        }
        let remaining = until.saturating_duration_since(now).as_secs_f32();
        let alpha = (remaining / 0.4).clamp(0.0, 1.0);
        egui::Area::new(egui::Id::from(ctx.viewport_id()).with("action_toast"))
            .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-18.0, -18.0))
            .order(egui::Order::Foreground)
            .interactable(false)
            .show(ctx, |ui| {
                ui.multiply_opacity(alpha);
                egui::Frame::new()
                    .fill(egui::Color32::from_rgba_unmultiplied(
                        0x18,
                        0x18,
                        0x18,
                        (238.0 * alpha) as u8,
                    ))
                    .stroke(egui::Stroke::new(
                        1.0,
                        egui::Color32::from_rgba_unmultiplied(
                            BORDER_CARD_HOVER.r(),
                            BORDER_CARD_HOVER.g(),
                            BORDER_CARD_HOVER.b(),
                            (220.0 * alpha) as u8,
                        ),
                    ))
                    .corner_radius(egui::CornerRadius::same(8))
                    .inner_margin(egui::Margin::symmetric(14, 9))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.painter().circle_filled(
                                ui.cursor().min + egui::vec2(4.0, 8.0),
                                3.5,
                                ONLINE_GREEN,
                            );
                            ui.add_space(10.0);
                            ui.label(
                                egui::RichText::new(msg)
                                    .size(12.5)
                                    .color(TEXT_PRIMARY),
                            );
                        });
                    });
            });
        ctx.request_repaint_after(Duration::from_millis(16));
    }

    fn schedule_active_animations(&mut self, ctx: &egui::Context) {
        if self.active_playback.is_none()
            && (self.scroll_velocity_y.abs() >= WHEEL_STOP_VELOCITY_THRESHOLD
                || self.autoscroll.active)
        {
            ctx.request_repaint();
            return;
        }
        if self.is_syncing() {
            ctx.request_repaint_after(Duration::from_millis(16));
            return;
        }
        if self.sync_anim_until.is_some() {
            self.sync_anim_until = None;
        }
        if self.is_fullscreen {
            return;
        }
        let skeleton_visible = self.active_playback.is_none() && self.filtered_feed().is_empty();
        if skeleton_visible {
            ctx.request_repaint_after(Duration::from_millis(16));
        } else if self.active_playback.is_some() {
            ctx.request_repaint_after(Duration::from_millis(45));
        }
    }
}

fn autoscroll_velocity(dy: f32) -> f32 {
    let abs_dy = dy.abs();
    if abs_dy <= AUTOSCROLL_DEADZONE_PX {
        return 0.0;
    }
    let excess = abs_dy - AUTOSCROLL_DEADZONE_PX;
    let speed = (excess * 5.0 + 0.045 * excess * excess).min(3600.0);
    dy.signum() * speed
}

fn apply_wheel_impulse(
    current_velocity_y: f32,
    last_wheel_time: Option<f64>,
    notches: f32,
    now_secs: f64,
) -> (f32, Option<f64>) {
    if notches == 0.0 {
        return (current_velocity_y, last_wheel_time);
    }
    let reversed =
        current_velocity_y != 0.0 && notches.signum() != current_velocity_y.signum();
    let base_vel = if reversed { 0.0 } else { current_velocity_y };
    let mult = if !reversed
        && let Some(prev_time) = last_wheel_time
        && now_secs >= prev_time
        && (now_secs - prev_time) <= WHEEL_FLICK_WINDOW_SECS
    {
        let tightness =
            (1.0 - ((now_secs - prev_time) as f32 / WHEEL_FLICK_WINDOW_SECS as f32))
                .clamp(0.0, 1.0);
        1.0 + tightness * (WHEEL_FLICK_MAX_MULT - 1.0)
    } else {
        1.0
    };
    let next_vel = (base_vel + notches * WHEEL_BASE_VELOCITY_PX_PER_SEC * mult)
        .clamp(-WHEEL_MAX_VELOCITY_PX_PER_SEC, WHEEL_MAX_VELOCITY_PX_PER_SEC);
    (next_vel, Some(now_secs))
}

fn step_momentum_scroll(offset_y: f32, velocity_y: f32, max_y: f32, dt: f32) -> (f32, f32) {
    let dt = dt.clamp(0.001, 0.05);
    let max_y = max_y.max(0.0);
    let mut next_offset = offset_y + velocity_y * dt;
    let mut next_vel = velocity_y * (-WHEEL_COAST_FRICTION * dt).exp();

    if next_offset <= 0.0 {
        next_offset = 0.0;
        next_vel = 0.0;
    } else if next_offset >= max_y {
        next_offset = max_y;
        next_vel = 0.0;
    }

    if next_vel.abs() < WHEEL_STOP_VELOCITY_THRESHOLD {
        next_vel = 0.0;
    }

    (next_offset, next_vel)
}

fn extract_vertical_wheel_notches(events: &[egui::Event], viewport_h: f32) -> f32 {
    let mut notches = 0.0_f32;
    for ev in events {
        if let egui::Event::MouseWheel {
            unit,
            delta,
            modifiers,
            ..
        } = ev
        {
            if modifiers.ctrl || modifiers.command || modifiers.shift {
                continue;
            }
            match unit {
                egui::MouseWheelUnit::Line => {
                    // Normalize Windows 3-line-per-notch ticks (`±3.0`) to 1.0 notch while
                    // preserving single-line (`±1.0`) and multi-notch batches proportionally.
                    let norm = if delta.y.abs() >= 2.5 {
                        delta.y / 3.0
                    } else {
                        delta.y
                    };
                    notches += norm;
                }
                egui::MouseWheelUnit::Point => {
                    notches += delta.y / 120.0;
                }
                egui::MouseWheelUnit::Page => {
                    notches += delta.y * (viewport_h.max(100.0) / 200.0);
                }
            }
        }
    }
    notches
}

fn secondary_click_pos_in_rect(ctx: &egui::Context, rect: egui::Rect) -> Option<egui::Pos2> {
    ctx.input(|i| {
        if !i.pointer.button_clicked(egui::PointerButton::Secondary) {
            return None;
        }
        i.pointer
            .interact_pos()
            .or_else(|| i.pointer.latest_pos())
            .filter(|pos| rect.contains(*pos))
    })
}

fn draw_context_menu_row(
    ui: &mut egui::Ui,
    label: &str,
    status_dot: Option<egui::Color32>,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), 32.0),
        egui::Sense::click(),
    );
    let hover_t = ui
        .ctx()
        .animate_bool_with_time(resp.id.with("hover"), resp.hovered(), 0.12);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if hover_t > 0.01 {
        let fill = theme::lerp_color(egui::Color32::TRANSPARENT, BG_HOVER, hover_t);
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(7), fill);
    }
    let text_col = theme::lerp_color(
        egui::Color32::from_rgb(0xDC, 0xDC, 0xDC),
        TEXT_PRIMARY,
        hover_t,
    );
    ui.painter().text(
        egui::pos2(rect.left() + 10.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(13.0),
        text_col,
    );
    if let Some(dot) = status_dot {
        ui.painter()
            .circle_filled(egui::pos2(rect.right() - 12.0, rect.center().y), 3.5, dot);
    }
    resp
}

const HOME_GRID_H_GAP: f32 = 16.0;
const HOME_GRID_V_GAP: f32 = 24.0;
const HOME_LEFT_MARGIN: f32 = 24.0;
const HOME_SCROLL_BAR_WIDTH: f32 = 8.0;
const HOME_SCROLL_INNER_MARGIN: f32 = 8.0;
const HOME_SCROLL_OUTER_MARGIN: f32 = 4.0;
const HOME_SCROLL_GUTTER: f32 =
    HOME_SCROLL_INNER_MARGIN + HOME_SCROLL_BAR_WIDTH + HOME_SCROLL_OUTER_MARGIN;
const HOME_EXTRA_RIGHT_PAD: f32 = HOME_LEFT_MARGIN - HOME_SCROLL_GUTTER;

fn apply_home_scroll_style(ui: &mut egui::Ui) {
    let style = ui.style_mut();
    style.spacing.scroll = egui::style::ScrollStyle {
        floating: false,
        bar_width: HOME_SCROLL_BAR_WIDTH,
        bar_inner_margin: HOME_SCROLL_INNER_MARGIN,
        bar_outer_margin: HOME_SCROLL_OUTER_MARGIN,
        handle_min_length: 24.0,
        ..egui::style::ScrollStyle::solid()
    };
    let visuals = &mut style.visuals;
    visuals.extreme_bg_color = egui::Color32::TRANSPARENT;

    visuals.widgets.inactive.bg_fill = egui::Color32::from_rgb(0x3A, 0x3A, 0x3A);
    visuals.widgets.inactive.weak_bg_fill = egui::Color32::from_rgb(0x3A, 0x3A, 0x3A);
    visuals.widgets.inactive.bg_stroke = egui::Stroke::NONE;
    visuals.widgets.inactive.corner_radius = egui::CornerRadius::same(4);

    visuals.widgets.hovered.bg_fill = egui::Color32::from_rgb(0x55, 0x55, 0x55);
    visuals.widgets.hovered.weak_bg_fill = egui::Color32::from_rgb(0x55, 0x55, 0x55);
    visuals.widgets.hovered.bg_stroke = egui::Stroke::NONE;
    visuals.widgets.hovered.corner_radius = egui::CornerRadius::same(4);

    visuals.widgets.active.bg_fill = egui::Color32::from_rgb(0x70, 0x70, 0x70);
    visuals.widgets.active.weak_bg_fill = egui::Color32::from_rgb(0x70, 0x70, 0x70);
    visuals.widgets.active.bg_stroke = egui::Stroke::NONE;
    visuals.widgets.active.corner_radius = egui::CornerRadius::same(4);
}

fn show_home_scroll_area<R>(
    ui: &mut egui::Ui,
    vertical_offset: f32,
    add_contents: impl FnOnce(&mut egui::Ui, f32) -> R,
) -> (egui::scroll_area::ScrollAreaOutput<()>, R) {
    let outer_avail_w = ui.available_width();
    let grid_avail_w =
        (outer_avail_w - HOME_LEFT_MARGIN - HOME_SCROLL_GUTTER - HOME_EXTRA_RIGHT_PAD).max(180.0);
    let mut inner_result = None;
    let output = ui
        .scope(|ui| {
            apply_home_scroll_style(ui);
            egui::ScrollArea::vertical()
                .id_salt("media_row_list_scroll")
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                .scroll_source(egui::scroll_area::ScrollSource {
                    mouse_wheel: false,
                    drag: egui::scroll_area::DragScroll::Never,
                    scroll_bar: true,
                })
                .vertical_scroll_offset(vertical_offset)
                .show(ui, |ui| {
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        ui.add_space(HOME_LEFT_MARGIN);
                        ui.vertical(|ui| {
                            inner_result = Some(add_contents(ui, grid_avail_w));
                        });
                    });
                })
        })
        .inner;
    let inner = inner_result.expect("scroll area closure executes synchronously");
    (output, inner)
}

fn footer_icon_slot(ui: &mut egui::Ui) -> (egui::Response, egui::Pos2, f32) {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(36.0, 36.0), egui::Sense::click());
    let hover_t = ui
        .ctx()
        .animate_bool_with_time(resp.id.with("hover"), resp.hovered(), 0.14);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if hover_t > 0.01 {
        ui.painter().circle_filled(
            rect.center(),
            18.0,
            theme::lerp_color(
                egui::Color32::TRANSPARENT,
                egui::Color32::from_rgba_unmultiplied(255, 255, 255, 20),
                hover_t,
            ),
        );
    }
    (resp, rect.center(), hover_t)
}

fn draw_footer_add_icon(painter: &egui::Painter, center: egui::Pos2, color: egui::Color32) {
    let stroke = egui::Stroke::new(2.0, color);
    let r = 8.5_f32;
    painter.line_segment(
        [
            egui::pos2(center.x - r, center.y),
            egui::pos2(center.x + r, center.y),
        ],
        stroke,
    );
    painter.line_segment(
        [
            egui::pos2(center.x, center.y - r),
            egui::pos2(center.x, center.y + r),
        ],
        stroke,
    );
}

fn draw_broadcast_signal_icon(painter: &egui::Painter, center: egui::Pos2, color: egui::Color32) {
    // Solid center circle (~4.8px diameter)
    painter.circle_filled(center, 2.4, color);

    // 3 symmetric curved arcs on the left and 3 on the right (~20x20px optical size)
    let stroke = egui::Stroke::new(1.9, color);
    let half_span = 48.0_f32.to_radians();
    const STEPS: usize = 12;
    for radius in [5.0_f32, 7.6, 10.2] {
        for base_angle in [0.0_f32, std::f32::consts::PI] {
            let mut pts = Vec::with_capacity(STEPS + 1);
            for step in 0..=STEPS {
                let t = step as f32 / STEPS as f32;
                let angle = base_angle - half_span + (2.0 * half_span) * t;
                pts.push(egui::pos2(
                    center.x + radius * angle.cos(),
                    center.y + radius * angle.sin(),
                ));
            }
            painter.add(egui::Shape::line(pts, stroke));
        }
    }
}

fn draw_footer_refresh_icon(
    painter: &egui::Painter,
    center: egui::Pos2,
    angle_rad: f32,
    color: egui::Color32,
) {
    let stroke = egui::Stroke::new(1.9, color);
    let r = 8.4;
    for arc_idx in 0..2 {
        let base = angle_rad + (arc_idx as f32) * std::f32::consts::PI;
        let pts: Vec<egui::Pos2> = (0..=10)
            .map(|i| {
                let t = base + (i as f32 / 10.0) * (std::f32::consts::PI * 0.72);
                egui::pos2(center.x + r * t.cos(), center.y + r * t.sin())
            })
            .collect();
        painter.add(egui::Shape::line(pts.clone(), stroke));
        if let Some(&end) = pts.last() {
            let end_angle = base + std::f32::consts::PI * 0.72;
            let tangent = egui::vec2(-end_angle.sin(), end_angle.cos());
            let normal = egui::vec2(end_angle.cos(), end_angle.sin());
            painter.line_segment([end, end - tangent * 3.6 + normal * 2.1], stroke);
            painter.line_segment([end, end - tangent * 2.8 - normal * 2.7], stroke);
        }
    }
}

fn draw_footer_settings_icon(painter: &egui::Painter, center: egui::Pos2, color: egui::Color32) {
    let stroke = egui::Stroke::new(1.95, color);
    // Smooth 6-lobe outlined gear (lobes at 12 o'clock and 6 o'clock, smooth concave valleys)
    const STEPS: usize = 96;
    let r_valley = 6.9_f32;
    let r_tip = 9.7_f32;
    let r_mid = 0.5 * (r_valley + r_tip);
    let r_amp = 0.5 * (r_tip - r_valley);
    let tanh_norm = 1.6_f32.tanh();

    let mut pts = Vec::with_capacity(STEPS);
    for i in 0..STEPS {
        let theta = (i as f32 / STEPS as f32) * std::f32::consts::TAU;
        let lobe_wave = (1.6 * (6.0 * (theta + std::f32::consts::FRAC_PI_2)).cos()).tanh() / tanh_norm;
        let r = r_mid + r_amp * lobe_wave;
        pts.push(egui::pos2(center.x + r * theta.cos(), center.y + r * theta.sin()));
    }
    painter.add(egui::Shape::closed_line(pts, stroke));
    painter.circle_stroke(center, 3.8, stroke);
}

fn draw_settings_nav_icon(
    painter: &egui::Painter,
    tab: SettingsTab,
    center: egui::Pos2,
    color: egui::Color32,
) {
    let stroke = egui::Stroke::new(1.5, color);
    match tab {
        SettingsTab::General => {
            // Two minimalist horizontal sliders
            let y1 = center.y - 3.0;
            let y2 = center.y + 3.0;
            painter.line_segment(
                [egui::pos2(center.x - 6.0, y1), egui::pos2(center.x + 6.0, y1)],
                stroke,
            );
            painter.line_segment(
                [egui::pos2(center.x - 6.0, y2), egui::pos2(center.x + 6.0, y2)],
                stroke,
            );
            painter.circle_filled(egui::pos2(center.x - 2.0, y1), 2.1, color);
            painter.circle_filled(egui::pos2(center.x + 2.0, y2), 2.1, color);
        }
        SettingsTab::Library => {
            // Minimalist folder outline
            let pts = vec![
                egui::pos2(center.x - 6.0, center.y - 4.5),
                egui::pos2(center.x - 1.5, center.y - 4.5),
                egui::pos2(center.x + 0.5, center.y - 2.5),
                egui::pos2(center.x + 6.0, center.y - 2.5),
                egui::pos2(center.x + 6.0, center.y + 4.5),
                egui::pos2(center.x - 6.0, center.y + 4.5),
            ];
            painter.add(egui::Shape::closed_line(pts, stroke));
        }
        SettingsTab::Logs => {
            // Minimalist terminal chevron + line
            painter.line_segment(
                [
                    egui::pos2(center.x - 5.5, center.y - 3.5),
                    egui::pos2(center.x - 1.5, center.y),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    egui::pos2(center.x - 1.5, center.y),
                    egui::pos2(center.x - 5.5, center.y + 3.5),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    egui::pos2(center.x + 0.5, center.y + 3.5),
                    egui::pos2(center.x + 5.5, center.y + 3.5),
                ],
                stroke,
            );
        }
    }
}

fn draw_pencil_icon(painter: &egui::Painter, center: egui::Pos2, color: egui::Color32) {
    let stroke = egui::Stroke::new(1.5, color);
    // Diagonal pencil body + tip
    let tip = egui::pos2(center.x - 5.0, center.y + 5.0);
    let top_r = egui::pos2(center.x + 3.5, center.y - 5.5);
    let bot_r = egui::pos2(center.x + 5.5, center.y - 3.5);
    let mid_t = egui::pos2(center.x - 3.2, center.y + 1.8);
    let mid_b = egui::pos2(center.x - 1.8, center.y + 3.2);
    painter.add(egui::Shape::closed_line(
        vec![tip, mid_t, top_r, bot_r, mid_b],
        stroke,
    ));
}

fn draw_check_icon(painter: &egui::Painter, center: egui::Pos2, color: egui::Color32) {
    let stroke = egui::Stroke::new(1.8, color);
    painter.line_segment(
        [
            egui::pos2(center.x - 4.5, center.y + 0.5),
            egui::pos2(center.x - 1.2, center.y + 3.8),
        ],
        stroke,
    );
    painter.line_segment(
        [
            egui::pos2(center.x - 1.2, center.y + 3.8),
            egui::pos2(center.x + 5.0, center.y - 3.5),
        ],
        stroke,
    );
}

fn event_matches_search(entry: &LogEvent, q: &str) -> bool {
    if q.is_empty() {
        return true;
    }
    entry.message.to_ascii_lowercase().contains(q)
        || entry.node_name.to_ascii_lowercase().contains(q)
        || entry.node_id.to_ascii_lowercase().contains(q)
        || entry.platform.as_str().contains(q)
        || entry.subsystem.as_str().contains(q)
        || entry
            .details
            .iter()
            .any(|(k, v)| k.to_ascii_lowercase().contains(q) || v.to_ascii_lowercase().contains(q))
}

fn draw_structured_log_row(
    ui: &mut egui::Ui,
    entry: &LogEvent,
    row_w: f32,
    expanded_ids: &mut HashSet<u64>,
) {
    let expanded = expanded_ids.contains(&entry.id);
    let expand_t = ui.ctx().animate_bool_with_time(
        ui.make_persistent_id(("log_row_exp", entry.id)),
        expanded,
        0.14,
    );

    let (row_rect, row_resp) =
        ui.allocate_exact_size(egui::vec2(row_w.max(120.0), 22.0), egui::Sense::click());
    if row_resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if row_resp.clicked() {
        if expanded {
            expanded_ids.remove(&entry.id);
        } else {
            expanded_ids.insert(entry.id);
        }
    }

    if ui.is_rect_visible(row_rect) {
        if expanded || row_resp.hovered() {
            ui.painter().rect_filled(
                row_rect,
                egui::CornerRadius::same(5),
                if expanded {
                    egui::Color32::from_rgb(0x16, 0x16, 0x16)
                } else {
                    egui::Color32::from_rgb(0x13, 0x13, 0x13)
                },
            );
        }

        let (level_label, level_color) = match entry.level {
            LogLevel::Error => ("ERROR", egui::Color32::from_rgb(0xEF, 0x53, 0x50)),
            LogLevel::Warn => ("WARN ", egui::Color32::from_rgb(0xFF, 0xA7, 0x26)),
            LogLevel::Info => ("INFO ", egui::Color32::from_rgb(0x66, 0xBB, 0x6A)),
            LogLevel::Debug => ("DEBUG", egui::Color32::from_rgb(0x9E, 0x9E, 0x9E)),
            LogLevel::Trace => ("TRACE", egui::Color32::from_rgb(0x6E, 0x6E, 0x6E)),
        };

        let sub_color = match entry.subsystem {
            LogSubsystem::Http | LogSubsystem::Net | LogSubsystem::Stream => {
                egui::Color32::from_rgb(0x64, 0xB5, 0xF6)
            }
            LogSubsystem::Peer => egui::Color32::from_rgb(0x81, 0xC7, 0x84),
            LogSubsystem::Buffer => egui::Color32::from_rgb(0xBA, 0x68, 0xC8),
            LogSubsystem::Player => egui::Color32::from_rgb(0xFF, 0xB7, 0x4D),
            LogSubsystem::Library | LogSubsystem::System => {
                egui::Color32::from_rgb(0xA8, 0xA8, 0xA8)
            }
        };

        let node_color = match entry.platform {
            LogPlatform::Pc => egui::Color32::from_rgb(0x8F, 0xDC, 0x9A),
            LogPlatform::Android => egui::Color32::from_rgb(0x7C, 0xD4, 0xFF),
            LogPlatform::Tv => egui::Color32::from_rgb(0xFF, 0xCC, 0x80),
        };

        let chevron_center = egui::pos2(row_rect.left() + 8.0, row_rect.center().y);
        if entry.details.is_empty() {
            ui.painter().circle_filled(
                chevron_center,
                1.5,
                egui::Color32::from_rgb(0x4A, 0x4A, 0x4A),
            );
        } else {
            theme::draw_chevron_icon(
                ui.painter(),
                chevron_center,
                expand_t,
                egui::Color32::from_rgb(0x88, 0x88, 0x88),
            );
        }

        let mono = egui::FontId::monospace(11.2);
        let mut job = egui::text::LayoutJob::default();
        let ts_ms = if entry.hq_received_ms > 0 {
            entry.hq_received_ms
        } else {
            entry.timestamp_ms
        };
        let ts_hms = format_timestamp_hms(ts_ms);
        job.append(
            &format!("{ts_hms} "),
            0.0,
            egui::TextFormat {
                font_id: mono.clone(),
                color: egui::Color32::from_rgb(0x70, 0x70, 0x70),
                ..Default::default()
            },
        );
        job.append(
            &format!("{level_label} "),
            0.0,
            egui::TextFormat {
                font_id: mono.clone(),
                color: level_color,
                ..Default::default()
            },
        );
        let node_tag = if entry.node_name.is_empty() {
            entry.platform.as_str().to_owned()
        } else {
            entry.node_name.clone()
        };
        job.append(
            &format!("[{node_tag}] "),
            0.0,
            egui::TextFormat {
                font_id: mono.clone(),
                color: node_color,
                ..Default::default()
            },
        );
        job.append(
            &format!("[{}] ", entry.subsystem.tag()),
            0.0,
            egui::TextFormat {
                font_id: mono.clone(),
                color: sub_color,
                ..Default::default()
            },
        );
        job.append(
            &entry.message,
            0.0,
            egui::TextFormat {
                font_id: mono.clone(),
                color: egui::Color32::from_rgb(0xE8, 0xE8, 0xE8),
                ..Default::default()
            },
        );
        if !expanded && !entry.details.is_empty() {
            let mut summary_parts = Vec::new();
            for key in [
                "client_ip",
                "peer_ip",
                "range",
                "status",
                "latency_ms",
                "seek_ms",
                "buffer_pct",
                "throughput_mb_s",
            ] {
                if let Some(val) = entry.details.get(key) {
                    summary_parts.push(format!("{key}={val}"));
                }
            }
            if !summary_parts.is_empty() {
                job.append(
                    &format!("  ({})", summary_parts.join(", ")),
                    0.0,
                    egui::TextFormat {
                        font_id: mono,
                        color: egui::Color32::from_rgb(0x88, 0x88, 0x88),
                        ..Default::default()
                    },
                );
            }
        }
        job.wrap.max_width = (row_rect.width() - 22.0).max(60.0);
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        let galley = ui.painter().layout_job(job);
        ui.painter().galley(
            egui::pos2(row_rect.left() + 18.0, row_rect.center().y - galley.size().y * 0.5),
            galley,
            egui::Color32::WHITE,
        );
    }

    if expand_t > 0.02 {
        ui.horizontal(|ui| {
            ui.add_space(18.0);
            egui::Frame::new()
                .fill(egui::Color32::from_rgb(0x13, 0x13, 0x13))
                .stroke(egui::Stroke::new(
                    1.0,
                    egui::Color32::from_rgb(0x28, 0x28, 0x28),
                ))
                .corner_radius(egui::CornerRadius::same(6))
                .inner_margin(egui::Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.set_max_width((row_w - 30.0).max(120.0));
                    ui.multiply_opacity(expand_t);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(&entry.message)
                                .font(egui::FontId::monospace(11.2))
                                .color(egui::Color32::from_rgb(0xEE, 0xEE, 0xEE)),
                        )
                        .selectable(true)
                        .wrap(),
                    );
                    if !entry.details.is_empty() {
                        ui.add_space(4.0);
                        egui::Grid::new(("log_details_grid", entry.id))
                            .num_columns(2)
                            .spacing([12.0, 2.0])
                            .show(ui, |ui| {
                                for (k, v) in &entry.details {
                                    ui.label(
                                        egui::RichText::new(k)
                                            .font(egui::FontId::monospace(10.8))
                                            .color(egui::Color32::from_rgb(0x84, 0xB8, 0xDF)),
                                    );
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(v)
                                                .font(egui::FontId::monospace(10.8))
                                                .color(egui::Color32::from_rgb(0xE0, 0xE0, 0xE0)),
                                        )
                                        .selectable(true)
                                        .wrap(),
                                    );
                                    ui.end_row();
                                }
                            });
                    }
                });
        });
        ui.add_space(2.0);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_modal_pill_button(
    ui: &mut egui::Ui,
    label: &str,
    font_size: f32,
    strong: bool,
    text_color: egui::Color32,
    bg_rest: egui::Color32,
    bg_hover: egui::Color32,
    height: f32,
    pad_x: f32,
    enabled: bool,
) -> egui::Response {
    let mut rich = egui::RichText::new(label).size(font_size).color(text_color);
    if strong {
        rich = rich.strong();
    }
    let galley = ui.painter().layout_no_wrap(
        rich.text().to_owned(),
        egui::FontId::proportional(font_size),
        text_color,
    );
    let width = (galley.size().x + pad_x * 2.0).max(height);
    let (rect, resp) = ui.allocate_exact_size(
        egui::vec2(width, height),
        if enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    if enabled && resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let hover_t = ui.ctx().animate_bool_with_time(
        resp.id.with("pill_hover"),
        enabled && resp.hovered(),
        0.12,
    );
    let down_t = ui.ctx().animate_bool_with_time(
        resp.id.with("pill_down"),
        enabled && resp.is_pointer_button_down_on(),
        0.08,
    );
    let draw_rect = rect.shrink(down_t * 1.1);
    let mut fill = theme::lerp_color(bg_rest, bg_hover, hover_t);
    if !enabled {
        fill = egui::Color32::from_rgba_unmultiplied(fill.r(), fill.g(), fill.b(), 120);
    }
    ui.painter()
        .rect_filled(draw_rect, egui::CornerRadius::same(10), fill);
    let mut fg = text_color;
    if !enabled {
        fg = egui::Color32::from_rgba_unmultiplied(fg.r(), fg.g(), fg.b(), 130);
    }
    let mut text_rich = egui::RichText::new(label).size(font_size).color(fg);
    if strong {
        text_rich = text_rich.strong();
    }
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(draw_rect)
            .layout(egui::Layout::centered_and_justified(
                egui::Direction::LeftToRight,
            )),
        |ui| {
            ui.add(egui::Label::new(text_rich).selectable(false));
        },
    );
    resp
}

struct LibraryButtonStyle {
    font_size: f32,
    strong: bool,
    text_color: egui::Color32,
    bg_rest: egui::Color32,
    bg_hover: egui::Color32,
    border_rest: egui::Color32,
    border_hover: egui::Color32,
    height: f32,
    pad_x: f32,
    corner_radius: u8,
    enabled: bool,
}

fn draw_library_button(
    ui: &mut egui::Ui,
    label: &str,
    style: LibraryButtonStyle,
) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(
        label.to_owned(),
        egui::FontId::proportional(style.font_size),
        style.text_color,
    );
    let width = (galley.size().x + style.pad_x * 2.0).max(style.height);
    let (rect, resp) = ui.allocate_exact_size(
        egui::vec2(width, style.height),
        if style.enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    if style.enabled && resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let hover_t = ui.ctx().animate_bool_with_time(
        resp.id.with("lib_btn_hover"),
        style.enabled && resp.hovered(),
        0.12,
    );
    let down_t = ui.ctx().animate_bool_with_time(
        resp.id.with("lib_btn_down"),
        style.enabled && resp.is_pointer_button_down_on(),
        0.08,
    );
    let draw_rect = rect.shrink(down_t * 1.1);
    let mut fill = theme::lerp_color(style.bg_rest, style.bg_hover, hover_t);
    let mut border = theme::lerp_color(style.border_rest, style.border_hover, hover_t);
    let mut fg = style.text_color;
    if !style.enabled {
        fill = egui::Color32::from_rgba_unmultiplied(fill.r(), fill.g(), fill.b(), 120);
        border = egui::Color32::from_rgba_unmultiplied(border.r(), border.g(), border.b(), 120);
        fg = egui::Color32::from_rgba_unmultiplied(fg.r(), fg.g(), fg.b(), 130);
    }
    let radius = egui::CornerRadius::same(style.corner_radius);
    ui.painter().rect_filled(draw_rect, radius, fill);
    ui.painter().rect_stroke(
        draw_rect,
        radius,
        egui::Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );
    let mut text_rich = egui::RichText::new(label).size(style.font_size).color(fg);
    if style.strong {
        text_rich = text_rich.strong();
    }
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(draw_rect)
            .layout(egui::Layout::centered_and_justified(
                egui::Direction::LeftToRight,
            )),
        |ui| {
            ui.add(egui::Label::new(text_rich).selectable(false));
        },
    );
    resp
}

fn draw_logs_dropdown(
    ui: &mut egui::Ui,
    id_salt: &str,
    label: &str,
    active_filter: bool,
    min_width: f32,
    align_right: bool,
    add_contents: impl FnOnce(&mut egui::Ui) -> bool,
) {
    let galley = ui.painter().layout_no_wrap(
        label.to_owned(),
        egui::FontId::proportional(12.0),
        egui::Color32::WHITE,
    );
    let width = (galley.size().x + 30.0).max(min_width);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, 34.0), egui::Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let state_id = egui::Id::from(ui.ctx().viewport_id()).with("logs_open_dropdown");
    let popup_id = ui.make_persistent_id(id_salt).with("popup");
    let mut is_open = ui
        .ctx()
        .data(|d| d.get_temp::<Option<egui::Id>>(state_id).flatten())
        == Some(popup_id);
    if resp.clicked() {
        is_open = !is_open;
        ui.ctx().data_mut(|d| {
            d.insert_temp::<Option<egui::Id>>(state_id, if is_open { Some(popup_id) } else { None });
        });
    }
    let hover_t = ui.ctx().animate_bool_with_time(
        resp.id.with("dd_hover"),
        resp.hovered() || is_open,
        0.12,
    );
    let down_t = ui.ctx().animate_bool_with_time(
        resp.id.with("dd_down"),
        resp.is_pointer_button_down_on(),
        0.08,
    );
    let draw_rect = rect.shrink(down_t * 1.0);
    let bg_rest = if active_filter {
        egui::Color32::from_rgb(0x22, 0x22, 0x22)
    } else {
        egui::Color32::from_rgb(0x1A, 0x1A, 0x1A)
    };
    let border_rest = if active_filter {
        egui::Color32::from_rgb(0x42, 0x42, 0x42)
    } else {
        egui::Color32::from_rgb(0x2B, 0x2B, 0x2B)
    };
    let fill = theme::lerp_color(bg_rest, egui::Color32::from_rgb(0x28, 0x28, 0x28), hover_t);
    let border = theme::lerp_color(
        border_rest,
        egui::Color32::from_rgb(0x52, 0x52, 0x52),
        hover_t,
    );
    let radius = egui::CornerRadius::same(8);
    ui.painter().rect_filled(draw_rect, radius, fill);
    ui.painter().rect_stroke(
        draw_rect,
        radius,
        egui::Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );

    let fg = if active_filter || is_open {
        egui::Color32::WHITE
    } else {
        theme::lerp_color(
            egui::Color32::from_rgb(0xB8, 0xB8, 0xB8),
            egui::Color32::WHITE,
            hover_t,
        )
    };
    ui.painter().text(
        egui::pos2(draw_rect.left() + 10.0, draw_rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(12.0),
        fg,
    );
    let cx = draw_rect.right() - 12.0;
    let cy = draw_rect.center().y;
    let chev_stroke = egui::Stroke::new(1.4, fg);
    ui.painter().line_segment(
        [egui::pos2(cx - 3.5, cy - 1.5), egui::pos2(cx, cy + 2.0)],
        chev_stroke,
    );
    ui.painter().line_segment(
        [egui::pos2(cx, cy + 2.0), egui::pos2(cx + 3.5, cy - 1.5)],
        chev_stroke,
    );

    if is_open {
        let menu_w = width.clamp(108.0, 160.0);
        let popup_x = if align_right {
            rect.right() - menu_w
        } else {
            rect.left()
        };
        let popup_pos = egui::pos2(popup_x.round(), (rect.bottom() + 4.0).round());
        let mut close_now = false;
        let area_resp = egui::Area::new(popup_id)
            .order(egui::Order::Foreground)
            .fixed_pos(popup_pos)
            .show(ui.ctx(), |ui| {
                ui.style_mut().interaction.selectable_labels = false;
                egui::Frame::new()
                    .fill(egui::Color32::from_rgb(0x16, 0x16, 0x16))
                    .stroke(egui::Stroke::new(
                        1.0,
                        egui::Color32::from_rgb(0x2E, 0x2E, 0x2E),
                    ))
                    .corner_radius(egui::CornerRadius::same(8))
                    .inner_margin(egui::Margin::same(4))
                    .shadow(egui::Shadow {
                        offset: [0, 8],
                        blur: 20,
                        spread: 2,
                        color: egui::Color32::from_rgba_unmultiplied(0, 0, 0, 190),
                    })
                    .show(ui, |ui| {
                        let inner_w = (menu_w - 8.0).max(96.0);
                        ui.set_width(inner_w);
                        ui.set_max_width(inner_w);
                        ui.spacing_mut().item_spacing.y = 2.0;
                        close_now = add_contents(ui);
                    });
            });

        if ui.ctx().input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            close_now = true;
        } else if !resp.clicked() && ui.input(|i| i.pointer.any_pressed()) {
            let pos = ui.input(|i| i.pointer.interact_pos());
            if pos.is_some_and(|p| !rect.contains(p) && !area_resp.response.rect.contains(p)) {
                close_now = true;
            }
        }
        if close_now {
            ui.ctx()
                .data_mut(|d| d.insert_temp::<Option<egui::Id>>(state_id, None));
        }
    }
}

fn draw_logs_dropdown_item(ui: &mut egui::Ui, label: &str, selected: bool) -> egui::Response {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 28.0), egui::Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let bg = if selected {
        egui::Color32::from_rgb(0x28, 0x28, 0x28)
    } else if resp.hovered() {
        egui::Color32::from_rgb(0x22, 0x22, 0x22)
    } else {
        egui::Color32::TRANSPARENT
    };
    if bg != egui::Color32::TRANSPARENT {
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(6), bg);
    }
    let fg = if selected {
        egui::Color32::WHITE
    } else if resp.hovered() {
        egui::Color32::from_rgb(0xE0, 0xE0, 0xE0)
    } else {
        egui::Color32::from_rgb(0xA4, 0xA4, 0xA4)
    };
    ui.painter().text(
        egui::pos2(rect.left() + 8.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(12.0),
        fg,
    );
    resp
}

fn home_grid_layout(avail_w: f32) -> (usize, f32) {
    let cols: usize = if avail_w >= 980.0 {
        3
    } else if avail_w >= 620.0 {
        2
    } else {
        1
    };
    let card_w = ((avail_w - HOME_GRID_H_GAP * (cols as f32 - 1.0)) / cols as f32)
        .floor()
        .max(180.0);
    (cols, card_w)
}

impl eframe::App for TriangleApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let (viewport_fullscreen, viewport_minimized) =
            ctx.input(|i| (i.viewport().fullscreen, i.viewport().minimized.unwrap_or(false)));
        if self.is_fullscreen {
            if viewport_fullscreen == Some(true) {
                self.os_fullscreen_confirmed = true;
            } else if !viewport_minimized
                && self.os_fullscreen_confirmed
                && viewport_fullscreen == Some(false)
                && !self.popup.active
            {
                self.close_playback(&ctx);
            }
        } else {
            self.os_fullscreen_confirmed = false;
        }

        self.handle_global_mouse_and_navigation(&ctx);

        if self.context_menu.is_some()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.context_menu = None;
        } else if self.active_playback.is_some()
            && !egui::Popup::is_any_open(&ctx)
            && self.video_player.is_queue_drawer_open()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.video_player.close_queue_drawer();
        } else if (self.active_playback.is_some() || self.is_fullscreen)
            && !self.popup.active
            && !egui::Popup::is_any_open(&ctx)
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.close_playback(&ctx);
        }

        self.sync_from_shared_state(&ctx);
        if let Some((ih, size, rgba)) = self.video_player.take_captured_thumbnail() {
            self.thumb_in_flight.remove(&ih);
            self.thumb_failed.remove(&ih);
            self.insert_thumbnail(&ctx, ih, size, rgba);
        }
        if self.video_player.take_eof_reached() {
            ctx.request_repaint();
            self.advance_queue_on_eof();
        }
        let chrome_hidden =
            self.is_fullscreen || self.popup.active || self.active_playback.is_some();
        if !chrome_hidden {
            self.draw_top_bar(ui);
            self.draw_sidebar(ui);
        }
        self.draw_main_content(ui);
        if !chrome_hidden {
            self.draw_settings_modal(&ctx);
            self.draw_autoscroll_anchor(&ctx);
            self.draw_context_menu(&ctx);
        }
        self.draw_toast(&ctx);
        self.finish_frame_input_suppression(&ctx);
        let (hovered_count, dropped_paths) = ctx.input(|i| {
            let paths = i
                .raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect::<Vec<_>>();
            (i.raw.hovered_files.len(), paths)
        });
        if !dropped_paths.is_empty() {
            self.handle_dropped_files(dropped_paths);
        }
        if hovered_count > 0 {
            self.draw_drop_dock_overlay(&ctx, hovered_count);
        }
        self.schedule_active_animations(&ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        let _ = self.config.save_to(&self.config_path);
        self.video_player.stop();
        let _ = self.cmd_tx.send(UiCommand::Shutdown);
        if let Some(handle) = self.backend_thread.take() {
            let (lock, cvar) = &*self.backend_done;
            let finished = lock
                .lock()
                .map(|guard| {
                    cvar.wait_timeout_while(guard, Duration::from_millis(150), |done| !*done)
                        .map(|(g, _)| *g)
                        .unwrap_or(false)
                })
                .unwrap_or(false);
            if finished {
                let _ = handle.join();
            }
        }
    }
}

fn aspect_fill_uv(tex_size: [usize; 2], target_size: egui::Vec2) -> egui::Rect {
    let full = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
    if tex_size[0] == 0 || tex_size[1] == 0 || target_size.x <= 0.0 || target_size.y <= 0.0 {
        return full;
    }
    let tex_ar = tex_size[0] as f32 / tex_size[1] as f32;
    let target_ar = target_size.x / target_size.y;
    if tex_ar > target_ar {
        let u_w = (target_ar / tex_ar).clamp(0.01, 1.0);
        let u_min = (1.0 - u_w) * 0.5;
        egui::Rect::from_min_max(egui::pos2(u_min, 0.0), egui::pos2(u_min + u_w, 1.0))
    } else {
        let v_h = (tex_ar / target_ar).clamp(0.01, 1.0);
        let v_min = (1.0 - v_h) * 0.5;
        egui::Rect::from_min_max(egui::pos2(0.0, v_min), egui::pos2(1.0, v_min + v_h))
    }
}

fn format_duration_badge(total_secs: u64) -> String {
    let hrs = total_secs / 3600;
    let mins = (total_secs % 3600) / 60;
    let secs = total_secs % 60;
    if hrs > 0 {
        format!("{hrs}:{mins:02}:{secs:02}")
    } else {
        format!("{mins}:{secs:02}")
    }
}

fn is_hidden_name(path: &std::path::Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|name| name.starts_with('.'))
}

fn is_supported_media_path(path: &std::path::Path) -> bool {
    is_supported_video_path(path)
}

fn collect_supported_media_paths(raw_paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut collected = Vec::new();
    let mut seen_files = HashSet::new();
    let mut dir_queue = VecDeque::new();

    for path in raw_paths {
        if is_hidden_name(&path) {
            continue;
        }
        if path.is_dir() {
            dir_queue.push_back(path);
        } else if path.is_file()
            && is_supported_media_path(&path)
            && seen_files.insert(path.clone())
        {
            collected.push(path);
        }
    }

    while let Some(dir) = dir_queue.pop_front() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let child = entry.path();
            if is_hidden_name(&child) {
                continue;
            }
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_dir() {
                dir_queue.push_back(child);
            } else if ft.is_file()
                && is_supported_media_path(&child)
                && seen_files.insert(child.clone())
            {
                collected.push(child);
            }
        }
    }

    collected
}

fn paint_dashed_rounded_rect(
    painter: &egui::Painter,
    rect: egui::Rect,
    radius: f32,
    stroke: egui::Stroke,
    dash_length: f32,
    gap_length: f32,
) {
    let r = radius.min(rect.width() * 0.5).min(rect.height() * 0.5);
    let mut points = Vec::with_capacity(40);
    let corner_steps = 8;

    let corners = [
        (
            egui::pos2(rect.max.x - r, rect.min.y + r),
            -std::f32::consts::FRAC_PI_2,
            0.0,
        ),
        (
            egui::pos2(rect.max.x - r, rect.max.y - r),
            0.0,
            std::f32::consts::FRAC_PI_2,
        ),
        (
            egui::pos2(rect.min.x + r, rect.max.y - r),
            std::f32::consts::FRAC_PI_2,
            std::f32::consts::PI,
        ),
        (
            egui::pos2(rect.min.x + r, rect.min.y + r),
            std::f32::consts::PI,
            std::f32::consts::PI + std::f32::consts::FRAC_PI_2,
        ),
    ];

    for (center, start_angle, end_angle) in corners {
        for step in 0..=corner_steps {
            let t = step as f32 / corner_steps as f32;
            let angle = start_angle + (end_angle - start_angle) * t;
            points.push(egui::pos2(
                center.x + r * angle.cos(),
                center.y + r * angle.sin(),
            ));
        }
    }
    if let Some(&first) = points.first() {
        points.push(first);
    }

    painter.add(egui::Shape::dashed_line(
        &points,
        stroke,
        dash_length,
        gap_length,
    ));
}

fn paint_drop_upload_icon(painter: &egui::Painter, rect: egui::Rect, color: egui::Color32) {
    let w = rect.width();
    let h = rect.height();
    let stroke = egui::Stroke::new(2.5, color);

    // Upward arrow shaft + chevron
    let cx = rect.center().x;
    let arrow_top = rect.min.y + h * 0.12;
    let arrow_bottom = rect.min.y + h * 0.66;
    let head_w = w * 0.22;
    let head_h = h * 0.22;

    painter.line_segment(
        [egui::pos2(cx, arrow_bottom), egui::pos2(cx, arrow_top)],
        stroke,
    );
    painter.line_segment(
        [
            egui::pos2(cx - head_w, arrow_top + head_h),
            egui::pos2(cx, arrow_top),
        ],
        stroke,
    );
    painter.line_segment(
        [
            egui::pos2(cx, arrow_top),
            egui::pos2(cx + head_w, arrow_top + head_h),
        ],
        stroke,
    );

    // Tray / dock base
    let tray_left = rect.min.x + w * 0.14;
    let tray_right = rect.max.x - w * 0.14;
    let tray_top = rect.min.y + h * 0.64;
    let tray_bottom = rect.max.y - h * 0.12;
    painter.add(egui::Shape::line(
        vec![
            egui::pos2(tray_left, tray_top),
            egui::pos2(tray_left, tray_bottom),
            egui::pos2(tray_right, tray_bottom),
            egui::pos2(tray_right, tray_top),
        ],
        stroke,
    ));
}

fn display_title_and_ext(title: &str) -> (&str, String) {
    if let Some((stem, ext)) = title.rsplit_once('.') {
        let lower = ext.to_ascii_lowercase();
        if SUPPORTED_VIDEO_EXTENSIONS.contains(&lower.as_str()) && !stem.is_empty() {
            return (stem, ext.to_ascii_uppercase());
        }
    }
    (title, "VIDEO".to_owned())
}

fn load_logo_texture(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let img = image::load_from_memory(crate::APP_ICON_PNG).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    let mut min_x = w;
    let mut min_y = h;
    let mut max_x = 0_u32;
    let mut max_y = 0_u32;
    for (x, y, px) in img.enumerate_pixels() {
        if px.0[3] > 8 {
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
    }

    let (tex_w, tex_h, raw) = if min_x <= max_x && min_y <= max_y {
        let cw = max_x - min_x + 1;
        let ch = max_y - min_y + 1;
        let side = cw.max(ch);
        let ox = (side - cw) / 2;
        let oy = (side - ch) / 2;
        let mut square = image::RgbaImage::new(side, side);
        for y in 0..ch {
            for x in 0..cw {
                square.put_pixel(x + ox, y + oy, *img.get_pixel(min_x + x, min_y + y));
            }
        }
        (side as usize, side as usize, square.into_raw())
    } else {
        (w as usize, h as usize, img.into_raw())
    };

    let color_image = egui::ColorImage::from_rgba_unmultiplied([tex_w, tex_h], &raw);
    Some(ctx.load_texture("triangle-app-logo", color_image, egui::TextureOptions::LINEAR))
}

async fn start_node_from_config(
    cfg: &mut PortableConfig,
    cfg_path: &std::path::Path,
    hq_telemetry: Arc<TelemetryStore>,
) -> Result<(Arc<TriangleNode>, HashMap<String, String>), String> {
    let node = TriangleNode::start_with_telemetry(
        NodeConfig {
            node_id: String::new(),
            device_name: cfg.device_name.clone(),
            max_ram_buffer_bytes: cfg.max_ram_buffer_bytes(),
            bt_listen_port: 0,
            catalog_port: 0,
            bridge_port: 0,
            sharing_enabled: cfg.sharing_enabled,
        },
        Some(hq_telemetry),
    )
    .await
    .map_err(|e| format!("failed to start TriangleNode: {e}"))?;

    let mut shared_map = HashMap::new();
    let mut valid_paths = Vec::new();
    for path_str in &cfg.shared_file_paths {
        let path = PathBuf::from(path_str);
        if !path.is_file() || !is_supported_video_path(&path) {
            continue;
        }
        let (media_type, mime) = infer_media_type_and_mime(&path);
        match node
            .share_local_file(path_str.clone(), None, media_type, Some(mime))
            .await
        {
            Ok(item) => {
                shared_map.insert(item.infohash, path_str.clone());
                valid_paths.push(path_str.clone());
            }
            Err(err) => {
                tracing::warn!(path = %path_str, %err, "failed to re-share persisted file");
            }
        }
    }

    if valid_paths != cfg.shared_file_paths {
        cfg.shared_file_paths = valid_paths;
        let _ = cfg.save_to(cfg_path);
    }

    Ok((Arc::new(node), shared_map))
}

fn enqueue_local_thumbs(
    items: &[MediaItem],
    paths: &HashMap<String, String>,
    seen: &mut HashSet<String>,
    thumb_tx: Option<&mpsc::Sender<(String, String)>>,
) {
    let Some(tx) = thumb_tx else {
        return;
    };
    for item in items {
        if item.media_type == MediaType::Video
            && seen.insert(item.infohash.clone())
            && let Some(path) = paths.get(&item.infohash)
        {
            let _ = tx.send((item.infohash.clone(), path.clone()));
        }
    }
}

fn publish_node_ready(
    shared_state: &Arc<Mutex<SharedBackendState>>,
    repaint_ctx: &egui::Context,
    device_name: String,
    sharing_enabled: bool,
    local_items: Vec<MediaItem>,
) {
    if let Ok(mut guard) = shared_state.lock() {
        guard.node_starting = false;
        guard.device_name = device_name;
        guard.sharing_enabled = sharing_enabled;
        guard.local_items = local_items;
        guard.status_error = None;
        guard.bump(repaint_ctx);
    }
}

fn publish_error(
    shared_state: &Arc<Mutex<SharedBackendState>>,
    repaint_ctx: &egui::Context,
    err: String,
) {
    if let Ok(mut guard) = shared_state.lock() {
        guard.node_starting = false;
        guard.status_error = Some(err);
        guard.bump(repaint_ctx);
    }
}

fn publish_toast(
    shared_state: &Arc<Mutex<SharedBackendState>>,
    repaint_ctx: &egui::Context,
    msg: String,
) {
    if let Ok(mut guard) = shared_state.lock() {
        guard.pending_toast = Some(msg);
        guard.bump(repaint_ctx);
    }
}

fn enqueue_remote_thumbnail_fetch(
    node: Arc<TriangleNode>,
    peer_id: String,
    infohash: String,
    sem: Arc<tokio::sync::Semaphore>,
    shared_state: Arc<Mutex<SharedBackendState>>,
    repaint_ctx: egui::Context,
) {
    tokio::spawn(async move {
        const MAX_404_RETRIES: usize = 2;
        for attempt in 0..=MAX_404_RETRIES {
            let res = {
                let _permit = sem.acquire().await;
                node.fetch_peer_thumbnail(peer_id.clone(), infohash.clone())
                    .await
            };
            match res {
                Ok(Some(jpeg_bytes)) => {
                    spawn_decode_jpeg_thumbnail(jpeg_bytes, infohash, shared_state, repaint_ctx);
                    return;
                }
                Ok(None) if attempt < MAX_404_RETRIES => {
                    tokio::time::sleep(Duration::from_millis(2500)).await;
                }
                _ => {
                    if let Ok(mut guard) = shared_state.lock() {
                        guard.failed_thumbnails.insert(infohash);
                        guard.bump(&repaint_ctx);
                    }
                    return;
                }
            }
        }
    });
}

#[allow(clippy::too_many_arguments)]
async fn poll_peers_and_catalogs(
    node: &Arc<TriangleNode>,
    shared_state: &Arc<Mutex<SharedBackendState>>,
    repaint_ctx: &egui::Context,
    catalog_grace: &mut HashMap<String, (Vec<MediaItem>, u8)>,
    prefetched_thumbs: &mut HashSet<String>,
    peer_rtt_log_state: &mut HashMap<String, (usize, Instant, bool)>,
    thumb_fetch_sem: &Arc<tokio::sync::Semaphore>,
) {
    let peers = node.discovered_peers();
    let handles: Vec<_> = peers
        .iter()
        .map(|peer| {
            let n = Arc::clone(node);
            let node_id = peer.node_id.clone();
            let device_name = peer.device_name.clone();
            let host = peer.host.clone();
            tokio::spawn(async move {
                let res = tokio::time::timeout(
                    Duration::from_secs(3),
                    n.fetch_peer_catalog_with_rtt(node_id.clone()),
                )
                .await;
                (node_id, device_name, host, res)
            })
        })
        .collect();

    let mut catalogs: HashMap<String, Vec<MediaItem>> = HashMap::new();
    let active_peer_ids: HashSet<&str> = peers.iter().map(|p| p.node_id.as_str()).collect();
    catalog_grace.retain(|k, _| active_peer_ids.contains(k.as_str()));
    peer_rtt_log_state.retain(|k, _| active_peer_ids.contains(k.as_str()));

    for handle in handles {
        let Ok((peer_id, peer_name, peer_ip, res)) = handle.await else {
            continue;
        };
        match res {
            Ok(Ok((items, latency_ms, is_hq))) => {
                let now = Instant::now();
                let item_count = items.len();
                let should_log = match peer_rtt_log_state.get(&peer_id) {
                    None => true,
                    Some((prev_count, prev_at, prev_err)) => {
                        *prev_err
                            || *prev_count != item_count
                            || now.saturating_duration_since(*prev_at) >= Duration::from_secs(30)
                    }
                };
                if should_log {
                    peer_rtt_log_state.insert(peer_id.clone(), (item_count, now, false));
                    tracing::debug!(
                        subsystem = "peer",
                        peer_node_id = %peer_id,
                        peer_name = %peer_name,
                        peer_ip = %peer_ip,
                        latency_ms,
                        items = item_count,
                        is_hq,
                        "peer catalog heartbeat"
                    );
                }
                catalog_grace.insert(peer_id.clone(), (items.clone(), 0));
                catalogs.insert(peer_id, items);
            }
            Ok(Err(err)) => {
                let prev_err = peer_rtt_log_state
                    .get(&peer_id)
                    .is_some_and(|(_, _, was_err)| *was_err);
                if !prev_err {
                    tracing::warn!(
                        subsystem = "peer",
                        peer_node_id = %peer_id,
                        peer_name = %peer_name,
                        peer_ip = %peer_ip,
                        error = %err,
                        "peer catalog heartbeat failed"
                    );
                    peer_rtt_log_state.insert(peer_id.clone(), (0, Instant::now(), true));
                }
                if let Some((cached, misses)) = catalog_grace.get_mut(&peer_id) {
                    if *misses < 2 {
                        *misses += 1;
                        catalogs.insert(peer_id, cached.clone());
                    } else {
                        catalog_grace.remove(&peer_id);
                    }
                }
            }
            Err(_) => {
                let prev_err = peer_rtt_log_state
                    .get(&peer_id)
                    .is_some_and(|(_, _, was_err)| *was_err);
                if !prev_err {
                    tracing::warn!(
                        subsystem = "peer",
                        peer_node_id = %peer_id,
                        peer_name = %peer_name,
                        peer_ip = %peer_ip,
                        latency_ms = 3000u64,
                        "peer catalog heartbeat timed out"
                    );
                    peer_rtt_log_state.insert(peer_id.clone(), (0, Instant::now(), true));
                }
                if let Some((cached, misses)) = catalog_grace.get_mut(&peer_id) {
                    if *misses < 2 {
                        *misses += 1;
                        catalogs.insert(peer_id, cached.clone());
                    } else {
                        catalog_grace.remove(&peer_id);
                    }
                }
            }
        }
    }

    // Prefetch thumbnails in the background for newly seen remote videos so they remain ready on un-minimize.
    for (peer_id, items) in &catalogs {
        for item in items {
            if item.media_type == MediaType::Video && prefetched_thumbs.insert(item.infohash.clone())
            {
                if prefetched_thumbs.len() > 256 {
                    prefetched_thumbs.clear();
                }
                enqueue_remote_thumbnail_fetch(
                    Arc::clone(node),
                    peer_id.clone(),
                    item.infohash.clone(),
                    Arc::clone(thumb_fetch_sem),
                    Arc::clone(shared_state),
                    repaint_ctx.clone(),
                );
            }
        }
    }

    if let Ok(mut guard) = shared_state.lock() {
        let changed = guard.peers != peers || guard.peer_catalogs != catalogs;
        if changed {
            guard.peers = peers;
            guard.peer_catalogs = catalogs;
            guard.bump(repaint_ctx);
        }
    }
}

async fn background_poll_and_stats_loop(
    shared_node: Arc<std::sync::RwLock<Option<Arc<TriangleNode>>>>,
    active_infohash: Arc<std::sync::RwLock<Option<String>>>,
    shared_state: Arc<Mutex<SharedBackendState>>,
    repaint_ctx: egui::Context,
    poll_notify: Arc<Notify>,
    thumb_fetch_sem: Arc<tokio::sync::Semaphore>,
) {
    let mut ticker = tokio::time::interval(Duration::from_secs(1));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut tick_count: u64 = 0;
    let mut catalog_grace: HashMap<String, (Vec<MediaItem>, u8)> = HashMap::new();
    let mut prefetched_thumbs: HashSet<String> = HashSet::new();
    let mut peer_rtt_log_state: HashMap<String, (usize, Instant, bool)> = HashMap::new();

    loop {
        let forced = tokio::select! {
            _ = poll_notify.notified() => true,
            _ = ticker.tick() => {
                tick_count = tick_count.wrapping_add(1);
                false
            }
        };

        let current_node = shared_node.read().ok().and_then(|g| g.clone());
        let Some(n) = current_node else {
            catalog_grace.clear();
            peer_rtt_log_state.clear();
            continue;
        };

        if forced || tick_count % 2 == 1 {
            if forced {
                prefetched_thumbs.clear();
            }
            poll_peers_and_catalogs(
                &n,
                &shared_state,
                &repaint_ctx,
                &mut catalog_grace,
                &mut prefetched_thumbs,
                &mut peer_rtt_log_state,
                &thumb_fetch_sem,
            )
            .await;
        }

        let ih_opt = active_infohash.read().ok().and_then(|g| g.clone());
        let new_stats = ih_opt.and_then(|ih| n.swarm_stats(ih).ok());
        let active_streams_count = n.active_receiver_infohashes().len();
        let (ring_used_bytes, ring_capacity_bytes) = n.total_ram_buffer_bytes();
        if let Ok(mut guard) = shared_state.lock()
            && (guard.active_stats != new_stats
                || guard.active_streams_count != active_streams_count
                || guard.ring_used_bytes != ring_used_bytes
                || guard.ring_capacity_bytes != ring_capacity_bytes)
        {
            guard.active_stats = new_stats;
            guard.active_streams_count = active_streams_count;
            guard.ring_used_bytes = ring_used_bytes;
            guard.ring_capacity_bytes = ring_capacity_bytes;
            guard.bump(&repaint_ctx);
        }
    }
}

async fn backend_loop(
    mut cfg: PortableConfig,
    cfg_path: PathBuf,
    mut cmd_rx: tokio_mpsc::UnboundedReceiver<UiCommand>,
    shared_state: Arc<Mutex<SharedBackendState>>,
    repaint_ctx: egui::Context,
    mpv_lib: Option<Arc<MpvLibrary>>,
    hq_telemetry: Arc<TelemetryStore>,
) {
    let mut node: Option<Arc<TriangleNode>> = None;
    let shared_node: Arc<std::sync::RwLock<Option<Arc<TriangleNode>>>> =
        Arc::new(std::sync::RwLock::new(None));
    let active_infohash: Arc<std::sync::RwLock<Option<String>>> =
        Arc::new(std::sync::RwLock::new(None));
    let mut shared_paths_by_hash: HashMap<String, String> = HashMap::new();
    let provider_paths: Arc<std::sync::RwLock<HashMap<String, String>>> =
        Arc::new(std::sync::RwLock::new(HashMap::new()));
    let mut extracted_local_thumbs: HashSet<String> = HashSet::new();
    let thumb_fetch_sem = Arc::new(tokio::sync::Semaphore::new(2));
    let poll_notify = Arc::new(Notify::new());
    let library_path = AssetLibrary::default_path().unwrap_or_else(|_| {
        cfg_path
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."))
            .join("library.json")
    });
    let mut library = AssetLibrary::load_from(&library_path);
    publish_library_snapshot(&library, false, &shared_state, &repaint_ctx);

    let thumb_tx = mpv_lib.clone().map(|lib| {
        let (tx, rx) = mpsc::channel::<(String, String)>();
        let shared_rx = Arc::new(Mutex::new(rx));
        for worker_idx in 0..2 {
            let worker_lib = Arc::clone(&lib);
            let worker_rx = Arc::clone(&shared_rx);
            let ss = Arc::clone(&shared_state);
            let rctx = repaint_ctx.clone();
            let snode = Arc::clone(&shared_node);
            let _ = std::thread::Builder::new()
                .name(format!("triangle-thumb-{worker_idx}"))
                .spawn(move || {
                    loop {
                        let next_job = {
                            let Ok(rx_guard) = worker_rx.lock() else {
                                break;
                            };
                            rx_guard.recv().ok()
                        };
                        let Some((infohash, path)) = next_job else {
                            break;
                        };
                        if let Some((rgba, duration_secs)) =
                            worker_lib.extract_sw_thumbnail_and_duration(&path, 320, 180)
                        {
                            if let Ok(guard) = snode.read()
                                && let Some(n) = guard.as_ref()
                            {
                                if let Some(jpeg) = encode_rgba_to_jpeg(&rgba, 320, 180) {
                                    n.set_thumbnail(infohash.clone(), jpeg);
                                }
                                if let Some(dur) = duration_secs.filter(|&d| d > 0) {
                                    n.set_media_duration(infohash.clone(), dur);
                                }
                            }
                            if let Ok(mut guard) = ss.lock() {
                                if let Some(dur) = duration_secs.filter(|&d| d > 0) {
                                    for item in &mut guard.local_items {
                                        if item.infohash == infohash {
                                            item.duration_secs = Some(dur);
                                        }
                                    }
                                }
                                guard.push_thumbnail(infohash, [320, 180], rgba);
                                guard.bump(&rctx);
                            }
                        } else if let Ok(mut guard) = ss.lock() {
                            guard.failed_thumbnails.insert(infohash);
                            guard.bump(&rctx);
                        }
                    }
                });
        }
        tx
    });

    match start_node_from_config(&mut cfg, &cfg_path, Arc::clone(&hq_telemetry)).await {
        Ok((n, map)) => {
            if let Ok(mut guard) = shared_node.write() {
                *guard = Some(Arc::clone(&n));
            }
            if let Some(lib) = mpv_lib.as_ref().map(Arc::clone) {
                let paths_ref = Arc::clone(&provider_paths);
                let snode_ref = Arc::clone(&shared_node);
                n.set_thumbnail_provider(Some(Arc::new(move |infohash: &str| {
                    let path = paths_ref
                        .read()
                        .ok()
                        .and_then(|map| map.get(infohash).cloned())?;
                    let (rgba, duration_secs) =
                        lib.extract_sw_thumbnail_and_duration(&path, 320, 180)?;
                    if let Some(dur) = duration_secs.filter(|&d| d > 0)
                        && let Ok(guard) = snode_ref.read()
                        && let Some(node_ref) = guard.as_ref()
                    {
                        node_ref.set_media_duration(infohash.to_owned(), dur);
                    }
                    encode_rgba_to_jpeg(&rgba, 320, 180)
                })));
            }
            node = Some(n);
            shared_paths_by_hash = map;
            if let Ok(mut guard) = provider_paths.write() {
                *guard = shared_paths_by_hash.clone();
            }
            sync_library_with_node(
                node.as_ref(),
                &cfg,
                &mut library,
                &library_path,
                &mut shared_paths_by_hash,
                &mut extracted_local_thumbs,
                thumb_tx.as_ref(),
                &shared_state,
                &repaint_ctx,
            )
            .await;
            if let Some(n) = &node {
                if let Ok(mut guard) = provider_paths.write() {
                    *guard = shared_paths_by_hash.clone();
                }
                let local_items = n.local_catalog();
                enqueue_local_thumbs(
                    &local_items,
                    &shared_paths_by_hash,
                    &mut extracted_local_thumbs,
                    thumb_tx.as_ref(),
                );
                publish_node_ready(
                    &shared_state,
                    &repaint_ctx,
                    n.device_name(),
                    n.is_sharing_enabled(),
                    local_items,
                );
            }
            poll_notify.notify_one();
        }
        Err(err) => {
            publish_error(&shared_state, &repaint_ctx, err);
        }
    }

    let poll_task = tokio::spawn(background_poll_and_stats_loop(
        Arc::clone(&shared_node),
        Arc::clone(&active_infohash),
        Arc::clone(&shared_state),
        repaint_ctx.clone(),
        Arc::clone(&poll_notify),
        Arc::clone(&thumb_fetch_sem),
    ));

    while let Some(cmd) = cmd_rx.recv().await {
        match cmd {
            UiCommand::RestartNode(new_cfg) => {
                if let Ok(mut guard) = active_infohash.write() {
                    *guard = None;
                }
                if let Ok(mut guard) = shared_node.write() {
                    *guard = None;
                }
                if let Some(old) = node.take() {
                    let _ = old.shutdown().await;
                }
                cfg = new_cfg.normalized();
                // Config was already persisted by the UI Save handler before queuing RestartNode.
                match start_node_from_config(&mut cfg, &cfg_path, Arc::clone(&hq_telemetry)).await {
                    Ok((n, map)) => {
                        if let Ok(mut guard) = shared_node.write() {
                            *guard = Some(Arc::clone(&n));
                        }
                        node = Some(n);
                        shared_paths_by_hash = map;
                        sync_library_with_node(
                            node.as_ref(),
                            &cfg,
                            &mut library,
                            &library_path,
                            &mut shared_paths_by_hash,
                            &mut extracted_local_thumbs,
                            thumb_tx.as_ref(),
                            &shared_state,
                            &repaint_ctx,
                        )
                        .await;
                        if let Some(n) = &node {
                            let local_items = n.local_catalog();
                            enqueue_local_thumbs(
                                &local_items,
                                &shared_paths_by_hash,
                                &mut extracted_local_thumbs,
                                thumb_tx.as_ref(),
                            );
                            publish_node_ready(
                                &shared_state,
                                &repaint_ctx,
                                n.device_name(),
                                n.is_sharing_enabled(),
                                local_items,
                            );
                        }
                        poll_notify.notify_one();
                    }
                    Err(err) => {
                        publish_error(&shared_state, &repaint_ctx, err);
                    }
                }
            }
            UiCommand::ToggleSharing(enabled) => {
                if let Some(n) = &node {
                    match n.set_sharing_enabled(enabled).await {
                        Ok(()) => {
                            cfg.sharing_enabled = enabled;
                            let _ = cfg.save_to(&cfg_path);
                            tracing::info!(
                                subsystem = "system",
                                sharing_enabled = enabled,
                                "toggled LAN catalog sharing"
                            );
                            if let Ok(mut guard) = shared_state.lock() {
                                guard.sharing_enabled = enabled;
                                guard.bump(&repaint_ctx);
                            }
                        }
                        Err(err) => {
                            publish_error(&shared_state, &repaint_ctx, err.to_string());
                        }
                    }
                }
            }
            UiCommand::AddFiles(raw_paths) => {
                if let Some(n) = &node {
                    let had_input = !raw_paths.is_empty();
                    let paths = tokio::task::spawn_blocking(move || {
                        collect_supported_media_paths(raw_paths)
                    })
                    .await
                    .unwrap_or_default();
                    if paths.is_empty() {
                        if had_input {
                            publish_toast(
                                &shared_state,
                                &repaint_ctx,
                                "No supported video files found".to_owned(),
                            );
                        }
                        continue;
                    }
                    let mut added_count = 0usize;
                    for path in paths {
                        let path_str = path.to_string_lossy().into_owned();
                        let (media_type, mime) = infer_media_type_and_mime(&path);
                        match n
                            .share_local_file(path_str.clone(), None, media_type, Some(mime))
                            .await
                        {
                            Ok(item) => {
                                added_count += 1;
                                shared_paths_by_hash.insert(item.infohash, path_str.clone());
                                if !cfg.shared_file_paths.contains(&path_str) {
                                    cfg.shared_file_paths.push(path_str);
                                }
                            }
                            Err(err) => {
                                publish_error(
                                    &shared_state,
                                    &repaint_ctx,
                                    format!("Share failed: {err}"),
                                );
                            }
                        }
                    }
                    let _ = cfg.save_to(&cfg_path);
                    if let Ok(mut guard) = provider_paths.write() {
                        *guard = shared_paths_by_hash.clone();
                    }
                    let local_items = n.local_catalog();
                    enqueue_local_thumbs(
                        &local_items,
                        &shared_paths_by_hash,
                        &mut extracted_local_thumbs,
                        thumb_tx.as_ref(),
                    );
                    if let Ok(mut guard) = shared_state.lock() {
                        guard.local_items = local_items;
                        if added_count > 0 {
                            guard.pending_toast = Some(if added_count == 1 {
                                "Added 1 video to LAN catalog".to_owned()
                            } else {
                                format!("Added {added_count} videos to LAN catalog")
                            });
                        }
                        guard.bump(&repaint_ctx);
                    }
                }
            }
            UiCommand::Unshare(infohash) => {
                if let Some(n) = &node {
                    match n.unshare_media(infohash.clone()).await {
                        Ok(()) => {
                            if let Some(removed_path) = shared_paths_by_hash.remove(&infohash) {
                                cfg.shared_file_paths.retain(|p| p != &removed_path);
                                let _ = cfg.save_to(&cfg_path);
                                if library.mark_excluded(std::path::Path::new(&removed_path)) {
                                    let _ = library.save_to(&library_path);
                                    publish_library_snapshot(
                                        &library,
                                        false,
                                        &shared_state,
                                        &repaint_ctx,
                                    );
                                }
                            }
                            let local_items = n.local_catalog();
                            if let Ok(mut guard) = shared_state.lock() {
                                guard.local_items = local_items;
                                guard.bump(&repaint_ctx);
                            }
                        }
                        Err(err) => {
                            publish_error(
                                &shared_state,
                                &repaint_ctx,
                                format!("Unshare failed: {err}"),
                            );
                        }
                    }
                }
            }
            UiCommand::AddLibraryFolder(path) => {
                if library.add_folder(path) {
                    sync_library_with_node(
                        node.as_ref(),
                        &cfg,
                        &mut library,
                        &library_path,
                        &mut shared_paths_by_hash,
                        &mut extracted_local_thumbs,
                        thumb_tx.as_ref(),
                        &shared_state,
                        &repaint_ctx,
                    )
                    .await;
                }
            }
            UiCommand::ToggleLibraryFolderEnabled { path, enabled } => {
                if library.set_folder_enabled(&path, enabled) {
                    sync_library_with_node(
                        node.as_ref(),
                        &cfg,
                        &mut library,
                        &library_path,
                        &mut shared_paths_by_hash,
                        &mut extracted_local_thumbs,
                        thumb_tx.as_ref(),
                        &shared_state,
                        &repaint_ctx,
                    )
                    .await;
                }
            }
            UiCommand::ToggleLibraryFolderRecursive { path, recursive } => {
                if library.set_folder_recursive(&path, recursive) {
                    sync_library_with_node(
                        node.as_ref(),
                        &cfg,
                        &mut library,
                        &library_path,
                        &mut shared_paths_by_hash,
                        &mut extracted_local_thumbs,
                        thumb_tx.as_ref(),
                        &shared_state,
                        &repaint_ctx,
                    )
                    .await;
                }
            }
            UiCommand::RemoveLibraryFolder(path) => {
                let _ = library.remove_folder(&path);
                sync_library_with_node(
                    node.as_ref(),
                    &cfg,
                    &mut library,
                    &library_path,
                    &mut shared_paths_by_hash,
                    &mut extracted_local_thumbs,
                    thumb_tx.as_ref(),
                    &shared_state,
                    &repaint_ctx,
                )
                .await;
            }
            UiCommand::RestoreHiddenInFolder(path) => {
                if library.restore_hidden_for_folder(&path) > 0 {
                    sync_library_with_node(
                        node.as_ref(),
                        &cfg,
                        &mut library,
                        &library_path,
                        &mut shared_paths_by_hash,
                        &mut extracted_local_thumbs,
                        thumb_tx.as_ref(),
                        &shared_state,
                        &repaint_ctx,
                    )
                    .await;
                }
            }
            UiCommand::RescanLibrary => {
                sync_library_with_node(
                    node.as_ref(),
                    &cfg,
                    &mut library,
                    &library_path,
                    &mut shared_paths_by_hash,
                    &mut extracted_local_thumbs,
                    thumb_tx.as_ref(),
                    &shared_state,
                    &repaint_ctx,
                )
                .await;
            }
            UiCommand::RefreshCatalogs => {
                if let Some(n) = &node {
                    n.refresh_discovery();
                }
                sync_library_with_node(
                    node.as_ref(),
                    &cfg,
                    &mut library,
                    &library_path,
                    &mut shared_paths_by_hash,
                    &mut extracted_local_thumbs,
                    thumb_tx.as_ref(),
                    &shared_state,
                    &repaint_ctx,
                )
                .await;
                poll_notify.notify_one();
            }
            UiCommand::PlayItem { item, peer_node_id } => {
                if let Some(n) = &node {
                    let prev_ih = active_infohash.write().ok().and_then(|mut g| g.take());
                    if let Some(prev) = prev_ih
                        && prev != item.infohash
                    {
                        let _ = n.stop_stream(prev).await;
                    }
                    match n.prepare_stream(item.clone(), peer_node_id.clone()).await {
                        Ok(url) => {
                            tracing::info!(
                                subsystem = "stream",
                                infohash = %item.infohash,
                                title = %item.title,
                                peer_node_id = ?peer_node_id,
                                url = %url,
                                "opening playback stream"
                            );
                            if let Ok(mut guard) = active_infohash.write() {
                                *guard = Some(item.infohash.clone());
                            }
                            if let Ok(mut guard) = shared_state.lock() {
                                guard.pending_stream = Some(PendingStreamReady {
                                    item,
                                    peer_node_id,
                                    url,
                                });
                                guard.status_error = None;
                                guard.bump(&repaint_ctx);
                            }
                        }
                        Err(err) => {
                            publish_error(
                                &shared_state,
                                &repaint_ctx,
                                format!("Stream error: {err}"),
                            );
                        }
                    }
                }
            }
            UiCommand::FetchQueueThumbnails(items) => {
                for (infohash, peer_node_id) in items {
                    let Some(n) = node.as_ref() else {
                        if let Ok(mut guard) = shared_state.lock() {
                            guard.failed_thumbnails.insert(infohash);
                            guard.bump(&repaint_ctx);
                        }
                        continue;
                    };
                    if let Some(peer_id) = peer_node_id {
                        enqueue_remote_thumbnail_fetch(
                            Arc::clone(n),
                            peer_id,
                            infohash,
                            Arc::clone(&thumb_fetch_sem),
                            Arc::clone(&shared_state),
                            repaint_ctx.clone(),
                        );
                    } else if let Some(jpeg_bytes) = n.get_thumbnail(&infohash) {
                        spawn_decode_jpeg_thumbnail(
                            jpeg_bytes,
                            infohash,
                            Arc::clone(&shared_state),
                            repaint_ctx.clone(),
                        );
                    } else if let (Some(path), Some(tx)) =
                        (shared_paths_by_hash.get(&infohash), thumb_tx.as_ref())
                    {
                        let _ = tx.send((infohash, path.clone()));
                    } else if let Ok(mut guard) = shared_state.lock() {
                        guard.failed_thumbnails.insert(infohash);
                        guard.bump(&repaint_ctx);
                    }
                }
            }
            UiCommand::StopPlayback => {
                let prev_ih = active_infohash.write().ok().and_then(|mut g| g.take());
                if let Some(prev) = prev_ih
                    && let Some(n) = &node
                {
                    tracing::info!(
                        subsystem = "stream",
                        infohash = %prev,
                        "stopped active playback stream"
                    );
                    let _ = n.stop_stream(prev).await;
                }
                if let Ok(mut guard) = shared_state.lock() {
                    guard.active_stats = None;
                    guard.bump(&repaint_ctx);
                }
            }
            UiCommand::Shutdown => {
                poll_task.abort();
                if let Ok(mut guard) = shared_node.write() {
                    *guard = None;
                }
                if let Some(n) = node.take() {
                    let _ = n.shutdown().await;
                }
                break;
            }
        }
        if let Ok(mut guard) = provider_paths.write() {
            *guard = shared_paths_by_hash.clone();
        }
    }
    poll_task.abort();
}

fn publish_library_snapshot(
    library: &AssetLibrary,
    scanning: bool,
    shared_state: &Arc<Mutex<SharedBackendState>>,
    repaint_ctx: &egui::Context,
) {
    let folders = library
        .folders
        .iter()
        .map(|folder| (folder.clone(), library.excluded_count_for_folder(folder)))
        .collect();
    if let Ok(mut guard) = shared_state.lock() {
        guard.library_folders = folders;
        guard.library_scanning = scanning;
        guard.bump(repaint_ctx);
    }
}

#[allow(clippy::too_many_arguments)]
async fn sync_library_with_node(
    node: Option<&Arc<TriangleNode>>,
    cfg: &PortableConfig,
    library: &mut AssetLibrary,
    library_path: &std::path::Path,
    shared_paths_by_hash: &mut HashMap<String, String>,
    extracted_local_thumbs: &mut HashSet<String>,
    thumb_tx: Option<&mpsc::Sender<(String, String)>>,
    shared_state: &Arc<Mutex<SharedBackendState>>,
    repaint_ctx: &egui::Context,
) {
    let scan_started = Instant::now();
    publish_library_snapshot(library, true, shared_state, repaint_ctx);

    let mut lib_for_scan = library.clone();
    if let Ok(scanned) = tokio::task::spawn_blocking(move || {
        lib_for_scan.scan_and_prune();
        lib_for_scan
    })
    .await
    {
        *library = scanned;
    }

    let desired = library.active_asset_paths();
    let ad_hoc_paths: HashSet<PathBuf> = cfg
        .shared_file_paths
        .iter()
        .map(PathBuf::from)
        .collect();

    let mut shared_added = 0usize;
    let mut unshared_count = 0usize;

    if let Some(n) = node {
        let to_unshare: Vec<(String, String)> = shared_paths_by_hash
            .iter()
            .filter_map(|(ih, path_str)| {
                let p = PathBuf::from(path_str);
                if !ad_hoc_paths.contains(&p) && !desired.contains(&p) {
                    Some((ih.clone(), path_str.clone()))
                } else {
                    None
                }
            })
            .collect();

        for (ih, _) in to_unshare {
            if n.unshare_media(ih.clone()).await.is_ok() {
                shared_paths_by_hash.remove(&ih);
                unshared_count += 1;
            }
        }

        let already_shared: HashSet<PathBuf> = shared_paths_by_hash
            .values()
            .map(PathBuf::from)
            .collect();
        let mut to_share: Vec<PathBuf> = desired
            .iter()
            .filter(|p| !already_shared.contains(*p))
            .cloned()
            .collect();
        to_share.sort();

        for path in to_share {
            let path_str = path.to_string_lossy().into_owned();
            let (media_type, mime) = infer_media_type_and_mime(&path);
            match n
                .share_local_file(path_str.clone(), None, media_type, Some(mime))
                .await
            {
                Ok(item) => {
                    library.set_infohash(&path, item.infohash.clone());
                    shared_paths_by_hash.insert(item.infohash, path_str);
                    shared_added += 1;
                }
                Err(err) => {
                    tracing::warn!(subsystem = "library", ?path, %err, "failed to share library asset");
                }
            }
        }

        let local_items = n.local_catalog();
        for item in &local_items {
            if let Some(dur) = item.duration_secs.filter(|&d| d > 0) {
                library.set_duration_by_infohash(&item.infohash, dur);
            }
        }
        enqueue_local_thumbs(
            &local_items,
            shared_paths_by_hash,
            extracted_local_thumbs,
            thumb_tx,
        );
        if let Ok(mut guard) = shared_state.lock() {
            guard.local_items = local_items;
        }
    }

    if let Err(err) = library.save_to(library_path) {
        tracing::warn!(subsystem = "library", %err, "failed to persist library.json");
    }
    tracing::info!(
        subsystem = "library",
        folders = library.folders.len(),
        active_assets = desired.len(),
        shared_added,
        unshared = unshared_count,
        latency_ms = scan_started.elapsed().as_millis(),
        "library folder sync completed"
    );
    publish_library_snapshot(library, false, shared_state, repaint_ctx);
}

fn spawn_decode_jpeg_thumbnail(
    jpeg_bytes: Vec<u8>,
    infohash: String,
    shared_state: Arc<Mutex<SharedBackendState>>,
    rctx: egui::Context,
) {
    tokio::spawn(async move {
        let decoded = tokio::task::spawn_blocking(move || decode_jpeg_to_rgba(&jpeg_bytes)).await;
        if let Ok(mut guard) = shared_state.lock() {
            if let Ok(Some((size, rgba))) = decoded {
                guard.push_thumbnail(infohash, size, rgba);
            } else {
                guard.failed_thumbnails.insert(infohash);
            }
            guard.bump(&rctx);
        }
    });
}

fn encode_rgba_to_jpeg(rgba: &[u8], width: u32, height: u32) -> Option<Vec<u8>> {
    let img = image::RgbaImage::from_raw(width, height, rgba.to_vec())?;
    let rgb = image::DynamicImage::ImageRgba8(img).to_rgb8();
    let mut out = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 82);
    encoder
        .encode(rgb.as_raw(), width, height, image::ExtendedColorType::Rgb8)
        .ok()?;
    Some(out)
}

fn extract_ambient_color(size: [usize; 2], rgba: &[u8]) -> egui::Color32 {
    let pixel_count = size[0].saturating_mul(size[1]);
    if pixel_count == 0 || rgba.len() < pixel_count * 4 {
        return DEFAULT_CARD_AMBIENT;
    }

    let stride = (pixel_count / 2048).max(1);
    let mut sum_r = 0.0f64;
    let mut sum_g = 0.0f64;
    let mut sum_b = 0.0f64;
    let mut weight_sum = 0.0f64;

    for idx in (0..pixel_count).step_by(stride) {
        let off = idx * 4;
        let a = rgba[off + 3];
        if a < 16 {
            continue;
        }
        let r = rgba[off] as f64;
        let g = rgba[off + 1] as f64;
        let b = rgba[off + 2] as f64;
        let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        if lum < 18.0 {
            continue;
        }
        let max_c = r.max(g).max(b);
        let min_c = r.min(g).min(b);
        let chroma_weight = 1.0 + ((max_c - min_c) / 255.0) * 1.5;
        sum_r += r * chroma_weight;
        sum_g += g * chroma_weight;
        sum_b += b * chroma_weight;
        weight_sum += chroma_weight;
    }

    if weight_sum <= 0.0 {
        return DEFAULT_CARD_AMBIENT;
    }

    let mut r = (sum_r / weight_sum) as f32;
    let mut g = (sum_g / weight_sum) as f32;
    let mut b = (sum_b / weight_sum) as f32;

    // Gently boost saturation so colorful thumbnails read clearly
    let max_c = r.max(g).max(b);
    let min_c = r.min(g).min(b);
    if max_c - min_c > 4.0 {
        let mid = (max_c + min_c) * 0.5;
        let sat_boost = 1.35;
        r = (mid + (r - mid) * sat_boost).clamp(0.0, 255.0);
        g = (mid + (g - mid) * sat_boost).clamp(0.0, 255.0);
        b = (mid + (b - mid) * sat_boost).clamp(0.0, 255.0);
    }

    // Cap brightness so the tint remains subtle over #0F0F0F
    let peak = r.max(g).max(b);
    if peak > 190.0 {
        let scale = 190.0 / peak;
        r *= scale;
        g *= scale;
        b *= scale;
    } else if peak > 0.0 && peak < 56.0 {
        let scale = 56.0 / peak;
        r = (r * scale).min(255.0);
        g = (g * scale).min(255.0);
        b = (b * scale).min(255.0);
    }

    egui::Color32::from_rgb(r.round() as u8, g.round() as u8, b.round() as u8)
}

fn decode_jpeg_to_rgba(bytes: &[u8]) -> Option<([usize; 2], Vec<u8>)> {
    let img = image::load_from_memory_with_format(bytes, image::ImageFormat::Jpeg).ok()?;
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    Some(([w as usize, h as usize], rgba.into_raw()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supported_media_path_filters_extensions_case_insensitively() {
        assert!(is_supported_media_path(std::path::Path::new("movie.MP4")));
        assert!(is_supported_media_path(std::path::Path::new("clip.mkv")));
        assert!(is_supported_media_path(std::path::Path::new("stream.Ts")));
        assert!(is_supported_media_path(std::path::Path::new("capture.MOV")));
        assert!(!is_supported_media_path(std::path::Path::new("legacy.RMVB")));
        assert!(is_supported_media_path(std::path::Path::new("clip.webm")));
        assert!(!is_supported_media_path(std::path::Path::new("disc.ISO")));
        assert!(!is_supported_media_path(std::path::Path::new("disc.M2TS")));
        assert!(!is_supported_media_path(std::path::Path::new("clip.flv")));
        assert!(!is_supported_media_path(std::path::Path::new("clip.avi")));
        assert!(!is_supported_media_path(std::path::Path::new("clip.mpeg")));
        assert!(!is_supported_media_path(std::path::Path::new("clip.mpg")));
        assert!(!is_supported_media_path(std::path::Path::new("raw.y4m")));
        assert!(!is_supported_media_path(std::path::Path::new("legacy.wmv")));
        assert!(!is_supported_media_path(std::path::Path::new("photo.jpg")));
        assert!(!is_supported_media_path(std::path::Path::new("pic.PNG")));
        assert!(!is_supported_media_path(std::path::Path::new("pic.webp")));
        assert!(!is_supported_media_path(std::path::Path::new("pic.avif")));
        assert!(!is_supported_media_path(std::path::Path::new("notes.txt")));
        assert!(!is_supported_media_path(std::path::Path::new("no_ext")));
    }

    #[test]
    fn collect_supported_media_paths_expands_dirs_skips_hidden_and_dedups() {
        let base = std::env::temp_dir().join(format!(
            "triangle_drop_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let nested = base.join("nested");
        let hidden_dir = base.join(".hidden");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::create_dir_all(&hidden_dir).unwrap();

        let vid1 = base.join("a.mp4");
        let vid2 = nested.join("b.MKV");
        let txt = base.join("readme.txt");
        let hidden_vid = base.join(".secret.mp4");
        let nested_hidden_vid = hidden_dir.join("c.mp4");

        std::fs::write(&vid1, b"1").unwrap();
        std::fs::write(&vid2, b"2").unwrap();
        std::fs::write(&txt, b"3").unwrap();
        std::fs::write(&hidden_vid, b"4").unwrap();
        std::fs::write(&nested_hidden_vid, b"5").unwrap();

        let collected = collect_supported_media_paths(vec![vid1.clone(), base.clone(), txt]);
        assert_eq!(collected.len(), 2);
        assert!(collected.contains(&vid1));
        assert!(collected.contains(&vid2));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn extract_ambient_color_handles_black_fallback_and_vivid_tints() {
        let black_rgba = vec![0, 0, 0, 255, 10, 10, 10, 255];
        assert_eq!(
            extract_ambient_color([2, 1], &black_rgba),
            DEFAULT_CARD_AMBIENT
        );

        let mut magenta_with_black_bars = Vec::new();
        for _ in 0..8 {
            magenta_with_black_bars.extend_from_slice(&[5, 5, 5, 255]);
        }
        for _ in 0..8 {
            magenta_with_black_bars.extend_from_slice(&[220, 40, 180, 255]);
        }
        let ambient = extract_ambient_color([4, 4], &magenta_with_black_bars);
        assert!(ambient.r() > ambient.g() + 40);
        assert!(ambient.b() > ambient.g() + 40);
        assert!(ambient.r() <= 190 && ambient.b() <= 190);
    }

    #[test]
    fn autoscroll_velocity_honors_deadzone_and_ramps_smoothly() {
        assert_eq!(autoscroll_velocity(0.0), 0.0);
        assert_eq!(autoscroll_velocity(12.0), 0.0);
        assert_eq!(autoscroll_velocity(-12.0), 0.0);

        let crawl = autoscroll_velocity(20.0);
        let fast = autoscroll_velocity(120.0);
        assert!(crawl > 0.0);
        assert!(fast > crawl * 10.0);
        assert!((autoscroll_velocity(-45.0) + autoscroll_velocity(45.0)).abs() < 1e-4);
        assert!(autoscroll_velocity(10_000.0) <= 3600.0);
    }

    #[test]
    fn wheel_impulse_accelerates_fast_flicks_and_brakes_on_reverse() {
        let (v1, t1) = apply_wheel_impulse(0.0, None, 1.0, 1.00);
        assert!((v1 - WHEEL_BASE_VELOCITY_PX_PER_SEC).abs() < 1e-3);

        // Rapid same-direction notch within 180ms amplifies impulse up to 2.2x.
        let (v2, t2) = apply_wheel_impulse(v1, t1, 1.0, 1.03);
        assert!(v2 > v1 + WHEEL_BASE_VELOCITY_PX_PER_SEC);
        assert!(v2 <= WHEEL_MAX_VELOCITY_PX_PER_SEC);

        // Reversing direction immediately brakes prior momentum before applying opposite impulse.
        let (v3, _) = apply_wheel_impulse(v2, t2, -1.0, 1.05);
        assert!((v3 - (-WHEEL_BASE_VELOCITY_PX_PER_SEC)).abs() < 1e-3);
    }

    #[test]
    fn step_momentum_scroll_coasts_clamps_and_stops_cleanly() {
        let mut offset = 0.0_f32;
        let mut vel = 900.0_f32;
        let max_y = 1200.0_f32;

        for _ in 0..180 {
            let (next_off, next_vel) = step_momentum_scroll(offset, vel, max_y, 1.0 / 60.0);
            assert!(next_off >= offset && next_off <= max_y);
            assert!(next_vel <= vel);
            offset = next_off;
            vel = next_vel;
        }
        assert_eq!(vel, 0.0);
        assert!(offset > 100.0);

        // Hitting bounds zeroes velocity immediately.
        let (clamped_off, clamped_vel) = step_momentum_scroll(1190.0, 2000.0, max_y, 1.0 / 60.0);
        assert_eq!(clamped_off, max_y);
        assert_eq!(clamped_vel, 0.0);
    }

    #[test]
    fn extract_vertical_wheel_notches_normalizes_ticks_and_ignores_zoom() {
        let notch_events = vec![
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta: egui::vec2(0.0, -3.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta: egui::vec2(0.0, -3.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
                modifiers: egui::Modifiers::CTRL,
            },
        ];
        let notches = extract_vertical_wheel_notches(&notch_events, 800.0);
        assert!((notches - (-1.0)).abs() < 1e-4);
    }
}
