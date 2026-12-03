#![cfg(windows)]

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::glow::{self, HasContext};
use tokio::runtime::Runtime;
use triangle_core::{MediaItem, MediaType, NodeConfig, TriangleNode};
use triangle_desktop::config::infer_media_type_and_mime;
use triangle_desktop::mpv_ffi::{
    MPV_END_FILE_REASON_EOF, MPV_END_FILE_REASON_ERROR, MPV_END_FILE_REASON_STOP,
    MPV_EVENT_COMMAND_REPLY, MPV_EVENT_END_FILE, MPV_EVENT_FILE_LOADED, MPV_EVENT_LOG_MESSAGE,
    MPV_EVENT_NONE, MPV_EVENT_PLAYBACK_RESTART, MPV_EVENT_PROPERTY_CHANGE, MPV_EVENT_SEEK,
    MPV_EVENT_START_FILE, MPV_FORMAT_DOUBLE, MPV_FORMAT_FLAG, MPV_RENDER_UPDATE_FRAME,
    MpvEventEndFile, MpvEventLogMessage, MpvEventProperty, MpvHandle, MpvLibrary,
    MpvRenderContext,
};
use triangle_desktop::video_player::apply_default_mpv_options;

const STRESS_DIR: &str = r"E:\AI pro\Triangle\Stress_test";
const LIBMPV_DIR: &str = r"E:\AI pro\Projects_requirements\libmpv";
const RAM_CAP_BYTES: u64 = 64 * 1024 * 1024;

type Hwnd = *mut c_void;
type Hdc = *mut c_void;
type Hglrc = *mut c_void;
type Hinstance = *mut c_void;
type Hmodule = *mut c_void;

#[repr(C)]
struct WndClassA {
    style: u32,
    lpfn_wnd_proc: Option<unsafe extern "system" fn(Hwnd, u32, usize, isize) -> isize>,
    cb_cls_extra: i32,
    cb_wnd_proc: i32,
    h_instance: Hinstance,
    h_icon: *mut c_void,
    h_cursor: *mut c_void,
    hbr_background: *mut c_void,
    lpsz_menu_name: *const c_char,
    lpsz_class_name: *const c_char,
}

#[repr(C)]
struct PixelFormatDescriptor {
    n_size: u16,
    n_version: u16,
    dw_flags: u32,
    i_pixel_type: u8,
    c_color_bits: u8,
    c_red_bits: u8,
    c_red_shift: u8,
    c_green_bits: u8,
    c_green_shift: u8,
    c_blue_bits: u8,
    c_blue_shift: u8,
    c_alpha_bits: u8,
    c_alpha_shift: u8,
    c_accum_bits: u8,
    c_accum_red_bits: u8,
    c_accum_green_bits: u8,
    c_accum_blue_bits: u8,
    c_accum_alpha_bits: u8,
    c_depth_bits: u8,
    c_stencil_bits: u8,
    c_aux_buffers: u8,
    i_layer_type: u8,
    b_reserved: u8,
    dw_layer_mask: u32,
    dw_visible_mask: u32,
    dw_damage_mask: u32,
}

#[repr(C)]
struct Msg {
    hwnd: Hwnd,
    message: u32,
    w_param: usize,
    l_param: isize,
    time: u32,
    pt_x: i32,
    pt_y: i32,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleA(lp_module_name: *const c_char) -> Hmodule;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn RegisterClassA(lp_wnd_class: *const WndClassA) -> u16;
    fn CreateWindowExA(
        dw_ex_style: u32,
        lp_class_name: *const c_char,
        lp_window_name: *const c_char,
        dw_style: u32,
        x: i32,
        y: i32,
        n_width: i32,
        n_height: i32,
        h_wnd_parent: Hwnd,
        h_menu: *mut c_void,
        h_instance: Hinstance,
        lp_param: *mut c_void,
    ) -> Hwnd;
    fn DestroyWindow(h_wnd: Hwnd) -> i32;
    fn GetDC(h_wnd: Hwnd) -> Hdc;
    fn ReleaseDC(h_wnd: Hwnd, h_dc: Hdc) -> i32;
    fn DefWindowProcA(h_wnd: Hwnd, msg: u32, w_param: usize, l_param: isize) -> isize;
    fn PeekMessageA(
        lp_msg: *mut Msg,
        h_wnd: Hwnd,
        w_msg_filter_min: u32,
        w_msg_filter_max: u32,
        w_remove_msg: u32,
    ) -> i32;
    fn TranslateMessage(lp_msg: *const Msg) -> i32;
    fn DispatchMessageA(lp_msg: *const Msg) -> isize;
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn ChoosePixelFormat(hdc: Hdc, ppfd: *const PixelFormatDescriptor) -> i32;
    fn SetPixelFormat(hdc: Hdc, format: i32, ppfd: *const PixelFormatDescriptor) -> i32;
}

#[link(name = "opengl32")]
unsafe extern "system" {
    fn wglCreateContext(hdc: Hdc) -> Hglrc;
    fn wglDeleteContext(hglrc: Hglrc) -> i32;
    fn wglMakeCurrent(hdc: Hdc, hglrc: Hglrc) -> i32;
    fn wglGetProcAddress(name: *const c_char) -> *const c_void;
}

unsafe extern "system" fn wnd_proc(hwnd: Hwnd, msg: u32, w: usize, l: isize) -> isize {
    unsafe { DefWindowProcA(hwnd, msg, w, l) }
}

struct OffscreenGlContext {
    hwnd: Hwnd,
    hdc: Hdc,
    hglrc: Hglrc,
    gl: glow::Context,
    fbo: glow::NativeFramebuffer,
    tex: glow::NativeTexture,
    width: i32,
    height: i32,
    _opengl32: libloading::Library,
}

impl OffscreenGlContext {
    fn new(width: i32, height: i32) -> Result<Self, String> {
        unsafe {
            let h_instance = GetModuleHandleA(ptr::null());
            let class_name = CString::new("TriangleStressGlWnd").map_err(|e| e.to_string())?;
            let wc = WndClassA {
                style: 0x0020, // CS_OWNDC
                lpfn_wnd_proc: Some(wnd_proc),
                cb_cls_extra: 0,
                cb_wnd_proc: 0,
                h_instance,
                h_icon: ptr::null_mut(),
                h_cursor: ptr::null_mut(),
                hbr_background: ptr::null_mut(),
                lpsz_menu_name: ptr::null(),
                lpsz_class_name: class_name.as_ptr(),
            };
            let _ = RegisterClassA(&raw const wc);

            let hwnd = CreateWindowExA(
                0,
                class_name.as_ptr(),
                class_name.as_ptr(),
                0x00CF0000, // WS_OVERLAPPEDWINDOW (not WS_VISIBLE)
                0,
                0,
                width,
                height,
                ptr::null_mut(),
                ptr::null_mut(),
                h_instance,
                ptr::null_mut(),
            );
            if hwnd.is_null() {
                return Err("CreateWindowExA returned null".to_owned());
            }

            let hdc = GetDC(hwnd);
            if hdc.is_null() {
                let _ = DestroyWindow(hwnd);
                return Err("GetDC returned null".to_owned());
            }

            let mut pfd: PixelFormatDescriptor = std::mem::zeroed();
            pfd.n_size = std::mem::size_of::<PixelFormatDescriptor>() as u16;
            pfd.n_version = 1;
            pfd.dw_flags = 0x00000004 | 0x00000020 | 0x00000001; // DRAW_TO_WINDOW | SUPPORT_OPENGL | DOUBLEBUFFER
            pfd.i_pixel_type = 0; // PFD_TYPE_RGBA
            pfd.c_color_bits = 32;
            pfd.c_alpha_bits = 8;
            pfd.c_depth_bits = 24;
            pfd.c_stencil_bits = 8;

            let pf = ChoosePixelFormat(hdc, &raw const pfd);
            if pf == 0 || SetPixelFormat(hdc, pf, &raw const pfd) == 0 {
                let _ = ReleaseDC(hwnd, hdc);
                let _ = DestroyWindow(hwnd);
                return Err("ChoosePixelFormat/SetPixelFormat failed".to_owned());
            }

            let hglrc = wglCreateContext(hdc);
            if hglrc.is_null() || wglMakeCurrent(hdc, hglrc) == 0 {
                if !hglrc.is_null() {
                    let _ = wglDeleteContext(hglrc);
                }
                let _ = ReleaseDC(hwnd, hdc);
                let _ = DestroyWindow(hwnd);
                return Err("wglCreateContext/wglMakeCurrent failed".to_owned());
            }

            let opengl32 =
                libloading::Library::new("opengl32.dll").map_err(|e| format!("opengl32: {e}"))?;
            let gl = glow::Context::from_loader_function(|name| {
                let Ok(cname) = CString::new(name) else {
                    return ptr::null();
                };
                let p = wglGetProcAddress(cname.as_ptr());
                let n = p as usize;
                if n != 0 && n != 1 && n != 2 && n != 3 && n != usize::MAX {
                    return p;
                }
                opengl32
                    .get::<*const c_void>(cname.to_bytes_with_nul())
                    .map(|s| *s)
                    .unwrap_or(ptr::null())
            });

            let fbo = gl.create_framebuffer().map_err(|e| format!("fbo: {e}"))?;
            let tex = gl.create_texture().map_err(|e| format!("tex: {e}"))?;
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
                width,
                height,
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
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);

            Ok(Self {
                hwnd,
                hdc,
                hglrc,
                gl,
                fbo,
                tex,
                width,
                height,
                _opengl32: opengl32,
            })
        }
    }

    fn pump_messages(&self) {
        unsafe {
            let mut msg: Msg = std::mem::zeroed();
            while PeekMessageA(&raw mut msg, self.hwnd, 0, 0, 1) != 0 {
                let _ = TranslateMessage(&raw const msg);
                let _ = DispatchMessageA(&raw const msg);
            }
        }
    }
}

impl Drop for OffscreenGlContext {
    fn drop(&mut self) {
        unsafe {
            self.gl.delete_framebuffer(self.fbo);
            self.gl.delete_texture(self.tex);
            let _ = wglMakeCurrent(ptr::null_mut(), ptr::null_mut());
            let _ = wglDeleteContext(self.hglrc);
            let _ = ReleaseDC(self.hwnd, self.hdc);
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

unsafe extern "C" fn on_render_update(ctx: *mut c_void) {
    if ctx.is_null() {
        return;
    }
    let flag = unsafe { &*ctx.cast::<AtomicBool>() };
    flag.store(true, Ordering::Release);
}

struct MpvHarness {
    _gl_ctx: OffscreenGlContext,
    lib: Arc<MpvLibrary>,
    handle: *mut MpvHandle,
    render_ctx: *mut MpvRenderContext,
    needs_redraw: Box<AtomicBool>,
    fbo_id: i32,
    w: i32,
    h: i32,
    time_pos: f64,
    duration: f64,
    paused: bool,
    paused_for_cache: bool,
    core_idle: bool,
    seeking: bool,
    eof_reached: bool,
    awaiting_new_file: bool,
    load_seq: u64,
    awaiting_load_ack: bool,
    file_loaded: bool,
    rendered_frames_for_file: u64,
    rendered_frames_since_seek: u64,
    playback_restarts_since_seek: u64,
    last_end_file: Option<(c_int, c_int)>,
    logs: Vec<String>,
}

impl MpvHarness {
    fn new(lib_dir: &Path) -> Result<Self, String> {
        let gl_ctx = OffscreenGlContext::new(640, 360)?;
        let lib = MpvLibrary::load_from_dir(lib_dir)?;
        unsafe {
            let handle = lib.create();
            if handle.is_null() {
                return Err("mpv_create returned null".to_owned());
            }
            apply_default_mpv_options(&lib, handle)?;
            lib.set_option_string(handle, "mute", "yes")?;
            lib.initialize(handle)?;
            let _ = lib.request_log_messages(handle, "info");
            let _ = lib.observe_property(handle, 1, "time-pos", MPV_FORMAT_DOUBLE);
            let _ = lib.observe_property(handle, 2, "duration", MPV_FORMAT_DOUBLE);
            let _ = lib.observe_property(handle, 3, "pause", MPV_FORMAT_FLAG);
            let _ = lib.observe_property(handle, 4, "core-idle", MPV_FORMAT_FLAG);
            let _ = lib.observe_property(handle, 5, "paused-for-cache", MPV_FORMAT_FLAG);
            let _ = lib.observe_property(handle, 6, "seeking", MPV_FORMAT_FLAG);
            let _ = lib.observe_property(handle, 7, "eof-reached", MPV_FORMAT_FLAG);

            let render_ctx = lib.create_opengl_render_context(handle)?;
            let mut needs_redraw = Box::new(AtomicBool::new(false));
            let ptr_flag = ptr::from_mut(needs_redraw.as_mut()).cast::<c_void>();
            lib.render_set_update_callback(render_ctx, Some(on_render_update), ptr_flag);

            let fbo_id = gl_ctx.fbo.0.get() as i32;
            let w = gl_ctx.width;
            let h = gl_ctx.height;
            Ok(Self {
                _gl_ctx: gl_ctx,
                lib,
                handle,
                render_ctx,
                needs_redraw,
                fbo_id,
                w,
                h,
                time_pos: 0.0,
                duration: 0.0,
                paused: false,
                paused_for_cache: false,
                core_idle: false,
                seeking: false,
                eof_reached: false,
                awaiting_new_file: false,
                load_seq: 0,
                awaiting_load_ack: false,
                file_loaded: false,
                rendered_frames_for_file: 0,
                rendered_frames_since_seek: 0,
                playback_restarts_since_seek: 0,
                last_end_file: None,
                logs: Vec::new(),
            })
        }
    }

    fn stop(&mut self) {
        self.load_seq = self.load_seq.wrapping_add(1).max(1);
        self.awaiting_load_ack = false;
        self.awaiting_new_file = false;
        self.file_loaded = false;
        unsafe {
            let _ = self.lib.command_async(self.handle, 0, &["stop"]);
        }
        self.pump();
    }

    fn load_url(&mut self, url: &str) -> Result<(), String> {
        self.time_pos = 0.0;
        self.duration = 0.0;
        self.paused = false;
        self.paused_for_cache = false;
        self.core_idle = true;
        self.seeking = false;
        self.eof_reached = false;
        self.load_seq = self.load_seq.wrapping_add(1).max(1);
        self.awaiting_load_ack = true;
        self.awaiting_new_file = true;
        self.file_loaded = false;
        self.rendered_frames_for_file = 0;
        self.rendered_frames_since_seek = 0;
        self.playback_restarts_since_seek = 0;
        self.last_end_file = None;
        self.logs.clear();

        unsafe {
            self.lib
                .set_property_flag_async(self.handle, 0, "pause", false)?;
            self.lib
                .command_async(self.handle, self.load_seq, &["loadfile", url, "replace"])?;
        }
        Ok(())
    }

    fn seek_abs(&mut self, target_secs: f64) -> Result<(), String> {
        self.rendered_frames_since_seek = 0;
        self.playback_restarts_since_seek = 0;
        self.last_end_file = None;
        let target_str = format!("{target_secs:.3}");
        unsafe {
            self.lib.command_async(
                self.handle,
                0,
                &["seek", &target_str, "absolute+keyframes"],
            )
        }
    }

    fn pump(&mut self) {
        self._gl_ctx.pump_messages();
        unsafe {
            loop {
                let ev_ptr = self.lib.wait_event(self.handle, 0.0);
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
                            let err_s = self.lib.error_string(ev.error);
                            self.logs.push(format!("COMMAND_REPLY loadfile err={}: {err_s}", ev.error));
                        }
                    }
                    MPV_EVENT_START_FILE if !self.awaiting_load_ack => {
                        self.awaiting_new_file = true;
                        self.file_loaded = false;
                    }
                    MPV_EVENT_FILE_LOADED if !self.awaiting_load_ack => {
                        self.awaiting_new_file = false;
                        self.file_loaded = true;
                    }
                    MPV_EVENT_SEEK => {}
                    MPV_EVENT_PLAYBACK_RESTART if !self.awaiting_load_ack => {
                        self.awaiting_new_file = false;
                        self.playback_restarts_since_seek += 1;
                    }
                    MPV_EVENT_END_FILE if !self.awaiting_load_ack && !ev.data.is_null() => {
                        let ef = &*ev.data.cast::<MpvEventEndFile>();
                        self.last_end_file = Some((ef.reason, ef.error));
                        if ef.reason == MPV_END_FILE_REASON_ERROR {
                            let err_s = self.lib.error_string(ef.error);
                            self.logs.push(format!(
                                "END_FILE reason={} error={} ({err_s})",
                                ef.reason, ef.error
                            ));
                        } else if ef.reason != MPV_END_FILE_REASON_STOP {
                            self.logs
                                .push(format!("END_FILE reason={} error={}", ef.reason, ef.error));
                        }
                    }
                    MPV_EVENT_LOG_MESSAGE if !ev.data.is_null() => {
                        let lm = &*ev.data.cast::<MpvEventLogMessage>();
                        let prefix = if lm.prefix.is_null() {
                            "?".to_owned()
                        } else {
                            CStr::from_ptr(lm.prefix).to_string_lossy().into_owned()
                        };
                        let level = if lm.level.is_null() {
                            "?".to_owned()
                        } else {
                            CStr::from_ptr(lm.level).to_string_lossy().into_owned()
                        };
                        let text = if lm.text.is_null() {
                            String::new()
                        } else {
                            CStr::from_ptr(lm.text)
                                .to_string_lossy()
                                .trim_end()
                                .to_owned()
                        };
                        let keep = level == "error"
                            || level == "fatal"
                            || level == "warn"
                            || prefix.contains("curl")
                            || text.contains("seek")
                            || text.contains("EOF")
                            || text.contains("retrying");
                        if keep {
                            let line = format!("[mpv/{level}/{prefix}] {text}");
                            if self.logs.len() < 200 {
                                self.logs.push(line);
                            }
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
                                let p = *prop.data.cast::<f64>();
                                if p.is_finite() && p >= 0.0 {
                                    self.time_pos = p;
                                }
                            }
                            ("duration", MPV_FORMAT_DOUBLE) if !self.awaiting_load_ack => {
                                let d = *prop.data.cast::<f64>();
                                if d.is_finite() && d >= 0.0 {
                                    self.duration = d;
                                }
                            }
                            ("pause", MPV_FORMAT_FLAG) => {
                                self.paused = *prop.data.cast::<c_int>() != 0;
                            }
                            ("core-idle", MPV_FORMAT_FLAG) => {
                                self.core_idle = *prop.data.cast::<c_int>() != 0;
                            }
                            ("paused-for-cache", MPV_FORMAT_FLAG) => {
                                self.paused_for_cache = *prop.data.cast::<c_int>() != 0;
                            }
                            ("seeking", MPV_FORMAT_FLAG) => {
                                self.seeking = *prop.data.cast::<c_int>() != 0;
                            }
                            ("eof-reached", MPV_FORMAT_FLAG) => {
                                self.eof_reached = *prop.data.cast::<c_int>() != 0;
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }

            if self.needs_redraw.swap(false, Ordering::AcqRel) {
                let flags = self.lib.render_update(self.render_ctx);
                if !self.awaiting_new_file && (flags & MPV_RENDER_UPDATE_FRAME) != 0 {
                    if self
                        .lib
                        .render_fbo(self.render_ctx, self.fbo_id, self.w, self.h)
                        .is_ok()
                    {
                        self.rendered_frames_for_file += 1;
                        self.rendered_frames_since_seek += 1;
                    }
                    self.lib.render_report_swap(self.render_ctx);
                }
            }
        }
    }
}

impl Drop for MpvHarness {
    fn drop(&mut self) {
        unsafe {
            if !self.render_ctx.is_null() {
                self.lib
                    .render_set_update_callback(self.render_ctx, None, ptr::null_mut());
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

struct FileReport {
    name: String,
    size_bytes: u64,
    ttff_ms: u128,
    max_seek_ms: u128,
    seek_details: Vec<String>,
    burst_ms: u128,
    peak_ram_bytes: u64,
    passed: bool,
    notes: String,
}

fn collect_temp_artifacts() -> Vec<String> {
    let mut found = Vec::new();
    let temp_dir = std::env::temp_dir();
    if let Ok(entries) = std::fs::read_dir(&temp_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if name.contains("triangle") || name.contains("rqbit") || name.contains("mpv") {
                found.push(entry.path().display().to_string());
            }
        }
    }
    found.sort();
    found
}

#[test]
#[ignore = "requires E:\\AI pro\\Triangle\\Stress_test media and libmpv-2.dll"]
fn stress_test_all_videos_end_to_end() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("triangle_core=info")),
        )
        .try_init();
    let stress_root = Path::new(STRESS_DIR);
    assert!(
        stress_root.exists(),
        "Stress_test directory not found at {STRESS_DIR}"
    );
    let lib_dir = Path::new(LIBMPV_DIR);
    assert!(
        lib_dir.join("libmpv-2.dll").exists(),
        "libmpv-2.dll not found in {LIBMPV_DIR}"
    );

    let mut files: Vec<PathBuf> = std::fs::read_dir(stress_root)
        .expect("read Stress_test")
        .filter_map(|e| e.ok().map(|x| x.path()))
        .filter(|p| p.is_file())
        .collect();
    files.sort();
    assert!(!files.is_empty(), "No media files found in {STRESS_DIR}");

    let temp_before = collect_temp_artifacts();
    let rt = Runtime::new().expect("tokio runtime");

    let (seeder, receiver, items) = rt.block_on(async {
        let seeder = TriangleNode::start(NodeConfig {
            device_name: "Stress Seeder".to_owned(),
            max_ram_buffer_bytes: RAM_CAP_BYTES,
            sharing_enabled: true,
            ..Default::default()
        })
        .await
        .expect("start seeder");

        let receiver = TriangleNode::start(NodeConfig {
            device_name: "Stress Receiver".to_owned(),
            max_ram_buffer_bytes: RAM_CAP_BYTES,
            sharing_enabled: true,
            ..Default::default()
        })
        .await
        .expect("start receiver");

        let mut items: Vec<(PathBuf, MediaItem)> = Vec::new();
        for path in &files {
            let t0 = Instant::now();
            let (mt, mime) = infer_media_type_and_mime(path);
            let title = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("video")
                .to_owned();
            let item = seeder
                .share_local_file(
                    path.to_string_lossy().into_owned(),
                    Some(title),
                    mt,
                    Some(mime),
                )
                .await
                .expect("share local file");
            println!(
                "[SEED] {} ({:.2} MiB) ih={} hashed/shared in {} ms",
                item.title,
                item.size_bytes as f64 / (1024.0 * 1024.0),
                item.infohash,
                t0.elapsed().as_millis()
            );
            assert!(matches!(mt, MediaType::Video));
            items.push((path.clone(), item));
        }

        (seeder, receiver, items)
    });

    let seeder_addr = SocketAddr::from(([127, 0, 0, 1], seeder.bt_listen_port()));
    let mut mpv = MpvHarness::new(lib_dir).expect("init libmpv harness");
    let mut reports: Vec<FileReport> = Vec::new();

    println!("\n=== PHASE 1: Per-file Playback, TTFF & Rapid Forward/Backward Seeks ===");
    for (_path, item) in &items {
        let mut notes = Vec::new();
        let mut passed = true;

        mpv.stop();
        let t0 = Instant::now();
        let url = rt
            .block_on(receiver.prepare_stream_with_peers(item.clone(), vec![seeder_addr]))
            .expect("prepare stream");
        let prep_ms = t0.elapsed().as_millis();

        // Confirm superseded receiver torrents were torn down cleanly.
        let active = receiver.active_receiver_infohashes();
        if active != vec![item.infohash.to_ascii_lowercase()] {
            passed = false;
            notes.push(format!("leaked active torrents: {active:?}"));
        }

        mpv.load_url(&url).expect("mpv loadfile");
        let mut ttff_ms: Option<u128> = None;
        let mut loaded_ms: Option<u128> = None;
        let deadline = Instant::now() + Duration::from_secs(15);

        while Instant::now() < deadline {
            mpv.pump();
            if mpv.file_loaded && loaded_ms.is_none() {
                loaded_ms = Some(t0.elapsed().as_millis());
            }
            if mpv.rendered_frames_for_file > 0 && mpv.duration > 0.0 {
                ttff_ms = Some(t0.elapsed().as_millis());
                break;
            }
            if let Some((reason, err)) = mpv.last_end_file
                && reason == MPV_END_FILE_REASON_ERROR
            {
                passed = false;
                notes.push(format!("END_FILE error {err} before first frame"));
                break;
            }
            std::thread::sleep(Duration::from_millis(8));
        }

        let ttff_val = ttff_ms.unwrap_or_else(|| {
            passed = false;
            notes.push("TIMEOUT waiting for first rendered frame".to_owned());
            t0.elapsed().as_millis()
        });
        if ttff_val >= 2000 {
            notes.push(format!("TTFF {ttff_val}ms >= 2000ms target"));
        }

        // Play briefly (longer on 120 Mbps L5 so continuous playback crosses >64 MiB ring eviction).
        let play_secs = if item.size_bytes > 500 * 1024 * 1024 {
            5.0
        } else {
            0.7
        };
        let play_end = Instant::now() + Duration::from_secs_f64(play_secs);
        let pos_before_play = mpv.time_pos;
        let mut saw_nonzero_ram = false;
        while Instant::now() < play_end {
            mpv.pump();
            if let Ok(st) = receiver.swarm_stats(item.infohash.clone()) {
                if st.ram_cached_bytes > 0 {
                    saw_nonzero_ram = true;
                }
                if st.ram_cached_bytes > RAM_CAP_BYTES {
                    passed = false;
                    notes.push(format!(
                        "ram_cached_bytes {} > {}",
                        st.ram_cached_bytes, RAM_CAP_BYTES
                    ));
                }
            }
            if let Some((reason, err)) = mpv.last_end_file
                && reason == MPV_END_FILE_REASON_ERROR
            {
                passed = false;
                notes.push(format!("END_FILE error {err} during continuous playback"));
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        if !saw_nonzero_ram {
            passed = false;
            notes.push("0 B RAM stall during initial playback".to_owned());
        }
        if mpv.time_pos <= pos_before_play + 0.1 {
            passed = false;
            notes.push(format!(
                "playback time did not advance (before={pos_before_play:.2}s after={:.2}s)",
                mpv.time_pos
            ));
        }

        // Seeks: start (0%), 25%, 50%, 75%, near-EOF, back to start
        let dur = mpv.duration.max(1.0);
        let seek_targets = [
            ("start", 0.0_f64),
            ("25%", dur * 0.25),
            ("50%", dur * 0.50),
            ("75%", dur * 0.75),
            ("near-EOF", (dur - 2.0).max(dur * 0.88)),
            ("back-start", 0.2_f64),
        ];

        let mut max_seek_ms = 0u128;
        let mut seek_details = Vec::new();
        for (label, target) in seek_targets {
            let st0 = Instant::now();
            mpv.seek_abs(target).expect("seek_abs");
            let s_deadline = Instant::now() + Duration::from_secs(15);
            let mut seek_done = false;
            while Instant::now() < s_deadline {
                mpv.pump();
                let restarted = mpv.playback_restarts_since_seek > 0 && mpv.rendered_frames_since_seek > 0;
                let near_target = !mpv.seeking && mpv.rendered_frames_since_seek > 0 && !mpv.paused_for_cache;
                if restarted && near_target {
                    seek_done = true;
                    break;
                }
                if let Some((reason, err)) = mpv.last_end_file {
                    if reason == MPV_END_FILE_REASON_EOF && label == "near-EOF" && mpv.rendered_frames_since_seek > 0 {
                        seek_done = true;
                        break;
                    }
                    if reason == MPV_END_FILE_REASON_ERROR {
                        passed = false;
                        notes.push(format!("seek {label} hit END_FILE error {err}"));
                        break;
                    }
                }
                std::thread::sleep(Duration::from_millis(8));
            }
            let elapsed = st0.elapsed().as_millis();
            max_seek_ms = max_seek_ms.max(elapsed);
            if !seek_done {
                passed = false;
                notes.push(format!(
                    "seek {label} ({target:.1}s) stalled/timed out at pos={:.1}s pfc={} idle={} seeking={} eof={} restarts={} frames={}",
                    mpv.time_pos,
                    mpv.paused_for_cache,
                    mpv.core_idle,
                    mpv.seeking,
                    mpv.eof_reached,
                    mpv.playback_restarts_since_seek,
                    mpv.rendered_frames_since_seek
                ));
            }
            seek_details.push(format!("{label}:{elapsed}ms@{:.1}s", mpv.time_pos));
        }

        // Rapid seek burst: 10% -> 40% -> 80% -> 15% with 40ms spacing
        let bt0 = Instant::now();
        for frac in [0.10_f64, 0.40, 0.80, 0.15] {
            let _ = mpv.seek_abs(dur * frac);
            let step_end = Instant::now() + Duration::from_millis(40);
            while Instant::now() < step_end {
                mpv.pump();
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        let b_deadline = Instant::now() + Duration::from_secs(15);
        let mut burst_ok = false;
        while Instant::now() < b_deadline {
            mpv.pump();
            if mpv.playback_restarts_since_seek > 0
                && mpv.rendered_frames_since_seek > 0
                && !mpv.seeking
                && !mpv.paused_for_cache
            {
                burst_ok = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(8));
        }
        let burst_ms = bt0.elapsed().as_millis();
        if !burst_ok {
            passed = false;
            notes.push("rapid seek burst failed to settle cleanly".to_owned());
        }

        let peak_ram = receiver.peak_ram_bytes(&item.infohash);
        if peak_ram == 0 || peak_ram > RAM_CAP_BYTES {
            passed = false;
            notes.push(format!("peak_ram {peak_ram} invalid vs cap {RAM_CAP_BYTES}"));
        }

        let bad_mpv_logs: Vec<&String> = mpv
            .logs
            .iter()
            .filter(|l| l.contains("error") || l.contains("Packet corrupt") || l.contains("fatal"))
            .collect();
        if !bad_mpv_logs.is_empty() {
            passed = false;
            notes.push(format!("unexpected mpv error logs: {bad_mpv_logs:?}"));
        }
        if !mpv.logs.is_empty() {
            println!("  [mpv logs for {}]: {:?}", item.title, mpv.logs);
        }

        println!(
            "[FILE] {} | prep={}ms loaded={}ms TTFF={}ms | seeks=[{}] | burst={}ms | peak_ram={:.2} MiB | pass={}",
            item.title,
            prep_ms,
            loaded_ms.unwrap_or(0),
            ttff_val,
            seek_details.join(", "),
            burst_ms,
            peak_ram as f64 / (1024.0 * 1024.0),
            passed
        );

        reports.push(FileReport {
            name: item.title.clone(),
            size_bytes: item.size_bytes,
            ttff_ms: ttff_val,
            max_seek_ms,
            seek_details,
            burst_ms,
            peak_ram_bytes: peak_ram,
            passed,
            notes: notes.join("; "),
        });
    }

    println!("\n=== PHASE 2: Rapid Back-to-Back Switching Across All Files ===");
    let switch_order = [0usize, 4, 2, 1, 3, 4, 0];
    let mut switch_failures = Vec::new();
    for (step, &idx) in switch_order.iter().enumerate() {
        let (_, item) = &items[idx];
        let t0 = Instant::now();
        let url = rt
            .block_on(receiver.prepare_stream_with_peers(item.clone(), vec![seeder_addr]))
            .expect("prepare_stream switch");
        mpv.load_url(&url).expect("loadfile switch");

        let active = receiver.active_receiver_infohashes();
        if active != vec![item.infohash.to_ascii_lowercase()] {
            switch_failures.push(format!(
                "step {step} ({}) active={active:?}",
                item.title
            ));
        }

        // Wait only 250ms on intermediate rapid switches, full first frame on the final two.
        let wait_full = step >= switch_order.len() - 2;
        let max_wait = if wait_full {
            Duration::from_secs(10)
        } else {
            Duration::from_millis(250)
        };
        let deadline = Instant::now() + max_wait;
        let mut first_frame = false;
        while Instant::now() < deadline {
            mpv.pump();
            if wait_full && mpv.rendered_frames_for_file > 0 && mpv.duration > 0.0 {
                first_frame = true;
                break;
            }
            if let Some((reason, err)) = mpv.last_end_file
                && reason == MPV_END_FILE_REASON_ERROR
            {
                switch_failures.push(format!("step {step} ({}) mpv error {err}", item.title));
                break;
            }
            std::thread::sleep(Duration::from_millis(8));
        }
        if wait_full && !first_frame {
            switch_failures.push(format!(
                "step {step} ({}) did not render first frame within 10s",
                item.title
            ));
        }
        println!(
            "  switch[{step}] -> {} ({} ms) full={wait_full} frames={}",
            item.title,
            t0.elapsed().as_millis(),
            mpv.rendered_frames_for_file
        );
    }

    rt.block_on(receiver.stop_active_streams())
        .expect("stop_active_streams");
    assert!(
        receiver.active_receiver_infohashes().is_empty(),
        "receiver still has active torrents after stop_active_streams: {:?}",
        receiver.active_receiver_infohashes()
    );

    drop(mpv);
    rt.block_on(async {
        let _ = receiver.shutdown().await;
        let _ = seeder.shutdown().await;
    });

    let temp_after = collect_temp_artifacts();
    assert_eq!(
        temp_before, temp_after,
        "unexpected temp/disk cache artifacts created: before={temp_before:?}, after={temp_after:?}"
    );

    println!("\n=== SUMMARY TABLE ===");
    for r in &reports {
        println!(
            "{} | {} bytes | TTFF={}ms | max_seek={}ms | burst={}ms | peak_ram={:.2} MiB | pass={} | seeks=[{}] | {}",
            r.name,
            r.size_bytes,
            r.ttff_ms,
            r.max_seek_ms,
            r.burst_ms,
            r.peak_ram_bytes as f64 / (1024.0 * 1024.0),
            r.passed,
            r.seek_details.join(", "),
            r.notes
        );
    }

    assert!(
        switch_failures.is_empty(),
        "rapid switch failures: {switch_failures:?}"
    );
    assert!(
        reports.iter().all(|r| r.passed && r.ttff_ms < 2000),
        "one or more stress files failed or exceeded 2s TTFF target"
    );
}
