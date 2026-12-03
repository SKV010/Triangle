use std::ffi::{CStr, c_char, c_int, c_void};
use std::num::NonZeroU32;
use std::path::Path;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use eframe::egui;
use eframe::egui_glow;
use eframe::glow;
use eframe::glow::HasContext;
use serde::Deserialize;

use crate::config::format_bytes;
use crate::mpv_ffi::{
    MPV_END_FILE_REASON_EOF, MPV_END_FILE_REASON_ERROR, MPV_EVENT_COMMAND_REPLY,
    MPV_EVENT_END_FILE, MPV_EVENT_FILE_LOADED, MPV_EVENT_NONE, MPV_EVENT_PLAYBACK_RESTART,
    MPV_EVENT_PROPERTY_CHANGE, MPV_FORMAT_DOUBLE, MPV_FORMAT_FLAG, MPV_FORMAT_INT64,
    MPV_FORMAT_STRING, MPV_RENDER_UPDATE_FRAME, MpvEventEndFile, MpvEventProperty, MpvHandle,
    MpvLibrary, MpvRenderContext,
};

struct RepaintSignal {
    needs_redraw: AtomicBool,
    ctx: egui::Context,
}

unsafe extern "C" fn on_mpv_render_update(ctx: *mut c_void) {
    if ctx.is_null() {
        return;
    }
    let signal = unsafe { &*ctx.cast::<RepaintSignal>() };
    signal.needs_redraw.store(true, Ordering::Release);
    signal.ctx.request_repaint();
}

struct MpvGlState {
    lib: Arc<MpvLibrary>,
    handle: *mut MpvHandle,
    render_ctx: *mut MpvRenderContext,
    signal: Box<RepaintSignal>,
    fbo: Option<glow::NativeFramebuffer>,
    color_tex: Option<glow::NativeTexture>,
    fbo_size: (i32, i32),
    thumb_fbo: Option<glow::NativeFramebuffer>,
    thumb_tex: Option<glow::NativeTexture>,
    capture_thumb_requested: AtomicBool,
    captured_thumb: Option<Vec<u8>>,
    clear_fbo: AtomicBool,
    awaiting_new_file: AtomicBool,
    has_rendered_first_frame: AtomicBool,
}

// Safety: MpvHandle and MpvRenderContext are thread-safe per libmpv docs, and all GL calls
// occur strictly on the eframe UI thread inside the PaintCallback.
unsafe impl Send for MpvGlState {}

impl Drop for MpvGlState {
    fn drop(&mut self) {
        unsafe {
            if !self.render_ctx.is_null() {
                self.lib.render_set_update_callback(self.render_ctx, None, ptr::null_mut());
                self.lib.render_free(self.render_ctx);
                self.render_ctx = ptr::null_mut();
            }
            if !self.handle.is_null() {
                self.lib.terminate_destroy(self.handle);
                self.handle = ptr::null_mut();
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolutionPreset {
    Original,
    P360,
    P480,
    P720,
    P1080,
    P1440,
    P2160,
    Uhd30,
    Uhd60,
}

impl ResolutionPreset {
    pub const ALL: [Self; 9] = [
        Self::Original,
        Self::P360,
        Self::P480,
        Self::P720,
        Self::P1080,
        Self::P1440,
        Self::P2160,
        Self::Uhd30,
        Self::Uhd60,
    ];

    pub fn from_key(key: &str) -> Self {
        match key.trim().to_ascii_lowercase().as_str() {
            "360p" => Self::P360,
            "480p" => Self::P480,
            "720p" => Self::P720,
            "1080p" => Self::P1080,
            "1440p" => Self::P1440,
            "4k" => Self::P2160,
            "4k30" => Self::Uhd30,
            "4k60" => Self::Uhd60,
            _ => Self::Original,
        }
    }

    pub const fn key(self) -> &'static str {
        match self {
            Self::Original => "original",
            Self::P360 => "360p",
            Self::P480 => "480p",
            Self::P720 => "720p",
            Self::P1080 => "1080p",
            Self::P1440 => "1440p",
            Self::P2160 => "4k",
            Self::Uhd30 => "4k30",
            Self::Uhd60 => "4k60",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Original => "Original",
            Self::P360 => "360p",
            Self::P480 => "480p",
            Self::P720 => "720p",
            Self::P1080 => "1080p",
            Self::P1440 => "1440p",
            Self::P2160 => "4K",
            Self::Uhd30 => "4K 30fps",
            Self::Uhd60 => "4K 60fps",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Original => "Orig",
            Self::P360 => "360p",
            Self::P480 => "480p",
            Self::P720 => "720p",
            Self::P1080 => "1080p",
            Self::P1440 => "1440p",
            Self::P2160 => "4K",
            Self::Uhd30 => "4K30",
            Self::Uhd60 => "4K60",
        }
    }

    pub const fn mpv_vf(self) -> &'static str {
        match self {
            Self::Original => "",
            Self::P360 => "scale=-2:360",
            Self::P480 => "scale=-2:480",
            Self::P720 => "scale=-2:720",
            Self::P1080 => "scale=-2:1080",
            Self::P1440 => "scale=-2:1440",
            Self::P2160 => "scale=-2:2160",
            Self::Uhd30 => "lavfi=[scale=-2:2160,fps=30]",
            Self::Uhd60 => "lavfi=[scale=-2:2160,fps=60]",
        }
    }

    const fn rank(self) -> u8 {
        match self {
            Self::Original => 255,
            Self::P360 => 1,
            Self::P480 => 2,
            Self::P720 => 3,
            Self::P1080 => 4,
            Self::P1440 => 5,
            Self::P2160 => 6,
            Self::Uhd30 => 7,
            Self::Uhd60 => 8,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleTrack {
    pub id: i64,
    pub title: Option<String>,
    pub lang: Option<String>,
    pub selected: bool,
}

impl SubtitleTrack {
    pub fn display_label(&self) -> String {
        match (&self.title, &self.lang) {
            (Some(t), Some(l)) if !t.is_empty() && !l.is_empty() => format!("{t} ({l})"),
            (Some(t), _) if !t.is_empty() => t.clone(),
            (_, Some(l)) if !l.is_empty() => format!("Subtitle ({l})"),
            _ => format!("Track #{}", self.id),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioTrack {
    pub id: i64,
    pub title: Option<String>,
    pub lang: Option<String>,
    pub codec: Option<String>,
    pub channels: Option<String>,
    pub selected: bool,
}

impl AudioTrack {
    pub fn display_label(&self) -> String {
        let title = self
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let lang_code = self
            .lang
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("und"));
        let lang_name = lang_code.map(human_language_name);

        let primary = match (title, lang_name, lang_code) {
            (Some(t), Some(ln), Some(lc)) => {
                let lower_t = t.to_ascii_lowercase();
                if lower_t.contains(&ln.to_ascii_lowercase())
                    || lower_t.contains(&lc.to_ascii_lowercase())
                {
                    t.to_owned()
                } else {
                    format!("{ln} ({t})")
                }
            }
            (Some(t), _, _) => t.to_owned(),
            (None, Some(ln), _) => ln,
            (None, None, Some(lc)) => lc.to_ascii_uppercase(),
            (None, None, None) => format!("Track {}", self.id),
        };

        let codec_part = self
            .codec
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_uppercase);
        let chan_part = self
            .channels
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let tech = match (codec_part, chan_part) {
            (Some(c), Some(ch)) => Some(format!("{c} {ch}")),
            (Some(c), None) => Some(c),
            (None, Some(ch)) => Some(ch),
            (None, None) => None,
        };

        match tech {
            Some(t) => format!("{primary} · {t}"),
            None => primary,
        }
    }
}

#[derive(Debug, Deserialize)]
struct MpvTrackJson {
    id: i64,
    #[serde(rename = "type")]
    track_type: String,
    title: Option<String>,
    lang: Option<String>,
    codec: Option<String>,
    #[serde(rename = "demux-channel-count")]
    demux_channel_count: Option<u32>,
    #[serde(rename = "demux-channels")]
    demux_channels: Option<String>,
    #[serde(default)]
    selected: bool,
}

#[derive(Clone)]
pub struct QueueViewEntry<'a> {
    pub title: String,
    pub peer_and_size: String,
    pub format_badge: String,
    pub is_playing: bool,
    pub thumbnail: Option<&'a egui::TextureHandle>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueAction {
    Play(usize),
    Reorder { from: usize, to: usize },
    Remove(usize),
    Refresh,
}

#[derive(Clone, Copy)]
pub struct PlayerViewContext<'a> {
    pub popup_mode: bool,
    pub title: Option<&'a str>,
    pub media_meta: Option<&'a str>,
    pub queue: &'a [QueueViewEntry<'a>],
    pub ram_stats: Option<(u64, u64)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PlayerUiAction {
    pub back_clicked: bool,
    pub toggle_popup: bool,
    pub close_popup: bool,
    pub prev_clicked: bool,
    pub next_clicked: bool,
    pub queue_action: Option<QueueAction>,
}

pub struct VideoPlayer {
    gl_state: Option<Arc<Mutex<MpvGlState>>>,
    init_error: Option<String>,
    playback_error: Option<String>,
    current_url: Option<String>,
    current_infohash: Option<String>,
    current_title: String,
    load_seq: u64,
    awaiting_load_ack: bool,
    paused: bool,
    paused_for_cache: bool,
    core_idle: bool,
    muted: bool,
    volume: f64,
    speed: f64,
    loop_enabled: bool,
    autoplay_enabled: bool,
    eof_reached: bool,
    eof_notified_for_load: bool,
    subtitle_tracks: Vec<SubtitleTrack>,
    active_sid: Option<i64>,
    last_subtitle_sid: Option<i64>,
    audio_tracks: Vec<AudioTrack>,
    active_aid: Option<i64>,
    active_resolution: ResolutionPreset,
    preferred_default_resolution: ResolutionPreset,
    default_resolution_applied: bool,
    native_video_width: Option<i64>,
    native_video_height: Option<i64>,
    native_fps: Option<f64>,
    position_secs: f64,
    duration_secs: f64,
    demuxer_cache_duration: f64,
    last_nonzero_volume: f64,
    seeking_pos: Option<f64>,
    drag_origin_pos: Option<f64>,
    seek_snapped_back: bool,
    pending_seek_target: Option<f64>,
    seek_debounce_deadline: Option<f64>,
    seek_in_flight: bool,
    seek_lock_until: f64,
    seek_accum_secs: i32,
    seek_feedback_text: Option<String>,
    seek_feedback_start: f64,
    seek_feedback_hold_until: f64,
    seek_feedback_until: f64,
    volume_feedback_until: f64,
    volume_dragging: bool,
    last_interaction_time: f64,
    center_pulse_until: f64,
    was_fullscreen: bool,
    queue_drawer_open: bool,
    queue_press_candidate: Option<(usize, egui::Pos2, f32)>,
    dragging_queue_index: Option<usize>,
    drag_grab_offset_y: f32,
    drag_target_index: Option<usize>,
    queue_drag_pointer_y: f32,
    queue_drag_session: u64,
    ep_preview_hovered: bool,
    thumb_capture_done: bool,
    thumb_capture_attempts: u8,
    next_thumb_attempt_pos: f64,
    last_paused_for_icon: bool,
    play_pause_anim_start: Option<Instant>,
}

pub const MPV_DEFAULT_OPTIONS: &[(&str, &str)] = &[
    ("vo", "libmpv"),
    ("hwdec", "auto-safe"),
    ("cache", "yes"),
    ("cache-on-disk", "no"),
    ("demuxer-max-bytes", "16MiB"),
    ("demuxer-max-back-bytes", "8MiB"),
    ("demuxer-readahead-secs", "10"),
    ("network-timeout", "15"),
    (
        "stream-lavf-o",
        "reconnect=1,reconnect_streamed=1,reconnect_delay_max=2",
    ),
    ("audio-wait-open", "0"),
    ("video-sync", "audio"),
    ("interpolation", "no"),
    ("hr-seek", "no"),
    ("ytdl", "no"),
    ("keep-open", "yes"),
];

/// Applies Triangle's standard RAM-only LAN streaming options to an uninitialized `MpvHandle`.
///
/// # Safety
/// `handle` must be a valid, uninitialized pointer returned by [`MpvLibrary::create`].
pub unsafe fn apply_default_mpv_options(
    lib: &MpvLibrary,
    handle: *mut MpvHandle,
) -> Result<(), String> {
    for &(k, v) in MPV_DEFAULT_OPTIONS {
        unsafe {
            lib.set_option_string(handle, k, v)
                .map_err(|err| format!("mpv option {k}={v} failed: {err}"))?;
        }
    }
    Ok(())
}

impl VideoPlayer {
    pub fn new(exe_dir: &Path, egui_ctx: &egui::Context, default_resolution_key: &str) -> Self {
        let preferred_default_resolution = ResolutionPreset::from_key(default_resolution_key);
        let (gl_state, init_error) = match Self::init_mpv(exe_dir, egui_ctx) {
            Ok(state) => (Some(Arc::new(Mutex::new(state))), None),
            Err(err) => (None, Some(err)),
        };
        Self {
            gl_state,
            init_error,
            playback_error: None,
            current_url: None,
            current_infohash: None,
            current_title: String::new(),
            load_seq: 0,
            awaiting_load_ack: false,
            paused: false,
            paused_for_cache: false,
            core_idle: false,
            muted: false,
            volume: 100.0,
            speed: 1.0,
            loop_enabled: false,
            autoplay_enabled: true,
            eof_reached: false,
            eof_notified_for_load: false,
            subtitle_tracks: Vec::new(),
            active_sid: None,
            last_subtitle_sid: None,
            audio_tracks: Vec::new(),
            active_aid: None,
            active_resolution: ResolutionPreset::Original,
            preferred_default_resolution,
            default_resolution_applied: false,
            native_video_width: None,
            native_video_height: None,
            native_fps: None,
            position_secs: 0.0,
            duration_secs: 0.0,
            demuxer_cache_duration: 0.0,
            last_nonzero_volume: 100.0,
            seeking_pos: None,
            drag_origin_pos: None,
            seek_snapped_back: false,
            pending_seek_target: None,
            seek_debounce_deadline: None,
            seek_in_flight: false,
            seek_lock_until: 0.0,
            seek_accum_secs: 0,
            seek_feedback_text: None,
            seek_feedback_start: 0.0,
            seek_feedback_hold_until: 0.0,
            seek_feedback_until: 0.0,
            volume_feedback_until: 0.0,
            volume_dragging: false,
            last_interaction_time: 0.0,
            center_pulse_until: 0.0,
            was_fullscreen: false,
            queue_drawer_open: false,
            queue_press_candidate: None,
            dragging_queue_index: None,
            drag_grab_offset_y: 0.0,
            drag_target_index: None,
            queue_drag_pointer_y: 0.0,
            queue_drag_session: 0,
            ep_preview_hovered: false,
            thumb_capture_done: false,
            thumb_capture_attempts: 0,
            next_thumb_attempt_pos: 1.0,
            last_paused_for_icon: false,
            play_pause_anim_start: None,
        }
    }

    pub fn mpv_lib(&self) -> Option<Arc<MpvLibrary>> {
        self.gl_state
            .as_ref()
            .and_then(|s| s.lock().ok())
            .map(|s| Arc::clone(&s.lib))
    }

    pub fn take_captured_thumbnail(&mut self) -> Option<(String, [usize; 2], Vec<u8>)> {
        let infohash = self.current_infohash.as_ref()?.clone();
        let state_arc = self.gl_state.as_ref()?;
        let Ok(mut state) = state_arc.lock() else {
            return None;
        };
        let rgba = state.captured_thumb.take()?;
        self.thumb_capture_done = true;
        Some((infohash, [THUMB_W as usize, THUMB_H as usize], rgba))
    }

    pub fn set_default_resolution(&mut self, key: &str) {
        self.preferred_default_resolution = ResolutionPreset::from_key(key);
    }

    pub fn is_queue_drawer_open(&self) -> bool {
        self.queue_drawer_open
    }

    fn reset_queue_drag_state(&mut self) {
        self.queue_press_candidate = None;
        self.dragging_queue_index = None;
        self.drag_grab_offset_y = 0.0;
        self.drag_target_index = None;
    }

    pub fn close_queue_drawer(&mut self) {
        self.queue_drawer_open = false;
        self.reset_queue_drag_state();
    }

    pub fn is_loop_enabled(&self) -> bool {
        self.loop_enabled
    }

    pub fn is_autoplay_enabled(&self) -> bool {
        self.autoplay_enabled
    }

    pub fn take_eof_reached(&mut self) -> bool {
        std::mem::take(&mut self.eof_reached)
    }

    fn mark_eof_reached(&mut self) {
        if !self.awaiting_load_ack && !self.loop_enabled && !self.eof_notified_for_load {
            self.eof_reached = true;
            self.eof_notified_for_load = true;
        }
    }

    pub fn source_aspect_ratio(&self) -> Option<f32> {
        match (self.native_video_width, self.native_video_height) {
            (Some(w), Some(h)) if w > 0 && h > 0 => Some(w as f32 / h as f32),
            _ => None,
        }
    }

    pub fn available_resolutions(&self) -> Vec<ResolutionPreset> {
        available_resolutions_for(self.native_video_height, self.native_fps)
    }

    fn init_mpv(exe_dir: &Path, egui_ctx: &egui::Context) -> Result<MpvGlState, String> {
        let lib = MpvLibrary::load_from_dir(exe_dir)?;
        unsafe {
            let handle = lib.create();
            if handle.is_null() {
                return Err("mpv_create returned null".to_owned());
            }

            if let Err(err) = apply_default_mpv_options(&lib, handle) {
                lib.terminate_destroy(handle);
                return Err(err);
            }

            if let Err(err) = lib.initialize(handle) {
                lib.terminate_destroy(handle);
                return Err(format!("mpv_initialize failed: {err}"));
            }

            let _ = lib.observe_property(handle, 1, "time-pos", MPV_FORMAT_DOUBLE);
            let _ = lib.observe_property(handle, 2, "duration", MPV_FORMAT_DOUBLE);
            let _ = lib.observe_property(handle, 3, "pause", MPV_FORMAT_FLAG);
            let _ = lib.observe_property(handle, 4, "volume", MPV_FORMAT_DOUBLE);
            let _ = lib.observe_property(handle, 5, "speed", MPV_FORMAT_DOUBLE);
            let _ = lib.observe_property(handle, 6, "core-idle", MPV_FORMAT_FLAG);
            let _ = lib.observe_property(handle, 7, "paused-for-cache", MPV_FORMAT_FLAG);
            let _ = lib.observe_property(handle, 8, "track-list/count", MPV_FORMAT_INT64);
            let _ = lib.observe_property(handle, 9, "sid", MPV_FORMAT_STRING);
            let _ = lib.observe_property(handle, 10, "video-params/h", MPV_FORMAT_INT64);
            let _ = lib.observe_property(handle, 11, "video-params/w", MPV_FORMAT_INT64);
            let _ = lib.observe_property(handle, 12, "container-fps", MPV_FORMAT_DOUBLE);
            let _ = lib.observe_property(handle, 13, "demuxer-cache-duration", MPV_FORMAT_DOUBLE);
            // With `keep-open=yes` in MPV_DEFAULT_OPTIONS, libmpv pauses at the final frame
            // instead of closing the file, so MPV_EVENT_END_FILE never fires on natural EOF.
            // Observing `eof-reached` alongside MPV_EVENT_END_FILE ensures Autoplay always triggers.
            let _ = lib.observe_property(handle, 14, "eof-reached", MPV_FORMAT_FLAG);
            let _ = lib.observe_property(handle, 15, "aid", MPV_FORMAT_STRING);

            let render_ctx = match lib.create_opengl_render_context(handle) {
                Ok(ctx) => ctx,
                Err(err) => {
                    lib.terminate_destroy(handle);
                    return Err(format!("mpv_render_context_create failed: {err}"));
                }
            };

            let mut signal = Box::new(RepaintSignal {
                needs_redraw: AtomicBool::new(true),
                ctx: egui_ctx.clone(),
            });
            let signal_ptr = ptr::from_mut(signal.as_mut()).cast::<c_void>();
            lib.render_set_update_callback(render_ctx, Some(on_mpv_render_update), signal_ptr);

            Ok(MpvGlState {
                lib,
                handle,
                render_ctx,
                signal,
                fbo: None,
                color_tex: None,
                fbo_size: (0, 0),
                thumb_fbo: None,
                thumb_tex: None,
                capture_thumb_requested: AtomicBool::new(false),
                captured_thumb: None,
                clear_fbo: AtomicBool::new(true),
                awaiting_new_file: AtomicBool::new(false),
                has_rendered_first_frame: AtomicBool::new(false),
            })
        }
    }

    pub fn load_url(&mut self, url: &str, title: String, infohash: Option<String>) {
        self.current_url = Some(url.to_owned());
        self.current_infohash = infohash;
        self.current_title = title;
        self.thumb_capture_done = false;
        self.thumb_capture_attempts = 0;
        self.next_thumb_attempt_pos = 1.0;
        self.reset_queue_drag_state();
        self.ep_preview_hovered = false;
        self.playback_error = None;
        self.load_seq = self.load_seq.wrapping_add(1).max(1);
        self.awaiting_load_ack = true;
        self.position_secs = 0.0;
        self.duration_secs = 0.0;
        self.demuxer_cache_duration = 0.0;
        self.paused = false;
        self.last_paused_for_icon = false;
        self.play_pause_anim_start = None;
        self.paused_for_cache = false;
        self.core_idle = true;
        self.eof_reached = false;
        self.eof_notified_for_load = false;
        self.subtitle_tracks.clear();
        self.active_sid = None;
        self.last_subtitle_sid = None;
        self.audio_tracks.clear();
        self.active_aid = None;
        self.active_resolution = ResolutionPreset::Original;
        self.default_resolution_applied = false;
        self.native_video_width = None;
        self.native_video_height = None;
        self.native_fps = None;
        self.seeking_pos = None;
        self.drag_origin_pos = None;
        self.seek_snapped_back = false;
        self.pending_seek_target = None;
        self.seek_debounce_deadline = None;
        self.seek_in_flight = false;
        self.seek_lock_until = 0.0;
        self.seek_accum_secs = 0;
        self.seek_feedback_text = None;
        self.seek_feedback_start = 0.0;
        self.seek_feedback_hold_until = 0.0;
        self.seek_feedback_until = 0.0;
        self.volume_feedback_until = 0.0;
        self.volume_dragging = false;

        if let Some(state_arc) = &self.gl_state
            && let Ok(mut state) = state_arc.lock()
        {
            state.has_rendered_first_frame.store(false, Ordering::Release);
            state.awaiting_new_file.store(true, Ordering::Release);
            state.clear_fbo.store(true, Ordering::Release);
            state.capture_thumb_requested.store(false, Ordering::Release);
            state.captured_thumb = None;
            unsafe {
                let _ = state
                    .lib
                    .set_property_flag_async(state.handle, 0, "pause", false);
                let _ = state
                    .lib
                    .set_property_string_async(state.handle, 0, "vf", "");
                let _ = state
                    .lib
                    .set_property_string_async(state.handle, 0, "hwdec", "auto-safe");
                let _ = state.lib.set_property_string_async(
                    state.handle,
                    0,
                    "loop-file",
                    if self.loop_enabled { "inf" } else { "no" },
                );
                if let Err(err) = state.lib.command_async(
                    state.handle,
                    self.load_seq,
                    &["loadfile", url, "replace"],
                ) {
                    self.awaiting_load_ack = false;
                    self.init_error = Some(format!("mpv loadfile failed: {err}"));
                } else {
                    self.init_error = None;
                }
            }
        }
    }

    pub fn stop(&mut self) {
        self.current_url = None;
        self.current_infohash = None;
        self.current_title.clear();
        self.thumb_capture_done = false;
        self.thumb_capture_attempts = 0;
        self.queue_drawer_open = false;
        self.reset_queue_drag_state();
        self.ep_preview_hovered = false;
        self.playback_error = None;
        self.load_seq = self.load_seq.wrapping_add(1).max(1);
        self.awaiting_load_ack = false;
        self.was_fullscreen = false;
        self.position_secs = 0.0;
        self.duration_secs = 0.0;
        self.paused = false;
        self.last_paused_for_icon = false;
        self.play_pause_anim_start = None;
        self.paused_for_cache = false;
        self.core_idle = false;
        self.eof_reached = false;
        self.eof_notified_for_load = false;
        self.subtitle_tracks.clear();
        self.active_sid = None;
        self.last_subtitle_sid = None;
        self.audio_tracks.clear();
        self.active_aid = None;
        self.active_resolution = ResolutionPreset::Original;
        self.default_resolution_applied = false;
        self.native_video_width = None;
        self.native_video_height = None;
        self.native_fps = None;
        self.seeking_pos = None;
        self.pending_seek_target = None;
        self.seek_debounce_deadline = None;
        self.seek_in_flight = false;
        self.seek_lock_until = 0.0;
        self.seek_feedback_text = None;

        if let Some(state_arc) = &self.gl_state
            && let Ok(mut state) = state_arc.lock()
        {
            state.has_rendered_first_frame.store(false, Ordering::Release);
            state.awaiting_new_file.store(false, Ordering::Release);
            state.clear_fbo.store(true, Ordering::Release);
            state.capture_thumb_requested.store(false, Ordering::Release);
            state.captured_thumb = None;
            unsafe {
                let _ = state
                    .lib
                    .set_property_string_async(state.handle, 0, "vf", "");
                let _ = state
                    .lib
                    .set_property_string_async(state.handle, 0, "hwdec", "auto-safe");
                let _ = state.lib.command_async(state.handle, 0, &["stop"]);
            }
        }
    }

    fn drain_mpv_events(&mut self) {
        let Some(state_arc) = &self.gl_state else {
            return;
        };
        let mut refresh_tracks = false;
        let mut refresh_video_params = false;
        let mut saw_eof = false;
        {
            let Ok(state) = state_arc.lock() else {
                return;
            };
            unsafe {
                loop {
                    let ev_ptr = state.lib.wait_event(state.handle, 0.0);
                    if ev_ptr.is_null() {
                        break;
                    }
                    let ev = &*ev_ptr;
                    if ev.event_id == MPV_EVENT_NONE {
                        break;
                    }
                    match ev.event_id {
                        MPV_EVENT_COMMAND_REPLY if ev.reply_userdata == self.load_seq => {
                            self.awaiting_load_ack = false;
                            if ev.error < 0 {
                                state.awaiting_new_file.store(false, Ordering::Release);
                                self.playback_error = Some(format!(
                                    "mpv loadfile error: {}",
                                    state.lib.error_string(ev.error)
                                ));
                            } else if self.native_video_height.is_none() {
                                refresh_video_params = true;
                            }
                        }
                        MPV_EVENT_END_FILE if !self.awaiting_load_ack && !ev.data.is_null() => {
                            let ef = &*ev.data.cast::<MpvEventEndFile>();
                            if ef.reason == MPV_END_FILE_REASON_ERROR {
                                state.awaiting_new_file.store(false, Ordering::Release);
                                let err_msg = state.lib.error_string(ef.error);
                                tracing::warn!(
                                    error = %err_msg,
                                    code = ef.error,
                                    "mpv playback ended with error"
                                );
                                self.playback_error = Some(format!("Playback error: {err_msg}"));
                            } else if ef.reason == MPV_END_FILE_REASON_EOF
                                && !self.awaiting_load_ack
                            {
                                saw_eof = true;
                            }
                        }
                        MPV_EVENT_FILE_LOADED if !self.awaiting_load_ack => {
                            state.awaiting_new_file.store(false, Ordering::Release);
                            refresh_tracks = true;
                            refresh_video_params = true;
                        }
                        MPV_EVENT_PLAYBACK_RESTART if !self.awaiting_load_ack => {
                            state.awaiting_new_file.store(false, Ordering::Release);
                            if self.seek_in_flight && self.seek_debounce_deadline.is_none() {
                                self.seek_in_flight = false;
                                self.pending_seek_target = None;
                                self.seek_lock_until = 0.0;
                            }
                        }
                        MPV_EVENT_PROPERTY_CHANGE if !ev.data.is_null() => {
                            let prop = &*ev.data.cast::<MpvEventProperty>();
                            if prop.name.is_null() || prop.data.is_null() {
                                continue;
                            }
                            let name = CStr::from_ptr(prop.name).to_string_lossy();
                            match (name.as_ref(), prop.format) {
                                ("time-pos", MPV_FORMAT_DOUBLE) if !self.awaiting_load_ack => {
                                    let pos = *prop.data.cast::<f64>();
                                    if pos.is_finite() && pos >= 0.0 {
                                        self.position_secs = pos;
                                    }
                                }
                                ("duration", MPV_FORMAT_DOUBLE) if !self.awaiting_load_ack => {
                                    let dur = *prop.data.cast::<f64>();
                                    if dur.is_finite() && dur >= 0.0 {
                                        self.duration_secs = dur;
                                    }
                                }
                                ("pause", MPV_FORMAT_FLAG) => {
                                    let flag = *prop.data.cast::<c_int>();
                                    self.paused = flag != 0;
                                }
                                ("volume", MPV_FORMAT_DOUBLE) => {
                                    let vol = *prop.data.cast::<f64>();
                                    if vol.is_finite() {
                                        let clamped = vol.clamp(0.0, 100.0);
                                        self.volume = clamped;
                                        if clamped > 0.5 {
                                            self.last_nonzero_volume = clamped;
                                        }
                                    }
                                }
                                ("speed", MPV_FORMAT_DOUBLE) => {
                                    let spd = *prop.data.cast::<f64>();
                                    if spd.is_finite() && spd > 0.0 {
                                        self.speed = spd;
                                    }
                                }
                                ("core-idle", MPV_FORMAT_FLAG) => {
                                    let flag = *prop.data.cast::<c_int>();
                                    self.core_idle = flag != 0;
                                }
                                ("paused-for-cache", MPV_FORMAT_FLAG) => {
                                    let flag = *prop.data.cast::<c_int>();
                                    self.paused_for_cache = flag != 0;
                                }
                                ("eof-reached", MPV_FORMAT_FLAG) if !self.awaiting_load_ack => {
                                    if *prop.data.cast::<c_int>() != 0 {
                                        saw_eof = true;
                                    }
                                }
                                ("track-list/count", MPV_FORMAT_INT64)
                                    if !self.awaiting_load_ack =>
                                {
                                    refresh_tracks = true;
                                }
                                ("sid", MPV_FORMAT_STRING) => {
                                    let c_str_ptr = *prop.data.cast::<*const c_char>();
                                    if !c_str_ptr.is_null() {
                                        let sid_str = CStr::from_ptr(c_str_ptr).to_string_lossy();
                                        self.active_sid = sid_str.trim().parse::<i64>().ok();
                                        for track in &mut self.subtitle_tracks {
                                            track.selected = Some(track.id) == self.active_sid;
                                        }
                                    }
                                }
                                ("aid", MPV_FORMAT_STRING) => {
                                    let c_str_ptr = *prop.data.cast::<*const c_char>();
                                    if !c_str_ptr.is_null() {
                                        let aid_str = CStr::from_ptr(c_str_ptr).to_string_lossy();
                                        self.active_aid = aid_str.trim().parse::<i64>().ok();
                                        for track in &mut self.audio_tracks {
                                            track.selected = Some(track.id) == self.active_aid;
                                        }
                                    }
                                }
                                ("video-params/h", MPV_FORMAT_INT64)
                                    if !self.awaiting_load_ack =>
                                {
                                    let h = *prop.data.cast::<i64>();
                                    // Latch native height once per file before any vf scale filter runs.
                                    if self.native_video_height.is_none() && h > 0 {
                                        self.native_video_height = Some(h);
                                    }
                                }
                                ("video-params/w", MPV_FORMAT_INT64)
                                    if !self.awaiting_load_ack =>
                                {
                                    let w = *prop.data.cast::<i64>();
                                    if self.native_video_width.is_none() && w > 0 {
                                        self.native_video_width = Some(w);
                                    }
                                }
                                ("container-fps", MPV_FORMAT_DOUBLE)
                                    if !self.awaiting_load_ack =>
                                {
                                    let fps = *prop.data.cast::<f64>();
                                    if self.native_fps.is_none() && fps.is_finite() && fps > 0.0 {
                                        self.native_fps = Some(fps);
                                    }
                                }
                                ("demuxer-cache-duration", MPV_FORMAT_DOUBLE)
                                    if !self.awaiting_load_ack =>
                                {
                                    let cached = *prop.data.cast::<f64>();
                                    if cached.is_finite() && cached >= 0.0 {
                                        self.demuxer_cache_duration = cached;
                                    }
                                }
                                _ => {}
                            }
                        }
                        _ => {}
                    }
                }
                if refresh_video_params {
                    if self.native_video_height.is_none()
                        && let Some(h_str) =
                            state.lib.get_property_string(state.handle, "video-params/h")
                        && let Ok(h) = h_str.trim().parse::<i64>()
                        && h > 0
                    {
                        self.native_video_height = Some(h);
                    }
                    if self.native_video_width.is_none()
                        && let Some(w_str) =
                            state.lib.get_property_string(state.handle, "video-params/w")
                        && let Ok(w) = w_str.trim().parse::<i64>()
                        && w > 0
                    {
                        self.native_video_width = Some(w);
                    }
                    if self.native_fps.is_none()
                        && let Some(fps_str) =
                            state.lib.get_property_string(state.handle, "container-fps")
                        && let Ok(fps) = fps_str.trim().parse::<f64>()
                        && fps.is_finite()
                        && fps > 0.0
                    {
                        self.native_fps = Some(fps);
                    }
                }
                if refresh_tracks
                    && let Some(raw_json) = state.lib.get_property_string(state.handle, "track-list")
                {
                    let (tracks, selected) = parse_subtitle_tracks(&raw_json);
                    self.subtitle_tracks = tracks;
                    if selected.is_some() {
                        self.active_sid = selected;
                    }
                    let (audio_tracks, selected_aid) = parse_audio_tracks(&raw_json);
                    self.audio_tracks = audio_tracks;
                    if selected_aid.is_some() {
                        self.active_aid = selected_aid;
                    } else if self.active_aid.is_none() && self.audio_tracks.len() == 1 {
                        self.active_aid = Some(self.audio_tracks[0].id);
                        self.audio_tracks[0].selected = true;
                    }
                }
            }
        }

        if saw_eof {
            self.mark_eof_reached();
        }

        if self.native_video_height.is_some() && !self.default_resolution_applied {
            self.default_resolution_applied = true;
            let available = self.available_resolutions();
            let target = clamp_resolution(self.preferred_default_resolution, &available);
            if target != self.active_resolution {
                self.apply_resolution(target);
            }
        }
    }

    pub fn toggle_loop(&mut self) {
        let next = !self.loop_enabled;
        self.loop_enabled = next;
        if let Some(state_arc) = &self.gl_state
            && let Ok(state) = state_arc.lock()
        {
            unsafe {
                let _ = state.lib.set_property_string_async(
                    state.handle,
                    0,
                    "loop-file",
                    if next { "inf" } else { "no" },
                );
            }
        }
    }

    fn select_audio_track(&mut self, aid: i64) {
        if self.active_aid == Some(aid) {
            return;
        }
        self.active_aid = Some(aid);
        let mut label = format!("Track {aid}");
        let mut language = String::new();
        let mut codec = String::new();
        for track in &mut self.audio_tracks {
            track.selected = track.id == aid;
            if track.selected {
                label = track.display_label();
                language = track.lang.clone().unwrap_or_default();
                codec = track.codec.clone().unwrap_or_default();
            }
        }
        if let Some(state_arc) = &self.gl_state
            && let Ok(state) = state_arc.lock()
        {
            let val = aid.to_string();
            unsafe {
                let _ = state
                    .lib
                    .set_property_string_async(state.handle, 0, "aid", &val);
            }
        }
        tracing::debug!(
            track_id = aid,
            label = %label,
            language = %language,
            codec = %codec,
            "Audio track changed"
        );
    }

    fn select_subtitle(&mut self, sid: Option<i64>) {
        self.active_sid = sid;
        if let Some(id) = sid {
            self.last_subtitle_sid = Some(id);
        }
        for track in &mut self.subtitle_tracks {
            track.selected = Some(track.id) == sid;
        }
        if let Some(state_arc) = &self.gl_state
            && let Ok(state) = state_arc.lock()
        {
            let val = sid.map_or_else(|| "no".to_owned(), |id| id.to_string());
            unsafe {
                let _ = state
                    .lib
                    .set_property_string_async(state.handle, 0, "sid", &val);
            }
        }
    }

    fn toggle_subtitles(&mut self) {
        if let Some(current) = self.active_sid {
            self.last_subtitle_sid = Some(current);
            self.select_subtitle(None);
        } else {
            let target = self
                .last_subtitle_sid
                .filter(|id| self.subtitle_tracks.iter().any(|t| t.id == *id))
                .or_else(|| self.subtitle_tracks.first().map(|t| t.id));
            if let Some(sid) = target {
                self.select_subtitle(Some(sid));
            }
        }
    }

    fn load_external_subtitle(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("Subtitle Files", &["srt", "ass", "ssa", "vtt"])
            .pick_file()
        else {
            return;
        };
        let path_str = path.to_string_lossy().into_owned();
        if let Some(state_arc) = &self.gl_state
            && let Ok(state) = state_arc.lock()
        {
            unsafe {
                let _ = state
                    .lib
                    .command_async(state.handle, 0, &["sub-add", &path_str, "select"]);
            }
        }
    }

    pub fn apply_resolution(&mut self, preset: ResolutionPreset) {
        let effective = if self.native_video_height.is_some() {
            clamp_resolution(preset, &self.available_resolutions())
        } else {
            preset
        };
        self.active_resolution = effective;
        let hwdec = if effective == ResolutionPreset::Original {
            "auto-safe"
        } else {
            "auto-copy"
        };
        if let Some(state_arc) = &self.gl_state
            && let Ok(state) = state_arc.lock()
        {
            unsafe {
                if effective == ResolutionPreset::Original {
                    let _ = state.lib.set_property_string_async(
                        state.handle,
                        0,
                        "vf",
                        effective.mpv_vf(),
                    );
                    let _ = state.lib.set_property_string_async(
                        state.handle,
                        0,
                        "hwdec",
                        hwdec,
                    );
                } else {
                    // Software scale filters require CPU-readable frames (`auto-copy` hwdec).
                    let _ = state.lib.set_property_string_async(
                        state.handle,
                        0,
                        "hwdec",
                        hwdec,
                    );
                    let _ = state.lib.set_property_string_async(
                        state.handle,
                        0,
                        "vf",
                        effective.mpv_vf(),
                    );
                }
            }
        }
        tracing::info!(
            resolution = effective.label(),
            vf = effective.mpv_vf(),
            hwdec,
            "Resolution switched to {}",
            effective.label()
        );
    }

    pub fn toggle_pause(&mut self) {
        if let Some(state_arc) = &self.gl_state
            && let Ok(state) = state_arc.lock()
        {
            let next = !self.paused;
            unsafe {
                let _ = state
                    .lib
                    .set_property_flag_async(state.handle, 0, "pause", next);
            }
            self.paused = next;
        }
    }

    fn toggle_mute(&mut self) {
        if let Some(state_arc) = &self.gl_state
            && let Ok(state) = state_arc.lock()
        {
            if self.muted || self.volume <= 0.5 {
                let restore = if self.last_nonzero_volume > 0.5 {
                    self.last_nonzero_volume
                } else {
                    100.0
                };
                self.muted = false;
                self.volume = restore;
                unsafe {
                    let _ = state
                        .lib
                        .set_property_double_async(state.handle, 0, "volume", restore);
                    let _ = state
                        .lib
                        .set_property_flag_async(state.handle, 0, "mute", false);
                }
            } else {
                self.last_nonzero_volume = self.volume;
                self.muted = true;
                unsafe {
                    let _ = state
                        .lib
                        .set_property_flag_async(state.handle, 0, "mute", true);
                }
            }
        }
    }

    fn set_volume(&mut self, vol: f64) {
        let clamped = vol.clamp(0.0, 100.0);
        if let Some(state_arc) = &self.gl_state
            && let Ok(state) = state_arc.lock()
        {
            self.volume = clamped;
            if clamped > 0.5 {
                self.last_nonzero_volume = clamped;
            }
            unsafe {
                let _ = state
                    .lib
                    .set_property_double_async(state.handle, 0, "volume", clamped);
                if clamped <= 0.5 {
                    if !self.muted {
                        self.muted = true;
                        let _ = state
                            .lib
                            .set_property_flag_async(state.handle, 0, "mute", true);
                    }
                } else if self.muted {
                    self.muted = false;
                    let _ = state
                        .lib
                        .set_property_flag_async(state.handle, 0, "mute", false);
                }
            }
        }
    }

    fn queue_seek_delta(&mut self, delta_secs: f64, now: f64) {
        if self.duration_secs <= 0.0 {
            self.dispatch_seek_relative_async(delta_secs, now);
        } else {
            let dur = self.duration_secs.max(0.0);
            let base = self.pending_seek_target.unwrap_or(self.position_secs);
            let target = (base + delta_secs).clamp(0.0, dur);
            self.pending_seek_target = Some(target);
            self.seek_debounce_deadline = Some(now + 0.300);
            self.seek_in_flight = false;
        }
        if self.seek_feedback_text.is_none() || now >= self.seek_feedback_until {
            self.seek_feedback_start = now;
            self.seek_accum_secs = 0;
        }
        self.seek_accum_secs += delta_secs.round() as i32;
        let label = if self.seek_accum_secs > 0 {
            format!("+{}", self.seek_accum_secs)
        } else {
            format!("{}", self.seek_accum_secs)
        };
        self.seek_feedback_text = Some(label);
        self.seek_feedback_hold_until = now + 0.600;
        self.seek_feedback_until = now + 0.750;
    }

    fn dispatch_seek_relative_async(&mut self, delta_secs: f64, now: f64) {
        if let Some(state_arc) = &self.gl_state
            && let Ok(state) = state_arc.lock()
        {
            let delta_str = format!("{delta_secs:.3}");
            unsafe {
                let _ = state.lib.command_async(
                    state.handle,
                    0,
                    &["seek", &delta_str, "relative+keyframes"],
                );
            }
            self.seek_in_flight = true;
            self.seek_lock_until = now + 0.850;
        }
    }

    fn dispatch_seek_async(&mut self, target: f64, now: f64) {
        if let Some(state_arc) = &self.gl_state
            && let Ok(state) = state_arc.lock()
        {
            let target_str = format!("{target:.3}");
            unsafe {
                let _ = state.lib.command_async(
                    state.handle,
                    0,
                    &["seek", &target_str, "absolute+keyframes"],
                );
            }
            self.position_secs = target;
            self.pending_seek_target = Some(target);
            self.seek_in_flight = true;
            self.seek_lock_until = now + 0.850;
            self.seek_accum_secs = 0;
        }
    }

    fn set_speed(&mut self, speed: f64) {
        let clamped = speed.clamp(0.25, 4.0);
        if let Some(state_arc) = &self.gl_state
            && let Ok(state) = state_arc.lock()
        {
            unsafe {
                let _ = state
                    .lib
                    .set_property_double_async(state.handle, 0, "speed", clamped);
            }
            self.speed = clamped;
        }
    }

    /// Renders the full-bleed video viewport with auto-hiding top/bottom gradient overlays.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        is_fullscreen: &mut bool,
        view: PlayerViewContext<'_>,
    ) -> PlayerUiAction {
        let PlayerViewContext {
            popup_mode,
            title,
            media_meta,
            queue,
            ram_stats,
        } = view;
        let mut action = PlayerUiAction::default();
        if self.current_url.is_some() {
            self.drain_mpv_events();
        }

        if !self.thumb_capture_done
            && self.current_infohash.is_some()
            && self.position_secs >= self.next_thumb_attempt_pos
            && let Some(state_arc) = &self.gl_state
            && let Ok(state) = state_arc.lock()
            && state.has_rendered_first_frame.load(Ordering::Acquire)
        {
            state.capture_thumb_requested.store(true, Ordering::Release);
            self.next_thumb_attempt_pos = self.position_secs + 0.6;
            self.thumb_capture_attempts = self.thumb_capture_attempts.saturating_add(1);
            if self.thumb_capture_attempts >= 4 {
                self.thumb_capture_done = true;
            }
        }

        if let Some(err) = &self.init_error {
            ui.colored_label(
                crate::theme::ERROR_RED,
                format!("Video playback unavailable: {err}"),
            );
            return action;
        }

        let Some(state_arc) = self.gl_state.as_ref().map(Arc::clone) else {
            ui.label("libmpv is not initialized.");
            return action;
        };

        let ctx = ui.ctx().clone();
        let now = ctx.input(|i| i.time);
        let was_popup_open = egui::Popup::is_any_open(&ctx);

        if *is_fullscreen && !self.was_fullscreen {
            self.last_interaction_time = now;
        }
        self.was_fullscreen = *is_fullscreen;

        // Keyboard shortcuts (consumed before buttons so Space never triggers focused widgets)
        if !ctx.egui_wants_keyboard_input() {
            let toggle_play = ctx.input_mut(|i| {
                i.consume_key(egui::Modifiers::NONE, egui::Key::Space)
                    || i.consume_key(egui::Modifiers::NONE, egui::Key::K)
            });
            if toggle_play {
                self.toggle_pause();
                self.last_interaction_time = now;
                self.center_pulse_until = now + 0.45;
            }
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::M)) {
                self.toggle_mute();
                self.last_interaction_time = now;
            }
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::C)) {
                self.toggle_subtitles();
                self.last_interaction_time = now;
            }
            let active_idx = queue.iter().position(|e| e.is_playing);
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::ArrowLeft)) {
                if active_idx.is_some_and(|i| i > 0) {
                    action.prev_clicked = true;
                }
                self.last_interaction_time = now;
            }
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::ArrowRight)) {
                if active_idx.is_some_and(|i| i + 1 < queue.len()) {
                    action.next_clicked = true;
                }
                self.last_interaction_time = now;
            }
            if ctx.input(|i| !i.modifiers.ctrl && !i.modifiers.command) {
                if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft)) {
                    self.queue_seek_delta(-10.0, now);
                    self.last_interaction_time = now;
                }
                if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight)) {
                    self.queue_seek_delta(10.0, now);
                    self.last_interaction_time = now;
                }
            }
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::J)) {
                self.queue_seek_delta(-10.0, now);
                self.last_interaction_time = now;
            }
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::L)) {
                self.queue_seek_delta(10.0, now);
                self.last_interaction_time = now;
            }
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp)) {
                self.set_volume(self.volume + 10.0);
                self.volume_feedback_until = now + 1.0;
                self.last_interaction_time = now;
            }
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown)) {
                self.set_volume(self.volume - 10.0);
                self.volume_feedback_until = now + 1.0;
                self.last_interaction_time = now;
            }
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::P)) {
                self.queue_drawer_open = !self.queue_drawer_open;
                self.reset_queue_drag_state();
                self.last_interaction_time = now;
            }
        }

        // Flush debounced arrow/J/L seek once the 120ms burst window settles
        if let Some(deadline) = self.seek_debounce_deadline {
            if now >= deadline {
                self.seek_debounce_deadline = None;
                if let Some(target) = self.pending_seek_target {
                    self.dispatch_seek_async(target, now);
                }
            } else {
                let wait = (deadline - now).max(0.01);
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait));
            }
        }

        // Release seekbar snap-back lock after 500ms if MPV_EVENT_PLAYBACK_RESTART hasn't fired yet
        if self.seek_in_flight && now >= self.seek_lock_until {
            self.seek_in_flight = false;
            self.pending_seek_target = None;
        }

        // Wake overlay controls on any mouse movement, pointer press, or key press
        let had_activity = ctx.input(|i| {
            i.pointer.delta().length_sq() > 0.25
                || i.pointer.any_pressed()
                || i.pointer.any_released()
                || i.events
                    .iter()
                    .any(|e| matches!(e, egui::Event::Key { pressed: true, .. }))
        });
        if had_activity {
            self.last_interaction_time = now;
        }

        // Video viewport + optional slide-in right-side Queue drawer (380px, 180ms ease-out)
        let avail = ui.available_size();
        let drawer_t = ctx.animate_bool_with_time(
            ui.make_persistent_id("yt_queue_drawer_t"),
            !popup_mode && self.queue_drawer_open,
            0.18,
        );
        let ease_t = 1.0 - (1.0 - drawer_t).powi(2);
        let drawer_w = if popup_mode {
            0.0
        } else {
            (380.0 * ease_t).min(avail.x * 0.55)
        };
        let video_w = (avail.x - drawer_w).max(1.0);
        let (full_rect, _) = ui.allocate_exact_size(
            egui::vec2(avail.x.max(1.0), avail.y.max(1.0)),
            egui::Sense::hover(),
        );
        let rect = egui::Rect::from_min_size(
            full_rect.min,
            egui::vec2(video_w, full_rect.height()),
        );
        let drawer_rect = egui::Rect::from_min_max(
            egui::pos2(rect.right(), full_rect.top()),
            full_rect.max,
        );
        let sense = if popup_mode {
            egui::Sense::click_and_drag()
        } else {
            egui::Sense::click()
        };
        let response = ui.interact(rect, ui.make_persistent_id("video_canvas"), sense);

        ui.painter()
            .rect_filled(rect, egui::CornerRadius::ZERO, egui::Color32::BLACK);

        let callback = egui::PaintCallback {
            rect,
            callback: Arc::new(egui_glow::CallbackFn::new(move |info, painter| {
                render_mpv_into_rect(info, painter.gl().as_ref(), &state_arc);
            })),
        };
        ui.painter().add(callback);

        if popup_mode && response.drag_started() {
            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        if popup_mode && response.double_clicked() {
            action.toggle_popup = true;
        } else if response.clicked() {
            if was_popup_open {
                egui::Popup::close_all(&ctx);
                self.last_interaction_time = now;
            } else {
                self.toggle_pause();
                self.last_interaction_time = now;
                self.center_pulse_until = now + 0.45;
            }
        }

        // 4-second Pause Info Overlay trigger (paused, no flyout open, 4000ms idle)
        let pause_idle = now - self.last_interaction_time;
        let show_pause_info = self.paused
            && !popup_mode
            && !was_popup_open
            && self.seeking_pos.is_none()
            && !self.volume_dragging
            && !self.ep_preview_hovered
            && pause_idle >= 4.0;
        let pause_info_fade = if !self.paused {
            ctx.animate_bool_with_time(response.id.with("pause_info_fade"), false, 0.0)
        } else {
            ctx.animate_bool_with_time(response.id.with("pause_info_fade"), show_pause_info, 0.25)
        };
        if self.paused && !popup_mode && !was_popup_open && !show_pause_info {
            let wait = (4.0 - pause_idle).max(0.05);
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait));
        }

        // Auto-hide in both windowed and fullscreen modes after 3000ms of inactivity while playing
        let should_show = (self.paused && !show_pause_info)
            || was_popup_open
            || self.seeking_pos.is_some()
            || self.volume_dragging
            || self.ep_preview_hovered
            || (now - self.last_interaction_time) < 3.0;
        let fade =
            ctx.animate_bool_with_time(response.id.with("controls_fade"), should_show, 0.25);

        if *is_fullscreen && !should_show && fade < 0.05 {
            ctx.set_cursor_icon(egui::CursorIcon::None);
        } else if response.hovered() && should_show {
            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
        }

        // Center buffering spinner + status + live RAM fill indicator
        let first_frame_ready = self
            .gl_state
            .as_ref()
            .and_then(|s| s.lock().ok())
            .is_some_and(|s| s.has_rendered_first_frame.load(Ordering::Acquire));
        let is_buffering = self.current_url.is_some()
            && self.playback_error.is_none()
            && (!first_frame_ready
                || self.paused_for_cache
                || (self.core_idle && !self.paused && self.duration_secs <= 0.0));
        if let Some(err) = &self.playback_error {
            let mid_painter = ctx
                .layer_painter(egui::LayerId::new(
                    egui::Order::Middle,
                    response.id.with("playback_error"),
                ))
                .with_clip_rect(rect);
            mid_painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                err,
                egui::FontId::proportional(14.0),
                crate::theme::ERROR_RED,
            );
        } else if is_buffering {
            let mid_painter = ctx
                .layer_painter(egui::LayerId::new(
                    egui::Order::Middle,
                    response.id.with("buffering_spinner"),
                ))
                .with_clip_rect(rect);
            let center = rect.center();
            draw_loading_spinner(&mid_painter, center - egui::vec2(0.0, 14.0), 16.0, now);
            let status_label = if !first_frame_ready {
                "Connecting to peer..."
            } else {
                "Buffering..."
            };
            mid_painter.text(
                center + egui::vec2(0.0, 16.0),
                egui::Align2::CENTER_CENTER,
                status_label,
                egui::FontId::proportional(13.5),
                egui::Color32::from_rgb(0xE0, 0xE0, 0xE0),
            );
            if let Some((cached, cap)) = ram_stats {
                let frac = if cap > 0 {
                    (cached as f32 / cap as f32).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let bar_w = 136.0;
                let bar_rect = egui::Rect::from_center_size(
                    center + egui::vec2(0.0, 36.0),
                    egui::vec2(bar_w, 4.0),
                );
                mid_painter.rect_filled(
                    bar_rect,
                    egui::CornerRadius::same(2),
                    egui::Color32::from_rgba_unmultiplied(255, 255, 255, 50),
                );
                if frac > 0.0 {
                    let fill_rect = egui::Rect::from_min_size(
                        bar_rect.min,
                        egui::vec2((bar_w * frac).max(3.0), 4.0),
                    );
                    mid_painter.rect_filled(
                        fill_rect,
                        egui::CornerRadius::same(2),
                        crate::theme::SHARING_GREEN_HOVER,
                    );
                }
                mid_painter.text(
                    center + egui::vec2(0.0, 50.0),
                    egui::Align2::CENTER_CENTER,
                    format!("RAM: {} / {}", format_bytes(cached), format_bytes(cap)),
                    egui::FontId::proportional(11.0),
                    crate::theme::TEXT_SECONDARY,
                );
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        }

        // Center Play/Pause pulse feedback
        if now < self.center_pulse_until {
            let t = ((self.center_pulse_until - now) / 0.45).clamp(0.0, 1.0) as f32;
            let mid_painter = ctx
                .layer_painter(egui::LayerId::new(
                    egui::Order::Middle,
                    response.id.with("center_pulse"),
                ))
                .with_clip_rect(rect);
            let radius = 26.0 + (1.0 - t) * 10.0;
            mid_painter.circle_filled(
                rect.center(),
                radius,
                egui::Color32::from_rgba_unmultiplied(0, 0, 0, (140.0 * t) as u8),
            );
            let icon_col = egui::Color32::from_rgba_unmultiplied(255, 255, 255, (235.0 * t) as u8);
            if self.paused {
                crate::theme::draw_pause_icon(&mid_painter, rect.center(), 20.0, icon_col);
            } else {
                crate::theme::draw_play_icon(&mid_painter, rect.center(), 20.0, icon_col);
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        }

        // Center accumulated seek feedback (-30 / +30): 150ms fade-in, 600ms hold, 150ms fade-out
        if now < self.seek_feedback_until
            && let Some(label) = &self.seek_feedback_text
        {
            let fade_in = ((now - self.seek_feedback_start) / 0.15).clamp(0.0, 1.0);
            let fade_out = if now > self.seek_feedback_hold_until {
                ((self.seek_feedback_until - now) / 0.15).clamp(0.0, 1.0)
            } else {
                1.0
            };
            let t = (fade_in.min(fade_out)) as f32;
            let mid_painter = ctx
                .layer_painter(egui::LayerId::new(
                    egui::Order::Middle,
                    response.id.with("seek_feedback"),
                ))
                .with_clip_rect(rect);
            let pill_center = egui::pos2(
                rect.center().x,
                (rect.center().y + 56.0).min(rect.bottom() - 96.0),
            );
            let pill_rect = egui::Rect::from_center_size(pill_center, egui::vec2(72.0, 32.0));
            mid_painter.rect_filled(
                pill_rect,
                egui::CornerRadius::same(16),
                egui::Color32::from_rgba_unmultiplied(20, 20, 20, (235.0 * t) as u8),
            );
            mid_painter.text(
                pill_rect.center(),
                egui::Align2::CENTER_CENTER,
                label,
                egui::FontId::proportional(15.0),
                egui::Color32::from_rgba_unmultiplied(255, 255, 255, (255.0 * t) as u8),
            );
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        } else if self.seek_feedback_text.is_some() {
            self.seek_feedback_text = None;
            self.seek_accum_secs = 0;
        }

        // Brief transient on-screen volume feedback bar (Up/Down arrow keys)
        if now < self.volume_feedback_until {
            let t = ((self.volume_feedback_until - now) / 0.20).clamp(0.0, 1.0) as f32;
            let mid_painter = ctx
                .layer_painter(egui::LayerId::new(
                    egui::Order::Middle,
                    response.id.with("volume_feedback"),
                ))
                .with_clip_rect(rect);
            let bar_center = egui::pos2(rect.center().x, (rect.top() + 64.0).min(rect.center().y));
            let pill_rect = egui::Rect::from_center_size(bar_center, egui::vec2(176.0, 34.0));
            mid_painter.rect_filled(
                pill_rect,
                egui::CornerRadius::same(17),
                egui::Color32::from_rgba_unmultiplied(20, 20, 20, (235.0 * t) as u8),
            );
            let vfrac = if self.muted {
                0.0
            } else {
                (self.volume / 100.0).clamp(0.0, 1.0) as f32
            };
            let track = egui::Rect::from_min_size(
                egui::pos2(pill_rect.left() + 18.0, pill_rect.center().y - 2.0),
                egui::vec2(102.0, 4.0),
            );
            mid_painter.rect_filled(
                track,
                egui::CornerRadius::same(2),
                egui::Color32::from_rgba_unmultiplied(109, 109, 110, (179.0 * t) as u8),
            );
            if vfrac > 0.0 {
                mid_painter.rect_filled(
                    egui::Rect::from_min_size(track.min, egui::vec2(track.width() * vfrac, 4.0)),
                    egui::CornerRadius::same(2),
                    egui::Color32::from_rgba_unmultiplied(255, 255, 255, (255.0 * t) as u8),
                );
            }
            let pct = if self.muted {
                "0%".to_owned()
            } else {
                format!("{}%", self.volume.round() as u32)
            };
            mid_painter.text(
                egui::pos2(pill_rect.right() - 26.0, pill_rect.center().y),
                egui::Align2::CENTER_CENTER,
                pct,
                egui::FontId::proportional(12.5),
                egui::Color32::from_rgba_unmultiplied(255, 255, 255, (255.0 * t) as u8),
            );
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        }

        // 4-Second Pause Info Overlay ("You're watching" + 28px bold title + Peer • Format • Size)
        if self.paused && !popup_mode && pause_info_fade > 0.01 {
            let pause_painter = ctx
                .layer_painter(egui::LayerId::new(
                    egui::Order::Middle,
                    response.id.with("pause_info_overlay"),
                ))
                .with_clip_rect(rect);
            pause_painter.rect_filled(
                rect,
                egui::CornerRadius::ZERO,
                egui::Color32::from_rgba_unmultiplied(0, 0, 0, (153.0 * pause_info_fade).round() as u8),
            );
            let pad = (rect.width() * 0.04).clamp(24.0, 56.0);
            let left_x = rect.left() + pad;
            let max_w = (rect.width() - pad * 2.0).max(120.0);
            let alpha = (255.0 * pause_info_fade).round() as u8;
            let dim_col = egui::Color32::from_rgba_unmultiplied(0xB3, 0xB3, 0xB3, alpha);
            let title_col = egui::Color32::from_rgba_unmultiplied(255, 255, 255, alpha);

            let base_y = rect.center().y - 26.0;
            pause_painter.text(
                egui::pos2(left_x, base_y),
                egui::Align2::LEFT_TOP,
                "You're watching",
                egui::FontId::proportional(14.0),
                dim_col,
            );

            let display_title = title.map(format_display_title).unwrap_or_default();
            let mut title_job = egui::text::LayoutJob::simple(
                display_title,
                egui::FontId::proportional(28.0),
                title_col,
                max_w,
            );
            title_job.wrap.max_rows = 2;
            title_job.wrap.break_anywhere = false;
            let title_galley = ctx.fonts_mut(|f| f.layout_job(title_job));
            let title_y = base_y + 24.0;
            let title_h = title_galley.size().y;
            pause_painter.galley(egui::pos2(left_x, title_y), title_galley, title_col);

            if let Some(meta) = media_meta {
                pause_painter.text(
                    egui::pos2(left_x, title_y + title_h + 10.0),
                    egui::Align2::LEFT_TOP,
                    meta,
                    egui::FontId::proportional(14.0),
                    dim_col,
                );
            }
        }

        if fade > 0.01 {
            // Deep multi-stop cinematic top & bottom Netflix gradient scrims on Middle layer
            let scrim_painter = ctx
                .layer_painter(egui::LayerId::new(
                    egui::Order::Middle,
                    response.id.with("scrims"),
                ))
                .with_clip_rect(rect);
            if !popup_mode {
                let top_rect = egui::Rect::from_min_max(
                    rect.min,
                    egui::pos2(rect.right(), (rect.top() + 110.0).min(rect.bottom())),
                );
                paint_vertical_scrim(
                    &scrim_painter,
                    top_rect,
                    egui::Color32::from_black_alpha((179.0 * fade).round() as u8),
                    egui::Color32::TRANSPARENT,
                );
            }
            let bot_height = if popup_mode { 84.0 } else { 200.0 };
            let bot_rect = egui::Rect::from_min_max(
                egui::pos2(rect.left(), (rect.bottom() - bot_height).max(rect.top())),
                rect.max,
            );
            paint_3stop_vertical_scrim(
                &scrim_painter,
                bot_rect,
                egui::Color32::TRANSPARENT,
                egui::Color32::from_black_alpha((108.0 * fade).round() as u8),
                egui::Color32::from_black_alpha((217.0 * fade).round() as u8),
            );

            let mut interacting = self.seeking_pos.is_some() || self.volume_dragging;

            // Clean Top Overlay: only bold ← Back arrow with generous 28px margin (no box/debug pills)
            if !popup_mode {
                let top_area = egui::Area::new(response.id.with("video_top_overlay"))
                    .fixed_pos(rect.min)
                    .order(egui::Order::Foreground)
                    .show(&ctx, |ui| {
                        ui.multiply_opacity(fade);
                        ui.set_width(rect.width());
                        egui::Frame::new()
                            .fill(egui::Color32::TRANSPARENT)
                            .inner_margin(egui::Margin::symmetric(28, 28))
                            .show(ui, |ui| {
                                let (back_resp, scale) = netflix_icon_slot(
                                    ui,
                                    "top_back",
                                    egui::vec2(44.0, 44.0),
                                    &mut interacting,
                                );
                                draw_nf_back_icon(ui.painter(), back_resp.rect.center(), scale);
                                nf_pill_tooltip(ui, &back_resp, "Back", true);
                                if back_resp.clicked() {
                                    action.back_clicked = true;
                                }
                            });
                    });
                if top_area.response.hovered() {
                    interacting = true;
                }
            }

            // Bottom floating overlay bar (punchy red seekbar + spacious vector control bar)
            let bot_area = egui::Area::new(response.id.with("video_bottom_overlay"))
                .fixed_pos(rect.left_bottom())
                .pivot(egui::Align2::LEFT_BOTTOM)
                .order(egui::Order::Foreground)
                .show(&ctx, |ui| {
                    ui.multiply_opacity(fade);
                    ui.set_width(rect.width());
                    let margin = if popup_mode {
                        egui::Margin::symmetric(10, 8)
                    } else {
                        egui::Margin::symmetric(28, 20)
                    };
                    egui::Frame::new()
                        .fill(egui::Color32::TRANSPARENT)
                        .inner_margin(margin)
                        .show(ui, |ui| {
                            if popup_mode {
                                self.draw_popup_transport_bar(
                                    ui,
                                    &mut interacting,
                                    &mut action,
                                );
                            } else {
                                self.draw_transport_bar(
                                    ui,
                                    TransportMeta { title, queue },
                                    &mut interacting,
                                    &mut action,
                                );
                            }
                        });
                });

            if bot_area.response.hovered() || interacting {
                self.last_interaction_time = now;
            }
        }

        if !self.paused && should_show {
            let remaining = (3.0 - (now - self.last_interaction_time)).max(0.05);
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(remaining));
        }

        if drawer_w > 1.0 {
            ui.scope_builder(egui::UiBuilder::new().max_rect(drawer_rect), |ui| {
                ui.set_clip_rect(drawer_rect);
                self.draw_yt_queue_drawer(ui, drawer_rect, queue, &mut action);
            });
        }

        action
    }

    fn draw_transport_bar(
        &mut self,
        ui: &mut egui::Ui,
        meta: TransportMeta<'_>,
        interacting: &mut bool,
        action: &mut PlayerUiAction,
    ) {
        let TransportMeta { title, queue } = meta;
        let vol_id = ui.make_persistent_id("netflix_vol_hover");
        let prev_vol_open = ui
            .ctx()
            .data(|d| d.get_temp::<bool>(vol_id))
            .unwrap_or(false);
        let has_known_duration = self.duration_secs > 0.0;
        let dur = self.duration_secs.max(0.1);
        let current_val = self.seeking_pos.unwrap_or(self.position_secs).clamp(0.0, dur);
        let display_val = if !has_known_duration {
            self.position_secs.max(0.0)
        } else if self.seek_snapped_back {
            self.drag_origin_pos.unwrap_or(self.position_secs)
        } else {
            self.seeking_pos
                .or(self.pending_seek_target)
                .unwrap_or(self.position_secs)
        };
        let elapsed_text = if !has_known_duration && self.position_secs <= 0.0 {
            "0:00".to_owned()
        } else {
            format_elapsed_time(display_val)
        };
        let remaining_text = if !has_known_duration {
            "--:--".to_owned()
        } else {
            format_remaining_time((self.duration_secs - display_val).max(0.0))
        };
        let timer_col = egui::Color32::from_rgb(0xE5, 0xE5, 0xE5);

        // Row 1: [Elapsed Time] — 12px gap — [Scrubber Bar] — 12px gap — [Remaining Time]
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let time_w = 68.0;
            let gap = 12.0;
            let (left_time_rect, _) =
                ui.allocate_exact_size(egui::vec2(time_w, 22.0), egui::Sense::hover());
            ui.painter().text(
                left_time_rect.right_center(),
                egui::Align2::RIGHT_CENTER,
                elapsed_text,
                egui::FontId::monospace(13.0),
                timer_col,
            );
            ui.add_space(gap);

            let seek_width = (ui.available_width() - time_w - gap).max(80.0);
            let (seek_rect, seek_resp) = ui.allocate_exact_size(
                egui::vec2(seek_width, 22.0),
                egui::Sense::click_and_drag(),
            );
            let active_track = seek_resp.hovered() || seek_resp.dragged();
            let hover_t = ui.ctx().animate_bool_with_time(
                seek_resp.id.with("seek_hover"),
                active_track,
                0.15,
            );
            if active_track {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                *interacting = true;
            }

            let track_h = 5.0 + hover_t * 3.0;
            let bar_rect = egui::Rect::from_center_size(
                seek_rect.center(),
                egui::vec2(seek_rect.width(), track_h),
            );

            if seek_resp.drag_started() {
                self.drag_origin_pos = Some(self.position_secs);
                self.seek_snapped_back = false;
            }

            let mut target_seek: Option<f64> = None;
            if has_known_duration
                && (seek_resp.dragged() || seek_resp.clicked())
                && let Some(pos) = seek_resp.interact_pointer_pos()
            {
                let frac =
                    ((pos.x - bar_rect.left()) / bar_rect.width().max(1.0)).clamp(0.0, 1.0);
                let t = f64::from(frac) * dur;
                if seek_resp.dragged() {
                    if (pos.y - bar_rect.center().y).abs() > 120.0 {
                        self.seek_snapped_back = true;
                        self.seeking_pos = None;
                    } else if !self.seek_snapped_back {
                        self.seeking_pos = Some(t);
                    }
                } else {
                    target_seek = Some(t);
                }
            }
            if seek_resp.drag_stopped() {
                if self.seek_snapped_back || !has_known_duration {
                    self.seek_snapped_back = false;
                    self.drag_origin_pos = None;
                    self.seeking_pos = None;
                } else {
                    target_seek = self.seeking_pos.take().or(Some(current_val));
                    self.drag_origin_pos = None;
                }
            }

            if let Some(target) = target_seek {
                let now = ui.ctx().input(|i| i.time);
                self.seek_debounce_deadline = None;
                self.dispatch_seek_async(target, now);
            }

            let frac = if has_known_duration {
                (display_val.clamp(0.0, dur) / dur).clamp(0.0, 1.0) as f32
            } else {
                0.0
            };
            let buffered_secs = (self.position_secs + self.demuxer_cache_duration).clamp(0.0, dur);
            let buffered_frac = if has_known_duration {
                (buffered_secs / dur).clamp(frac as f64, 1.0) as f32
            } else {
                0.0
            };
            let p = ui.painter();
            // Layer 1: unfilled track
            p.rect_filled(bar_rect, egui::CornerRadius::same(4), nf_track());
            // Layer 2: buffered range
            let buffered_w = bar_rect.width() * buffered_frac;
            if buffered_w > 0.0 {
                let buf_rect = egui::Rect::from_min_size(
                    bar_rect.min,
                    egui::vec2(buffered_w, track_h),
                );
                p.rect_filled(buf_rect, egui::CornerRadius::same(4), nf_buffer());
            }
            // Layer 3: played range
            let filled_w = bar_rect.width() * frac;
            if filled_w > 0.0 {
                let filled_rect = egui::Rect::from_min_size(
                    bar_rect.min,
                    egui::vec2(filled_w, track_h),
                );
                p.rect_filled(filled_rect, egui::CornerRadius::same(4), NETFLIX_RED);
            }
            let knob_x = bar_rect.left() + filled_w;
            let knob_center = egui::pos2(knob_x, bar_rect.center().y);
            if hover_t > 0.02 && has_known_duration {
                p.circle_filled(knob_center, 7.5 * hover_t, NETFLIX_RED);
            }

            if has_known_duration
                && active_track
                && !self.seek_snapped_back
                && !prev_vol_open
                && !egui::Popup::is_any_open(ui.ctx())
                && let Some(pointer_pos) = ui.ctx().pointer_hover_pos()
            {
                let h_frac = ((pointer_pos.x - bar_rect.left()) / bar_rect.width().max(1.0))
                    .clamp(0.0, 1.0);
                let h_time = format_duration(f64::from(h_frac) * dur);
                let tip_pos = egui::pos2(
                    pointer_pos
                        .x
                        .clamp(bar_rect.left() + 28.0, bar_rect.right() - 28.0),
                    bar_rect.top() - 18.0,
                );
                let tip_rect = egui::Rect::from_center_size(tip_pos, egui::vec2(54.0, 24.0));
                p.rect_filled(tip_rect, egui::CornerRadius::same(6), nf_surface());
                p.text(
                    tip_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    h_time,
                    egui::FontId::proportional(12.0),
                    egui::Color32::WHITE,
                );
            }

            ui.add_space(gap);
            let (right_time_rect, _) =
                ui.allocate_exact_size(egui::vec2(time_w, 22.0), egui::Sense::hover());
            ui.painter().text(
                right_time_rect.left_center(),
                egui::Align2::LEFT_CENTER,
                remaining_text,
                egui::FontId::monospace(13.0),
                timer_col,
            );
        });

        ui.add_space(10.0);

        // Row 2: Netflix PC control bar (Left: Play, -10, +10, Volume + 96px slider, Title | Right: Playlist, Subtitles, Settings, Fullscreen)
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let row_top = ui.cursor().top();
            let row_bot = row_top + 44.0;
            let now = ui.ctx().input(|i| i.time);

            // Left group (20px gaps): Play/Pause, Rewind 10, Forward 10, Volume (+ horizontal 96px slider)
            if self.paused != self.last_paused_for_icon {
                self.last_paused_for_icon = self.paused;
                self.play_pause_anim_start = Some(Instant::now());
            }
            let (play_resp, play_scale) =
                netflix_icon_slot(ui, "ctl_play", egui::vec2(44.0, 44.0), interacting);
            let play_center = play_resp.rect.center();
            let anim_t = self.play_pause_anim_start.and_then(|start| {
                let elapsed = start.elapsed().as_secs_f32();
                if elapsed < 0.24 {
                    ui.ctx().request_repaint();
                    Some((elapsed / 0.24).clamp(0.0, 1.0))
                } else {
                    None
                }
            });
            if anim_t.is_none() {
                self.play_pause_anim_start = None;
            }
            if let Some(t) = anim_t {
                let out_t = (t / 0.375).clamp(0.0, 1.0);
                if out_t < 1.0 {
                    let out_ease = 1.0 - (1.0 - out_t).powi(2);
                    let out_alpha = 1.0 - out_ease;
                    let out_angle = -0.56 * out_ease;
                    let out_scale = play_scale * (1.0 - 0.16 * out_ease);
                    if self.paused {
                        draw_nf_pause_icon_xform(
                            ui.painter(),
                            play_center,
                            out_scale,
                            out_angle,
                            out_alpha,
                        );
                    } else {
                        draw_nf_play_icon_xform(
                            ui.painter(),
                            play_center,
                            out_scale,
                            out_angle,
                            out_alpha,
                        );
                    }
                }
                let in_t = ((t - 0.12) / 0.88).clamp(0.0, 1.0);
                if in_t > 0.0 {
                    let in_alpha = (in_t / 0.40).clamp(0.0, 1.0);
                    let v = in_t - 1.0;
                    const BACK_S: f32 = 1.45;
                    let spring = 1.0 + (BACK_S + 1.0) * v.powi(3) + BACK_S * v.powi(2);
                    let in_angle = -0.63 * (1.0 - spring);
                    let scale_ease = 1.0 - (1.0 - in_t).powi(3);
                    let in_scale = play_scale * (0.86 + 0.14 * scale_ease);
                    if self.paused {
                        draw_nf_play_icon_xform(
                            ui.painter(),
                            play_center,
                            in_scale,
                            in_angle,
                            in_alpha,
                        );
                    } else {
                        draw_nf_pause_icon_xform(
                            ui.painter(),
                            play_center,
                            in_scale,
                            in_angle,
                            in_alpha,
                        );
                    }
                }
            } else if self.paused {
                draw_nf_play_icon(ui.painter(), play_center, play_scale);
            } else {
                draw_nf_pause_icon(ui.painter(), play_center, play_scale);
            }
            nf_pill_tooltip(
                ui,
                &play_resp,
                if self.paused { "Play" } else { "Pause" },
                false,
            );
            if play_resp.clicked() {
                self.toggle_pause();
            }

            ui.add_space(20.0);

            let (rw_resp, rw_scale) =
                netflix_icon_slot(ui, "ctl_rw10", egui::vec2(44.0, 44.0), interacting);
            draw_nf_skip10_icon(ui.painter(), rw_resp.rect.center(), rw_scale, false);
            nf_pill_tooltip(ui, &rw_resp, "Back 10s", false);
            if rw_resp.clicked() {
                self.queue_seek_delta(-10.0, now);
            }

            ui.add_space(20.0);

            let (ff_resp, ff_scale) =
                netflix_icon_slot(ui, "ctl_ff10", egui::vec2(44.0, 44.0), interacting);
            draw_nf_skip10_icon(ui.painter(), ff_resp.rect.center(), ff_scale, true);
            nf_pill_tooltip(ui, &ff_resp, "Forward 10s", false);
            if ff_resp.clicked() {
                self.queue_seek_delta(10.0, now);
            }

            ui.add_space(20.0);

            let (mute_resp, vol_scale) =
                netflix_icon_slot(ui, "ctl_vol", egui::vec2(44.0, 44.0), interacting);
            let vol_frac = if self.muted {
                0.0
            } else {
                (self.volume / 100.0).clamp(0.0, 1.0) as f32
            };
            draw_nf_volume_icon(
                ui.painter(),
                mute_resp.rect.center(),
                vol_scale,
                self.muted || self.volume <= 0.5,
                vol_frac,
            );
            let mute_hovered = mute_resp.hovered();
            if !prev_vol_open {
                nf_pill_tooltip(
                    ui,
                    &mute_resp,
                    if self.muted { "Unmute" } else { "Mute" },
                    false,
                );
            }
            if mute_resp.clicked() {
                self.toggle_mute();
            }

            let vol_expand = ui
                .ctx()
                .animate_bool_with_time(vol_id, prev_vol_open || self.volume_dragging, 0.15);
            let mut slider_active = false;
            if vol_expand > 0.01 {
                let slider_w = 96.0 * vol_expand;
                let (vol_rect, vol_resp) = ui.allocate_exact_size(
                    egui::vec2(slider_w + 12.0 * vol_expand, 44.0),
                    egui::Sense::click_and_drag(),
                );
                let active_vol = vol_resp.hovered() || vol_resp.dragged();
                self.volume_dragging = vol_resp.dragged();
                if active_vol {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    *interacting = true;
                    slider_active = true;
                }
                let track_left = vol_rect.left() + 6.0 * vol_expand;
                let track_right = (track_left + slider_w).max(track_left + 1.0);
                let track_w = (track_right - track_left).max(1.0);
                if (vol_resp.dragged() || vol_resp.clicked())
                    && let Some(pos) = vol_resp.interact_pointer_pos()
                {
                    let vfrac = ((pos.x - track_left) / track_w).clamp(0.0, 1.0);
                    self.set_volume(f64::from(vfrac) * 100.0);
                }
                let cur_frac = if self.muted {
                    0.0
                } else {
                    (self.volume / 100.0).clamp(0.0, 1.0) as f32
                };
                let cy = vol_rect.center().y;
                let h_track = egui::Rect::from_min_max(
                    egui::pos2(track_left, cy - 2.0),
                    egui::pos2(track_right, cy + 2.0),
                );
                ui.painter()
                    .rect_filled(h_track, egui::CornerRadius::same(2), nf_track());
                let fill_w = track_w * cur_frac;
                if fill_w > 0.0 {
                    ui.painter().rect_filled(
                        egui::Rect::from_min_max(
                            egui::pos2(track_left, cy - 2.0),
                            egui::pos2(track_left + fill_w, cy + 2.0),
                        ),
                        egui::CornerRadius::same(2),
                        egui::Color32::WHITE,
                    );
                }
                let knob_t = ui.ctx().animate_bool_with_time(
                    vol_id.with("knob"),
                    active_vol,
                    0.15,
                );
                if vol_expand > 0.25 {
                    let r = (4.5 + 2.0 * knob_t) * vol_expand;
                    ui.painter().circle_filled(
                        egui::pos2(track_left + fill_w, cy),
                        r,
                        egui::Color32::WHITE,
                    );
                }
            } else {
                self.volume_dragging = false;
            }
            ui.ctx().data_mut(|d| {
                d.insert_temp(vol_id, mute_hovered || slider_active || self.volume_dragging);
            });

            let left_end_x = ui.cursor().left();
            let mut right_start_x = left_end_x;

            // Right group (20px gaps): Playlist/Episodes, Audio & Subtitles, Settings/Speed
            let popover_frame = netflix_popover_frame();
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // Settings (Speed track, Downscale Quality list, Minimalist Loop toggle)
                let (set_resp, set_scale) =
                    netflix_icon_slot(ui, "ctl_settings", egui::vec2(44.0, 44.0), interacting);
                draw_nf_settings_icon(ui.painter(), set_resp.rect.center(), set_scale);
                let set_pop_id = egui::Popup::default_response_id(&set_resp);
                let set_open = egui::Popup::is_id_open(ui.ctx(), set_pop_id);
                let set_anim = ui
                    .ctx()
                    .animate_bool_with_time(set_pop_id.with("pop_anim"), set_open, 0.15);
                if !set_open {
                    nf_pill_tooltip(ui, &set_resp, "Settings", false);
                }
                let available_res = self.available_resolutions();
                let current_res = self.active_resolution;
                let current_speed = self.speed;
                let audio_tracks = self.audio_tracks.clone();
                let active_aid = self.active_aid;
                let loop_on = self.loop_enabled;
                let autoplay_on = self.autoplay_enabled;
                let mut picked_res: Option<ResolutionPreset> = None;
                let mut picked_speed: Option<f64> = None;
                let mut picked_audio: Option<i64> = None;
                let mut toggle_loop = false;
                let mut toggle_autoplay = false;
                egui::Popup::menu(&set_resp)
                    .align(egui::RectAlign::TOP_END)
                    .align_alternatives(&[egui::RectAlign::TOP_START, egui::RectAlign::TOP])
                    .gap(10.0 - (1.0 - set_anim) * 6.0)
                    .frame(popover_frame)
                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                    .show(|ui| {
                        ui.multiply_opacity(set_anim);
                        *interacting = true;
                        ui.style_mut().interaction.selectable_labels = false;
                        ui.set_min_width(258.0);
                        ui.set_max_width(258.0);
                        ui.spacing_mut().item_spacing.y = 4.0;

                        draw_nf_popover_section_header(ui, "PLAYBACK SPEED");
                        ui.add_space(4.0);
                        if let Some(spd) = nf_speed_track(ui, current_speed) {
                            picked_speed = Some(spd);
                        }

                        draw_nf_popover_divider(ui);

                        draw_nf_popover_section_header(ui, "QUALITY");
                        ui.add_space(4.0);
                        for preset in available_res {
                            if nf_menu_row(ui, preset.label(), preset == current_res, true)
                                .clicked()
                            {
                                picked_res = Some(preset);
                            }
                        }

                        draw_nf_popover_divider(ui);

                        draw_nf_popover_section_header(ui, "AUDIO");
                        ui.add_space(4.0);
                        if audio_tracks.is_empty() {
                            nf_muted_menu_row(ui, "No audio tracks");
                        } else {
                            let single_track = audio_tracks.len() == 1;
                            egui::ScrollArea::vertical()
                                .id_salt("nf_audio_scroll")
                                .max_height(152.0)
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    ui.spacing_mut().item_spacing.y = 4.0;
                                    for track in &audio_tracks {
                                        let selected = Some(track.id) == active_aid
                                            || (active_aid.is_none()
                                                && (track.selected || single_track));
                                        if nf_menu_row(ui, &track.display_label(), selected, true)
                                            .clicked()
                                        {
                                            picked_audio = Some(track.id);
                                        }
                                    }
                                });
                        }

                        draw_nf_popover_divider(ui);

                        if nf_settings_toggle_row(ui, "Loop Video", "loop_toggle", loop_on) {
                            toggle_loop = true;
                        }
                        if nf_settings_toggle_row(ui, "Autoplay Next", "autoplay_toggle", autoplay_on)
                        {
                            toggle_autoplay = true;
                        }
                    });
                if let Some(p) = picked_res {
                    self.apply_resolution(p);
                }
                if let Some(s) = picked_speed {
                    self.set_speed(s);
                }
                if let Some(aid) = picked_audio {
                    self.select_audio_track(aid);
                }
                if toggle_loop {
                    self.toggle_loop();
                }
                if toggle_autoplay {
                    self.autoplay_enabled = !self.autoplay_enabled;
                }

                ui.add_space(20.0);

                // Subtitles (CC)
                let (cc_resp, cc_scale) =
                    netflix_icon_slot(ui, "ctl_cc", egui::vec2(44.0, 44.0), interacting);
                draw_nf_subtitles_icon(
                    ui.painter(),
                    cc_resp.rect.center(),
                    cc_scale,
                    self.active_sid.is_some(),
                );
                let cc_pop_id = egui::Popup::default_response_id(&cc_resp);
                let cc_open = egui::Popup::is_id_open(ui.ctx(), cc_pop_id);
                let cc_anim = ui
                    .ctx()
                    .animate_bool_with_time(cc_pop_id.with("pop_anim"), cc_open, 0.15);
                if !cc_open {
                    nf_pill_tooltip(ui, &cc_resp, "Subtitles", false);
                }
                let tracks = self.subtitle_tracks.clone();
                let active_sid = self.active_sid;
                let mut select_sub: Option<Option<i64>> = None;
                let mut open_sub_picker = false;
                egui::Popup::menu(&cc_resp)
                    .align(egui::RectAlign::TOP_END)
                    .align_alternatives(&[egui::RectAlign::TOP_START, egui::RectAlign::TOP])
                    .gap(10.0 - (1.0 - cc_anim) * 6.0)
                    .frame(popover_frame)
                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                    .show(|ui| {
                        ui.multiply_opacity(cc_anim);
                        *interacting = true;
                        ui.set_min_width(208.0);
                        ui.set_max_width(208.0);
                        ui.spacing_mut().item_spacing.y = 4.0;

                        draw_nf_popover_title(ui, "Subtitles");
                        draw_nf_popover_divider(ui);

                        egui::ScrollArea::vertical()
                            .id_salt("nf_sub_scroll")
                            .max_height(220.0)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 3.0;
                                if nf_menu_row(ui, "Off", active_sid.is_none(), true).clicked() {
                                    select_sub = Some(None);
                                }
                                for track in &tracks {
                                    if nf_menu_row(
                                        ui,
                                        &track.display_label(),
                                        Some(track.id) == active_sid,
                                        true,
                                    )
                                    .clicked()
                                    {
                                        select_sub = Some(Some(track.id));
                                    }
                                }
                            });

                        draw_nf_popover_divider(ui);

                        if nf_menu_row(ui, "+ Load Subtitle...", false, false).clicked() {
                            ui.close();
                            open_sub_picker = true;
                        }
                    });
                if let Some(sid_opt) = select_sub {
                    self.select_subtitle(sid_opt);
                }
                if open_sub_picker {
                    self.load_external_subtitle();
                }

                ui.add_space(20.0);

                // Queue drawer toggle (works in both windowed and fullscreen)
                let (q_resp, q_scale) =
                    netflix_icon_slot(ui, "ctl_queue", egui::vec2(44.0, 44.0), interacting);
                draw_nf_queue_icon(ui.painter(), q_resp.rect.center(), q_scale);
                nf_pill_tooltip(ui, &q_resp, "Queue", false);
                if q_resp.clicked() {
                    self.queue_drawer_open = !self.queue_drawer_open;
                    self.reset_queue_drag_state();
                }

                // Right-to-left layout: add Next before Previous so visually left-to-right is:
                // |◀ (Previous) -> ▶| (Next) -> Queue -> Subtitles -> Settings -> Fullscreen
                let active_idx = queue.iter().position(|e| e.is_playing);
                let mut any_ep_preview = false;

                let next_ep = active_idx.and_then(|i| queue.get(i + 1).map(|e| (i + 1, e)));
                if let Some((next_idx, next_entry)) = next_ep {
                    ui.add_space(20.0);
                    let (next_resp, next_scale) =
                        netflix_icon_slot(ui, "ctl_next_ep", egui::vec2(44.0, 44.0), interacting);
                    draw_nf_next_ep_icon(ui.painter(), next_resp.rect.center(), next_scale);
                    let (preview_active, card_clicked) = draw_nf_ep_preview_card(
                        ui,
                        next_resp.rect,
                        "nf_next_ep_preview",
                        "Next",
                        next_entry,
                        next_resp.hovered(),
                        interacting,
                    );
                    any_ep_preview |= preview_active;
                    if next_resp.clicked() || card_clicked {
                        action.queue_action = Some(QueueAction::Play(next_idx));
                    }
                }

                let prev_ep = active_idx
                    .and_then(|i| i.checked_sub(1).and_then(|pi| queue.get(pi)));
                if let Some(prev_entry) = prev_ep {
                    ui.add_space(20.0);
                    let (prev_resp, prev_scale) =
                        netflix_icon_slot(ui, "ctl_prev_ep", egui::vec2(44.0, 44.0), interacting);
                    draw_nf_prev_ep_icon(ui.painter(), prev_resp.rect.center(), prev_scale);
                    let (preview_active, card_clicked) = draw_nf_ep_preview_card(
                        ui,
                        prev_resp.rect,
                        "nf_prev_ep_preview",
                        "Previous",
                        prev_entry,
                        prev_resp.hovered(),
                        interacting,
                    );
                    any_ep_preview |= preview_active;
                    if prev_resp.clicked() || card_clicked {
                        action.prev_clicked = true;
                    }
                }

                self.ep_preview_hovered = any_ep_preview;

                right_start_x = ui.cursor().right();
            });

            // Title block in left group right after Volume
            if let Some(raw_title) = title
                && right_start_x - left_end_x > 80.0
            {
                let clean_title = format_display_title(raw_title);
                let title_rect = egui::Rect::from_min_max(
                    egui::pos2(left_end_x + 18.0, row_top),
                    egui::pos2(right_start_x - 18.0, row_bot),
                );
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(title_rect)
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                    |ui| {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(clean_title)
                                    .size(15.5)
                                    .strong()
                                    .color(egui::Color32::WHITE),
                            )
                            .truncate()
                            .selectable(false),
                        );
                    },
                );
            }
        });
    }

    fn draw_popup_transport_bar(
        &mut self,
        ui: &mut egui::Ui,
        interacting: &mut bool,
        action: &mut PlayerUiAction,
    ) {
        let now = ui.ctx().input(|i| i.time);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;

            let (play_resp, play_s) =
                netflix_icon_slot(ui, "pop_play", egui::vec2(32.0, 32.0), interacting);
            if self.paused {
                draw_nf_play_icon(ui.painter(), play_resp.rect.center(), play_s * 0.78);
            } else {
                draw_nf_pause_icon(ui.painter(), play_resp.rect.center(), play_s * 0.78);
            }
            if play_resp.on_hover_text("Play / Pause").clicked() {
                self.toggle_pause();
            }

            let (rw_resp, rw_s) =
                netflix_icon_slot(ui, "pop_rw10", egui::vec2(32.0, 32.0), interacting);
            draw_nf_skip10_icon(ui.painter(), rw_resp.rect.center(), rw_s * 0.80, false);
            if rw_resp.on_hover_text("Back 10s").clicked() {
                self.queue_seek_delta(-10.0, now);
            }

            let (ff_resp, ff_s) =
                netflix_icon_slot(ui, "pop_ff10", egui::vec2(32.0, 32.0), interacting);
            draw_nf_skip10_icon(ui.painter(), ff_resp.rect.center(), ff_s * 0.80, true);
            if ff_resp.on_hover_text("Forward 10s").clicked() {
                self.queue_seek_delta(10.0, now);
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (close_resp, close_s) =
                    netflix_icon_slot(ui, "pop_close", egui::vec2(30.0, 32.0), interacting);
                draw_nf_close_icon(ui.painter(), close_resp.rect.center(), close_s);
                if close_resp.on_hover_text("Close player").clicked() {
                    action.close_popup = true;
                }

                let (res_resp, res_s) =
                    netflix_icon_slot(ui, "pop_restore", egui::vec2(32.0, 32.0), interacting);
                draw_nf_pip_icon(ui.painter(), res_resp.rect.center(), res_s * 0.85);
                if res_resp.on_hover_text("Restore full window").clicked() {
                    action.toggle_popup = true;
                }
            });
        });
    }
}

const NETFLIX_RED: egui::Color32 = egui::Color32::from_rgb(0xE5, 0x09, 0x14);
const THUMB_W: i32 = 240;
const THUMB_H: i32 = 135;

fn nf_surface() -> egui::Color32 {
    egui::Color32::from_rgba_unmultiplied(20, 20, 20, 235)
}

fn nf_text_dim() -> egui::Color32 {
    egui::Color32::from_rgb(0xB3, 0xB3, 0xB3)
}

fn nf_track() -> egui::Color32 {
    egui::Color32::from_rgba_unmultiplied(109, 109, 110, 179)
}

fn nf_buffer() -> egui::Color32 {
    egui::Color32::from_rgba_unmultiplied(255, 255, 255, 89)
}

fn nf_popover_bg() -> egui::Color32 {
    egui::Color32::from_rgba_unmultiplied(0x22, 0x22, 0x22, 248)
}

fn nf_popover_border() -> egui::Color32 {
    egui::Color32::from_rgba_unmultiplied(255, 255, 255, 20)
}

fn nf_row_hover() -> egui::Color32 {
    egui::Color32::from_rgba_unmultiplied(255, 255, 255, 20)
}

struct TransportMeta<'a> {
    title: Option<&'a str>,
    queue: &'a [QueueViewEntry<'a>],
}

fn netflix_popover_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(nf_popover_bg())
        .corner_radius(egui::CornerRadius::same(8))
        .stroke(egui::Stroke::new(1.0, nf_popover_border()))
        .inner_margin(egui::Margin::same(16))
}

fn draw_nf_popover_title(ui: &mut egui::Ui, title: &str) {
    ui.label(
        egui::RichText::new(title)
            .size(15.0)
            .strong()
            .color(egui::Color32::WHITE),
    );
}

fn draw_nf_popover_section_header(ui: &mut egui::Ui, label: &str) {
    ui.add(
        egui::Label::new(
            egui::RichText::new(label)
                .size(11.0)
                .strong()
                .color(egui::Color32::from_rgb(0x9A, 0x9A, 0x9A)),
        )
        .selectable(false),
    );
}

fn draw_nf_popover_divider(ui: &mut egui::Ui) {
    ui.add_space(6.0);
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width().max(20.0), 1.0), egui::Sense::hover());
    ui.painter().rect_filled(
        rect,
        egui::CornerRadius::ZERO,
        nf_popover_border(),
    );
    ui.add_space(6.0);
}

fn draw_nf_checkmark(painter: &egui::Painter, center: egui::Pos2, color: egui::Color32) {
    painter.add(egui::Shape::line(
        vec![
            egui::pos2(center.x - 4.5, center.y + 0.5),
            egui::pos2(center.x - 1.2, center.y + 3.8),
            egui::pos2(center.x + 5.2, center.y - 3.6),
        ],
        egui::Stroke::new(2.0, color),
    ));
}

fn paint_truncated_text(
    ui: &egui::Ui,
    text: &str,
    left: f32,
    center_y: f32,
    max_width: f32,
    size: f32,
    color: egui::Color32,
) {
    let mut job = egui::text::LayoutJob::simple_singleline(
        text.to_owned(),
        egui::FontId::proportional(size),
        color,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(max_width.max(20.0));
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    let y = center_y - galley.size().y * 0.5;
    ui.painter().galley(egui::pos2(left, y), galley, color);
}

fn paint_truncated_bold_text(
    ui: &mut egui::Ui,
    text: &str,
    left: f32,
    center_y: f32,
    max_width: f32,
    size: f32,
    color: egui::Color32,
) {
    let rect = egui::Rect::from_min_size(
        egui::pos2(left, center_y - size * 0.75),
        egui::vec2(max_width.max(20.0), size * 1.5),
    );
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
        |ui| {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(text)
                        .size(size)
                        .strong()
                        .color(color),
                )
                .truncate()
                .selectable(false),
            );
        },
    );
}

fn nf_menu_row(
    ui: &mut egui::Ui,
    label: &str,
    selected: bool,
    show_check_slot: bool,
) -> egui::Response {
    let width = ui.available_width().max(120.0);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, 34.0), egui::Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(6), nf_row_hover());
    }
    if show_check_slot && selected {
        draw_nf_checkmark(
            ui.painter(),
            egui::pos2(rect.left() + 14.0, rect.center().y),
            egui::Color32::WHITE,
        );
    }
    let text_left = rect.left() + if show_check_slot { 30.0 } else { 10.0 };
    let text_col = if selected || resp.hovered() {
        egui::Color32::WHITE
    } else {
        egui::Color32::from_rgb(0xD4, 0xD4, 0xD4)
    };
    paint_truncated_text(
        ui,
        label,
        text_left,
        rect.center().y,
        rect.right() - text_left - 8.0,
        13.5,
        text_col,
    );
    resp
}

fn nf_muted_menu_row(ui: &mut egui::Ui, label: &str) {
    let width = ui.available_width().max(120.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 32.0), egui::Sense::hover());
    paint_truncated_text(
        ui,
        label,
        rect.left() + 10.0,
        rect.center().y,
        rect.width() - 18.0,
        13.0,
        egui::Color32::from_rgb(0x7A, 0x7A, 0x7A),
    );
}

fn nf_settings_toggle_row(ui: &mut egui::Ui, label: &str, id_salt: &str, on: bool) -> bool {
    let width = ui.available_width().max(120.0);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, 36.0), egui::Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(6), nf_row_hover());
    }

    let text_col = if on || resp.hovered() {
        egui::Color32::WHITE
    } else {
        egui::Color32::from_rgb(0xD4, 0xD4, 0xD4)
    };
    paint_truncated_text(
        ui,
        label,
        rect.left() + 10.0,
        rect.center().y,
        (rect.width() - 62.0).max(40.0),
        13.5,
        text_col,
    );

    let t = ui
        .ctx()
        .animate_bool_with_time(resp.id.with(id_salt), on, 0.14);
    let track_rect = egui::Rect::from_center_size(
        egui::pos2(rect.right() - 26.0, rect.center().y),
        egui::vec2(36.0, 20.0),
    );
    let track_bg = crate::theme::lerp_color(
        egui::Color32::from_rgb(0x3D, 0x3D, 0x3D),
        egui::Color32::from_rgb(0xE8, 0xE8, 0xE8),
        t,
    );
    let thumb_col = crate::theme::lerp_color(
        egui::Color32::from_rgb(0xB8, 0xB8, 0xB8),
        egui::Color32::from_rgb(0x18, 0x18, 0x18),
        t,
    );
    ui.painter()
        .rect_filled(track_rect, egui::CornerRadius::same(10), track_bg);
    ui.painter().rect_stroke(
        track_rect,
        egui::CornerRadius::same(10),
        egui::Stroke::new(1.0, egui::Color32::from_rgba_unmultiplied(255, 255, 255, 28)),
        egui::StrokeKind::Inside,
    );
    let thumb_x = track_rect.left() + 10.0 + t * (track_rect.width() - 20.0);
    ui.painter()
        .circle_filled(egui::pos2(thumb_x, track_rect.center().y), 6.5, thumb_col);

    resp.clicked()
}

fn nf_speed_track(ui: &mut egui::Ui, current_speed: f64) -> Option<f64> {
    const STOPS: [(f64, &str); 5] = [
        (0.5, "0.5x"),
        (1.0, "1x"),
        (1.25, "1.25x"),
        (1.5, "1.5x"),
        (2.0, "2x"),
    ];
    let width = ui.available_width().max(180.0);
    let (_, rect) = ui.allocate_space(egui::vec2(width, 52.0));
    let pad_x = 18.0;
    let x_start = rect.left() + pad_x;
    let x_end = (rect.right() - pad_x).max(x_start + 4.0);
    let step = (x_end - x_start) / (STOPS.len() as f32 - 1.0);
    let track_y = rect.top() + 14.0;

    ui.painter().line_segment(
        [egui::pos2(x_start, track_y), egui::pos2(x_end, track_y)],
        egui::Stroke::new(2.0, egui::Color32::from_rgb(0x52, 0x52, 0x52)),
    );

    let mut picked = None;
    for (i, &(spd, lbl)) in STOPS.iter().enumerate() {
        let nx = x_start + (i as f32) * step;
        let half_w = (step * 0.5).max(18.0);
        let hit_left = if i == 0 {
            rect.left()
        } else {
            (nx - half_w).max(rect.left())
        };
        let hit_right = if i + 1 == STOPS.len() {
            rect.right()
        } else {
            (nx + half_w).min(rect.right())
        };
        let hit_rect = egui::Rect::from_min_max(
            egui::pos2(hit_left, rect.top()),
            egui::pos2(hit_right, rect.bottom()),
        );
        let stop_resp =
            ui.interact(hit_rect, ui.make_persistent_id(("nf_spd", i)), egui::Sense::click());
        if stop_resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }

        let active = (current_speed - spd).abs() < 0.05;
        let hovered = stop_resp.hovered();
        let center = egui::pos2(nx, track_y);
        let p = ui.painter();

        if active {
            p.circle_filled(
                center,
                9.5,
                egui::Color32::from_rgba_unmultiplied(255, 255, 255, 42),
            );
            p.circle_filled(center, 5.5, egui::Color32::WHITE);
        } else {
            let dot_r = if hovered { 4.8 } else { 3.8 };
            let dot_col = if hovered {
                egui::Color32::from_rgb(0xD8, 0xD8, 0xD8)
            } else {
                egui::Color32::from_rgb(0x78, 0x78, 0x78)
            };
            p.circle_filled(center, dot_r, dot_col);
        }

        let lbl_y = track_y + 21.0;
        if active {
            p.text(
                egui::pos2(nx, lbl_y),
                egui::Align2::CENTER_CENTER,
                lbl,
                egui::FontId::proportional(13.0),
                egui::Color32::WHITE,
            );
        } else {
            p.text(
                egui::pos2(nx, lbl_y),
                egui::Align2::CENTER_CENTER,
                lbl,
                egui::FontId::proportional(11.5),
                if hovered {
                    egui::Color32::from_rgb(0xD8, 0xD8, 0xD8)
                } else {
                    egui::Color32::from_rgb(0x8C, 0x8C, 0x8C)
                },
            );
        }

        if stop_resp.clicked() {
            picked = Some(spd);
        }
    }
    picked
}

fn aspect_fill_uv(tex_size: [usize; 2], target_size: egui::Vec2) -> egui::Rect {
    let tw = tex_size[0].max(1) as f32;
    let th = tex_size[1].max(1) as f32;
    let src_aspect = tw / th;
    let dst_aspect = (target_size.x / target_size.y.max(1.0)).max(0.01);
    if (src_aspect - dst_aspect).abs() < 0.01 {
        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0))
    } else if src_aspect > dst_aspect {
        let keep = dst_aspect / src_aspect;
        let pad = (1.0 - keep) * 0.5;
        egui::Rect::from_min_max(egui::pos2(pad, 0.0), egui::pos2(1.0 - pad, 1.0))
    } else {
        let keep = src_aspect / dst_aspect;
        let pad = (1.0 - keep) * 0.5;
        egui::Rect::from_min_max(egui::pos2(0.0, pad), egui::pos2(1.0, 1.0 - pad))
    }
}

fn draw_nf_preview_play_circle(painter: &egui::Painter, center: egui::Pos2) {
    draw_nf_preview_play_circle_tinted(
        painter,
        center,
        egui::Color32::WHITE,
        egui::Color32::from_rgba_unmultiplied(255, 255, 255, 220),
    );
}

fn draw_nf_preview_play_circle_tinted(
    painter: &egui::Painter,
    center: egui::Pos2,
    icon_color: egui::Color32,
    stroke_color: egui::Color32,
) {
    painter.circle_filled(
        center,
        14.0,
        egui::Color32::from_rgba_unmultiplied(0, 0, 0, 165),
    );
    painter.circle_stroke(center, 14.0, egui::Stroke::new(1.5, stroke_color));
    painter.add(egui::Shape::convex_polygon(
        vec![
            egui::pos2(center.x - 4.0, center.y - 6.0),
            egui::pos2(center.x + 6.5, center.y),
            egui::pos2(center.x - 4.0, center.y + 6.0),
        ],
        icon_color,
        egui::Stroke::NONE,
    ));
}

fn draw_yt_refresh_icon(painter: &egui::Painter, center: egui::Pos2, color: egui::Color32) {
    let r = 8.2_f32;
    let start_a = 0.12 * std::f32::consts::TAU;
    let end_a = 0.88 * std::f32::consts::TAU;
    let steps = 20_usize;
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let a = start_a + (end_a - start_a) * t;
        pts.push(egui::pos2(center.x + r * a.cos(), center.y + r * a.sin()));
    }
    painter.add(egui::Shape::line(pts, egui::Stroke::new(1.8, color)));

    let arc_end = egui::pos2(center.x + r * end_a.cos(), center.y + r * end_a.sin());
    let tangent = egui::vec2(-end_a.sin(), end_a.cos());
    let normal = egui::vec2(end_a.cos(), end_a.sin());
    let tip = arc_end + tangent * 2.4;
    let base = arc_end - tangent * 2.2;
    painter.add(egui::Shape::convex_polygon(
        vec![tip, base + normal * 3.5, base - normal * 3.5],
        color,
        egui::Stroke::NONE,
    ));
}

fn draw_yt_playing_arrow(painter: &egui::Painter, center: egui::Pos2, color: egui::Color32) {
    painter.add(egui::Shape::convex_polygon(
        vec![
            egui::pos2(center.x - 4.0, center.y - 5.5),
            egui::pos2(center.x + 5.5, center.y),
            egui::pos2(center.x - 4.0, center.y + 5.5),
        ],
        color,
        egui::Stroke::NONE,
    ));
}

fn draw_yt_close_x(painter: &egui::Painter, center: egui::Pos2, half: f32, color: egui::Color32) {
    let stroke = egui::Stroke::new(1.8, color);
    painter.line_segment(
        [
            egui::pos2(center.x - half, center.y - half),
            egui::pos2(center.x + half, center.y + half),
        ],
        stroke,
    );
    painter.line_segment(
        [
            egui::pos2(center.x + half, center.y - half),
            egui::pos2(center.x - half, center.y + half),
        ],
        stroke,
    );
}

impl VideoPlayer {
    fn draw_yt_queue_drawer(
        &mut self,
        ui: &mut egui::Ui,
        drawer_rect: egui::Rect,
        queue: &[QueueViewEntry<'_>],
        action: &mut PlayerUiAction,
    ) {
        let bg = egui::Color32::from_rgb(0x0F, 0x0F, 0x0F);
        let header_bg = egui::Color32::from_rgb(0x16, 0x16, 0x16);
        let border_col = egui::Color32::from_rgba_unmultiplied(255, 255, 255, 20);
        let active_bg = egui::Color32::from_rgb(0x24, 0x24, 0x24);
        let row_hover_bg = egui::Color32::from_rgb(0x1F, 0x1F, 0x1F);
        let counter_col = egui::Color32::from_rgb(0x9E, 0x9E, 0x9E);
        let icon_rest_col = egui::Color32::from_rgb(0xB3, 0xB3, 0xB3);
        let icon_hover_fill = egui::Color32::from_rgba_unmultiplied(255, 255, 255, 26);

        ui.painter()
            .rect_filled(drawer_rect, egui::CornerRadius::ZERO, bg);

        let w = drawer_rect.width().max(1.0);

        // Header
        egui::Frame::new()
            .fill(header_bg)
            .inner_margin(egui::Margin::symmetric(16, 14))
            .show(ui, |ui| {
                ui.set_width((w - 32.0).max(1.0));
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("Queue")
                            .size(18.0)
                            .strong()
                            .color(egui::Color32::WHITE),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let (close_rect, close_resp) = ui.allocate_exact_size(
                            egui::vec2(28.0, 28.0),
                            egui::Sense::click(),
                        );
                        if close_resp.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            ui.painter().circle_filled(
                                close_rect.center(),
                                13.0,
                                icon_hover_fill,
                            );
                        }
                        draw_yt_close_x(
                            ui.painter(),
                            close_rect.center(),
                            5.0,
                            if close_resp.hovered() {
                                egui::Color32::WHITE
                            } else {
                                icon_rest_col
                            },
                        );
                        if close_resp.clicked() {
                            self.close_queue_drawer();
                        }
                    });
                });

                ui.add_space(4.0);

                let current_pos = queue
                    .iter()
                    .position(|e| e.is_playing)
                    .map_or(0, |i| i + 1);
                let total = queue.len();
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(format!("{current_pos}/{total}"))
                            .size(12.5)
                            .color(counter_col),
                    );
                    ui.with_layout(
                        egui::Layout::right_to_left(egui::Align::Center),
                        |ui| {
                            let (ref_rect, ref_resp) = ui.allocate_exact_size(
                                egui::vec2(32.0, 32.0),
                                egui::Sense::click(),
                            );
                            if ref_resp.hovered() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                ui.painter().circle_filled(
                                    ref_rect.center(),
                                    14.0,
                                    icon_hover_fill,
                                );
                            }
                            draw_yt_refresh_icon(
                                ui.painter(),
                                ref_rect.center(),
                                if ref_resp.hovered() {
                                    egui::Color32::WHITE
                                } else {
                                    icon_rest_col
                                },
                            );
                            nf_pill_tooltip(ui, &ref_resp, "Refresh queue", true);
                            if ref_resp.clicked() {
                                action.queue_action = Some(QueueAction::Refresh);
                            }
                        },
                    );
                });
            });

        let (div_rect, _) = ui.allocate_exact_size(egui::vec2(w, 1.0), egui::Sense::hover());
        ui.painter()
            .rect_filled(div_rect, egui::CornerRadius::ZERO, border_col);

        if queue.is_empty() {
            self.reset_queue_drag_state();
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(16, 20))
                .show(ui, |ui| {
                    ui.label(
                        egui::RichText::new("Queue is empty. Use +Q on any video to add it.")
                            .size(13.0)
                            .color(counter_col),
                    );
                });
            ui.painter().line_segment(
                [drawer_rect.left_top(), drawer_rect.left_bottom()],
                egui::Stroke::new(1.0, border_col),
            );
            return;
        }

        const ROW_H: f32 = 72.0;
        let queue_len = queue.len();
        if self
            .dragging_queue_index
            .is_some_and(|i| i >= queue_len)
            || self
                .queue_press_candidate
                .is_some_and(|(i, _, _)| i >= queue_len)
        {
            self.reset_queue_drag_state();
        }

        egui::ScrollArea::vertical()
            .id_salt("yt_queue_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let list_top_y = ui.cursor().top();

                // Click vs. drag (> 6px) separation
                if let Some((cand_idx, origin_pos, grab_offset)) = self.queue_press_candidate {
                    if ui.input(|i| i.pointer.primary_down()) {
                        if let Some(pos) = ui.ctx().pointer_latest_pos()
                            && pos.distance(origin_pos) > 6.0
                        {
                            self.dragging_queue_index = Some(cand_idx);
                            self.drag_grab_offset_y = grab_offset;
                            self.drag_target_index = Some(cand_idx);
                            self.queue_drag_pointer_y = pos.y;
                            self.queue_drag_session = self.queue_drag_session.wrapping_add(1);
                            self.queue_press_candidate = None;
                        }
                    } else {
                        action.queue_action = Some(QueueAction::Play(cand_idx));
                        self.queue_press_candidate = None;
                    }
                }

                if let Some(_from_idx) = self.dragging_queue_index {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                    if let Some(pos) = ui.ctx().pointer_latest_pos() {
                        self.queue_drag_pointer_y = pos.y;
                    }
                    let dragged_center_y =
                        (self.queue_drag_pointer_y - self.drag_grab_offset_y) + ROW_H * 0.5;
                    let target = ((dragged_center_y - list_top_y) / ROW_H)
                        .floor()
                        .clamp(0.0, (queue_len - 1) as f32)
                        as usize;
                    self.drag_target_index = Some(target);
                }

                const RM_W: f32 = 30.0;

                for (idx, entry) in queue.iter().enumerate() {
                    let row_w = ui.available_width().max(120.0);
                    let (slot_rect, _) =
                        ui.allocate_exact_size(egui::vec2(row_w, ROW_H), egui::Sense::hover());

                    if self.dragging_queue_index == Some(idx) {
                        continue;
                    }

                    let offset_y = if let (Some(from_idx), Some(target_idx)) =
                        (self.dragging_queue_index, self.drag_target_index)
                    {
                        let target_offset =
                            if from_idx < target_idx && idx > from_idx && idx <= target_idx {
                                -ROW_H
                            } else if target_idx < from_idx && idx >= target_idx && idx < from_idx {
                                ROW_H
                            } else {
                                0.0
                            };
                        ui.ctx().animate_value_with_time(
                            ui.make_persistent_id(("yt_q_disp", self.queue_drag_session, idx)),
                            target_offset,
                            0.15,
                        )
                    } else {
                        0.0
                    };

                    let card_rect = slot_rect.translate(egui::vec2(0.0, offset_y));
                    let card_hovered = ui.rect_contains_pointer(card_rect);

                    let card_resp = ui.interact(
                        card_rect,
                        ui.make_persistent_id(("yt_q_card", idx)),
                        egui::Sense::click_and_drag(),
                    );

                    // Hover-only remove button (✕) on right edge (never shown on active video row)
                    let allow_remove = !entry.is_playing;
                    let rm_rect = egui::Rect::from_center_size(
                        egui::pos2(card_rect.right() - 18.0, card_rect.center().y),
                        egui::vec2(24.0, 24.0),
                    );
                    let show_rm =
                        allow_remove && card_hovered && self.dragging_queue_index.is_none();
                    let rm_resp = if show_rm {
                        Some(ui.interact(
                            rm_rect,
                            ui.make_persistent_id(("yt_q_rm", idx)),
                            egui::Sense::click(),
                        ))
                    } else {
                        None
                    };
                    let rm_hovered = rm_resp.as_ref().is_some_and(|r| r.hovered());
                    let remove_clicked = rm_resp.as_ref().is_some_and(|r| r.clicked());

                    if self.dragging_queue_index.is_none() && card_hovered && !rm_hovered {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }

                    if self.dragging_queue_index.is_none()
                        && self.queue_press_candidate.is_none()
                        && !rm_hovered
                        && ui.input(|i| i.pointer.primary_pressed())
                        && card_hovered
                        && let Some(pos) = ui.ctx().pointer_latest_pos()
                    {
                        self.queue_press_candidate = Some((idx, pos, pos.y - card_rect.top()));
                    }

                    let row_bg = if entry.is_playing {
                        active_bg
                    } else if card_hovered && self.dragging_queue_index.is_none() {
                        row_hover_bg
                    } else {
                        bg
                    };
                    ui.painter()
                        .rect_filled(card_rect, egui::CornerRadius::ZERO, row_bg);
                    if entry.is_playing {
                        ui.painter().rect_filled(
                            egui::Rect::from_min_size(
                                card_rect.min,
                                egui::vec2(3.0, card_rect.height()),
                            ),
                            egui::CornerRadius::ZERO,
                            egui::Color32::from_rgb(0xE5, 0x09, 0x14),
                        );
                    }

                    paint_yt_queue_card_contents(ui, card_rect, entry, RM_W);

                    if let Some(rm_resp) = rm_resp {
                        if rm_resp.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            ui.painter().circle_filled(
                                rm_rect.center(),
                                11.0,
                                icon_hover_fill,
                            );
                        }
                        draw_yt_close_x(
                            ui.painter(),
                            rm_rect.center(),
                            4.2,
                            if rm_resp.hovered() {
                                egui::Color32::WHITE
                            } else {
                                icon_rest_col
                            },
                        );
                    }

                    if remove_clicked {
                        self.queue_press_candidate = None;
                        action.queue_action = Some(QueueAction::Remove(idx));
                    } else if card_resp.clicked()
                        && self.dragging_queue_index.is_none()
                        && !rm_hovered
                    {
                        self.queue_press_candidate = None;
                        action.queue_action = Some(QueueAction::Play(idx));
                    }
                }

                // Foreground floating dragged card + commit-on-release reorder
                if let (Some(from_idx), Some(target_idx)) =
                    (self.dragging_queue_index, self.drag_target_index)
                {
                    if let Some(dragged) = queue.get(from_idx) {
                        let float_w = (drawer_rect.width() - 8.0).max(120.0);
                        let float_pos = egui::pos2(
                            drawer_rect.left() + 4.0,
                            self.queue_drag_pointer_y - self.drag_grab_offset_y,
                        );
                        egui::Area::new(ui.make_persistent_id("yt_q_drag_float"))
                            .order(egui::Order::Foreground)
                            .interactable(false)
                            .fixed_pos(float_pos)
                            .show(ui.ctx(), |ui| {
                                egui::Frame::new()
                                    .fill(egui::Color32::from_rgb(0x2A, 0x2A, 0x2A))
                                    .corner_radius(egui::CornerRadius::same(6))
                                    .stroke(egui::Stroke::new(
                                        1.0,
                                        egui::Color32::from_rgba_unmultiplied(255, 255, 255, 41),
                                    ))
                                    .shadow(egui::Shadow {
                                        offset: [0, 8],
                                        blur: 20,
                                        spread: 0,
                                        color: egui::Color32::from_black_alpha(160),
                                    })
                                    .show(ui, |ui| {
                                        let (float_rect, _) = ui.allocate_exact_size(
                                            egui::vec2(float_w, ROW_H),
                                            egui::Sense::hover(),
                                        );
                                        paint_yt_queue_card_contents(ui, float_rect, dragged, RM_W);
                                    });
                            });
                    }
                    if ui.input(|i| i.pointer.any_released()) {
                        if target_idx != from_idx {
                            action.queue_action = Some(QueueAction::Reorder {
                                from: from_idx,
                                to: target_idx,
                            });
                        }
                        self.reset_queue_drag_state();
                    }
                }
            });

        ui.painter().line_segment(
            [drawer_rect.left_top(), drawer_rect.left_bottom()],
            egui::Stroke::new(1.0, border_col),
        );
    }
}

fn paint_yt_queue_card_contents(
    ui: &egui::Ui,
    card_rect: egui::Rect,
    entry: &QueueViewEntry<'_>,
    rm_w: f32,
) {
    let painter = ui.painter().with_clip_rect(card_rect);

    // Uniform 28px left gutter: Netflix-red ▶ if playing, clean empty alignment otherwise
    let gutter_rect = egui::Rect::from_min_size(card_rect.min, egui::vec2(28.0, card_rect.height()));
    if entry.is_playing {
        draw_yt_playing_arrow(
            &painter,
            gutter_rect.center(),
            egui::Color32::from_rgb(0xE5, 0x09, 0x14),
        );
    }

    // Thumbnail (100x56, 6px radius) + aspect-fill UV crop + format badge
    let thumb_rect = egui::Rect::from_min_size(
        egui::pos2(gutter_rect.right(), card_rect.top() + 8.0),
        egui::vec2(100.0, 56.0),
    );
    if let Some(tex) = entry.thumbnail {
        egui::Image::new((tex.id(), thumb_rect.size()))
            .uv(aspect_fill_uv(tex.size(), thumb_rect.size()))
            .corner_radius(6.0)
            .paint_at(ui, thumb_rect);
    } else {
        painter.rect_filled(
            thumb_rect,
            egui::CornerRadius::same(6),
            egui::Color32::from_rgb(0x1E, 0x1E, 0x1E),
        );
        painter.rect_stroke(
            thumb_rect,
            egui::CornerRadius::same(6),
            egui::Stroke::new(1.0, egui::Color32::from_rgba_unmultiplied(255, 255, 255, 15)),
            egui::StrokeKind::Inside,
        );
        let muted_play = egui::Color32::from_rgb(0x6E, 0x6E, 0x6E);
        draw_nf_preview_play_circle_tinted(&painter, thumb_rect.center(), muted_play, muted_play);
    }

    if !entry.format_badge.is_empty() {
        let badge_text_col = egui::Color32::from_rgb(0xE5, 0xE5, 0xE5);
        let badge_galley = ui.fonts_mut(|f| {
            f.layout_no_wrap(
                entry.format_badge.clone(),
                egui::FontId::proportional(9.5),
                badge_text_col,
            )
        });
        let bsize = badge_galley.size() + egui::vec2(7.0, 3.0);
        let brect = egui::Rect::from_min_size(
            egui::pos2(
                thumb_rect.right() - bsize.x - 4.0,
                thumb_rect.bottom() - bsize.y - 4.0,
            ),
            bsize,
        );
        painter.rect_filled(
            brect,
            egui::CornerRadius::same(3),
            egui::Color32::from_rgba_unmultiplied(0, 0, 0, 199),
        );
        painter.galley(
            egui::pos2(brect.left() + 3.5, brect.top() + 1.5),
            badge_galley,
            badge_text_col,
        );
    }

    // Text block: 2-line ellipsized title + muted peer • size below
    let title_col = if entry.is_playing {
        egui::Color32::WHITE
    } else {
        egui::Color32::from_rgb(0xE5, 0xE5, 0xE5)
    };
    let meta_col = if entry.is_playing {
        egui::Color32::from_rgb(0xB3, 0xB3, 0xB3)
    } else {
        egui::Color32::from_rgb(0x8A, 0x8A, 0x8A)
    };

    let text_left = thumb_rect.right() + 10.0;
    let text_right = (card_rect.right() - rm_w - 4.0).max(text_left + 40.0);
    let text_w = text_right - text_left;
    let clean_title = format_display_title(&entry.title);
    let mut title_job = egui::text::LayoutJob::simple(
        clean_title,
        egui::FontId::proportional(13.5),
        title_col,
        text_w,
    );
    title_job.wrap.max_rows = 2;
    title_job.wrap.break_anywhere = false;
    let title_galley = ui.fonts_mut(|f| f.layout_job(title_job));
    let title_pos = egui::pos2(text_left, card_rect.top() + 11.0);
    painter.galley(title_pos, title_galley, title_col);

    paint_truncated_text(
        ui,
        &entry.peer_and_size,
        text_left,
        card_rect.bottom() - 16.0,
        text_w,
        11.5,
        meta_col,
    );
}

fn format_display_title(raw: &str) -> String {
    raw.replace('_', " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn netflix_icon_slot(
    ui: &mut egui::Ui,
    id_salt: &str,
    hit_size: egui::Vec2,
    interacting: &mut bool,
) -> (egui::Response, f32) {
    let (rect, resp) = ui.allocate_exact_size(hit_size, egui::Sense::click());
    let hover_t = ui
        .ctx()
        .animate_bool_with_time(resp.id.with(id_salt), resp.hovered(), 0.15);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        *interacting = true;
    }
    let _ = rect;
    (resp, 1.0 + 0.15 * hover_t)
}

fn draw_nf_ep_preview_card(
    ui: &mut egui::Ui,
    btn_rect: egui::Rect,
    id_salt: &str,
    header_label: &str,
    entry: &QueueViewEntry<'_>,
    btn_hovered: bool,
    interacting: &mut bool,
) -> (bool, bool) {
    let preview_id = ui.make_persistent_id(id_salt);
    let prev_open = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(preview_id))
        .unwrap_or(false)
        && !egui::Popup::is_any_open(ui.ctx());
    let anim = ui
        .ctx()
        .animate_bool_with_time(preview_id.with("anim"), prev_open, 0.15);
    let bridge_rect = egui::Rect::from_min_max(
        egui::pos2(btn_rect.left() - 20.0, btn_rect.top() - 16.0),
        egui::pos2(btn_rect.right() + 20.0, btn_rect.top() + 2.0),
    );
    let bridge_hovered = ui
        .ctx()
        .pointer_hover_pos()
        .is_some_and(|p| bridge_rect.contains(p));
    let mut card_hovered = false;
    let mut card_clicked = false;
    if anim > 0.02 && !egui::Popup::is_any_open(ui.ctx()) {
        let slide_y = (1.0 - anim) * 6.0;
        let screen = ui.ctx().viewport_rect();
        let card_x = btn_rect.right().min(screen.right() - 16.0);
        let anchor = egui::pos2(card_x, btn_rect.top() - 10.0 + slide_y);
        let card_area = egui::Area::new(preview_id.with("area"))
            .order(egui::Order::Foreground)
            .pivot(egui::Align2::RIGHT_BOTTOM)
            .fixed_pos(anchor)
            .show(ui.ctx(), |ui| {
                ui.multiply_opacity(anim);
                egui::Frame::new()
                    .fill(egui::Color32::from_rgba_unmultiplied(20, 20, 20, 242))
                    .corner_radius(egui::CornerRadius::same(6))
                    .stroke(egui::Stroke::new(
                        1.0,
                        egui::Color32::from_rgba_unmultiplied(255, 255, 255, 31),
                    ))
                    .shadow(egui::Shadow {
                        offset: [0, 8],
                        blur: 24,
                        spread: 0,
                        color: egui::Color32::from_black_alpha(150),
                    })
                    .inner_margin(egui::Margin::same(12))
                    .show(ui, |ui| {
                        ui.set_min_width(296.0);
                        ui.set_max_width(296.0);
                        let (card_rect, card_resp) = ui.allocate_exact_size(
                            egui::vec2(296.0, 92.0),
                            egui::Sense::click(),
                        );
                        if card_resp.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            card_hovered = true;
                            *interacting = true;
                        }
                        let p = ui.painter();
                        p.text(
                            egui::pos2(card_rect.left(), card_rect.top() + 2.0),
                            egui::Align2::LEFT_TOP,
                            header_label,
                            egui::FontId::proportional(12.0),
                            nf_text_dim(),
                        );
                        let thumb_rect = egui::Rect::from_min_size(
                            egui::pos2(card_rect.left(), card_rect.top() + 22.0),
                            egui::vec2(120.0, 68.0),
                        );
                        if let Some(tex) = entry.thumbnail {
                            egui::Image::new((tex.id(), thumb_rect.size()))
                                .uv(aspect_fill_uv(tex.size(), thumb_rect.size()))
                                .corner_radius(4.0)
                                .paint_at(ui, thumb_rect);
                        } else {
                            p.rect_filled(
                                thumb_rect,
                                egui::CornerRadius::same(4),
                                egui::Color32::from_rgb(0x18, 0x18, 0x18),
                            );
                            draw_nf_preview_play_circle(p, thumb_rect.center());
                        }
                        let text_left = thumb_rect.right() + 12.0;
                        let text_max_w = (card_rect.right() - text_left).max(40.0);
                        let clean_title = format_display_title(&entry.title);
                        paint_truncated_bold_text(
                            ui,
                            &clean_title,
                            text_left,
                            thumb_rect.top() + 22.0,
                            text_max_w,
                            14.5,
                            egui::Color32::WHITE,
                        );
                        paint_truncated_text(
                            ui,
                            &entry.peer_and_size,
                            text_left,
                            thumb_rect.top() + 46.0,
                            text_max_w,
                            12.0,
                            nf_text_dim(),
                        );
                        if card_resp.clicked() {
                            card_clicked = true;
                        }
                    });
            });
        if card_area.response.hovered() {
            card_hovered = true;
            *interacting = true;
        }
    }
    let active = btn_hovered || bridge_hovered || card_hovered;
    ui.ctx().data_mut(|d| d.insert_temp(preview_id, active));
    (active, card_clicked)
}

fn nf_pill_tooltip(ui: &egui::Ui, resp: &egui::Response, text: &str, below: bool) {
    if egui::Popup::is_any_open(ui.ctx()) {
        return;
    }
    let tip_id = resp.id.with("nf_pill_tip");
    let now = ui.ctx().input(|i| i.time);
    let hover_since = ui.ctx().data_mut(|d| {
        if resp.hovered() {
            let start = d.get_temp::<f64>(tip_id).unwrap_or(now);
            d.insert_temp(tip_id, start);
            Some(start)
        } else {
            d.remove::<f64>(tip_id);
            None
        }
    });
    let Some(since) = hover_since else {
        return;
    };
    let elapsed = now - since;
    if elapsed < 0.30 {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs_f64(0.30 - elapsed));
        return;
    }
    let painter = ui.ctx().layer_painter(egui::LayerId::new(
        egui::Order::Tooltip,
        tip_id.with("layer"),
    ));
    let galley = painter.layout_no_wrap(
        text.to_owned(),
        egui::FontId::proportional(12.5),
        egui::Color32::WHITE,
    );
    let pad = egui::vec2(10.0, 5.0);
    let box_size = galley.size() + pad * 2.0;
    let screen = ui.ctx().viewport_rect();
    let x = resp
        .rect
        .center()
        .x
        .clamp(screen.left() + box_size.x * 0.5 + 8.0, screen.right() - box_size.x * 0.5 - 8.0);
    let y = if below {
        resp.rect.bottom() + 8.0 + box_size.y * 0.5
    } else {
        resp.rect.top() - 8.0 - box_size.y * 0.5
    };
    let tip_rect = egui::Rect::from_center_size(egui::pos2(x, y), box_size);
    painter.rect_filled(tip_rect, egui::CornerRadius::same(6), nf_surface());
    painter.galley(
        egui::pos2(tip_rect.left() + pad.x, tip_rect.top() + pad.y),
        galley,
        egui::Color32::WHITE,
    );
}

fn draw_nf_back_icon(painter: &egui::Painter, center: egui::Pos2, scale: f32) {
    let stroke = egui::Stroke::new(2.3, egui::Color32::WHITE);
    let left_x = center.x - 11.5 * scale;
    let right_x = center.x + 11.5 * scale;
    painter.line_segment(
        [egui::pos2(left_x + 1.0, center.y), egui::pos2(right_x, center.y)],
        stroke,
    );
    painter.add(egui::Shape::line(
        vec![
            egui::pos2(center.x - 2.0 * scale, center.y - 9.5 * scale),
            egui::pos2(left_x, center.y),
            egui::pos2(center.x - 2.0 * scale, center.y + 9.5 * scale),
        ],
        stroke,
    ));
}

fn rotate_around(pt: egui::Pos2, center: egui::Pos2, angle_rad: f32) -> egui::Pos2 {
    if angle_rad.abs() < 1e-5 {
        return pt;
    }
    let (sin_a, cos_a) = angle_rad.sin_cos();
    let dx = pt.x - center.x;
    let dy = pt.y - center.y;
    egui::pos2(
        center.x + dx * cos_a - dy * sin_a,
        center.y + dx * sin_a + dy * cos_a,
    )
}

fn draw_nf_play_icon(painter: &egui::Painter, center: egui::Pos2, scale: f32) {
    draw_nf_play_icon_xform(painter, center, scale, 0.0, 1.0);
}

fn draw_nf_play_icon_xform(
    painter: &egui::Painter,
    center: egui::Pos2,
    scale: f32,
    angle_rad: f32,
    alpha: f32,
) {
    let a = (alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
    if a == 0 {
        return;
    }
    let r = 13.5 * scale;
    let color = egui::Color32::from_white_alpha(a);
    let pts = vec![
        rotate_around(
            egui::pos2(center.x - r * 0.56, center.y - r * 0.88),
            center,
            angle_rad,
        ),
        rotate_around(egui::pos2(center.x + r * 0.94, center.y), center, angle_rad),
        rotate_around(
            egui::pos2(center.x - r * 0.56, center.y + r * 0.88),
            center,
            angle_rad,
        ),
    ];
    painter.add(egui::Shape::convex_polygon(pts, color, egui::Stroke::NONE));
}

fn draw_nf_pause_icon(painter: &egui::Painter, center: egui::Pos2, scale: f32) {
    draw_nf_pause_icon_xform(painter, center, scale, 0.0, 1.0);
}

fn draw_nf_pause_icon_xform(
    painter: &egui::Painter,
    center: egui::Pos2,
    scale: f32,
    angle_rad: f32,
    alpha: f32,
) {
    let a = (alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
    if a == 0 {
        return;
    }
    let color = egui::Color32::from_white_alpha(a);
    let w = 6.2 * scale;
    let h = 23.0 * scale;
    let gap = 5.2 * scale;
    let left = egui::Rect::from_center_size(
        egui::pos2(center.x - gap * 0.5 - w * 0.5, center.y),
        egui::vec2(w, h),
    );
    let right = egui::Rect::from_center_size(
        egui::pos2(center.x + gap * 0.5 + w * 0.5, center.y),
        egui::vec2(w, h),
    );
    if angle_rad.abs() < 1e-5 {
        let rad = egui::CornerRadius::same(2);
        painter.rect_filled(left, rad, color);
        painter.rect_filled(right, rad, color);
    } else {
        for bar in [left, right] {
            let pts = vec![
                rotate_around(bar.left_top(), center, angle_rad),
                rotate_around(bar.right_top(), center, angle_rad),
                rotate_around(bar.right_bottom(), center, angle_rad),
                rotate_around(bar.left_bottom(), center, angle_rad),
            ];
            painter.add(egui::Shape::convex_polygon(pts, color, egui::Stroke::NONE));
        }
    }
}

fn draw_nf_skip10_icon(painter: &egui::Painter, center: egui::Pos2, scale: f32, forward: bool) {
    let stroke = egui::Stroke::new(2.0, egui::Color32::WHITE);
    let r = 11.4 * scale;
    let (start_deg, end_deg): (f32, f32) = if forward {
        (-15.0, 285.0)
    } else {
        (195.0, -105.0)
    };
    const STEPS: usize = 24;
    let pts: Vec<egui::Pos2> = (0..=STEPS)
        .map(|i| {
            let t = i as f32 / STEPS as f32;
            let ang = (start_deg + (end_deg - start_deg) * t).to_radians();
            egui::pos2(center.x + r * ang.cos(), center.y + r * ang.sin())
        })
        .collect();
    painter.add(egui::Shape::line(pts, stroke));

    let end_ang = end_deg.to_radians();
    let tip = egui::pos2(center.x + r * end_ang.cos(), center.y + r * end_ang.sin());
    let dir = if forward {
        egui::vec2(-end_ang.sin(), end_ang.cos())
    } else {
        egui::vec2(end_ang.sin(), -end_ang.cos())
    };
    let radial = egui::vec2(end_ang.cos(), end_ang.sin());
    let wing = 4.6 * scale;
    painter.add(egui::Shape::line(
        vec![
            tip - dir * wing + radial * (wing * 0.65),
            tip,
            tip - dir * (wing * 0.85) - radial * (wing * 0.8),
        ],
        stroke,
    ));

    painter.text(
        center + egui::vec2(0.0, 0.8 * scale),
        egui::Align2::CENTER_CENTER,
        "10",
        egui::FontId::proportional(9.8 * scale),
        egui::Color32::WHITE,
    );
}

fn draw_nf_volume_icon(
    painter: &egui::Painter,
    center: egui::Pos2,
    scale: f32,
    muted: bool,
    vol_frac: f32,
) {
    let s = scale;
    let back_rect = egui::Rect::from_min_max(
        egui::pos2(center.x - 11.0 * s, center.y - 4.0 * s),
        egui::pos2(center.x - 5.5 * s, center.y + 4.0 * s),
    );
    painter.rect_filled(back_rect, egui::CornerRadius::same(1), egui::Color32::WHITE);
    let cone_quad = vec![
        egui::pos2(center.x - 6.2 * s, center.y - 4.0 * s),
        egui::pos2(center.x + 0.4 * s, center.y - 9.0 * s),
        egui::pos2(center.x + 0.4 * s, center.y + 9.0 * s),
        egui::pos2(center.x - 6.2 * s, center.y + 4.0 * s),
    ];
    painter.add(egui::Shape::convex_polygon(
        cone_quad,
        egui::Color32::WHITE,
        egui::Stroke::NONE,
    ));

    let wave_stroke = egui::Stroke::new(2.2, egui::Color32::WHITE);
    if muted || vol_frac <= 0.005 {
        painter.line_segment(
            [
                egui::pos2(center.x + 4.2 * s, center.y - 3.6 * s),
                egui::pos2(center.x + 11.0 * s, center.y + 3.6 * s),
            ],
            wave_stroke,
        );
        painter.line_segment(
            [
                egui::pos2(center.x + 11.0 * s, center.y - 3.6 * s),
                egui::pos2(center.x + 4.2 * s, center.y + 3.6 * s),
            ],
            wave_stroke,
        );
    } else {
        let draw_arc = |rad: f32| {
            let pts: Vec<egui::Pos2> = (-6..=6)
                .map(|i| {
                    let ang = (i as f32 / 6.0) * 0.68;
                    egui::pos2(
                        center.x + 1.4 * s + rad * ang.cos(),
                        center.y + rad * ang.sin(),
                    )
                })
                .collect();
            painter.add(egui::Shape::line(pts, wave_stroke));
        };
        draw_arc(5.4 * s);
        if vol_frac >= 0.50 {
            draw_arc(9.6 * s);
        }
    }
}

fn draw_nf_prev_ep_icon(painter: &egui::Painter, center: egui::Pos2, scale: f32) {
    let s = scale;
    let bar = egui::Rect::from_min_max(
        egui::pos2(center.x - 11.0 * s, center.y - 10.0 * s),
        egui::pos2(center.x - 7.5 * s, center.y + 10.0 * s),
    );
    painter.rect_filled(bar, egui::CornerRadius::same(1), egui::Color32::WHITE);
    let tri = vec![
        egui::pos2(center.x + 10.5 * s, center.y - 10.0 * s),
        egui::pos2(center.x - 5.5 * s, center.y),
        egui::pos2(center.x + 10.5 * s, center.y + 10.0 * s),
    ];
    painter.add(egui::Shape::convex_polygon(
        tri,
        egui::Color32::WHITE,
        egui::Stroke::NONE,
    ));
}

fn draw_nf_next_ep_icon(painter: &egui::Painter, center: egui::Pos2, scale: f32) {
    let s = scale;
    let tri = vec![
        egui::pos2(center.x - 10.5 * s, center.y - 10.0 * s),
        egui::pos2(center.x + 5.5 * s, center.y),
        egui::pos2(center.x - 10.5 * s, center.y + 10.0 * s),
    ];
    painter.add(egui::Shape::convex_polygon(
        tri,
        egui::Color32::WHITE,
        egui::Stroke::NONE,
    ));
    let bar = egui::Rect::from_min_max(
        egui::pos2(center.x + 7.5 * s, center.y - 10.0 * s),
        egui::pos2(center.x + 11.0 * s, center.y + 10.0 * s),
    );
    painter.rect_filled(bar, egui::CornerRadius::same(1), egui::Color32::WHITE);
}

fn draw_nf_queue_icon(painter: &egui::Painter, center: egui::Pos2, scale: f32) {
    let s = scale;
    let stroke = egui::Stroke::new(2.0, egui::Color32::WHITE);
    let left = center.x - 10.5 * s;
    let right = center.x + 10.5 * s;
    painter.line_segment(
        [egui::pos2(left, center.y - 6.5 * s), egui::pos2(right, center.y - 6.5 * s)],
        stroke,
    );
    painter.line_segment(
        [egui::pos2(left, center.y), egui::pos2(right, center.y)],
        stroke,
    );
    painter.line_segment(
        [
            egui::pos2(left + 6.5 * s, center.y + 6.5 * s),
            egui::pos2(right, center.y + 6.5 * s),
        ],
        stroke,
    );
    painter.add(egui::Shape::convex_polygon(
        vec![
            egui::pos2(left, center.y + 3.3 * s),
            egui::pos2(left + 4.8 * s, center.y + 6.5 * s),
            egui::pos2(left, center.y + 9.7 * s),
        ],
        egui::Color32::WHITE,
        egui::Stroke::NONE,
    ));
}

fn draw_nf_subtitles_icon(painter: &egui::Painter, center: egui::Pos2, scale: f32, active: bool) {
    let s = scale;
    let box_rect = egui::Rect::from_center_size(center, egui::vec2(22.0 * s, 16.0 * s));
    let radius = egui::CornerRadius::same(3);
    let box_stroke = egui::Stroke::new(2.0, egui::Color32::WHITE);
    if active {
        painter.rect_filled(box_rect, radius, egui::Color32::WHITE);
    }
    painter.rect_stroke(box_rect, radius, box_stroke, egui::StrokeKind::Middle);
    let line_color = if active {
        egui::Color32::from_rgb(0x14, 0x14, 0x14)
    } else {
        egui::Color32::WHITE
    };
    let line_stroke = egui::Stroke::new(2.0, line_color);
    painter.line_segment(
        [
            egui::pos2(box_rect.left() + 4.5 * s, center.y + 2.5 * s),
            egui::pos2(box_rect.center().x + 2.0 * s, center.y + 2.5 * s),
        ],
        line_stroke,
    );
    painter.line_segment(
        [
            egui::pos2(box_rect.center().x + 4.5 * s, center.y + 2.5 * s),
            egui::pos2(box_rect.right() - 4.5 * s, center.y + 2.5 * s),
        ],
        line_stroke,
    );
    painter.line_segment(
        [
            egui::pos2(box_rect.left() + 4.5 * s, center.y - 2.0 * s),
            egui::pos2(box_rect.left() + 9.0 * s, center.y - 2.0 * s),
        ],
        line_stroke,
    );
    painter.line_segment(
        [
            egui::pos2(box_rect.left() + 11.5 * s, center.y - 2.0 * s),
            egui::pos2(box_rect.right() - 4.5 * s, center.y - 2.0 * s),
        ],
        line_stroke,
    );
}

fn draw_nf_settings_icon(painter: &egui::Painter, center: egui::Pos2, scale: f32) {
    let s = scale;
    let stroke = egui::Stroke::new(2.0, egui::Color32::WHITE);
    painter.circle_stroke(center, 4.2 * s, stroke);
    painter.circle_stroke(center, 7.6 * s, egui::Stroke::new(1.6, egui::Color32::WHITE));
    for i in 0..8 {
        let ang = (i as f32) * std::f32::consts::FRAC_PI_4;
        let inner = egui::pos2(center.x + 7.4 * s * ang.cos(), center.y + 7.4 * s * ang.sin());
        let outer = egui::pos2(center.x + 11.0 * s * ang.cos(), center.y + 11.0 * s * ang.sin());
        painter.line_segment([inner, outer], egui::Stroke::new(2.4, egui::Color32::WHITE));
    }
}

fn draw_nf_pip_icon(painter: &egui::Painter, center: egui::Pos2, scale: f32) {
    let s = scale;
    let outer = egui::Rect::from_center_size(center, egui::vec2(22.0 * s, 16.5 * s));
    painter.rect_stroke(
        outer,
        egui::CornerRadius::same(3),
        egui::Stroke::new(2.0, egui::Color32::WHITE),
        egui::StrokeKind::Middle,
    );
    let inset = egui::Rect::from_min_max(
        egui::pos2(outer.center().x + 0.5 * s, outer.center().y - 0.5 * s),
        egui::pos2(outer.right() - 2.8 * s, outer.bottom() - 2.8 * s),
    );
    painter.rect_filled(inset, egui::CornerRadius::same(1), egui::Color32::WHITE);
}

fn draw_nf_close_icon(painter: &egui::Painter, center: egui::Pos2, scale: f32) {
    let d = 6.5 * scale;
    let stroke = egui::Stroke::new(2.0, egui::Color32::WHITE);
    painter.line_segment(
        [egui::pos2(center.x - d, center.y - d), egui::pos2(center.x + d, center.y + d)],
        stroke,
    );
    painter.line_segment(
        [egui::pos2(center.x + d, center.y - d), egui::pos2(center.x - d, center.y + d)],
        stroke,
    );
}

fn human_language_name(code: &str) -> String {
    match code.trim().to_ascii_lowercase().as_str() {
        "en" | "eng" => "English".to_owned(),
        "hi" | "hin" => "Hindi".to_owned(),
        "ja" | "jpn" => "Japanese".to_owned(),
        "es" | "spa" => "Spanish".to_owned(),
        "fr" | "fra" | "fre" => "French".to_owned(),
        "de" | "deu" | "ger" => "German".to_owned(),
        "it" | "ita" => "Italian".to_owned(),
        "pt" | "por" => "Portuguese".to_owned(),
        "ru" | "rus" => "Russian".to_owned(),
        "ko" | "kor" => "Korean".to_owned(),
        "zh" | "zho" | "chi" => "Chinese".to_owned(),
        "ar" | "ara" => "Arabic".to_owned(),
        "ta" | "tam" => "Tamil".to_owned(),
        "te" | "tel" => "Telugu".to_owned(),
        "ml" | "mal" => "Malayalam".to_owned(),
        "kn" | "kan" => "Kannada".to_owned(),
        "bn" | "ben" => "Bengali".to_owned(),
        "mr" | "mar" => "Marathi".to_owned(),
        "pa" | "pan" => "Punjabi".to_owned(),
        "tr" | "tur" => "Turkish".to_owned(),
        "pl" | "pol" => "Polish".to_owned(),
        "nl" | "nld" | "dut" => "Dutch".to_owned(),
        "sv" | "swe" => "Swedish".to_owned(),
        "uk" | "ukr" => "Ukrainian".to_owned(),
        "vi" | "vie" => "Vietnamese".to_owned(),
        "th" | "tha" => "Thai".to_owned(),
        "id" | "ind" => "Indonesian".to_owned(),
        other => other.to_ascii_uppercase(),
    }
}

fn format_audio_channels(channels: Option<&str>, count: Option<u32>) -> Option<String> {
    if let Some(raw) = channels.map(str::trim).filter(|s| !s.is_empty()) {
        let lower = raw.to_ascii_lowercase();
        if lower == "mono" {
            return Some("1.0".to_owned());
        }
        if lower == "stereo" {
            return Some("2.0".to_owned());
        }
        if lower == "quad" {
            return Some("4.0".to_owned());
        }
        if let Some(stripped) = lower.split('(').next().map(str::trim)
            && !stripped.is_empty()
        {
            return Some(stripped.to_owned());
        }
    }
    count.map(|c| match c {
        1 => "1.0".to_owned(),
        2 => "2.0".to_owned(),
        6 => "5.1".to_owned(),
        8 => "7.1".to_owned(),
        n => format!("{n}ch"),
    })
}

fn parse_audio_tracks(raw_json: &str) -> (Vec<AudioTrack>, Option<i64>) {
    let Ok(entries) = serde_json::from_str::<Vec<MpvTrackJson>>(raw_json) else {
        return (Vec::new(), None);
    };
    let mut tracks = Vec::new();
    let mut selected_id = None;
    for entry in entries {
        if entry.track_type == "audio" {
            if entry.selected {
                selected_id = Some(entry.id);
            }
            let channels = format_audio_channels(
                entry.demux_channels.as_deref(),
                entry.demux_channel_count,
            );
            tracks.push(AudioTrack {
                id: entry.id,
                title: entry.title,
                lang: entry.lang,
                codec: entry.codec,
                channels,
                selected: entry.selected,
            });
        }
    }
    (tracks, selected_id)
}

fn parse_subtitle_tracks(raw_json: &str) -> (Vec<SubtitleTrack>, Option<i64>) {
    let Ok(entries) = serde_json::from_str::<Vec<MpvTrackJson>>(raw_json) else {
        return (Vec::new(), None);
    };
    let mut tracks = Vec::new();
    let mut selected_id = None;
    for entry in entries {
        if entry.track_type == "sub" {
            if entry.selected {
                selected_id = Some(entry.id);
            }
            tracks.push(SubtitleTrack {
                id: entry.id,
                title: entry.title,
                lang: entry.lang,
                selected: entry.selected,
            });
        }
    }
    (tracks, selected_id)
}

pub fn available_resolutions_for(
    native_height: Option<i64>,
    native_fps: Option<f64>,
) -> Vec<ResolutionPreset> {
    let mut out = vec![ResolutionPreset::Original];
    let Some(h) = native_height else {
        return out;
    };
    if h >= 360 {
        out.push(ResolutionPreset::P360);
    }
    if h >= 720 {
        out.push(ResolutionPreset::P720);
    }
    if h >= 1080 {
        out.push(ResolutionPreset::P1080);
    }
    if h >= 2160 {
        out.push(ResolutionPreset::Uhd30);
        if native_fps.unwrap_or(0.0) >= 50.0 {
            out.push(ResolutionPreset::Uhd60);
        }
    }
    out
}

pub fn clamp_resolution(
    preferred: ResolutionPreset,
    available: &[ResolutionPreset],
) -> ResolutionPreset {
    if available.contains(&preferred) {
        return preferred;
    }
    if preferred == ResolutionPreset::Original {
        return ResolutionPreset::Original;
    }
    available
        .iter()
        .copied()
        .filter(|&p| p != ResolutionPreset::Original && p.rank() <= preferred.rank())
        .max_by_key(|p| p.rank())
        .unwrap_or(ResolutionPreset::Original)
}

fn paint_3stop_vertical_scrim(
    painter: &egui::Painter,
    rect: egui::Rect,
    top_color: egui::Color32,
    mid_color: egui::Color32,
    bottom_color: egui::Color32,
) {
    let mid_y = rect.center().y;
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), top_color);
    mesh.colored_vertex(rect.right_top(), top_color);
    mesh.colored_vertex(egui::pos2(rect.left(), mid_y), mid_color);
    mesh.colored_vertex(egui::pos2(rect.right(), mid_y), mid_color);
    mesh.colored_vertex(rect.left_bottom(), bottom_color);
    mesh.colored_vertex(rect.right_bottom(), bottom_color);
    mesh.add_triangle(0, 1, 3);
    mesh.add_triangle(0, 3, 2);
    mesh.add_triangle(2, 3, 5);
    mesh.add_triangle(2, 5, 4);
    painter.add(egui::Shape::mesh(mesh));
}

fn paint_vertical_scrim(
    painter: &egui::Painter,
    rect: egui::Rect,
    top_color: egui::Color32,
    bottom_color: egui::Color32,
) {
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), top_color);
    mesh.colored_vertex(rect.right_top(), top_color);
    mesh.colored_vertex(rect.right_bottom(), bottom_color);
    mesh.colored_vertex(rect.left_bottom(), bottom_color);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(egui::Shape::mesh(mesh));
}

fn render_mpv_into_rect(
    info: egui::PaintCallbackInfo,
    gl: &glow::Context,
    state_arc: &Arc<Mutex<MpvGlState>>,
) {
    let vp = info.viewport_in_pixels();
    let w = vp.width_px;
    let h = vp.height_px;
    if w <= 0 || h <= 0 {
        return;
    }

    let Ok(mut state) = state_arc.lock() else {
        return;
    };
    if state.render_ctx.is_null() {
        return;
    }

    unsafe {
        let prev_fbo_raw = gl.get_parameter_i32(glow::DRAW_FRAMEBUFFER_BINDING);
        let prev_fbo = NonZeroU32::new(prev_fbo_raw.max(0) as u32).map(glow::NativeFramebuffer);

        let resized = state.fbo.is_none() || state.fbo_size != (w, h);
        if resized {
            if let Some(old_fbo) = state.fbo.take() {
                gl.delete_framebuffer(old_fbo);
            }
            if let Some(old_tex) = state.color_tex.take() {
                gl.delete_texture(old_tex);
            }

            if let (Ok(fbo), Ok(tex)) = (gl.create_framebuffer(), gl.create_texture()) {
                gl.bind_texture(glow::TEXTURE_2D, Some(tex));
                gl.tex_parameter_i32(
                    glow::TEXTURE_2D,
                    glow::TEXTURE_MIN_FILTER,
                    glow::LINEAR as i32,
                );
                gl.tex_parameter_i32(
                    glow::TEXTURE_2D,
                    glow::TEXTURE_MAG_FILTER,
                    glow::LINEAR as i32,
                );
                gl.tex_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    glow::RGBA8 as i32,
                    w,
                    h,
                    0,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelUnpackData::Slice(None),
                );
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
                gl.framebuffer_texture_2d(
                    glow::FRAMEBUFFER,
                    glow::COLOR_ATTACHMENT0,
                    glow::TEXTURE_2D,
                    Some(tex),
                    0,
                );
                gl.bind_texture(glow::TEXTURE_2D, None);
                state.fbo = Some(fbo);
                state.color_tex = Some(tex);
                state.fbo_size = (w, h);
            }
        }

        let Some(fbo) = state.fbo else {
            gl.bind_framebuffer(glow::FRAMEBUFFER, prev_fbo);
            return;
        };

        let clear_now = state.clear_fbo.swap(false, Ordering::AcqRel);
        let has_first = state.has_rendered_first_frame.load(Ordering::Acquire);
        if clear_now || !has_first || resized {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            gl.clear_color(0.0, 0.0, 0.0, 1.0);
            gl.clear(glow::COLOR_BUFFER_BIT);
        }

        let awaiting = state.awaiting_new_file.load(Ordering::Acquire);
        let needs_update = state.signal.needs_redraw.swap(false, Ordering::AcqRel);
        let flags = if needs_update || resized {
            state.lib.render_update(state.render_ctx)
        } else {
            0
        };

        let mut rendered_new_frame = false;
        if !awaiting && ((flags & MPV_RENDER_UPDATE_FRAME) != 0 || (has_first && resized)) {
            let fbo_id = fbo.0.get() as i32;
            if state.lib.render_fbo(state.render_ctx, fbo_id, w, h).is_ok()
                && (flags & MPV_RENDER_UPDATE_FRAME) != 0
            {
                state.has_rendered_first_frame.store(true, Ordering::Release);
                rendered_new_frame = true;
            }
        }

        if state.has_rendered_first_frame.load(Ordering::Acquire) {
            if rendered_new_frame
                && state.capture_thumb_requested.load(Ordering::Acquire)
                && state.captured_thumb.is_none()
            {
                if state.thumb_fbo.is_none()
                    && let (Ok(tfbo), Ok(ttex)) = (gl.create_framebuffer(), gl.create_texture())
                {
                    gl.bind_texture(glow::TEXTURE_2D, Some(ttex));
                    gl.tex_parameter_i32(
                        glow::TEXTURE_2D,
                        glow::TEXTURE_MIN_FILTER,
                        glow::LINEAR as i32,
                    );
                    gl.tex_parameter_i32(
                        glow::TEXTURE_2D,
                        glow::TEXTURE_MAG_FILTER,
                        glow::LINEAR as i32,
                    );
                    gl.tex_image_2d(
                        glow::TEXTURE_2D,
                        0,
                        glow::RGBA8 as i32,
                        THUMB_W,
                        THUMB_H,
                        0,
                        glow::RGBA,
                        glow::UNSIGNED_BYTE,
                        glow::PixelUnpackData::Slice(None),
                    );
                    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(tfbo));
                    gl.framebuffer_texture_2d(
                        glow::FRAMEBUFFER,
                        glow::COLOR_ATTACHMENT0,
                        glow::TEXTURE_2D,
                        Some(ttex),
                        0,
                    );
                    gl.bind_texture(glow::TEXTURE_2D, None);
                    state.thumb_fbo = Some(tfbo);
                    state.thumb_tex = Some(ttex);
                }
                if let Some(tfbo) = state.thumb_fbo {
                    gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(fbo));
                    gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(tfbo));
                    let target_aspect = (THUMB_W as f32) / (THUMB_H as f32);
                    let src_aspect = (w as f32) / (h.max(1) as f32);
                    let (sx0, sy0, sx1, sy1) = if src_aspect > target_aspect {
                        let crop_w = ((h as f32) * target_aspect).round() as i32;
                        let x0 = ((w - crop_w) / 2).max(0);
                        (x0, 0, (x0 + crop_w).min(w), h)
                    } else {
                        let crop_h = ((w as f32) / target_aspect).round() as i32;
                        let y0 = ((h - crop_h) / 2).max(0);
                        (0, y0, w, (y0 + crop_h).min(h))
                    };
                    gl.blit_framebuffer(
                        sx0,
                        sy0,
                        sx1,
                        sy1,
                        0,
                        0,
                        THUMB_W,
                        THUMB_H,
                        glow::COLOR_BUFFER_BIT,
                        glow::LINEAR,
                    );
                    gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(tfbo));
                    let row_bytes = (THUMB_W as usize) * 4;
                    let mut raw = vec![0u8; row_bytes * (THUMB_H as usize)];
                    gl.read_pixels(
                        0,
                        0,
                        THUMB_W,
                        THUMB_H,
                        glow::RGBA,
                        glow::UNSIGNED_BYTE,
                        glow::PixelPackData::Slice(Some(&mut raw)),
                    );
                    let non_black = raw
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .step_by(16)
                        .any(|px| px[0] > 12 || px[1] > 12 || px[2] > 12);
                    if non_black {
                        let mut flipped = vec![0u8; raw.len()];
                        let th = THUMB_H as usize;
                        for y in 0..th {
                            let src_start = (th - 1 - y) * row_bytes;
                            let dst_start = y * row_bytes;
                            flipped[dst_start..dst_start + row_bytes]
                                .copy_from_slice(&raw[src_start..src_start + row_bytes]);
                        }
                        state.captured_thumb = Some(flipped);
                        state.capture_thumb_requested.store(false, Ordering::Release);
                    }
                }
            }

            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(fbo));
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, prev_fbo);
            gl.blit_framebuffer(
                0,
                0,
                w,
                h,
                vp.left_px,
                vp.from_bottom_px,
                vp.left_px + w,
                vp.from_bottom_px + h,
                glow::COLOR_BUFFER_BIT,
                glow::LINEAR,
            );
            gl.bind_framebuffer(glow::FRAMEBUFFER, prev_fbo);
            if rendered_new_frame {
                state.lib.render_report_swap(state.render_ctx);
            }
        } else {
            gl.bind_framebuffer(glow::FRAMEBUFFER, prev_fbo);
        }
    }
}

fn draw_loading_spinner(painter: &egui::Painter, center: egui::Pos2, radius: f32, time: f64) {
    let start_angle = (time * 4.5) as f32;
    let segments = 14;
    let arc_len = std::f32::consts::PI * 1.45;
    painter.circle_stroke(
        center,
        radius,
        egui::Stroke::new(2.5, egui::Color32::from_rgba_unmultiplied(255, 255, 255, 40)),
    );
    let pts: Vec<egui::Pos2> = (0..=segments)
        .map(|i| {
            let a = start_angle + (i as f32 / segments as f32) * arc_len;
            egui::pos2(center.x + radius * a.cos(), center.y + radius * a.sin())
        })
        .collect();
    for pair in pts.windows(2) {
        painter.line_segment(
            [pair[0], pair[1]],
            egui::Stroke::new(2.5, egui::Color32::WHITE),
        );
    }
}

fn format_elapsed_time(secs: f64) -> String {
    if !secs.is_finite() || secs < 0.0 {
        return "0:00".to_owned();
    }
    let total = secs as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

fn format_remaining_time(secs: f64) -> String {
    if !secs.is_finite() || secs < 0.0 {
        return "-0:00".to_owned();
    }
    let total = secs as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("-{h}:{m:02}:{s:02}")
    } else {
        format!("-{m}:{s:02}")
    }
}

fn format_duration(secs: f64) -> String {
    if !secs.is_finite() || secs < 0.0 {
        return "00:00".to_owned();
    }
    let total = secs as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h:02}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dynamic_resolutions_filter_downscale_only() {
        assert_eq!(
            available_resolutions_for(Some(1080), Some(60.0)),
            vec![
                ResolutionPreset::Original,
                ResolutionPreset::P360,
                ResolutionPreset::P720,
                ResolutionPreset::P1080,
            ]
        );
        assert_eq!(
            available_resolutions_for(Some(2160), Some(30.0)),
            vec![
                ResolutionPreset::Original,
                ResolutionPreset::P360,
                ResolutionPreset::P720,
                ResolutionPreset::P1080,
                ResolutionPreset::Uhd30,
            ]
        );
        assert_eq!(
            available_resolutions_for(Some(2160), Some(59.94)),
            vec![
                ResolutionPreset::Original,
                ResolutionPreset::P360,
                ResolutionPreset::P720,
                ResolutionPreset::P1080,
                ResolutionPreset::Uhd30,
                ResolutionPreset::Uhd60,
            ]
        );
    }

    #[test]
    fn clamp_resolution_picks_closest_available() {
        let avail_720 = available_resolutions_for(Some(720), Some(30.0));
        assert_eq!(
            clamp_resolution(ResolutionPreset::Uhd60, &avail_720),
            ResolutionPreset::P720
        );
        assert_eq!(
            clamp_resolution(ResolutionPreset::Original, &avail_720),
            ResolutionPreset::Original
        );
    }

    #[test]
    fn parses_subtitle_tracks_from_mpv_track_list() {
        let json = r#"[
            {"id":1,"type":"video","selected":true},
            {"id":1,"type":"audio","lang":"eng","selected":true},
            {"id":1,"type":"sub","title":"English","lang":"eng","selected":false},
            {"id":2,"type":"sub","title":"Signs","lang":"jpn","selected":true}
        ]"#;
        let (tracks, selected) = parse_subtitle_tracks(json);
        assert_eq!(tracks.len(), 2);
        assert_eq!(selected, Some(2));
        assert_eq!(tracks[0].display_label(), "English (eng)");
        assert!(tracks[1].selected);
    }

    #[test]
    fn eof_latch_fires_once_per_load_and_respects_loop_and_awaiting_ack() {
        let mut player = VideoPlayer::new(Path::new("."), &egui::Context::default(), "auto");
        assert!(player.is_autoplay_enabled());
        assert!(!player.take_eof_reached());

        // Ignored while awaiting loadfile ack or when Loop Video is enabled
        player.awaiting_load_ack = true;
        player.mark_eof_reached();
        assert!(!player.take_eof_reached());

        player.awaiting_load_ack = false;
        player.loop_enabled = true;
        player.mark_eof_reached();
        assert!(!player.take_eof_reached());

        // Fires once per file load when keep-open=yes reports eof-reached=true
        player.loop_enabled = false;
        player.mark_eof_reached();
        assert!(player.take_eof_reached());
        // Does not re-trigger on repeated property updates until next load_url/stop
        player.mark_eof_reached();
        assert!(!player.take_eof_reached());

        // Reset on stop allows the next load to trigger EOF again
        player.stop();
        player.mark_eof_reached();
        assert!(player.take_eof_reached());
    }

    #[test]
    fn toggle_subtitles_remembers_and_restores_last_sid() {
        let mut player = VideoPlayer::new(Path::new("."), &egui::Context::default(), "auto");

        // No-op when no subtitle tracks exist
        player.toggle_subtitles();
        assert_eq!(player.active_sid, None);

        player.subtitle_tracks = vec![
            SubtitleTrack {
                id: 1,
                title: Some("English".to_owned()),
                lang: Some("eng".to_owned()),
                selected: false,
            },
            SubtitleTrack {
                id: 2,
                title: Some("Signs".to_owned()),
                lang: Some("jpn".to_owned()),
                selected: false,
            },
        ];

        // With no prior active track, toggling ON picks the first track
        player.toggle_subtitles();
        assert_eq!(player.active_sid, Some(1));

        // Select track 2, then toggle OFF and back ON -> restores track 2
        player.select_subtitle(Some(2));
        player.toggle_subtitles();
        assert_eq!(player.active_sid, None);
        assert_eq!(player.last_subtitle_sid, Some(2));

        player.toggle_subtitles();
        assert_eq!(player.active_sid, Some(2));

        // If last_subtitle_sid is no longer available, falls back to first track
        player.toggle_subtitles();
        player.subtitle_tracks.retain(|t| t.id != 2);
        player.toggle_subtitles();
        assert_eq!(player.active_sid, Some(1));
    }

    #[test]
    fn parses_audio_tracks_and_formats_labels() {
        let json = r#"[
            {"id":1,"type":"video","selected":true},
            {"id":1,"type":"audio","lang":"eng","codec":"eac3","demux-channels":"5.1(side)","demux-channel-count":6,"selected":true},
            {"id":2,"type":"audio","lang":"hin","codec":"aac","demux-channels":"stereo","demux-channel-count":2,"selected":false},
            {"id":3,"type":"audio","title":"Director Commentary","lang":"eng","codec":"ac3","demux-channel-count":2,"selected":false},
            {"id":4,"type":"audio","selected":false}
        ]"#;
        let (tracks, selected) = parse_audio_tracks(json);
        assert_eq!(tracks.len(), 4);
        assert_eq!(selected, Some(1));
        assert_eq!(tracks[0].display_label(), "English · EAC3 5.1");
        assert!(tracks[0].selected);
        assert_eq!(tracks[1].display_label(), "Hindi · AAC 2.0");
        assert_eq!(
            tracks[2].display_label(),
            "English (Director Commentary) · AC3 2.0"
        );
        assert_eq!(tracks[3].display_label(), "Track 4");
    }

    #[test]
    fn select_audio_track_updates_active_aid_and_selection_without_resetting_state() {
        let mut player = VideoPlayer::new(Path::new("."), &egui::Context::default(), "auto");
        player.speed = 1.5;
        player.loop_enabled = true;
        player.active_sid = Some(2);
        player.audio_tracks = vec![
            AudioTrack {
                id: 1,
                title: None,
                lang: Some("eng".to_owned()),
                codec: Some("eac3".to_owned()),
                channels: Some("5.1".to_owned()),
                selected: true,
            },
            AudioTrack {
                id: 2,
                title: None,
                lang: Some("hin".to_owned()),
                codec: Some("aac".to_owned()),
                channels: Some("2.0".to_owned()),
                selected: false,
            },
        ];
        player.active_aid = Some(1);

        player.select_audio_track(2);
        assert_eq!(player.active_aid, Some(2));
        assert!(!player.audio_tracks[0].selected);
        assert!(player.audio_tracks[1].selected);
        assert_eq!(player.speed, 1.5);
        assert!(player.loop_enabled);
        assert_eq!(player.active_sid, Some(2));
    }
}
