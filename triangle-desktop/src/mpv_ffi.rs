#![allow(non_camel_case_types, clippy::missing_safety_doc)]

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::Path;
use std::ptr;
use std::sync::Arc;

use libloading::Library;

pub const MPV_FORMAT_STRING: c_int = 1;
pub const MPV_FORMAT_FLAG: c_int = 3;
pub const MPV_FORMAT_INT64: c_int = 4;
pub const MPV_FORMAT_DOUBLE: c_int = 5;

pub const MPV_EVENT_NONE: c_int = 0;
pub const MPV_EVENT_LOG_MESSAGE: c_int = 2;
pub const MPV_EVENT_COMMAND_REPLY: c_int = 5;
pub const MPV_EVENT_START_FILE: c_int = 6;
pub const MPV_EVENT_END_FILE: c_int = 7;
pub const MPV_EVENT_FILE_LOADED: c_int = 8;
pub const MPV_EVENT_VIDEO_RECONFIG: c_int = 17;
pub const MPV_EVENT_SEEK: c_int = 20;
pub const MPV_EVENT_PLAYBACK_RESTART: c_int = 21;
pub const MPV_EVENT_PROPERTY_CHANGE: c_int = 22;

pub const MPV_END_FILE_REASON_EOF: c_int = 0;
pub const MPV_END_FILE_REASON_STOP: c_int = 2;
pub const MPV_END_FILE_REASON_QUIT: c_int = 3;
pub const MPV_END_FILE_REASON_ERROR: c_int = 4;
pub const MPV_END_FILE_REASON_REDIRECT: c_int = 5;

pub const MPV_RENDER_PARAM_INVALID: c_int = 0;
pub const MPV_RENDER_PARAM_API_TYPE: c_int = 1;
pub const MPV_RENDER_PARAM_OPENGL_INIT_PARAMS: c_int = 2;
pub const MPV_RENDER_PARAM_OPENGL_FBO: c_int = 3;
pub const MPV_RENDER_PARAM_FLIP_Y: c_int = 4;
pub const MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME: c_int = 12;
pub const MPV_RENDER_PARAM_SW_SIZE: c_int = 17;
pub const MPV_RENDER_PARAM_SW_FORMAT: c_int = 18;
pub const MPV_RENDER_PARAM_SW_STRIDE: c_int = 19;
pub const MPV_RENDER_PARAM_SW_POINTER: c_int = 20;

pub const MPV_RENDER_UPDATE_FRAME: u64 = 1 << 0;

#[repr(C)]
pub struct MpvHandle {
    _private: [u8; 0],
}

#[repr(C)]
pub struct MpvRenderContext {
    _private: [u8; 0],
}

#[repr(C)]
pub struct MpvRenderParam {
    pub type_: c_int,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct MpvOpenGlInitParams {
    pub get_proc_address:
        Option<unsafe extern "C" fn(ctx: *mut c_void, name: *const c_char) -> *mut c_void>,
    pub get_proc_address_ctx: *mut c_void,
}

#[repr(C)]
pub struct MpvOpenGlFbo {
    pub fbo: c_int,
    pub w: c_int,
    pub h: c_int,
    pub internal_format: c_int,
}

#[repr(C)]
pub struct MpvEvent {
    pub event_id: c_int,
    pub error: c_int,
    pub reply_userdata: u64,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct MpvEventProperty {
    pub name: *const c_char,
    pub format: c_int,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct MpvEventLogMessage {
    pub prefix: *const c_char,
    pub level: *const c_char,
    pub text: *const c_char,
    pub log_level: c_int,
}

#[repr(C)]
pub struct MpvEventEndFile {
    pub reason: c_int,
    pub error: c_int,
    pub playlist_entry_id: i64,
    pub playlist_insert_id: i64,
    pub playlist_insert_num_entries: c_int,
}

type FnMpvCreate = unsafe extern "C" fn() -> *mut MpvHandle;
type FnMpvInitialize = unsafe extern "C" fn(*mut MpvHandle) -> c_int;
type FnMpvTerminateDestroy = unsafe extern "C" fn(*mut MpvHandle);
type FnMpvSetOptionString =
    unsafe extern "C" fn(*mut MpvHandle, *const c_char, *const c_char) -> c_int;
type FnMpvCommandAsync =
    unsafe extern "C" fn(*mut MpvHandle, u64, *const *const c_char) -> c_int;
type FnMpvSetPropertyAsync =
    unsafe extern "C" fn(*mut MpvHandle, u64, *const c_char, c_int, *mut c_void) -> c_int;
type FnMpvGetProperty =
    unsafe extern "C" fn(*mut MpvHandle, *const c_char, c_int, *mut c_void) -> c_int;
type FnMpvGetPropertyString =
    unsafe extern "C" fn(*mut MpvHandle, *const c_char) -> *mut c_char;
type FnMpvFree = unsafe extern "C" fn(*mut c_void);
type FnMpvObserveProperty =
    unsafe extern "C" fn(*mut MpvHandle, u64, *const c_char, c_int) -> c_int;
type FnMpvWaitEvent = unsafe extern "C" fn(*mut MpvHandle, f64) -> *mut MpvEvent;
type FnMpvRequestLogMessages = unsafe extern "C" fn(*mut MpvHandle, *const c_char) -> c_int;
type FnMpvErrorString = unsafe extern "C" fn(c_int) -> *const c_char;

type FnMpvRenderContextCreate =
    unsafe extern "C" fn(*mut *mut MpvRenderContext, *mut MpvHandle, *mut MpvRenderParam) -> c_int;
type FnMpvRenderContextSetUpdateCallback = unsafe extern "C" fn(
    *mut MpvRenderContext,
    Option<unsafe extern "C" fn(*mut c_void)>,
    *mut c_void,
);
type FnMpvRenderContextUpdate = unsafe extern "C" fn(*mut MpvRenderContext) -> u64;
type FnMpvRenderContextRender =
    unsafe extern "C" fn(*mut MpvRenderContext, *mut MpvRenderParam) -> c_int;
type FnMpvRenderContextReportSwap = unsafe extern "C" fn(*mut MpvRenderContext);
type FnMpvRenderContextFree = unsafe extern "C" fn(*mut MpvRenderContext);

type FnWglGetProcAddress = unsafe extern "C" fn(*const c_char) -> *mut c_void;

/// Dynamically loaded `libmpv-2.dll` function table + `opengl32.dll` symbol resolver.
pub struct MpvLibrary {
    _lib: Library,
    opengl32: Library,
    wgl_get_proc_address: FnWglGetProcAddress,
    mpv_create: FnMpvCreate,
    mpv_initialize: FnMpvInitialize,
    mpv_terminate_destroy: FnMpvTerminateDestroy,
    mpv_set_option_string: FnMpvSetOptionString,
    mpv_command_async: FnMpvCommandAsync,
    mpv_set_property_async: FnMpvSetPropertyAsync,
    mpv_get_property: FnMpvGetProperty,
    mpv_get_property_string: FnMpvGetPropertyString,
    mpv_free: FnMpvFree,
    mpv_observe_property: FnMpvObserveProperty,
    mpv_wait_event: FnMpvWaitEvent,
    mpv_request_log_messages: FnMpvRequestLogMessages,
    mpv_error_string: FnMpvErrorString,
    mpv_render_context_create: FnMpvRenderContextCreate,
    mpv_render_context_set_update_callback: FnMpvRenderContextSetUpdateCallback,
    mpv_render_context_update: FnMpvRenderContextUpdate,
    mpv_render_context_render: FnMpvRenderContextRender,
    mpv_render_context_report_swap: FnMpvRenderContextReportSwap,
    mpv_render_context_free: FnMpvRenderContextFree,
}

// Safety: all resolved function pointers belong to loaded process-wide DLLs kept alive inside MpvLibrary.
unsafe impl Send for MpvLibrary {}
unsafe impl Sync for MpvLibrary {}

impl MpvLibrary {
    /// Loads `libmpv-2.dll` from the given directory (strictly adjacent to `triangle-desktop.exe`).
    pub fn load_from_dir(dir: &Path) -> Result<Arc<Self>, String> {
        let dll_path = dir.join("libmpv-2.dll");
        if !dll_path.exists() {
            return Err(format!(
                "libmpv-2.dll not found at {}. Run scripts/package-windows.ps1 or place libmpv-2.dll beside the executable.",
                dll_path.display()
            ));
        }

        unsafe {
            let lib = Library::new(&dll_path)
                .map_err(|e| format!("failed to load {}: {e}", dll_path.display()))?;
            let opengl32 = Library::new("opengl32.dll")
                .map_err(|e| format!("failed to load opengl32.dll: {e}"))?;

            let wgl_get_proc_address = *opengl32
                .get::<FnWglGetProcAddress>(b"wglGetProcAddress\0")
                .map_err(|e| format!("missing wglGetProcAddress: {e}"))?;

            macro_rules! load_sym {
                ($name:literal, $ty:ty) => {
                    *lib.get::<$ty>($name).map_err(|e| {
                        format!(
                            "missing symbol {} in libmpv-2.dll: {e}",
                            String::from_utf8_lossy($name)
                        )
                    })?
                };
            }

            Ok(Arc::new(Self {
                mpv_create: load_sym!(b"mpv_create\0", FnMpvCreate),
                mpv_initialize: load_sym!(b"mpv_initialize\0", FnMpvInitialize),
                mpv_terminate_destroy: load_sym!(b"mpv_terminate_destroy\0", FnMpvTerminateDestroy),
                mpv_set_option_string: load_sym!(b"mpv_set_option_string\0", FnMpvSetOptionString),
                mpv_command_async: load_sym!(b"mpv_command_async\0", FnMpvCommandAsync),
                mpv_set_property_async: load_sym!(
                    b"mpv_set_property_async\0",
                    FnMpvSetPropertyAsync
                ),
                mpv_get_property: load_sym!(b"mpv_get_property\0", FnMpvGetProperty),
                mpv_get_property_string: load_sym!(
                    b"mpv_get_property_string\0",
                    FnMpvGetPropertyString
                ),
                mpv_free: load_sym!(b"mpv_free\0", FnMpvFree),
                mpv_observe_property: load_sym!(
                    b"mpv_observe_property\0",
                    FnMpvObserveProperty
                ),
                mpv_wait_event: load_sym!(b"mpv_wait_event\0", FnMpvWaitEvent),
                mpv_request_log_messages: load_sym!(
                    b"mpv_request_log_messages\0",
                    FnMpvRequestLogMessages
                ),
                mpv_error_string: load_sym!(b"mpv_error_string\0", FnMpvErrorString),
                mpv_render_context_create: load_sym!(
                    b"mpv_render_context_create\0",
                    FnMpvRenderContextCreate
                ),
                mpv_render_context_set_update_callback: load_sym!(
                    b"mpv_render_context_set_update_callback\0",
                    FnMpvRenderContextSetUpdateCallback
                ),
                mpv_render_context_update: load_sym!(
                    b"mpv_render_context_update\0",
                    FnMpvRenderContextUpdate
                ),
                mpv_render_context_render: load_sym!(
                    b"mpv_render_context_render\0",
                    FnMpvRenderContextRender
                ),
                mpv_render_context_report_swap: load_sym!(
                    b"mpv_render_context_report_swap\0",
                    FnMpvRenderContextReportSwap
                ),
                mpv_render_context_free: load_sym!(
                    b"mpv_render_context_free\0",
                    FnMpvRenderContextFree
                ),
                wgl_get_proc_address,
                opengl32,
                _lib: lib,
            }))
        }
    }

    pub fn error_string(&self, err: c_int) -> String {
        unsafe {
            let ptr = (self.mpv_error_string)(err);
            if ptr.is_null() {
                format!("mpv error {err}")
            } else {
                CStr::from_ptr(ptr).to_string_lossy().into_owned()
            }
        }
    }

    pub fn check(&self, err: c_int) -> Result<(), String> {
        if err >= 0 {
            Ok(())
        } else {
            Err(self.error_string(err))
        }
    }

    pub unsafe fn create(&self) -> *mut MpvHandle {
        unsafe { (self.mpv_create)() }
    }

    pub unsafe fn initialize(&self, handle: *mut MpvHandle) -> Result<(), String> {
        let rc = unsafe { (self.mpv_initialize)(handle) };
        self.check(rc)
    }

    pub unsafe fn terminate_destroy(&self, handle: *mut MpvHandle) {
        unsafe { (self.mpv_terminate_destroy)(handle) };
    }

    pub unsafe fn set_option_string(
        &self,
        handle: *mut MpvHandle,
        name: &str,
        value: &str,
    ) -> Result<(), String> {
        let c_name = CString::new(name).map_err(|e| e.to_string())?;
        let c_val = CString::new(value).map_err(|e| e.to_string())?;
        let rc = unsafe { (self.mpv_set_option_string)(handle, c_name.as_ptr(), c_val.as_ptr()) };
        self.check(rc)
    }

    pub unsafe fn command_async(
        &self,
        handle: *mut MpvHandle,
        reply_userdata: u64,
        args: &[&str],
    ) -> Result<(), String> {
        let c_args: Vec<CString> = args
            .iter()
            .map(|s| CString::new(*s))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        let mut ptrs: Vec<*const c_char> = c_args.iter().map(|s| s.as_ptr()).collect();
        ptrs.push(ptr::null());
        let rc = unsafe { (self.mpv_command_async)(handle, reply_userdata, ptrs.as_ptr()) };
        self.check(rc)
    }

    pub unsafe fn set_property_flag_async(
        &self,
        handle: *mut MpvHandle,
        reply_userdata: u64,
        name: &str,
        value: bool,
    ) -> Result<(), String> {
        let c_name = CString::new(name).map_err(|e| e.to_string())?;
        let mut flag: c_int = i32::from(value);
        let rc = unsafe {
            (self.mpv_set_property_async)(
                handle,
                reply_userdata,
                c_name.as_ptr(),
                MPV_FORMAT_FLAG,
                (&raw mut flag).cast::<c_void>(),
            )
        };
        self.check(rc)
    }

    pub unsafe fn set_property_double_async(
        &self,
        handle: *mut MpvHandle,
        reply_userdata: u64,
        name: &str,
        value: f64,
    ) -> Result<(), String> {
        let c_name = CString::new(name).map_err(|e| e.to_string())?;
        let mut val = value;
        let rc = unsafe {
            (self.mpv_set_property_async)(
                handle,
                reply_userdata,
                c_name.as_ptr(),
                MPV_FORMAT_DOUBLE,
                (&raw mut val).cast::<c_void>(),
            )
        };
        self.check(rc)
    }

    pub unsafe fn set_property_string_async(
        &self,
        handle: *mut MpvHandle,
        reply_userdata: u64,
        name: &str,
        value: &str,
    ) -> Result<(), String> {
        let c_name = CString::new(name).map_err(|e| e.to_string())?;
        let c_val = CString::new(value).map_err(|e| e.to_string())?;
        let mut ptr = c_val.as_ptr();
        let rc = unsafe {
            (self.mpv_set_property_async)(
                handle,
                reply_userdata,
                c_name.as_ptr(),
                MPV_FORMAT_STRING,
                (&raw mut ptr).cast::<c_void>(),
            )
        };
        self.check(rc)
    }

    pub unsafe fn get_property_double(&self, handle: *mut MpvHandle, name: &str) -> Option<f64> {
        let c_name = CString::new(name).ok()?;
        let mut val: f64 = 0.0;
        let rc = unsafe {
            (self.mpv_get_property)(
                handle,
                c_name.as_ptr(),
                MPV_FORMAT_DOUBLE,
                (&raw mut val).cast::<c_void>(),
            )
        };
        if rc >= 0 && val.is_finite() {
            Some(val)
        } else {
            None
        }
    }

    pub unsafe fn get_property_string(&self, handle: *mut MpvHandle, name: &str) -> Option<String> {
        let c_name = CString::new(name).ok()?;
        let raw = unsafe { (self.mpv_get_property_string)(handle, c_name.as_ptr()) };
        if raw.is_null() {
            return None;
        }
        let result = unsafe { CStr::from_ptr(raw).to_string_lossy().into_owned() };
        unsafe { (self.mpv_free)(raw.cast::<c_void>()) };
        Some(result)
    }

    pub unsafe fn observe_property(
        &self,
        handle: *mut MpvHandle,
        reply_userdata: u64,
        name: &str,
        format: c_int,
    ) -> Result<(), String> {
        let c_name = CString::new(name).map_err(|e| e.to_string())?;
        let rc =
            unsafe { (self.mpv_observe_property)(handle, reply_userdata, c_name.as_ptr(), format) };
        self.check(rc)
    }

    pub unsafe fn wait_event(&self, handle: *mut MpvHandle, timeout: f64) -> *mut MpvEvent {
        unsafe { (self.mpv_wait_event)(handle, timeout) }
    }

    pub unsafe fn request_log_messages(
        &self,
        handle: *mut MpvHandle,
        min_level: &str,
    ) -> Result<(), String> {
        let c_level = CString::new(min_level).map_err(|e| e.to_string())?;
        let rc = unsafe { (self.mpv_request_log_messages)(handle, c_level.as_ptr()) };
        self.check(rc)
    }

    pub unsafe fn create_opengl_render_context(
        &self,
        handle: *mut MpvHandle,
    ) -> Result<*mut MpvRenderContext, String> {
        let api_type = c"opengl";
        let mut init_params = MpvOpenGlInitParams {
            get_proc_address: Some(gl_get_proc_address),
            get_proc_address_ctx: ptr::from_ref(self).cast_mut().cast::<c_void>(),
        };
        let mut params = [
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_API_TYPE,
                data: api_type.as_ptr().cast_mut().cast::<c_void>(),
            },
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_OPENGL_INIT_PARAMS,
                data: (&raw mut init_params).cast::<c_void>(),
            },
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_INVALID,
                data: ptr::null_mut(),
            },
        ];

        let mut render_ctx: *mut MpvRenderContext = ptr::null_mut();
        let rc = unsafe {
            (self.mpv_render_context_create)(&raw mut render_ctx, handle, params.as_mut_ptr())
        };
        self.check(rc)?;
        Ok(render_ctx)
    }

    pub unsafe fn render_set_update_callback(
        &self,
        ctx: *mut MpvRenderContext,
        callback: Option<unsafe extern "C" fn(*mut c_void)>,
        callback_ctx: *mut c_void,
    ) {
        unsafe { (self.mpv_render_context_set_update_callback)(ctx, callback, callback_ctx) };
    }

    pub unsafe fn render_update(&self, ctx: *mut MpvRenderContext) -> u64 {
        unsafe { (self.mpv_render_context_update)(ctx) }
    }

    pub unsafe fn render_fbo(
        &self,
        ctx: *mut MpvRenderContext,
        fbo: i32,
        width: i32,
        height: i32,
    ) -> Result<(), String> {
        let mut fbo_param = MpvOpenGlFbo {
            fbo,
            w: width,
            h: height,
            internal_format: 0,
        };
        let mut flip_y: c_int = 1;
        let mut block_for_target_time: c_int = 0;
        let mut params = [
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_OPENGL_FBO,
                data: (&raw mut fbo_param).cast::<c_void>(),
            },
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_FLIP_Y,
                data: (&raw mut flip_y).cast::<c_void>(),
            },
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME,
                data: (&raw mut block_for_target_time).cast::<c_void>(),
            },
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_INVALID,
                data: ptr::null_mut(),
            },
        ];
        let rc = unsafe { (self.mpv_render_context_render)(ctx, params.as_mut_ptr()) };
        self.check(rc)
    }

    pub unsafe fn create_sw_render_context(
        &self,
        handle: *mut MpvHandle,
    ) -> Result<*mut MpvRenderContext, String> {
        let api_type = c"sw";
        let mut params = [
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_API_TYPE,
                data: api_type.as_ptr().cast_mut().cast::<c_void>(),
            },
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_INVALID,
                data: ptr::null_mut(),
            },
        ];
        let mut render_ctx: *mut MpvRenderContext = ptr::null_mut();
        let rc = unsafe {
            (self.mpv_render_context_create)(&raw mut render_ctx, handle, params.as_mut_ptr())
        };
        self.check(rc)?;
        Ok(render_ctx)
    }

    pub unsafe fn render_sw_frame(
        &self,
        ctx: *mut MpvRenderContext,
        width: usize,
        height: usize,
        rgba_out: &mut [u8],
    ) -> Result<(), String> {
        let mut sw_size: [c_int; 2] = [width as c_int, height as c_int];
        let sw_format = c"rgba";
        let mut sw_stride: usize = width * 4;
        let mut params = [
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_SW_SIZE,
                data: sw_size.as_mut_ptr().cast::<c_void>(),
            },
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_SW_FORMAT,
                data: sw_format.as_ptr().cast_mut().cast::<c_void>(),
            },
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_SW_STRIDE,
                data: (&raw mut sw_stride).cast::<c_void>(),
            },
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_SW_POINTER,
                data: rgba_out.as_mut_ptr().cast::<c_void>(),
            },
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_INVALID,
                data: ptr::null_mut(),
            },
        ];
        let rc = unsafe { (self.mpv_render_context_render)(ctx, params.as_mut_ptr()) };
        self.check(rc)
    }

    /// Extracts the first decoded video keyframe (`0.0s`, no seek) into RGBA bytes using mpv's
    /// software renderer.
    pub fn extract_sw_first_frame(
        &self,
        source: &str,
        width: usize,
        height: usize,
    ) -> Option<Vec<u8>> {
        if width == 0 || height == 0 {
            return None;
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        unsafe {
            let handle = self.create();
            if handle.is_null() {
                return None;
            }
            for &(k, v) in &[
                ("vo", "libmpv"),
                ("vid", "1"),
                ("hwdec", "no"),
                ("aid", "no"),
                ("sid", "no"),
                ("ytdl", "no"),
                ("cache", "no"),
                ("cache-on-disk", "no"),
                ("quiet", "yes"),
                ("pause", "yes"),
            ] {
                if self.set_option_string(handle, k, v).is_err() {
                    self.terminate_destroy(handle);
                    return None;
                }
            }
            if self.initialize(handle).is_err() {
                self.terminate_destroy(handle);
                return None;
            }
            let Ok(sw_ctx) = self.create_sw_render_context(handle) else {
                self.terminate_destroy(handle);
                return None;
            };

            if self
                .command_async(handle, 1, &["loadfile", source, "replace"])
                .is_err()
            {
                self.render_free(sw_ctx);
                self.terminate_destroy(handle);
                return None;
            }

            let mut buf = vec![0u8; width * height * 4];
            let mut file_ready = false;
            let mut result = None;

            while std::time::Instant::now() < deadline {
                let ev_ptr = self.wait_event(handle, 0.05);
                if !ev_ptr.is_null() {
                    let ev = &*ev_ptr;
                    match ev.event_id {
                        MPV_EVENT_END_FILE => break,
                        MPV_EVENT_FILE_LOADED
                        | MPV_EVENT_VIDEO_RECONFIG
                        | MPV_EVENT_PLAYBACK_RESTART => {
                            file_ready = true;
                        }
                        _ => {}
                    }
                }

                if file_ready
                    && (self.render_update(sw_ctx) & MPV_RENDER_UPDATE_FRAME) != 0
                    && self.render_sw_frame(sw_ctx, width, height, &mut buf).is_ok()
                {
                    result = Some(buf);
                    break;
                }
            }

            self.render_free(sw_ctx);
            self.terminate_destroy(handle);
            result
        }
    }

    /// Probes the media duration in whole seconds using `libmpv` with video/audio output disabled.
    pub fn probe_duration_secs(&self, source: &str) -> Option<u64> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
        unsafe {
            let handle = self.create();
            if handle.is_null() {
                return None;
            }
            for &(k, v) in &[
                ("vo", "null"),
                ("vid", "no"),
                ("aid", "no"),
                ("sid", "no"),
                ("ytdl", "no"),
                ("cache", "no"),
                ("cache-on-disk", "no"),
                ("quiet", "yes"),
                ("pause", "yes"),
            ] {
                if self.set_option_string(handle, k, v).is_err() {
                    self.terminate_destroy(handle);
                    return None;
                }
            }
            if self.initialize(handle).is_err() {
                self.terminate_destroy(handle);
                return None;
            }
            if self
                .command_async(handle, 1, &["loadfile", source, "replace"])
                .is_err()
            {
                self.terminate_destroy(handle);
                return None;
            }

            let mut result = None;
            while std::time::Instant::now() < deadline {
                let ev_ptr = self.wait_event(handle, 0.05);
                if !ev_ptr.is_null() {
                    let ev = &*ev_ptr;
                    match ev.event_id {
                        MPV_EVENT_END_FILE => break,
                        MPV_EVENT_FILE_LOADED => {
                            if let Some(dur) = self.get_property_double(handle, "duration")
                                && dur.is_finite()
                                && dur > 0.0
                            {
                                let secs = dur.round() as u64;
                                if secs > 0 {
                                    result = Some(secs);
                                }
                            }
                            break;
                        }
                        _ => {}
                    }
                }
            }

            self.terminate_destroy(handle);
            result
        }
    }

    pub unsafe fn render_report_swap(&self, ctx: *mut MpvRenderContext) {
        unsafe { (self.mpv_render_context_report_swap)(ctx) };
    }

    pub unsafe fn render_free(&self, ctx: *mut MpvRenderContext) {
        unsafe { (self.mpv_render_context_free)(ctx) };
    }

    fn resolve_gl_proc(&self, name: *const c_char) -> *mut c_void {
        if name.is_null() {
            return ptr::null_mut();
        }
        unsafe {
            let addr = (self.wgl_get_proc_address)(name);
            let num = addr as usize;
            if num != 0 && num != 1 && num != 2 && num != 3 && num != usize::MAX {
                return addr;
            }
            let bytes = CStr::from_ptr(name).to_bytes_with_nul();
            self.opengl32
                .get::<*mut c_void>(bytes)
                .map(|sym| *sym)
                .unwrap_or(ptr::null_mut())
        }
    }
}

unsafe extern "C" fn gl_get_proc_address(ctx: *mut c_void, name: *const c_char) -> *mut c_void {
    if ctx.is_null() {
        return ptr::null_mut();
    }
    let lib = unsafe { &*ctx.cast::<MpvLibrary>() };
    lib.resolve_gl_proc(name)
}
